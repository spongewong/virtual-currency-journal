use crate::{analysis::true_range, chart::price, market::Candle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Waiting,
    Touched,
    Confirmed,
    Failed,
}

#[derive(Clone, Debug)]
pub struct WolfeSignal {
    pub bullish: bool,
    pub state: State,
    pub points: [(usize, f64); 5],
    pub line_13: (usize, f64, usize, f64),
    pub line_24: (usize, f64, usize, f64),
    pub epa_line: (usize, f64, usize, f64),
    pub epa_target: f64,
    pub trigger: f64,
    pub invalidation: f64,
}

#[derive(Clone, Debug)]
pub struct BroadeningSignal {
    pub ascending: bool,
    pub upper_line: (usize, f64, usize, f64),
    pub lower_line: (usize, f64, usize, f64),
    pub upper_now: f64,
    pub lower_now: f64,
    pub position: f64,
}

#[derive(Clone, Debug, Default)]
pub struct StructureOverlay {
    pub wolfe: Option<WolfeSignal>,
    pub broadening: Option<BroadeningSignal>,
}

#[derive(Clone, Copy)]
struct Direction(f64);

const BULL: Direction = Direction(1.0);
const BEAR: Direction = Direction(-1.0);

// Reflect bearish prices so both variants share identical thresholds.
impl Direction {
    fn close(self, bar: &Candle) -> f64 {
        self.0 * bar.close
    }

    fn high(self, bar: &Candle) -> f64 {
        if self.0 > 0.0 {
            bar.high
        } else {
            -bar.low
        }
    }

    fn low(self, bar: &Candle) -> f64 {
        if self.0 > 0.0 {
            bar.low
        } else {
            -bar.high
        }
    }

    fn price(self, level: f64) -> String {
        price(self.0 * level)
    }

    fn cmp_word(self, above: bool) -> &'static str {
        if (self.0 > 0.0) == above {
            "高于"
        } else {
            "低于"
        }
    }
}

#[derive(Debug)]
struct Flag {
    state: State,
    breakout: f64,
    failure: f64,
}

pub fn report(candles: &[Candle]) -> Vec<String> {
    if candles.len() < 20 {
        return vec!["形态识别需要至少 20 根已收盘 K 线。".into()];
    }
    let slice = &candles[candles.len().saturating_sub(180)..];
    let mut results = Vec::with_capacity(8);
    for (name, dir) in [("牛旗", BULL), ("熊旗", BEAR)] {
        results.push(match flag(slice, dir) {
            Some(signal) => {
                let status = match signal.state {
                    State::Confirmed => "收盘确认突破",
                    State::Failed => "形态失效",
                    _ => "等待突破",
                };
                format!(
                    "{name} · {status}｜收盘{} {} 确认 · 收盘{} {} 失效",
                    dir.cmp_word(true),
                    dir.price(signal.breakout),
                    dir.cmp_word(false),
                    dir.price(signal.failure),
                )
            }
            None => format!("{name} · 暂未识别"),
        });
    }
    let pivots = pivots(slice);
    for (name, dir) in [("多头沃尔夫浪", BULL), ("空头沃尔夫浪", BEAR)] {
        results.push(match wolfe(slice, &pivots, dir) {
            Some(signal) => {
                let status = match signal.state {
                    State::Confirmed => "破轨确认 · 指向 EPA",
                    State::Touched => "点5 触及/扫轨 · 等破轨确认",
                    State::Failed => "形态失效",
                    State::Waiting => "5点结构成型中",
                };
                format!(
                    "{name} · {status}｜1-4 目标(EPA) {} · 触发 {} · 失效 {}",
                    price(signal.epa_target),
                    price(signal.trigger),
                    price(signal.invalidation),
                )
            }
            None => format!("{name} · 暂未识别"),
        });
    }
    if let Some(wedge) = detect_broadening(candles) {
        let name = if wedge.ascending {
            "上升扩散楔形"
        } else {
            "下降扩散楔形"
        };
        let pos_note = if wedge.position >= 0.80 {
            "逼近上轨压力"
        } else if wedge.position <= 0.22 {
            "逼近下轨支撑"
        } else {
            "处于楔形内部"
        };
        results.push(format!(
            "{name} · {pos_note}（位置 {:.0}%）｜下轨支撑 {} · 上轨压力 {}",
            wedge.position * 100.0,
            price(wedge.lower_now),
            price(wedge.upper_now),
        ));
    }
    for (name, dir) in [("多头谐波鲨鱼", BULL), ("空头谐波鲨鱼", BEAR)] {
        results.push(match shark(slice, &pivots, dir) {
            Some(signal) => {
                let status = match signal.state {
                    State::Waiting => "等待触及反转区",
                    State::Touched => "已触及 · 等待收盘确认",
                    State::Confirmed => "收盘确认反应",
                    State::Failed => "形态失效",
                };
                let (lower, upper) = if dir.0 > 0.0 {
                    (signal.far, signal.near)
                } else {
                    (signal.near, signal.far)
                };
                let confirmation = signal.confirmation.map_or_else(String::new, |level| {
                    format!(" · 收盘{} {} 确认", dir.cmp_word(true), dir.price(level))
                });
                format!(
                    "{name} · {status}｜反转区 {}–{}{confirmation} · {} {} 失效",
                    dir.price(lower),
                    dir.price(upper),
                    if dir.0 > 0.0 {
                        "最低价低于"
                    } else {
                        "最高价高于"
                    },
                    dir.price(signal.far)
                )
            }
            None => format!("{name} · 暂未识别"),
        });
    }
    results.push("已覆盖旗形（短/中/长）、沃尔夫浪(1-2-3-4-5)、扩散楔形与谐波鲨鱼。".into());
    results
}

/// Extract chartable structural overlays (Wolfe Wave 1-2-3-4-5 + EPA & Broadening Wedge)
/// indexed in the caller's full `candles` slice coordinate space.
pub fn detect_overlay(candles: &[Candle]) -> StructureOverlay {
    if candles.len() < 20 {
        return StructureOverlay::default();
    }
    let offset = candles.len().saturating_sub(180);
    let slice = &candles[offset..];
    let piv = pivots(slice);
    let mut wolfe_best = [wolfe(slice, &piv, BEAR), wolfe(slice, &piv, BULL)]
        .into_iter()
        .flatten()
        .filter(|w| w.state != State::Failed)
        .max_by_key(|w| (w.state == State::Confirmed, w.state == State::Touched, w.points[4].0));
    if let Some(ref mut w) = wolfe_best {
        for p in &mut w.points {
            p.0 += offset;
        }
        w.line_13.0 += offset;
        w.line_13.2 += offset;
        w.line_24.0 += offset;
        w.line_24.2 += offset;
        w.epa_line.0 += offset;
        w.epa_line.2 += offset;
    }
    let broadening = detect_broadening(candles);
    StructureOverlay {
        wolfe: wolfe_best,
        broadening,
    }
}

/// Detect active (non-failed) Wolfe Wave on the tail of a candle series for resonance integration.
pub fn detect_wolfe(candles: &[Candle]) -> Option<WolfeSignal> {
    detect_overlay(candles).wolfe
}

/// Detect macro or swing Ascending/Descending Broadening Wedge (megaphone / expanding channel).
pub fn detect_broadening(candles: &[Candle]) -> Option<BroadeningSignal> {
    if candles.len() < 28 {
        return None;
    }
    let n = candles.len();
    let radius = if n >= 200 {
        8
    } else if n >= 90 {
        4
    } else {
        2
    };
    let piv = pivots_with_radius(candles, radius);
    let highs: Vec<Pivot> = piv.iter().copied().filter(|p| p.high).collect();
    let lows: Vec<Pivot> = piv.iter().copied().filter(|p| !p.high).collect();
    if highs.len() < 2 || lows.len() < 2 {
        return None;
    }
    let last_idx = n - 1;
    let last_close = candles[last_idx].close;
    if !last_close.is_finite() || last_close <= 0.0 {
        return None;
    }
    let recent_highs = &highs[highs.len().saturating_sub(4)..];
    let recent_lows = &lows[lows.len().saturating_sub(4)..];

    // Check Ascending Broadening Wedge (upper slope > lower slope > 0, diverging upward)
    // and Descending Broadening Wedge (lower slope < upper slope < 0, diverging downward).
    let (h1, h2) = (recent_highs[0], *recent_highs.last()?);
    let (l1, l2) = (recent_lows[0], *recent_lows.last()?);
    if h2.index <= h1.index + 3 || l2.index <= l1.index + 3 {
        return None;
    }
    let span = h2.index.max(l2.index).saturating_sub(h1.index.min(l1.index));
    if span < 12 || last_idx.saturating_sub(h2.index.max(l2.index)) > span {
        return None;
    }
    let up_slope = (h2.price - h1.price) / (h2.index - h1.index) as f64;
    let lo_slope = (l2.price - l1.price) / (l2.index - l1.index) as f64;
    let ascending = up_slope > 0.0 && lo_slope > 0.0 && up_slope > lo_slope * 1.35;
    let descending = up_slope < 0.0 && lo_slope < 0.0 && lo_slope < up_slope * 1.35;
    if !ascending && !descending {
        return None;
    }
    let start_x = h1.index.min(l1.index);
    let eval_up = |x: usize| h1.price + up_slope * (x as f64 - h1.index as f64);
    let eval_lo = |x: usize| l1.price + lo_slope * (x as f64 - l1.index as f64);
    let (up_start, lo_start) = (eval_up(start_x), eval_lo(start_x));
    let (up_now, lo_now) = (eval_up(last_idx), eval_lo(last_idx));
    if up_start <= lo_start || up_now <= lo_now || lo_now <= 0.0 {
        return None;
    }
    // Must visibly broaden (width at current bar >= 1.25x width at start) and keep >= 80% closes inside.
    if (up_now - lo_now) < (up_start - lo_start) * 1.25 {
        return None;
    }
    let window = &candles[start_x..=last_idx];
    let inside = window
        .iter()
        .enumerate()
        .filter(|(i, b)| {
            let x = start_x + i;
            let u = eval_up(x);
            let l = eval_lo(x);
            let tol = (u - l) * 0.08;
            b.close >= l - tol && b.close <= u + tol
        })
        .count();
    if inside * 100 < window.len() * 80 {
        return None;
    }
    let pos = ((last_close - lo_now) / (up_now - lo_now)).clamp(0.0, 1.0);
    Some(BroadeningSignal {
        ascending,
        upper_line: (h1.index, h1.price, last_idx, up_now),
        lower_line: (l1.index, l1.price, last_idx, lo_now),
        upper_now: up_now,
        lower_now: lo_now,
        position: pos,
    })
}

fn flag(candles: &[Candle], dir: Direction) -> Option<Flag> {
    let mut waiting = None;
    let mut latest_event = None;
    for end in (candles.len().saturating_sub(3)..=candles.len()).rev() {
        for length in (5..=38).rev() {
            if length > end {
                continue;
            }
            let start = end - length;
            let Some((upper, lower, slope)) =
                flag_channel(candles, &candles[start..end], start, dir)
            else {
                continue;
            };
            let mut outcome = Flag {
                state: State::Waiting,
                breakout: upper,
                failure: lower,
            };
            let mut event = None;
            for (offset, bar) in candles[end..].iter().enumerate() {
                let shift = slope * offset as f64;
                let close = dir.close(bar);
                if close < lower + shift {
                    outcome = Flag {
                        state: State::Failed,
                        breakout: upper + shift,
                        failure: lower + shift,
                    };
                    event = Some(end + offset);
                    break;
                }
                if outcome.state == State::Waiting && close > upper + shift {
                    outcome = Flag {
                        state: State::Confirmed,
                        breakout: upper + shift,
                        failure: lower + shift,
                    };
                    event = Some(end + offset);
                }
            }
            if let Some(index) = event {
                if latest_event
                    .as_ref()
                    .is_none_or(|(latest, _)| index > *latest)
                {
                    latest_event = Some((index, outcome));
                }
            } else if end == candles.len() && waiting.is_none() {
                waiting = Some(outcome);
            }
        }
    }
    latest_event.map(|(_, signal)| signal).or(waiting)
}

fn flag_channel(
    candles: &[Candle],
    channel: &[Candle],
    start: usize,
    dir: Direction,
) -> Option<(f64, f64, f64)> {
    let (min_low, max_high) = channel
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), bar| {
            (lo.min(dir.low(bar)), hi.max(dir.high(bar)))
        });
    let (high_center, high_slope) = line(channel.iter().map(|b| dir.high(b)), channel.len());
    let (low_center, low_slope) = line(channel.iter().map(|b| dir.low(b)), channel.len());
    let slope = (high_slope + low_slope) / 2.0;
    let midpoint = (channel.len() - 1) as f64 / 2.0;
    for length in 5..=16 {
        let Some(begin) = start.checked_sub(length) else {
            break;
        };
        let pole = &candles[begin..start];
        let first = dir.close(&pole[0]);
        let last = dir.close(pole.last()?);
        let rise = last - first;
        let average_range = pole
            .windows(2)
            .map(|p| true_range(p[0].close, &p[1]))
            .sum::<f64>()
            / (length - 1) as f64;
        let path = pole
            .windows(2)
            .map(|p| (p[1].close - p[0].close).abs())
            .sum::<f64>();
        if rise <= 0.0
            || rise < 2.5 * average_range
            || rise < 0.65 * path
            || !(0.08 * rise..=0.50 * rise).contains(&(last - min_low))
            || max_high > last + 0.12 * rise
            || slope > 0.01 * rise
            || (high_slope - low_slope).abs() * (2.0 * midpoint) > 0.15 * rise
        {
            continue;
        }
        let (upper, lower) = channel.iter().enumerate().fold(
            (f64::NEG_INFINITY, f64::INFINITY),
            |(hi, lo), (i, bar)| {
                let s = slope * i as f64;
                (hi.max(dir.high(bar) - s), lo.min(dir.low(bar) - s))
            },
        );
        if upper - lower > 0.35 * rise || high_center - low_center < 0.35 * (upper - lower) {
            continue;
        }
        let shift = slope * channel.len() as f64;
        return Some((upper + shift, lower + shift, slope));
    }
    None
}

fn line(values: impl Iterator<Item = f64>, length: usize) -> (f64, f64) {
    let midpoint = (length - 1) as f64 / 2.0;
    let (sum, covariance, variance) =
        values
            .enumerate()
            .fold((0.0, 0.0, 0.0), |(sum, cov, var), (i, price)| {
                let x = i as f64 - midpoint;
                (sum + price, cov + x * price, var + x * x)
            });
    (sum / length as f64, covariance / variance)
}

#[derive(Clone, Copy)]
struct Pivot {
    index: usize,
    price: f64,
    high: bool,
}

fn pivots(candles: &[Candle]) -> Vec<Pivot> {
    pivots_with_radius(candles, 2)
}

fn pivots_with_radius(candles: &[Candle], radius: usize) -> Vec<Pivot> {
    let mut result: Vec<Pivot> = Vec::new();
    let win = radius * 2 + 1;
    if candles.len() < win {
        return result;
    }
    for offset in 0..=candles.len() - win {
        let idx = offset + radius;
        let center = &candles[idx];
        let left = &candles[offset..idx];
        let right = &candles[idx + 1..offset + win];
        let high = left.iter().chain(right.iter()).all(|bar| center.high > bar.high);
        let low = left.iter().chain(right.iter()).all(|bar| center.low < bar.low);
        if high == low {
            continue;
        }
        let pivot = Pivot {
            index: idx,
            price: if high { center.high } else { center.low },
            high,
        };
        match result.last_mut() {
            Some(prev) if prev.high == high => {
                if (high && pivot.price > prev.price) || (!high && pivot.price < prev.price) {
                    *prev = pivot;
                }
            }
            _ => result.push(pivot),
        }
    }
    result
}

/// Detect 5-point Wolfe Wave (`1-2-3-4-5`) with `1-4` EPA projection and `2-4` breakout rail.
/// `BEAR` detects a bearish rising 5-point wedge/channel (P1 high, P2 low, P3 higher high,
/// P4 higher low with P4 < P1 so 1-4 EPA projects downward, P5 touching/sweeping 1-3 rail);
/// `BULL` is the exact mathematical mirror targeting upward.
fn wolfe(candles: &[Candle], pivots: &[Pivot], dir: Direction) -> Option<WolfeSignal> {
    if candles.len() < 20 || pivots.len() < 5 {
        return None;
    }
    let last_idx = candles.len() - 1;
    // Reflect coordinates so both BEAR (s=+1) and BULL (s=-1) solve identical rising-wedge math.
    let s = -dir.0;
    let expect_p1_high = dir.0 < 0.0;

    for pts in pivots.windows(5).rev() {
        if pts[0].high != expect_p1_high {
            continue;
        }
        let [i1, i2, i3, i4, i5] = std::array::from_fn(|k| pts[k].index);
        if last_idx.saturating_sub(i5) > 28 || i5.saturating_sub(i1) < 10 || i5.saturating_sub(i1) > 95 {
            continue;
        }
        let [p1, p2, p3, p4, p5] = std::array::from_fn(|k| s * pts[k].price);
        // Core Wolfe Wave structure:
        //   P3 > P1 (higher high), P4 > P2 (higher low), P2 < P1, and P4 < P1 (so 1->4 EPA slopes toward target!)
        if !(p2 < p1 && p3 > p1 && p4 > p2 && p4 < p1 && p5 > p4) {
            continue;
        }
        let d13 = (i3 - i1) as f64;
        let d24 = (i4 - i2) as f64;
        let d14 = (i4 - i1) as f64;
        if d13 <= 0.0 || d24 <= 0.0 || d14 <= 0.0 {
            continue;
        }
        let slope_13 = (p3 - p1) / d13;
        let slope_24 = (p4 - p2) / d24;
        // Upper and lower rails must slope upward and converge or stay roughly parallel (not widening wildly).
        if slope_13 <= 0.0 || slope_24 <= 0.0 || slope_24 < slope_13 * 0.60 || slope_24 > slope_13 * 2.8 {
            continue;
        }
        let eval_13 = |x: usize| p1 + slope_13 * (x as f64 - i1 as f64);
        let eval_24 = |x: usize| p2 + slope_24 * (x as f64 - i2 as f64);
        let eval_14 = |x: usize| p1 + (p4 - p1) / d14 * (x as f64 - i1 as f64);

        let chan_h = (eval_13(i4) - p4).max(p1 - p2);
        if chan_h <= 0.0 {
            continue;
        }
        // Point 5 must reach near or overshoot the 1-3 upper rail (Sweet Zone), without blowing far away.
        let rail13_at_5 = eval_13(i5);
        if p5 < rail13_at_5 - 0.18 * chan_h || p5 > rail13_at_5 + 0.55 * chan_h {
            continue;
        }

        // Compute ETA (intersection of 1-3 & 2-4 if converging, else project forward symmetrically).
        let span = i5 - i1;
        let eta_idx = if (slope_24 - slope_13) > 1e-12 {
            let num = (p1 - slope_13 * i1 as f64) - (p2 - slope_24 * i2 as f64);
            let x_apex = num / (slope_24 - slope_13);
            if x_apex.is_finite() && x_apex > i5 as f64 {
                (x_apex.round() as usize).clamp(last_idx + 2, last_idx + span.max(12))
            } else {
                last_idx + (span / 2).clamp(6, 24)
            }
        } else {
            last_idx + (span / 2).clamp(6, 24)
        };

        // Evaluate state from P5 through last_idx.
        let inv_raw = p5.max(rail13_at_5) + 0.18 * chan_h;
        let mut state = State::Waiting;
        for (idx, bar) in candles.iter().enumerate().skip(i5) {
            let c = s * bar.close;
            let rail13 = eval_13(idx);
            let rail24 = eval_24(idx);
            if c > inv_raw.max(rail13 + 0.45 * chan_h) {
                state = State::Failed;
                break;
            }
            if c < rail24 - 0.05 * chan_h {
                state = State::Confirmed;
            } else if state == State::Waiting && c <= rail13 {
                state = State::Touched;
            }
        }
        let target_raw = eval_14(eta_idx);
        let target = s * target_raw;
        if !target.is_finite() || target <= 0.0 {
            continue;
        }
        // Guard against absurdly low downward target projections (< 20% of current price).
        let cur = candles[last_idx].close;
        let clamped_target = if dir.0 < 0.0 {
            target.max(cur * 0.25)
        } else {
            target.min(cur * 2.5)
        };
        let trigger = (s * eval_24(last_idx)).max(1e-12);
        let invalidation = (s * inv_raw).max(1e-12);
        let raw_points = std::array::from_fn(|k| (pts[k].index, pts[k].price));
        let epa_end_price = (s * eval_14(eta_idx)).clamp(cur * 0.25, cur * 2.5);
        return Some(WolfeSignal {
            bullish: dir.0 > 0.0,
            state,
            points: raw_points,
            line_13: (i1, pts[0].price, last_idx, s * eval_13(last_idx)),
            line_24: (i2, pts[1].price, last_idx, s * eval_24(last_idx)),
            epa_line: (i1, pts[0].price, eta_idx, epa_end_price),
            epa_target: clamped_target,
            trigger,
            invalidation,
        });
    }
    None
}

#[derive(Debug)]
struct Shark {
    state: State,
    far: f64,
    near: f64,
    confirmation: Option<f64>,
}

fn shark(candles: &[Candle], pivots: &[Pivot], dir: Direction) -> Option<Shark> {
    for points in pivots.windows(4).rev() {
        let b_index = points[3].index;
        if candles.len() - b_index > 27 {
            break;
        }
        if points[0].high == (dir.0 > 0.0) {
            continue;
        }
        let [o, x, a, b] = std::array::from_fn(|i| dir.0 * points[i].price);
        let (ox, xa, ab) = (x - o, x - a, b - a);
        if ox <= 0.0
            || !(0.382..=0.618).contains(&(xa / ox))
            || !(1.13..=1.618).contains(&(ab / xa))
        {
            continue;
        }
        let far = (x - 1.13 * ox).max(b - 2.24 * ab);
        let near = (x - 0.886 * ox).min(b - 1.618 * ab);
        if far >= near || dir.0 * far <= 0.0 || dir.0 * near <= 0.0 {
            continue;
        }
        let mut signal = Shark {
            state: State::Waiting,
            far,
            near,
            confirmation: None,
        };
        let mut event = b_index;
        for (i, bar) in candles.iter().enumerate().skip(b_index + 1) {
            let low = dir.low(bar);
            if low < far {
                signal.state = State::Failed;
                event = i;
                break;
            }
            if signal.state == State::Touched
                && signal
                    .confirmation
                    .is_some_and(|level| dir.close(bar) > level)
            {
                signal.state = State::Confirmed;
                event = i;
            }
            if signal.state == State::Waiting && low <= near {
                signal.state = State::Touched;
                event = i;
            }
            if signal.state == State::Touched {
                signal.confirmation = Some(dir.high(bar));
            }
        }
        let freshness = if signal.state == State::Waiting {
            13
        } else {
            7
        };
        if candles.len() - event <= freshness {
            return Some(signal);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bars(prices: &[f64], direction: Direction) -> Vec<Candle> {
        prices
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let close = if direction.0 > 0.0 { *p } else { 250.0 - p };
                Candle {
                    stamp: i as i64,
                    open: close,
                    high: close + 0.6,
                    low: close - 0.6,
                    close,
                    volume: None,
                    taker_buy_volume: None,
                }
            })
            .collect()
    }

    #[test]
    fn flags_wait_confirm_and_fail_in_both_directions() {
        let base = [
            100., 100.1, 99.9, 100., 100.1, 99.8, 100., 100.3, 100., 103., 106., 109., 112., 115.,
            118., 117., 116.5, 116., 115.5, 115.,
        ];
        for direction in [BULL, BEAR] {
            let mut data = base.to_vec();
            for (next, expected) in [
                (None, State::Waiting),
                (Some(118.), State::Confirmed),
                (Some(109.), State::Failed),
            ] {
                data.extend(next);
                let signal = flag(&bars(&data, direction), direction).unwrap();
                assert_eq!(signal.state, expected);
                assert!(signal.breakout > signal.failure);
                data.truncate(base.len());
            }
        }
        let straight: Vec<_> = (0..40).map(|i| 100.0 + i as f64).collect();
        assert!(flag(&bars(&straight, BULL), BULL).is_none());
        assert!(flag(&bars(&[100.; 40], BULL), BULL).is_none());
    }

    #[test]
    fn shark_uses_intersecting_zones_and_requires_next_close() {
        let mut prices = vec![
            108., 104., 100.6, 105., 111., 116., 119.4, 116., 113., 110.6, 114., 118., 124.4, 120.,
            115., 111., 109., 107., 106., 104.,
        ];
        for (added, expected) in [
            (None, State::Waiting),
            (Some(101.1), State::Touched),
            (Some(104.), State::Confirmed),
            (Some(97.), State::Failed),
        ] {
            prices.extend(added);
            for direction in [BULL, BEAR] {
                let candles = bars(&prices, direction);
                let signal = shark(&candles, &pivots(&candles), direction).unwrap();
                let offset = if direction.0 > 0.0 { 0.0 } else { 250.0 };
                assert!((signal.far + offset - 97.4).abs() < 0.00001);
                assert!((signal.near + offset - 100.73).abs() < 0.00001);
                assert_eq!(signal.state, expected);
            }
        }
        let flat = bars(&[100.; 40], BULL);
        assert!(shark(&flat, &pivots(&flat), BULL).is_none());
    }

    #[test]
    fn detects_bearish_and_bullish_wolfe_wave_with_epa_target() {
        // Synthetic 5-point bearish Wolfe Wave (Image 2 pattern):
        // P1=110 (high), P2=100 (low), P3=114 (high), P4=106 (low, < P1!), P5=118.5 (overshoots 1-3), then pulls back.
        let prices = [
            125.0, 118.0, 110.0, 102.0, 96.0, 99.0, 104.0, 108.0,
            110.0, // P1 (idx 8)
            106.0, 103.0, 101.0,
            100.0, // P2 (idx 12)
            104.0, 108.0, 111.0,
            114.0, // P3 (idx 16)
            111.0, 109.0, 107.0,
            106.0, // P4 (idx 20)
            109.0, 112.0, 115.0,
            118.5, // P5 (idx 24, sweeps 1-3 = 118.0)
            114.0, 111.0, // back inside channel -> Touched
        ];
        let bear_candles = bars(&prices, BULL);
        let bear_sig = wolfe(&bear_candles, &pivots(&bear_candles), BEAR).unwrap();
        assert!(!bear_sig.bullish);
        assert_eq!(bear_sig.state, State::Touched);
        assert!(bear_sig.epa_target < 106.0, "1-4 EPA must project downward below P4");
        assert!(bear_sig.invalidation > 118.5);

        // Exact mirror -> Bullish Wolfe Wave
        let bull_candles = bars(&prices, BEAR);
        let bull_sig = wolfe(&bull_candles, &pivots(&bull_candles), BULL).unwrap();
        assert!(bull_sig.bullish);
        assert_eq!(bull_sig.state, State::Touched);
        assert!(bull_sig.epa_target > 250.0 - 106.0);
    }

    #[test]
    fn detects_ascending_broadening_wedge_macro_structure() {
        // Mirrors Image 1: 2017 peak 20k -> 2018 low 3k -> 2021 peak 69k -> 2022 low 15.5k -> 2025 peak 126k -> pullback 48k
        let keyframes: [(usize, f64); 8] = [
            (0, 10_000.0),
            (5, 20_000.0),
            (12, 3_200.0),
            (22, 69_000.0),
            (30, 15_500.0),
            (42, 126_000.0),
            (48, 85_000.0),
            (54, 48_000.0),
        ];
        let mut series = Vec::new();
        for w in keyframes.windows(2) {
            let (i0, p0) = w[0];
            let (i1, p1) = w[1];
            let steps = i1 - i0;
            for k in 0..steps {
                let p = p0 + (p1 - p0) * (k as f64 / steps as f64);
                series.push(p);
            }
        }
        series.push(48_000.0);
        let candles = bars(&series, BULL);
        let wedge = detect_broadening(&candles).unwrap();
        assert!(wedge.ascending);
        assert!(wedge.upper_now > 120_000.0);
        assert!(wedge.lower_now > 20_000.0 && wedge.lower_now < 45_000.0);
    }
}
