use super::*;
use directional_strategy::{Profile, Signal, Strategy};

#[derive(PartialEq, Clone)]
struct Request {
    asset: String,
    market: String,
    period: Period,
    strategy: Strategy,
}

struct Reading {
    source: String,
    close_at: i64,
    expires: i64,
    signal: Signal,
    profile: Option<Profile>,
    archive_note: String,
}

type Reply = Result<Reading, String>;

#[cfg(test)]
#[test]
fn calendar_month_closes_at_next_month_start() {
    let ts = |s: &str| {
        chrono::DateTime::parse_from_rfc3339(s)
            .unwrap()
            .timestamp_millis()
    };
    let feb = ts("2024-02-01T00:00:00Z");
    let mar = ts("2024-03-01T00:00:00Z");
    assert_eq!(boundary(feb, Period::Month, true), mar);
    assert_eq!(
        boundary(mar, Period::Month, true),
        ts("2024-04-01T00:00:00Z")
    );
    assert_eq!(boundary(feb, Period::Week, false) - feb, 7 * 86_400_000);
}

fn boundary(stamp: i64, period: Period, calendar_month: bool) -> i64 {
    if period == Period::Month && calendar_month {
        return chrono::DateTime::from_timestamp_millis(stamp)
            .and_then(|t| t.checked_add_months(chrono::Months::new(1)))
            .map_or(i64::MAX, |t| t.timestamp_millis());
    }
    stamp.saturating_add(period.duration_ms())
}

fn closed(
    bars: &mut Vec<market::Candle>,
    period: Period,
    now: i64,
    calendar: bool,
) -> Result<i64, String> {
    bars.retain(|b| boundary(b.stamp, period, calendar) <= now);
    let last = bars.last().ok_or("等待已收盘的 K 线")?.stamp;
    if now >= boundary(boundary(last, period, calendar), period, calendar) {
        return Err("行情已过期，等待最新收盘数据".into());
    }
    Ok(last)
}

fn read(req: &Request) -> Reply {
    let (source, mut bars) = market::fetch_deep_history(&req.market, &req.asset, req.period)
        .ok_or("暂未获取到交易所行情")?;
    let now = chrono::Utc::now().timestamp_millis();
    use chrono::Datelike;
    let calendar = source != "Gate"
        || bars.iter().all(|b| {
            chrono::DateTime::from_timestamp_millis(b.stamp).is_some_and(|d| d.day() == 1)
        });
    let stamp = closed(&mut bars, req.period, now, calendar)?;
    let close_at = boundary(stamp, req.period, calendar);
    let mut btc = Vec::new();
    if req.strategy == Strategy::ShortAlt {
        let (btc_source, mut benchmark) =
            market::fetch_deep_history(&source, "BTC", req.period).ok_or("等待 BTC 基准行情")?;
        if btc_source != source || closed(&mut benchmark, req.period, now, calendar)? != stamp {
            return Err("等待同一交易所、同一周期的 BTC 收盘数据".into());
        }
        btc = benchmark;
    }
    let (profile, archive_note) = directional_strategy::portable_calibration(
        req.strategy,
        &req.asset,
        &source,
        req.period,
        &bars,
        &btc,
    )?;
    let signal =
        directional_strategy::evaluate_calibrated(req.strategy, &bars, &btc, profile.as_ref());
    Ok(Reading {
        source,
        close_at,
        expires: boundary(close_at, req.period, calendar),
        signal,
        profile,
        archive_note,
    })
}

pub(super) struct Panel {
    pub(super) short: bool,
    period: Period,
    key: Option<Request>,
    pending: Option<(Request, mpsc::Receiver<Reply>)>,
    result: Option<Reply>,
    refreshed: Option<Instant>,
}

impl Default for Panel {
    fn default() -> Self {
        Self {
            short: false,
            period: Period::FourHours,
            key: None,
            pending: None,
            result: None,
            refreshed: None,
        }
    }
}

impl Panel {
    pub(super) fn short_summary(&self, asset: &str, market: &str) -> String {
        let prefix = format!("{asset} · {} · 做空", self.period.label());
        if self.key.as_ref().is_some_and(|key| {
            key.asset == asset
                && key.market == market
                && key.strategy != Strategy::Long
                && key.period == self.period
        }) {
            if let Some(Ok(r)) = &self.result {
                if chrono::Utc::now().timestamp_millis() < r.expires {
                    return format!(
                        "{prefix} · {} · {}",
                        if r.signal.active {
                            "共振成立"
                        } else {
                            "观望"
                        },
                        r.signal.reason
                    );
                }
            }
        }
        format!("{prefix} · 等待验证，可在「行情分析」查看")
    }
    fn refresh(&mut self, req: Request, ctx: &egui::Context) {
        if self.key.as_ref() != Some(&req) {
            self.key = Some(req.clone());
            self.result = None;
            self.refreshed = None;
        }
        if let Some((key, rx)) = self.pending.as_ref() {
            let result = match rx.try_recv() {
                Ok(value) => value,
                Err(mpsc::TryRecvError::Disconnected) => Err("分析任务中断，稍后重试".into()),
                Err(mpsc::TryRecvError::Empty) => return,
            };
            if key == &req {
                self.result = Some(result);
                self.refreshed = Some(Instant::now());
            }
            self.pending = None;
        }
        let retry = match self.result.as_ref() {
            Some(Ok(reading)) => {
                let expires = reading.expires;
                chrono::Utc::now().timestamp_millis() >= expires
            }
            _ => self
                .refreshed
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(30)),
        };
        if retry {
            self.result = None;
            let (tx, rx) = mpsc::channel();
            self.pending = Some((req.clone(), rx));
            let wake = ctx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(read(&req));
                wake.request_repaint();
            });
        }
        ctx.request_repaint_after(Duration::from_secs(1));
    }

    pub(super) fn side_label(&self) -> &'static str {
        if self.short {
            "做空"
        } else {
            "做多"
        }
    }
    pub(super) fn show(&mut self, ui: &mut egui::Ui, asset: &str, market: &str) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("技术方向").strong().color(INK));
            for (short, label) in [(false, "做多"), (true, "做空")] {
                if ui.add(seg_button(label, self.short == short)).clicked() {
                    self.short = short;
                }
            }
            ui.separator();
            ui.label(asset);
            for p in [
                Period::Hour,
                Period::FourHours,
                Period::Day,
                Period::Week,
                Period::Month,
            ] {
                if ui.selectable_label(self.period == p, p.label()).clicked() {
                    self.period = p;
                }
            }
        });
        if asset.is_empty() || asset == "USDT" {
            ui.small("请选择有现货量价数据的币种");
            return;
        }
        let req = Request {
            asset: asset.into(),
            market: market.into(),
            period: self.period,
            strategy: match (self.short, asset) {
                (false, _) => Strategy::Long,
                (true, "BTC") => Strategy::ShortBtc,
                (true, _) => Strategy::ShortAlt,
            },
        };
        self.refresh(req, ui.ctx());
        match self.result.as_ref() {
            Some(Ok(r)) => {
                let status = if r.signal.active {
                    self.side_label()
                } else {
                    "观望"
                };
                let evidence = r.profile.map_or(String::new(), |p| {
                    format!(" · 留出命中 {}/{}", p.hits, p.samples)
                });
                ui.small(format!(
                    "{status} · {} · {}{evidence}",
                    r.signal.reason, r.source
                ))
                .on_hover_text(format!(
                    "{} · 最近收盘 {} 北京时间",
                    r.archive_note,
                    beijing(r.close_at, "%Y-%m-%d %H:%M")
                ));
            }
            Some(Err(e)) => {
                ui.small(format!("观望 · {e}"));
            }
            None => {
                ui.small("正在读取已收盘行情并验证策略…");
            }
        }
    }
}
