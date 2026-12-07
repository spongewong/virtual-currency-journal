use crate::market::Candle;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Bias {
    Up,
    Down,
    Neutral,
}

impl Bias {
    pub fn label(self) -> &'static str {
        match self {
            Self::Up => "偏多",
            Self::Down => "偏空",
            Self::Neutral => "观望",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Reading {
    pub bias: Bias,
    pub phase: &'static str,
    pub event_tag: &'static str,
    pub evidence: &'static str,
    pub range: Option<(f64, f64)>,
    pub volume_ratio: Option<f64>,
    pub last_close: Option<f64>,
    pub invalidation: Option<f64>,
    pub confidence: u8,
    pub cause_factor: f64,
    pub atr: f64,
    pub range_bars: usize,
    pub structural: bool,
    pub breakout: bool,
    pub live: bool,
}

impl Reading {
    /// Measured-move targets (nearest first). Width is capped at 6 ATR so one oversized
    /// window can never project absurd levels; non-positive / unrealistic levels are dropped.
    fn measured(&self, up: bool) -> Option<Vec<f64>> {
        let (low, high) = self.range?;
        self.volume_ratio?;
        let width = high - low;
        if width <= 0.0 || !width.is_finite() {
            return None;
        }
        let effective = if self.atr > 0.0 {
            width.min(6.0 * self.atr)
        } else {
            width
        };
        let scale = self.cause_factor.clamp(0.85, 1.55);
        let levels: Vec<f64> = [0.5, 1.0, 1.5]
            .into_iter()
            .map(|step| {
                if up {
                    high + step * effective * scale
                } else {
                    low - step * effective * scale
                }
            })
            .filter(|level| level.is_finite() && *level > 0.0 && (up || *level >= 0.25 * low))
            .collect();
        (!levels.is_empty()).then_some(levels)
    }

    pub fn targets(&self) -> Option<Vec<f64>> {
        self.measured(true)
    }

    pub fn downside_targets(&self) -> Option<Vec<f64>> {
        self.measured(false)
    }

    pub fn confidence_label(&self) -> &'static str {
        if self.confidence >= 75 {
            "高置信"
        } else if self.confidence >= 52 {
            "中置信"
        } else {
            "弱信号"
        }
    }
}

struct ZoneMetrics {
    low: f64,
    high: f64,
    ice: f64,
    creek: f64,
    average_volume: f64,
    average_spread: f64,
    atr: f64,
    threshold: f64,
    rising: bool,
    falling: bool,
    balanced: bool,
    healthy_up_vol: bool,
    healthy_down_vol: bool,
    cause_factor: f64,
    zone_len: usize,
    structural: bool,
}

struct RangeSel {
    start: usize,
    end: usize,
    structural: bool,
}

fn event_count(len: usize) -> usize {
    if len >= 24 {
        3
    } else {
        1
    }
}

fn calc_atr(bars: &[Candle]) -> f64 {
    if bars.len() < 2 {
        return bars.last().map_or(0.0, |b| (b.high - b.low).max(0.0));
    }
    let slice = &bars[bars.len().saturating_sub(15)..];
    let sum: f64 = slice
        .windows(2)
        .map(|w| w[1].high.max(w[0].close) - w[1].low.min(w[0].close))
        .sum();
    sum / (slice.len() - 1) as f64
}

fn robust_bounds(bars: &[Candle]) -> (f64, f64) {
    let (low, high) = bounds(bars);
    if bars.len() < 8 {
        return (low, high);
    }
    // 10th / 90th percentile of lows / highs: one spike wick must not redefine the box.
    let mut lows: Vec<f64> = bars.iter().map(|b| b.low).collect();
    let mut highs: Vec<f64> = bars.iter().map(|b| b.high).collect();
    lows.sort_by(f64::total_cmp);
    highs.sort_by(f64::total_cmp);
    let idx = (bars.len() / 10).min(bars.len() - 1);
    let (ice, creek) = (lows[idx], highs[highs.len() - 1 - idx]);
    if creek > ice {
        (ice, creek)
    } else {
        (low, high)
    }
}

/// Locate the most recent genuine trading range: the longest window ending right before the
/// event bars whose height is bounded by ATR, whose support and resistance were each tested
/// at least twice, and in which closes stay inside the box. A fixed-length fallback is flagged
/// as non-structural so confidence is capped.
fn locate_range(bars: &[Candle]) -> Option<RangeSel> {
    if bars.len() < 9 {
        return None;
    }
    let end = bars.len() - event_count(bars.len());
    let atr = calc_atr(&bars[..end]);
    let max_len = end.saturating_sub(2).min(90);
    if atr > 0.0 && max_len >= 8 {
        // Collect every window that passes the box criteria, then prefer the tightest box:
        // a window stretched by the tail of the prior trend is wider and must lose to the true box.
        let mut candidates: Vec<(usize, f64)> = Vec::new();
        for len in 8..=max_len {
            let zone = &bars[end - len..end];
            let (ice, creek) = robust_bounds(zone);
            let width = creek - ice;
            if width <= 0.0 || width > 6.0 * atr || width < 1.2 * atr {
                continue;
            }
            let touch_low = zone.iter().filter(|b| b.low <= ice + 0.2 * width).count();
            let touch_high = zone.iter().filter(|b| b.high >= creek - 0.2 * width).count();
            if touch_low < 2 || touch_high < 2 {
                continue;
            }
            let inside = zone
                .iter()
                .filter(|b| b.close >= ice - 0.1 * width && b.close <= creek + 0.1 * width)
                .count();
            if inside * 100 < zone.len() * 85 {
                continue;
            }
            // A range is flat: first-half vs second-half mean close must not drift (else it is a trend).
            let (a, b) = zone.split_at(zone.len() / 2);
            let mean = |x: &[Candle]| x.iter().map(|c| c.close).sum::<f64>() / x.len() as f64;
            if (mean(b) - mean(a)).abs() > 0.25 * width {
                continue;
            }
            candidates.push((len, width));
        }
        let tightest = candidates.iter().map(|c| c.1).fold(f64::INFINITY, f64::min);
        if let Some(&(len, _)) = candidates
            .iter()
            .filter(|c| c.1 <= tightest * 1.25)
            .max_by_key(|c| c.0)
        {
            return Some(RangeSel {
                start: end - len,
                end,
                structural: true,
            });
        }
    }
    let len = ((end.saturating_sub(4)) * 2 / 3).clamp(4, 36).min(end);
    Some(RangeSel {
        start: end - len,
        end,
        structural: false,
    })
}

fn zone_metrics(bars: &[Candle]) -> Option<(ZoneMetrics, &[Candle], &[Candle])> {
    let sel = locate_range(bars)?;
    let zone = &bars[sel.start..sel.end];
    let context = &bars[sel.start.saturating_sub(24)..sel.start];
    let events = &bars[sel.end..];
    let latest = &events[events.len() - 1];
    let (ice, creek) = robust_bounds(zone);
    let width = creek - ice;
    let volume_sum = zone.iter().map(|bar| bar.volume).sum::<Option<f64>>()?;
    if volume_sum <= 0.0 || !volume_sum.is_finite() {
        return None;
    }
    let average_volume = volume_sum / zone.len() as f64;
    let average_spread = zone
        .iter()
        .map(|bar| (bar.high - bar.low).max(0.0))
        .sum::<f64>()
        / zone.len() as f64;
    let atr = calc_atr(&bars[..sel.end]).max(average_spread);
    let threshold = (average_spread * 0.15).max(latest.close * 0.00001);
    let (first, second) = zone.split_at(zone.len() / 2);
    let (early_low, early_high) = bounds(first);
    let (late_low, late_high) = bounds(second);
    let rising = late_low > early_low + threshold && late_high > early_high + threshold;
    let falling = late_low < early_low - threshold && late_high < early_high - threshold;
    let balanced = !rising && !falling && width > 1.5 * average_spread && width > threshold;

    // Effort vs result: healthy markup = up bars carry more volume than down bars (and vice versa).
    let (mut up_vol, mut up_cnt, mut dn_vol, mut dn_cnt) = (0.0, 0_usize, 0.0, 0_usize);
    for b in zone.iter().chain(events.iter()) {
        if let Some(v) = b.volume {
            if b.close > b.open {
                up_vol += v;
                up_cnt += 1;
            } else if b.close < b.open {
                dn_vol += v;
                dn_cnt += 1;
            }
        }
    }
    let avg_up = if up_cnt > 0 { up_vol / up_cnt as f64 } else { 0.0 };
    let avg_dn = if dn_cnt > 0 { dn_vol / dn_cnt as f64 } else { 0.0 };
    let healthy_up_vol = up_cnt >= 2 && avg_up > avg_dn * 1.08;
    let healthy_down_vol = dn_cnt >= 2 && avg_dn > avg_up * 1.08;

    // Law of Cause & Effect: a longer base builds a larger potential move.
    let cause_factor = if zone.len() <= 16 {
        1.0
    } else {
        (zone.len() as f64 / 16.0).sqrt().clamp(1.0, 1.55)
    };

    Some((
        ZoneMetrics {
            low: ice,
            high: creek,
            ice,
            creek,
            average_volume,
            average_spread,
            atr,
            threshold,
            rising,
            falling,
            balanced,
            healthy_up_vol,
            healthy_down_vol,
            cause_factor,
            zone_len: zone.len(),
            structural: sel.structural,
        },
        context,
        events,
    ))
}

fn bar_effort_absorption(bar: &Candle, avg_vol: f64, threshold: f64) -> (bool, bool) {
    let Some(vol) = bar.volume else {
        return (false, false);
    };
    let spread = (bar.high - bar.low).max(threshold);
    let close_pos = (bar.close - bar.low) / spread;
    let lower_wick = (bar.open.min(bar.close) - bar.low).max(0.0) / spread;
    let upper_wick = (bar.high - bar.open.max(bar.close)).max(0.0) / spread;
    let high_effort = vol >= 1.45 * avg_vol;
    // Demand absorption: heavy volume, strong lower wick rejection, closes in upper 40%.
    let demand_absorb = high_effort && lower_wick >= 0.42 && close_pos >= 0.60;
    // Supply churning: heavy volume, strong upper wick rejection, closes in lower 40%.
    let supply_churn = high_effort && upper_wick >= 0.42 && close_pos <= 0.40;
    (demand_absorb, supply_churn)
}

/// Closed-bar Wyckoff reading. When no genuine trading range exists (fixed-window fallback),
/// confidence is capped so the UI never presents a guess as a high-conviction signal.
pub fn read(bars: &[Candle]) -> Reading {
    let mut reading = read_inner(bars);
    if !reading.structural {
        reading.confidence = reading.confidence.min(48);
    }
    reading
}

fn read_inner(bars: &[Candle]) -> Reading {
    let mut result = Reading {
        bias: Bias::Neutral,
        phase: "待判断",
        event_tag: "",
        evidence: "至少需要 9 根已收盘 K 线",
        range: None,
        volume_ratio: None,
        last_close: None,
        invalidation: None,
        confidence: 0,
        cause_factor: 1.0,
        atr: 0.0,
        range_bars: 0,
        structural: false,
        breakout: false,
        live: false,
    };
    let Some(sel) = locate_range(bars) else {
        return result;
    };
    let zone = &bars[sel.start..sel.end];
    let latest = &bars[bars.len() - 1];
    result.last_close = Some(latest.close);
    result.range = Some(robust_bounds(zone));
    result.range_bars = zone.len();
    result.structural = sel.structural;

    let Some(volume) = latest.volume else {
        result.evidence = "成交量缺失，等待量价确认";
        return result;
    };
    let Some((m, context, events)) = zone_metrics(bars) else {
        result.evidence = "成交量历史不足，等待量价确认";
        return result;
    };
    let relative = volume / m.average_volume;
    result.volume_ratio = Some(relative);
    result.cause_factor = m.cause_factor;
    result.atr = m.atr;
    result.range_bars = m.zone_len;
    result.structural = m.structural;
    let width = m.high - m.low;
    let mid = (m.low + m.high) / 2.0;
    result.phase = "Phase B · 震荡整理";
    result.evidence = "箱体内因果构建，等待量价破局";
    result.confidence = 35;

    // 1) Scan recent event bars for SOS (Sign of Strength) / SOW (Sign of Weakness).
    let mut sos_idx = None;
    let mut sow_idx = None;
    for (idx, bar) in events.iter().enumerate() {
        let Some(vol) = bar.volume else { continue };
        let spread = (bar.high - bar.low).max(0.0);
        let strong = vol >= 1.4 * m.average_volume && spread >= m.average_spread;
        let close_pos = (bar.close - bar.low) / spread.max(m.threshold);
        if (m.balanced || m.rising)
            && bar.close > m.high + m.threshold
            && strong
            && close_pos >= 0.65
        {
            sos_idx = Some(idx);
        } else if (m.balanced || m.falling)
            && bar.close < m.low - m.threshold
            && strong
            && close_pos <= 0.35
        {
            sow_idx = Some(idx);
        }
    }

    // 2) LPS (Last Point of Support / Back-up to Creek): SOS followed by low-volume pullback holding above Creek.
    if let Some(idx) = sos_idx {
        if idx + 1 < events.len() && latest.close > m.creek {
            let low_vol_pullback = relative <= 0.90
                && latest.low <= m.high + 0.5 * m.atr
                && latest.close >= m.creek;
            if low_vol_pullback {
                result.bias = Bias::Up;
                result.phase = "Phase D · 回踩确认";
                result.event_tag = "LPS";
                result.evidence = "SOS 上破后缩量回踩 Creek 获撑（LPS 买点）";
                result.invalidation = Some((m.creek - 0.35 * m.atr).max(0.0));
                result.confidence = if m.healthy_up_vol { 86 } else { 78 };
                result.breakout = true;
                return result;
            }
        }
        if latest.close > m.high {
            result.bias = Bias::Up;
            result.phase = "Phase D · 上升突破";
            result.event_tag = "SOS";
            result.evidence = "放量宽幅收于区间上沿之外（SOS）";
            result.invalidation = Some((m.creek - 0.3 * m.atr).max(0.0));
            result.confidence = if m.healthy_up_vol { 84 } else { 74 };
            result.breakout = true;
            return result;
        }
    }

    // 3) LPSY (Last Point of Supply): SOW followed by weak low-volume bounce capped by Ice.
    if let Some(idx) = sow_idx {
        if idx + 1 < events.len() && latest.close < m.ice {
            let weak_bounce = relative <= 0.90
                && latest.high >= m.low - 0.5 * m.atr
                && latest.close <= m.ice;
            if weak_bounce {
                result.bias = Bias::Down;
                result.phase = "Phase D · 反抽承压";
                result.event_tag = "LPSY";
                result.evidence = "SOW 跌破后缩量反抽 Ice 受阻（LPSY 卖点）";
                result.invalidation = Some(m.ice + 0.35 * m.atr);
                result.confidence = if m.healthy_down_vol { 86 } else { 78 };
                result.breakout = true;
                return result;
            }
        }
        if latest.close < m.low {
            result.bias = Bias::Down;
            result.phase = "Phase D · 下跌破位";
            result.event_tag = "SOW";
            result.evidence = "放量宽幅收于区间下沿之外（SOW）";
            result.invalidation = Some(m.ice + 0.3 * m.atr);
            result.confidence = if m.healthy_down_vol { 84 } else { 74 };
            result.breakout = true;
            return result;
        }
    }

    if latest.close > m.high + m.threshold || latest.close < m.low - m.threshold {
        result.phase = "Phase B · 边界试探";
        result.evidence = "已越过区间边界，量能不足待确认";
        result.confidence = 45;
        return result;
    }

    // 4) Balanced trading range: Phase C Spring / Test / UTAD & Effort-vs-Result Absorption/Churning.
    let (demand_absorb, supply_churn) = bar_effort_absorption(latest, m.average_volume, m.threshold);
    if m.balanced {
        if let (Some(first_ctx), Some(last_ctx)) = (context.first(), context.last()) {
            let preceding = last_ctx.close - first_ctx.close;
            if preceding < -0.35 * width {
                result.phase = "疑似吸筹";
                let spring_bar = events
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, b)| b.low < m.ice - m.threshold && b.close >= m.ice);
                if let Some((s_idx, s_bar)) = spring_bar {
                    result.event_tag = "Spring";
                    result.invalidation = Some((s_bar.low - 0.25 * m.atr).max(0.0));
                    // Secondary low-volume Test after Spring without making a new low => classic Phase C entry.
                    let tested = s_idx + 1 < events.len()
                        && latest.low >= s_bar.low
                        && latest.close >= m.ice
                        && relative <= 0.85;
                    if tested {
                        result.bias = Bias::Up;
                        result.phase = "Phase C · 弹簧测试";
                        result.event_tag = "Test";
                        result.evidence = "Spring 后缩量二次测试不破前低（供应枯竭）";
                        result.confidence = 80;
                        return result;
                    }
                    result.evidence = "跌破区间后收回（Spring 候选）";
                    result.confidence = 62;
                } else if demand_absorb && latest.low <= m.ice + 0.45 * width {
                    result.bias = Bias::Up;
                    result.phase = "Phase B · 需求吸收";
                    result.event_tag = "吸收";
                    result.evidence = "下沿放量长下影收高，主力筹码吸收";
                    result.invalidation = Some((latest.low - 0.25 * m.atr).max(0.0));
                    result.confidence = 68;
                    return result;
                } else {
                    result.evidence = "下跌后进入整理区间，观察弹簧震仓";
                    result.confidence = 48;
                }
                if latest.close >= mid && relative >= 1.15 && latest.close > latest.open {
                    result.bias = Bias::Up;
                    result.evidence = "下跌后整理，区间内放量反弹";
                    result.invalidation = Some((m.low - 0.25 * m.atr).max(0.0));
                    result.confidence = if m.healthy_up_vol { 72 } else { 62 };
                }
            } else if preceding > 0.35 * width {
                result.phase = "疑似派发";
                let utad_bar = events
                    .iter()
                    .enumerate()
                    .rev()
                    .find(|(_, b)| b.high > m.creek + m.threshold && b.close <= m.creek);
                if let Some((u_idx, u_bar)) = utad_bar {
                    result.event_tag = "UTAD";
                    result.invalidation = Some(u_bar.high + 0.25 * m.atr);
                    let failed_test = u_idx + 1 < events.len()
                        && latest.high <= u_bar.high
                        && latest.close <= m.creek
                        && relative <= 0.85
                        && latest.close < latest.open;
                    if failed_test {
                        result.bias = Bias::Down;
                        result.phase = "Phase C · 上冲测试";
                        result.event_tag = "UTAD";
                        result.evidence = "UTAD 假突破后缩量反抽无力（需求枯竭）";
                        result.confidence = 80;
                        return result;
                    }
                    result.evidence = "突破区间后回落（Upthrust 候选）";
                    result.confidence = 62;
                } else if supply_churn && latest.high >= m.creek - 0.45 * width {
                    result.bias = Bias::Down;
                    result.phase = "Phase B · 供应滞涨";
                    result.event_tag = "滞涨";
                    result.evidence = "上沿高量长上影滞涨，派发压力显现";
                    result.invalidation = Some(latest.high + 0.25 * m.atr);
                    result.confidence = 68;
                    return result;
                } else {
                    result.evidence = "上涨后进入整理区间，警惕上冲回落";
                    result.confidence = 48;
                }
                if latest.close <= mid && relative >= 1.15 && latest.close < latest.open {
                    result.bias = Bias::Down;
                    result.evidence = "上涨后整理，区间内放量回落";
                    result.invalidation = Some(m.high + 0.25 * m.atr);
                    result.confidence = if m.healthy_down_vol { 72 } else { 62 };
                }
            } else if demand_absorb && latest.low <= m.ice + 0.35 * width {
                result.bias = Bias::Up;
                result.event_tag = "吸收";
                result.evidence = "箱体下沿放量承接（Effort > Result 下跌受阻）";
                result.invalidation = Some((latest.low - 0.25 * m.atr).max(0.0));
                result.confidence = 60;
            } else if supply_churn && latest.high >= m.creek - 0.35 * width {
                result.bias = Bias::Down;
                result.event_tag = "滞涨";
                result.evidence = "箱体上沿放量滞涨（Effort > Result 上涨遇阻）";
                result.invalidation = Some(latest.high + 0.25 * m.atr);
                result.confidence = 60;
            }
        }
    } else if m.rising && latest.close >= mid && latest.close > latest.open && relative >= 1.15 {
        result.bias = Bias::Up;
        result.phase = "Phase E · 上升阶段";
        result.event_tag = "Markup";
        result.evidence = if m.healthy_up_vol {
            "高低点抬升，涨放量跌缩量（健康多头趋势）"
        } else {
            "高低点抬升，放量收涨"
        };
        result.invalidation = Some((m.ice - 0.25 * m.atr).max(0.0));
        result.confidence = if m.healthy_up_vol { 78 } else { 65 };
    } else if m.falling && latest.close <= mid && latest.close < latest.open && relative >= 1.15 {
        result.bias = Bias::Down;
        result.phase = "Phase E · 下跌阶段";
        result.event_tag = "Markdown";
        result.evidence = if m.healthy_down_vol {
            "高低点下移，跌放量涨缩量（空头主导趋势）"
        } else {
            "高低点下移，放量收跌"
        };
        result.invalidation = Some(m.creek + 0.25 * m.atr);
        result.confidence = if m.healthy_down_vol { 78 } else { 65 };
    }
    result
}

/// Real-time Wyckoff reading that preserves closed-bar range structure while fusing
/// the live forming candle (with time-normalized volume projection) so breakouts,
/// failures, Springs, Upthrusts, LPS/LPSY, and Absorption respond within seconds.
pub fn read_live(bars: &[Candle], period_ms: i64, now_ms: i64) -> Reading {
    let mut reading = read_live_inner(bars, period_ms, now_ms);
    if !reading.structural {
        reading.confidence = reading.confidence.min(48);
    }
    reading
}

fn read_live_inner(bars: &[Candle], period_ms: i64, now_ms: i64) -> Reading {
    if bars.len() < 10 {
        return read_inner(bars);
    }
    let closed = &bars[..bars.len() - 1];
    let forming = &bars[bars.len() - 1];
    let mut result = read_inner(closed);
    result.last_close = Some(forming.close);

    let Some((m, _, _)) = zone_metrics(closed) else {
        return result;
    };
    let Some(raw_vol) = forming.volume else {
        return result;
    };
    let elapsed_ratio = if period_ms > 0 {
        ((now_ms - forming.stamp) as f64 / period_ms as f64).clamp(0.15, 1.0)
    } else {
        1.0
    };
    let raw_ratio = raw_vol / m.average_volume;
    let projected_ratio = raw_ratio / elapsed_ratio;
    result.volume_ratio = Some(projected_ratio);

    let spread = (forming.high - forming.low).max(0.0);
    let close_pos = (forming.close - forming.low) / spread.max(m.threshold);
    let mid = (m.low + m.high) / 2.0;
    let live_strong_vol = projected_ratio >= 1.35 && raw_ratio >= 0.25;

    // 1) Confirmed breakout failing back into the range in real time -> immediate warning.
    if result.breakout && result.bias == Bias::Up && forming.close <= m.creek {
        result.bias = Bias::Neutral;
        result.breakout = false;
        result.phase = "突破回测";
        result.event_tag = "回测";
        result.evidence = "盘中跌回 Creek 之内，观察下方承接";
        result.confidence = 50;
        result.live = true;
        return result;
    }
    if result.breakout && result.bias == Bias::Down && forming.close >= m.ice {
        result.bias = Bias::Neutral;
        result.breakout = false;
        result.phase = "跌破反抽";
        result.event_tag = "反抽";
        result.evidence = "盘中收回 Ice 之上，观察上方压力";
        result.confidence = 50;
        result.live = true;
        return result;
    }

    // 2) Live upside breakout beyond range high.
    if forming.close > m.high + m.threshold {
        if live_strong_vol
            && forming.close > forming.open
            && close_pos >= 0.60
            && (m.balanced || m.rising || result.bias == Bias::Up)
        {
            result.bias = Bias::Up;
            result.phase = "Phase D · 盘中上破";
            result.event_tag = "SOS";
            result.evidence = "盘中放量上破 Creek（SOS 形成中）";
            result.invalidation = Some((m.creek - 0.3 * m.atr).max(0.0));
            result.confidence = if m.healthy_up_vol { 82 } else { 72 };
            result.breakout = true;
            result.live = true;
        } else if !result.breakout {
            result.event_tag = "试探";
            result.evidence = "盘中越过上沿，量能不足观察承接";
            result.confidence = 52;
            result.live = true;
        }
        return result;
    }

    // 3) Live downside breakdown below range low.
    if forming.close < m.low - m.threshold {
        if live_strong_vol
            && forming.close < forming.open
            && close_pos <= 0.40
            && (m.balanced || m.falling || result.bias == Bias::Down)
        {
            result.bias = Bias::Down;
            result.phase = "Phase D · 盘中下破";
            result.event_tag = "SOW";
            result.evidence = "盘中放量跌破 Ice（SOW 形成中）";
            result.invalidation = Some(m.ice + 0.3 * m.atr);
            result.confidence = if m.healthy_down_vol { 82 } else { 72 };
            result.breakout = true;
            result.live = true;
        } else if !result.breakout {
            result.event_tag = "试探";
            result.evidence = "盘中跌破下沿，观察是否放量失守";
            result.confidence = 52;
            result.live = true;
        }
        return result;
    }

    // 4) Live Spring reclaim / UTAD rejection.
    if forming.low < m.ice - m.threshold && forming.close >= m.ice {
        result.live = true;
        result.event_tag = "Spring";
        result.invalidation = Some((forming.low - 0.25 * m.atr).max(0.0));
        if projected_ratio >= 1.15 && raw_ratio >= 0.20 && forming.close > forming.open {
            result.bias = Bias::Up;
            result.phase = "Phase C · 盘中弹簧";
            result.evidence = "盘中刺破 Ice 后放量收回（Spring 实时）";
            result.confidence = 76;
        } else {
            result.evidence = "盘中跌破下沿收回（Spring 形成中）";
            result.confidence = 58;
        }
        return result;
    }
    if forming.high > m.creek + m.threshold && forming.close <= m.creek {
        result.live = true;
        result.event_tag = "UTAD";
        result.invalidation = Some(forming.high + 0.25 * m.atr);
        if projected_ratio >= 1.15 && raw_ratio >= 0.20 && forming.close < forming.open {
            result.bias = Bias::Down;
            result.phase = "Phase C · 盘中上冲";
            result.evidence = "盘中刺破 Creek 后放量回落（UTAD 实时）";
            result.confidence = 76;
        } else {
            result.evidence = "盘中突破上沿回落（UTAD 形成中）";
            result.confidence = 58;
        }
        return result;
    }

    // 5) Live intra-range momentum surge when closed reading was neutral.
    if result.bias == Bias::Neutral && projected_ratio >= 1.25 && raw_ratio >= 0.25 {
        if forming.close >= mid && forming.close > forming.open && close_pos >= 0.65 {
            result.bias = Bias::Up;
            result.event_tag = "转强";
            result.evidence = "盘中放量推升，逼近上沿 Creek";
            result.invalidation = Some((m.ice - 0.25 * m.atr).max(0.0));
            result.confidence = 64;
            result.live = true;
        } else if forming.close <= mid && forming.close < forming.open && close_pos <= 0.35 {
            result.bias = Bias::Down;
            result.event_tag = "转弱";
            result.evidence = "盘中放量走弱，逼近下沿 Ice";
            result.invalidation = Some(m.creek + 0.25 * m.atr);
            result.confidence = 64;
            result.live = true;
        }
    }
    result
}

fn bounds(bars: &[Candle]) -> (f64, f64) {
    bars.iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), bar| {
            (low.min(bar.low), high.max(bar.high))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(open: f64, high: f64, low: f64, close: f64, volume: f64) -> Candle {
        Candle {
            stamp: 0,
            open,
            high,
            low,
            close,
            volume: Some(volume),
            taker_buy_volume: None,
        }
    }

    #[test]
    fn separates_reclaims_breakouts_and_insufficient_volume() {
        let mut bars = Vec::new();
        for close in [122.0, 117.0, 110.0, 104.0] {
            bars.push(bar(close + 1.0, close + 2.0, close - 1.0, close, 100.0));
        }
        let quiet = bar(103.0, 105.0, 102.0, 104.0, 100.0);
        let upper = bar(106.0, 110.0, 105.0, 108.0, 100.0);
        bars.extend([quiet, upper, quiet, upper]);
        bars.push(bar(106.0, 107.0, 99.0, 104.0, 85.0));
        let reading = read(&bars);
        assert_eq!(reading.phase, "疑似吸筹");
        assert_eq!(reading.bias, Bias::Neutral);
        assert!(reading.evidence.contains("Spring"));
        assert_eq!(reading.range, Some((102.0, 110.0)));
        assert_eq!(reading.targets(), Some(vec![114.0, 118.0, 122.0]));
        assert_eq!(reading.downside_targets(), Some(vec![98.0, 94.0, 90.0]));
        assert!(!reading.breakout);
        *bars.last_mut().unwrap() = bar(107.0, 115.0, 107.0, 114.0, 90.0);
        assert_eq!(read(&bars).bias, Bias::Neutral);
        bars.last_mut().unwrap().volume = Some(150.0);
        assert_eq!(read(&bars).bias, Bias::Up);
        assert!(read(&bars).breakout);
        let mut reflected: Vec<_> = bars
            .iter()
            .map(|bar| Candle {
                open: 250.0 - bar.open,
                high: 250.0 - bar.low,
                low: 250.0 - bar.high,
                close: 250.0 - bar.close,
                ..*bar
            })
            .collect();
        let down = read(&reflected);
        assert_eq!(down.bias, Bias::Down);
        assert!(down.downside_targets().is_some());
        reflected.last_mut().unwrap().volume = None;
        assert_eq!(read(&reflected).bias, Bias::Neutral);
        assert_eq!(read(&reflected).volume_ratio, None);
        assert_eq!(read(&reflected).targets(), None);
        assert_eq!(read(&bars[..8]).range, None);
    }

    #[test]
    fn live_reading_reacts_to_intraday_breakout_and_pullback() {
        let mut bars = Vec::new();
        for close in [122.0, 117.0, 110.0, 104.0] {
            bars.push(bar(close + 1.0, close + 2.0, close - 1.0, close, 100.0));
        }
        let quiet = bar(103.0, 105.0, 102.0, 104.0, 100.0);
        let upper = bar(106.0, 110.0, 105.0, 108.0, 100.0);
        bars.extend([quiet, upper, quiet, upper, quiet]);
        let mut live_bar = bar(108.0, 113.5, 108.0, 113.0, 60.0);
        live_bar.stamp = 1_000_000;
        bars.push(live_bar);

        let reading = read_live(&bars, 3_600_000, 1_000_000 + 900_000);
        assert_eq!(reading.bias, Bias::Up);
        assert!(reading.breakout && reading.live);
        assert!(reading.volume_ratio.unwrap() > 2.0);
        assert!(reading.invalidation.is_some());

        let last = bars.last_mut().unwrap();
        last.open = 104.0;
        last.high = 104.5;
        last.low = 98.5;
        last.close = 99.0;
        let down = read_live(&bars, 3_600_000, 1_000_000 + 900_000);
        assert_eq!(down.bias, Bias::Down);
        assert!(down.breakout && down.live);
    }

    #[test]
    fn measured_targets_are_capped_ordered_and_never_non_positive() {
        // Regression: an oversized range on a fallen asset used to project 0.000e0 targets.
        let reading = Reading {
            bias: Bias::Down,
            phase: "",
            event_tag: "",
            evidence: "",
            range: Some((15_000.0, 50_000.0)),
            volume_ratio: Some(2.0),
            last_close: Some(14_000.0),
            invalidation: None,
            confidence: 70,
            cause_factor: 1.55,
            atr: 2_000.0,
            range_bars: 60,
            structural: true,
            breakout: true,
            live: false,
        };
        let down = reading.downside_targets().unwrap();
        // Width capped at 6 ATR = 12_000, so T1 = 15_000 - 0.5*12_000*1.55.
        assert!((down[0] - 5_700.0).abs() < 1e-6);
        assert!(down.iter().all(|t| *t >= 3_750.0));
        assert!(down.windows(2).all(|w| w[0] > w[1]));
        let up = reading.targets().unwrap();
        assert!(up.windows(2).all(|w| w[0] < w[1]) && up[0] > 50_000.0);
    }

    #[test]
    fn range_detection_ignores_the_preceding_trend() {
        let mut bars = Vec::new();
        for i in 0..30 {
            let c = 200.0 - i as f64 * 3.0; // strong prior downtrend
            bars.push(bar(c + 1.0, c + 2.0, c - 1.0, c, 100.0));
        }
        for i in 0..24 {
            if i % 2 == 0 {
                bars.push(bar(103.0, 105.0, 102.0, 104.0, 100.0));
            } else {
                bars.push(bar(106.0, 110.0, 105.0, 108.0, 100.0));
            }
        }
        bars.extend([quiet_bar(), quiet_bar(), quiet_bar()]);
        let reading = read(&bars);
        let (low, high) = reading.range.unwrap();
        assert!(reading.structural);
        assert!(low >= 100.0 && high <= 112.0, "range must be the box, got {low}-{high}");
    }

    fn quiet_bar() -> Candle {
        bar(105.0, 107.0, 104.0, 106.0, 90.0)
    }

    #[test]
    fn detects_lps_backup_after_sos_breakout() {
        let mut bars = Vec::new();
        // Prior decline (10 bars)
        for i in 0..10 {
            let c = 130.0 - i as f64 * 2.5;
            bars.push(bar(c + 1.0, c + 2.0, c - 1.0, c, 100.0));
        }
        // Trading range (14 bars between 102 and 110)
        for i in 0..14 {
            if i % 2 == 0 {
                bars.push(bar(103.0, 105.0, 102.0, 104.0, 100.0));
            } else {
                bars.push(bar(106.0, 110.0, 105.0, 108.0, 105.0));
            }
        }
        // Event bars (3 bars): quiet bar, strong SOS breakout, then low-volume LPS pullback holding Creek.
        bars.push(bar(107.0, 109.0, 106.0, 108.5, 95.0));
        bars.push(bar(108.5, 116.5, 108.0, 115.5, 190.0));
        bars.push(bar(114.0, 114.5, 110.2, 112.5, 65.0));
        let reading = read(&bars);
        assert_eq!(reading.bias, Bias::Up);
        assert_eq!(reading.event_tag, "LPS");
        assert!(reading.confidence >= 75);
        assert!(reading.invalidation.is_some());
    }
}
