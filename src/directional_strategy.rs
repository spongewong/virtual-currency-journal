use crate::market::Candle;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Strategy {
    Long,
    ShortAlt,
    ShortBtc,
}

pub struct Signal {
    pub active: bool,
    pub reason: &'static str,
}

fn wait(reason: &'static str) -> Signal {
    Signal {
        active: false,
        reason,
    }
}

fn valid(window: &[Candle]) -> bool {
    let step = window[1].stamp.checked_sub(window[0].stamp);
    step.is_some_and(|s| s > 0)
        && (window
            .windows(2)
            .all(|w| w[1].stamp.checked_sub(w[0].stamp) == step)
            || window.windows(2).all(|w| {
                chrono::DateTime::from_timestamp_millis(w[0].stamp)
                    .and_then(|d| d.checked_add_months(chrono::Months::new(1)))
                    .is_some_and(|d| d.timestamp_millis() == w[1].stamp)
            }))
        && window.iter().all(|c| {
            [c.open, c.close, c.high, c.low]
                .iter()
                .all(|p| p.is_finite() && *p > 0.0)
                && c.high >= c.open.max(c.close)
                && c.low <= c.open.min(c.close)
        })
}

/// All inputs end at the latest completed candle.
fn assess(strategy: Strategy, asset: &[Candle], btc: &[Candle], volume_ratio: f64) -> Signal {
    const N: usize = 21;
    if asset.len() < N {
        return wait("有效历史不足21根");
    }
    let window = &asset[asset.len() - N..];
    if !valid(window) {
        return wait("价格或时间序列异常");
    }
    let last = &window[N - 1];
    let sign = if strategy == Strategy::Long {
        1.0
    } else {
        -1.0
    };
    let average = window[..20].iter().map(|c| c.close).sum::<f64>() / 20.0;
    if sign * (last.close - average) <= 0.0 || sign * (last.close - window[15].close) <= 0.0 {
        return wait("均线趋势与五周期动量未同向");
    }
    if strategy == Strategy::ShortAlt {
        let end = btc.partition_point(|c| c.stamp <= last.stamp);
        if end < N {
            return wait("BTC基准历史不足");
        }
        let bench = &btc[end - N..end];
        if !valid(bench) || !bench.iter().zip(window).all(|(b, a)| b.stamp == a.stamp) {
            return wait("BTC基准时间未对齐");
        }
        if last.close / window[15].close >= bench[20].close / bench[15].close {
            return wait("山寨币未跑输BTC");
        }
    }
    let mut volume = 0.0;
    for c in &window[..20] {
        match c.volume {
            Some(v) if v.is_finite() && v > 0.0 => volume += v,
            _ => return wait("历史成交量缺失"),
        }
    }
    if !last
        .volume
        .is_some_and(|v| v.is_finite() && v >= volume / 20.0 * volume_ratio)
        || sign * (last.close - last.open) <= 0.0
    {
        return wait("量价未确认方向");
    }
    Signal {
        active: true,
        reason: if strategy == Strategy::ShortAlt {
            "下跌趋势、负动量、量价及相对弱势共振"
        } else if strategy == Strategy::ShortBtc {
            "下跌趋势、负动量与量价共振"
        } else {
            "上涨趋势、正动量与量价共振"
        },
    }
}

/// Walk forward one bar at a time and score next-close direction.
fn score(strategy: Strategy, asset: &[Candle], btc: &[Candle], ratio: f64) -> (usize, usize) {
    let mut hits = 0;
    let mut count = 0;
    for end in 21..asset.len() {
        if valid(&asset[end - 2..=end])
            && assess(strategy, &asset[end - 21..end], btc, ratio).active
        {
            let change = asset[end].close - asset[end - 1].close;
            hits += usize::from(match strategy {
                Strategy::Long => change > 0.0,
                Strategy::ShortAlt | Strategy::ShortBtc => change < 0.0,
            });
            count += 1;
        }
    }
    (hits, count)
}

#[derive(Clone, Copy, Debug)]
pub struct Profile {
    pub volume_ratio: f64,
    pub hits: usize,
    pub samples: usize,
}

pub fn calibrate(strategy: Strategy, asset: &[Candle], btc: &[Candle]) -> Option<Profile> {
    let history = asset.get(..asset.len().checked_sub(1)?)?;
    let split = history.len() * 2 / 3;
    if split < 30 {
        return None;
    }
    let mut best = None;
    let mut best_rate = 0.5;
    for ratio in [0.9, 1.0, 1.2, 1.5] {
        let (hits, total) = score(strategy, &history[..split], btc, ratio);
        if total >= 10 {
            let rate = (hits as f64 + 1.0) / (total as f64 + 2.0);
            if rate > best_rate {
                best = Some(ratio);
                best_rate = rate;
            }
        }
    }
    let volume_ratio = best?;
    let (hits, samples) = score(strategy, &history[split - 20..], btc, volume_ratio);
    (samples >= 8 && hits * 2 > samples).then_some(Profile {
        volume_ratio,
        hits,
        samples,
    })
}

pub fn evaluate_calibrated(
    strategy: Strategy,
    asset: &[Candle],
    btc: &[Candle],
    profile: Option<&Profile>,
) -> Signal {
    match profile {
        Some(p) => assess(strategy, asset, btc, p.volume_ratio),
        None => wait("训练或独立留出验证不足"),
    }
}

/// Re-score the incumbent on the same holdout as the training-selected challenger.
/// Each accepted threshold has one immutable, portable JSON file.
pub fn portable_calibration(
    strategy: Strategy,
    symbol: &str,
    source: &str,
    period: crate::Period,
    bars: &[Candle],
    btc: &[Candle],
) -> Result<(Option<Profile>, String), String> {
    let dir = crate::calibration::StrategyLedger::file_path()
        .with_file_name("strategy_archives")
        .join("directional");
    calibrate_in(&dir, strategy, symbol, source, period, bars, btc)
}

fn calibrate_in(
    root: &std::path::Path,
    strategy: Strategy,
    symbol: &str,
    source: &str,
    period: crate::Period,
    bars: &[Candle],
    btc: &[Candle],
) -> Result<(Option<Profile>, String), String> {
    use std::{fs, io::Write};
    if !symbol.bytes().all(|b| b.is_ascii_alphanumeric())
        || symbol.is_empty()
        || !crate::model::EXCHANGES.contains(&source)
    {
        return Err("策略档案币种或行情来源无效".into());
    }
    let kind = match strategy {
        Strategy::Long if symbol == "BTC" => "long-btc",
        Strategy::Long => "long",
        Strategy::ShortBtc => "short-btc",
        Strategy::ShortAlt => "short-alt",
    };
    let key = format!("{kind}-{symbol}-{source}-{}", period.id());
    let dir = root.join(&key);
    fs::create_dir_all(&dir).map_err(|e| format!("无法打开策略档案目录：{e}"))?;
    let previous = fs::read_dir(&dir)
        .map_err(|e| e.to_string())?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.extension().is_some_and(|s| s == "json")
                && p.file_stem()
                    .is_some_and(|s| s.to_string_lossy().parse::<i64>().is_ok())
        })
        .max();
    let challenger = calibrate(strategy, bars, btc);
    let history = &bars[..bars.len().saturating_sub(1)];
    let split = history.len() * 2 / 3;
    let mut incumbent = None;
    if let Some(path) = &previous {
        let file = fs::read(path).map_err(|e| e.to_string())?;
        let archive: serde_json::Value =
            serde_json::from_slice(&file).map_err(|e| format!("策略档案损坏：{e}"))?;
        let ratio = archive["volume_ratio"]
            .as_f64()
            .filter(|v| [0.9, 1.0, 1.2, 1.5].contains(v));
        if archive["version"] != 1 || archive["key"] != key || ratio.is_none() {
            return Err("策略档案版本、标的或参数无效".into());
        }
        if split >= 30 {
            let ratio = ratio.unwrap_or_default();
            let (hits, samples) = score(strategy, &history[split - 20..], btc, ratio);
            incumbent = Some(Profile {
                volume_ratio: ratio,
                hits,
                samples,
            });
        }
    }
    if let Some(new) = challenger {
        let improved = incumbent.is_none_or(|old| {
            new.volume_ratio != old.volume_ratio
                && (old.samples < 8 || new.hits * old.samples > old.hits * new.samples)
        });
        if improved {
            let end = history.last().ok_or("缺少留出数据")?.stamp;
            let path = dir.join(format!("{end:016}.json"));
            let record = serde_json::json!({
                "version":1, "key":key, "volume_ratio":new.volume_ratio,
                "holdout_start":history[split].stamp, "holdout_end":end,
                "hits":new.hits, "samples":new.samples,
                "previous":incumbent.map(|p| serde_json::json!({"volume_ratio":p.volume_ratio,"hits":p.hits,"samples":p.samples}))
            });
            let mut tmp = tempfile::NamedTempFile::new_in(&dir).map_err(|e| e.to_string())?;
            tmp.write_all(record.to_string().as_bytes())
                .map_err(|e| e.to_string())?;
            tmp.as_file().sync_all().map_err(|e| e.to_string())?;
            tmp.persist_noclobber(&path)
                .map_err(|e| format!("保存策略档案失败：{e}"))?;
            return Ok((Some(new), format!("已保存策略档案 · {}", path.display())));
        }
    }
    if let Some(p) = incumbent.filter(|p| p.samples >= 8 && p.hits * 2 > p.samples) {
        return Ok((Some(p), "已载入策略档案，并以本期留出数据复核".into()));
    }
    Ok((None, "等待足够的样本和通过验证的参数".into()))
}

#[cfg(test)]
fn evaluate(strategy: Strategy, asset: &[Candle], btc: &[Candle]) -> Signal {
    assess(strategy, asset, btc, 1.0)
}
#[cfg(test)]
fn validate(strategy: Strategy, asset: &[Candle], btc: &[Candle]) -> (usize, usize) {
    score(strategy, asset, btc, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bars(slope: f64) -> Vec<Candle> {
        (0..25)
            .map(|i| {
                let close = 100.0 + slope * i as f64;
                let open = close - slope;
                Candle {
                    stamp: i,
                    open,
                    close,
                    high: open.max(close),
                    low: open.min(close),
                    volume: Some(10.0),
                    taker_buy_volume: None,
                }
            })
            .collect()
    }
    #[test]
    fn holdout_rejects_failed_forward_predictions() {
        let mut series: Vec<_> = (0..120)
            .map(|i| {
                let mut c = bars(1.0).remove(0);
                c.stamp = i;
                c.close += i as f64;
                c.open = c.close - 1.0;
                c.high = c.close;
                c.low = c.open;
                c
            })
            .collect();
        let profile = calibrate(Strategy::Long, &series, &[]).unwrap();
        let root = tempfile::tempdir().unwrap();
        let restore = |dir: &std::path::Path| {
            calibrate_in(
                dir,
                Strategy::Long,
                "BTC",
                "OKX",
                crate::Period::Hour,
                &series,
                &[],
            )
            .unwrap()
        };
        let first = restore(root.path()).0.unwrap();
        let moved = tempfile::tempdir().unwrap();
        let key = "long-btc-BTC-OKX-1h";
        let new_dir = moved.path().join(key);
        std::fs::create_dir(&new_dir).unwrap();
        let file = std::fs::read_dir(root.path().join(key))
            .unwrap()
            .next()
            .unwrap()
            .unwrap();
        std::fs::copy(file.path(), new_dir.join(file.file_name())).unwrap();
        let (reloaded, note) = restore(moved.path());
        assert_eq!(reloaded.unwrap().volume_ratio, first.volume_ratio);
        assert!(note.contains("载入"));
        assert_eq!(profile.hits, profile.samples);
        assert!(evaluate_calibrated(Strategy::Long, &series, &[], Some(&profile)).active);
        for c in &mut series[79..] {
            c.open = c.close;
            c.low = c.close;
        }
        assert!(calibrate(Strategy::Long, &series, &[]).is_none());
        assert!(!evaluate_calibrated(Strategy::Long, &series, &[], None).active);
    }

    /// Two public Binance /api/v3/klines JSON arrays in a caller-supplied directory.
    #[test]
    #[ignore = "requires BTCUSDT.json and ETHUSDT.json public 4h candles"]
    fn replay_frozen_strategies_on_unseen_market_data() {
        let dir = std::path::PathBuf::from(std::env::var_os("DIARY_REPLAY_DIR").unwrap());
        let load = |symbol: &str| -> Vec<Candle> {
            let rows: Vec<serde_json::Value> = serde_json::from_slice(
                &std::fs::read(dir.join(format!("{symbol}USDT.json"))).unwrap(),
            )
            .unwrap();
            rows.iter()
                .map(|r| {
                    let field = |i: usize| r[i].as_str().unwrap().parse::<f64>().unwrap();
                    Candle {
                        stamp: r[0].as_i64().unwrap(),
                        open: field(1),
                        high: field(2),
                        low: field(3),
                        close: field(4),
                        volume: Some(field(5)),
                        taker_buy_volume: Some(field(9)),
                    }
                })
                .collect()
        };
        let btc = load("BTC");
        let eth = load("ETH");
        for (label, strat, bars) in [
            ("BTC long", Strategy::Long, &btc),
            ("ETH short", Strategy::ShortAlt, &eth),
        ] {
            assert_eq!(bars.len(), 1000);
            let split = 800;
            if let Some(p) = calibrate(strat, &bars[..split], &btc[..split]) {
                let (wins, n) = score(strat, &bars[split - 20..], &btc, p.volume_ratio);
                println!(
                    "{label}: holdout {}/{}; untouched next 200 bars {wins}/{n}",
                    p.hits, p.samples
                );
            } else {
                println!("{label}: rejected in calibration; 0 forward signals");
            }
        }
    }

    #[test]
    fn direction_and_relative_strength_gate_signals() {
        let up = bars(1.0);
        let down = bars(-1.0);
        assert_eq!(validate(Strategy::Long, &up, &[]), (4, 4));
        assert!(!evaluate(Strategy::Long, &down, &[]).active);
        assert!(evaluate(Strategy::ShortBtc, &down, &[]).active);
        assert!(!evaluate(Strategy::ShortBtc, &up, &[]).active);
        assert_eq!(validate(Strategy::ShortAlt, &down, &up), (4, 4));
        assert!(!evaluate(Strategy::ShortAlt, &down, &down).active);
        assert!(!evaluate(Strategy::ShortAlt, &down, &up[..24]).active);
        assert!(!evaluate(Strategy::Long, &up[..20], &[]).active);
    }
}
