use crate::{chart::price, market::Candle};

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Waiting,
    Touched,
    Confirmed,
    Failed,
}

#[derive(Clone, Copy)]
struct Direction(f64);

const BULL: Direction = Direction(1.0);
const BEAR: Direction = Direction(-1.0);

// Reflect bearish prices so both variants use identical thresholds.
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
    let candles = &candles[candles.len().saturating_sub(120)..];
    let mut results = Vec::with_capacity(5);
    for (name, direction) in [("牛旗", BULL), ("熊旗", BEAR)] {
        results.push(match flag(candles, direction) {
            Some(signal) => {
                let rising = direction.0 > 0.0;
                let status = match signal.state {
                    State::Confirmed => "收盘确认突破",
                    State::Failed => "形态失效",
                    _ => "等待突破",
                };
                format!(
                    "{name} · {status}｜收盘{} {} 确认 · 收盘{} {} 失效",
                    if rising { "高于" } else { "低于" },
                    direction.price(signal.breakout),
                    if rising { "低于" } else { "高于" },
                    direction.price(signal.failure),
                )
            }
            None => format!("{name} · 暂未识别"),
        });
    }
    let pivots = pivots(candles);
    for (name, direction) in [("多头谐波鲨鱼", BULL), ("空头谐波鲨鱼", BEAR)] {
        results.push(match shark(candles, &pivots, direction) {
            Some(signal) => {
                let status = match signal.state {
                    State::Waiting => "等待触及反转区",
                    State::Touched => "已触及 · 等待收盘确认",
                    State::Confirmed => "收盘确认反应",
                    State::Failed => "形态失效",
                };
                let (lower, upper) = if direction.0 > 0.0 {
                    (signal.far, signal.near)
                } else {
                    (signal.near, signal.far)
                };
                let confirmation = signal.confirmation.map_or_else(String::new, |level| {
                    format!(
                        " · 收盘{} {} 确认",
                        if direction.0 > 0.0 {
                            "高于"
                        } else {
                            "低于"
                        },
                        direction.price(level)
                    )
                });
                format!(
                    "{name} · {status}｜反转区 {}–{}{confirmation} · {} {} 失效",
                    direction.price(lower),
                    direction.price(upper),
                    if direction.0 > 0.0 {
                        "最低价低于"
                    } else {
                        "最高价高于"
                    },
                    direction.price(signal.far)
                )
            }
            None => format!("{name} · 暂未识别"),
        });
    }
    results.push("仅扫描近期已收盘 K 线。收盘确认表示已达到形态条件。".into());
    results
}

fn flag(candles: &[Candle], direction: Direction) -> Option<Flag> {
    let mut waiting = None;
    let mut latest_event = None;
    // Each candidate channel ends before any bar used to judge its breakout.
    for end in (candles.len().saturating_sub(3)..=candles.len()).rev() {
        for length in (5..=12).rev() {
            let start = end - length;
            let channel = &candles[start..end];
            let Some((upper, lower, slope)) = flag_channel(candles, channel, start, direction)
            else {
                continue;
            };
            let following = &candles[end..];
            let mut outcome = Flag {
                state: State::Waiting,
                breakout: upper,
                failure: lower,
            };
            let mut event = None;
            for (offset, bar) in following.iter().enumerate() {
                let shift = slope * offset as f64;
                let close = direction.close(bar);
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
    direction: Direction,
) -> Option<(f64, f64, f64)> {
    let min_low = channel
        .iter()
        .map(|bar| direction.low(bar))
        .fold(f64::INFINITY, f64::min);
    let max_high = channel
        .iter()
        .map(|bar| direction.high(bar))
        .fold(f64::NEG_INFINITY, f64::max);
    let (high_center, high_slope) =
        line(channel.iter().map(|bar| direction.high(bar)), channel.len());
    let (low_center, low_slope) = line(channel.iter().map(|bar| direction.low(bar)), channel.len());
    let slope = (high_slope + low_slope) / 2.0;
    let midpoint = (channel.len() - 1) as f64 / 2.0;
    for length in 5..=10 {
        let Some(begin) = start.checked_sub(length) else {
            break;
        };
        let pole = &candles[begin..start];
        let first = direction.close(&pole[0]);
        let last = direction.close(pole.last()?);
        let rise = last - first;
        let average_range = pole
            .windows(2)
            .map(|pair| {
                let previous = pair[0].close;
                pair[1].high.max(previous) - pair[1].low.min(previous)
            })
            .sum::<f64>()
            / (length - 1) as f64;
        let path = pole
            .windows(2)
            .map(|pair| (pair[1].close - pair[0].close).abs())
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
        let upper = channel
            .iter()
            .enumerate()
            .map(|(i, bar)| direction.high(bar) - slope * i as f64)
            .fold(f64::NEG_INFINITY, f64::max);
        let lower = channel
            .iter()
            .enumerate()
            .map(|(i, bar)| direction.low(bar) - slope * i as f64)
            .fold(f64::INFINITY, f64::min);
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
    let (sum, covariance, variance) = values.enumerate().fold(
        (0.0, 0.0, 0.0),
        |(sum, covariance, variance), (i, price)| {
            let x = i as f64 - midpoint;
            (sum + price, covariance + x * price, variance + x * x)
        },
    );
    (sum / length as f64, covariance / variance)
}

#[derive(Clone, Copy)]
struct Pivot {
    index: usize,
    price: f64,
    high: bool,
}

fn pivots(candles: &[Candle]) -> Vec<Pivot> {
    let mut result: Vec<Pivot> = Vec::new();
    for (offset, window) in candles.windows(5).enumerate() {
        let center = &window[2];
        let neighbors = [&window[0], &window[1], &window[3], &window[4]];
        let high = neighbors.iter().all(|bar| center.high > bar.high);
        let low = neighbors.iter().all(|bar| center.low < bar.low);
        if high == low {
            continue;
        }
        let pivot = Pivot {
            index: offset + 2,
            price: if high { center.high } else { center.low },
            high,
        };
        match result.last_mut() {
            Some(previous) if previous.high == high => {
                if (high && pivot.price > previous.price) || (!high && pivot.price < previous.price)
                {
                    *previous = pivot;
                }
            }
            _ => result.push(pivot),
        }
    }
    result
}

#[derive(Debug)]
struct Shark {
    state: State,
    far: f64,
    near: f64,
    confirmation: Option<f64>,
}

fn shark(candles: &[Candle], pivots: &[Pivot], direction: Direction) -> Option<Shark> {
    for points in pivots.windows(4).rev() {
        let b_index = points[3].index;
        if candles.len() - b_index > 27 {
            break;
        }
        if points[0].high == (direction.0 > 0.0) {
            continue;
        }
        let [o, x, a, b] = std::array::from_fn(|i| direction.0 * points[i].price);
        let ox = x - o;
        let xa = x - a;
        let ab = b - a;
        if ox <= 0.0
            || !(0.382..=0.618).contains(&(xa / ox))
            || !(1.13..=1.618).contains(&(ab / xa))
        {
            continue;
        }
        // O-X-A-B-C variant: intersect the OX retracement with the BC/AB extension.
        let far = (x - 1.13 * ox).max(b - 2.24 * ab);
        let near = (x - 0.886 * ox).min(b - 1.618 * ab);
        if far >= near || direction.0 * far <= 0.0 || direction.0 * near <= 0.0 {
            continue;
        }
        let mut signal = Shark {
            state: State::Waiting,
            far,
            near,
            confirmation: None,
        };
        let mut event = b_index;
        for i in b_index + 1..candles.len() {
            let bar = &candles[i];
            let low = direction.low(bar);
            if low < far {
                signal.state = State::Failed;
                event = i;
                break;
            }
            if signal.state == State::Touched
                && signal
                    .confirmation
                    .is_some_and(|level| direction.close(bar) > level)
            {
                signal.state = State::Confirmed;
                event = i;
            }
            if signal.state == State::Waiting && low <= near {
                signal.state = State::Touched;
                event = i;
            }
            if signal.state == State::Touched {
                signal.confirmation = Some(direction.high(bar));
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
}
