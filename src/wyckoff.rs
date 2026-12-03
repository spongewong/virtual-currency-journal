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

#[derive(Debug)]
pub struct Reading {
    pub bias: Bias,
    pub phase: &'static str,
    pub evidence: &'static str,
    pub range: Option<(f64, f64)>,
    pub volume_ratio: Option<f64>,
    pub last_close: Option<f64>,
    pub breakout: bool,
}

impl Reading {
    pub fn targets(&self) -> Option<(f64, f64, f64)> {
        let (low, high) = self.range?;
        self.volume_ratio?;
        let width = high - low;
        if width <= 0.0 {
            return None;
        }
        Some((high + 0.5 * width, high + width, high + 1.5 * width))
    }
}

pub fn read(bars: &[Candle]) -> Reading {
    let mut result = Reading {
        bias: Bias::Neutral,
        phase: "待判断",
        evidence: "至少需要 9 根已收盘 K 线",
        range: None,
        volume_ratio: None,
        last_close: None,
        breakout: false,
    };
    if bars.len() < 9 {
        return result;
    }
    let event_count = if bars.len() >= 24 { 3 } else { 1 };
    let range_end = bars.len() - event_count;
    let range_len = ((range_end - 4) * 2 / 3).clamp(4, 20);
    let range_start = range_end - range_len;
    let zone = &bars[range_start..range_end];
    let context = &bars[range_start.saturating_sub(12)..range_start];
    let events = &bars[range_end..];
    let latest = &events[events.len() - 1];
    result.last_close = Some(latest.close);
    let (low, high) = bounds(zone);
    let width = high - low;
    result.range = Some((low, high));

    let Some(volume) = latest.volume else {
        result.evidence = "成交量缺失，等待量价确认";
        return result;
    };
    let Some(volume_sum) = zone.iter().map(|bar| bar.volume).sum::<Option<f64>>() else {
        result.evidence = "成交量历史不足，等待量价确认";
        return result;
    };
    if volume_sum <= 0.0 || !volume_sum.is_finite() {
        result.evidence = "成交量基准不可用";
        return result;
    }
    let average_volume = volume_sum / zone.len() as f64;
    let relative = volume / average_volume;
    result.volume_ratio = Some(relative);
    let average_spread = zone.iter().map(|bar| bar.high - bar.low).sum::<f64>() / zone.len() as f64;
    let threshold = (average_spread * 0.15).max(latest.close * 0.00001);
    let mid = (low + high) / 2.0;
    let (first, second) = zone.split_at(zone.len() / 2);
    let (early_low, early_high) = bounds(first);
    let (late_low, late_high) = bounds(second);
    let rising = late_low > early_low + threshold && late_high > early_high + threshold;
    let falling = late_low < early_low - threshold && late_high < early_high - threshold;
    let balanced = !rising && !falling && width > 1.5 * average_spread && width > threshold;
    result.phase = "震荡整理";
    result.evidence = "等待量价方向确认";

    let mut signal = None;
    for bar in events {
        let Some(volume) = bar.volume else { continue };
        let spread = bar.high - bar.low;
        let strong = volume >= 1.4 * average_volume && spread >= average_spread;
        let close_position = (bar.close - bar.low) / spread.max(threshold);
        if (balanced || rising) && bar.close > high + threshold && strong && close_position >= 0.65
        {
            signal = Some((Bias::Up, "上升阶段", "放量收于区间上沿之外（SOS）"));
        } else if (balanced || falling)
            && bar.close < low - threshold
            && strong
            && close_position <= 0.35
        {
            signal = Some((Bias::Down, "下跌阶段", "放量收于区间下沿之外（SOW）"));
        }
    }
    match signal {
        Some((Bias::Up, _, _)) if latest.close <= high => signal = None,
        Some((Bias::Down, _, _)) if latest.close >= low => signal = None,
        _ => {}
    }
    if let Some((bias, phase, evidence)) = signal {
        result.bias = bias;
        result.phase = phase;
        result.evidence = evidence;
        result.breakout = true;
        return result;
    }
    if latest.close > high + threshold || latest.close < low - threshold {
        result.evidence = "已越过区间，等待放量确认";
        return result;
    }
    if balanced {
        let preceding = context[context.len() - 1].close - context[0].close;
        if preceding < -0.35 * width {
            result.phase = "疑似吸筹";
            result.evidence = if events
                .iter()
                .any(|bar| bar.low < low - threshold && bar.close >= low)
            {
                "跌破区间后收回（Spring 候选）"
            } else {
                "下跌后进入整理区间"
            };
            if latest.close >= mid && relative >= 1.15 && latest.close > latest.open {
                result.bias = Bias::Up;
                result.evidence = "下跌后整理，区间内放量反弹";
            }
        } else if preceding > 0.35 * width {
            result.phase = "疑似派发";
            result.evidence = if events
                .iter()
                .any(|bar| bar.high > high + threshold && bar.close <= high)
            {
                "突破区间后回落（Upthrust 候选）"
            } else {
                "上涨后进入整理区间"
            };
            if latest.close <= mid && relative >= 1.15 && latest.close < latest.open {
                result.bias = Bias::Down;
                result.evidence = "上涨后整理，区间内放量回落";
            }
        }
    } else if rising && latest.close >= mid && latest.close > latest.open && relative >= 1.15 {
        result.bias = Bias::Up;
        result.phase = "上升阶段";
        result.evidence = "高低点抬升，放量收涨";
    } else if falling && latest.close <= mid && latest.close < latest.open && relative >= 1.15 {
        result.bias = Bias::Down;
        result.phase = "下跌阶段";
        result.evidence = "高低点下移，放量收跌";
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
        assert_eq!(reading.targets(), Some((114.0, 118.0, 122.0)));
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
        assert_eq!(read(&reflected).bias, Bias::Down);
        reflected.last_mut().unwrap().volume = None;
        assert_eq!(read(&reflected).bias, Bias::Neutral);
        assert_eq!(read(&reflected).volume_ratio, None);
        assert_eq!(read(&reflected).targets(), None);
        assert_eq!(read(&bars[..8]).range, None);
    }
}
