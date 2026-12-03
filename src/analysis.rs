use crate::{chart, market::Candle, patterns, wyckoff};
use serde_json::{json, Value};
use std::{sync::mpsc, time::Duration};
use wyckoff::Bias;

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub enum Method {
    #[default]
    Patterns,
    Synthesis,
    Overview,
    Trend,
    Levels,
    Momentum,
    Volatility,
}

impl Method {
    pub const ALL: [Self; 7] = [
        Self::Synthesis,
        Self::Patterns,
        Self::Overview,
        Self::Trend,
        Self::Levels,
        Self::Momentum,
        Self::Volatility,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Patterns => "形态识别",
            Self::Synthesis => "趋势总览",
            Self::Overview => "综合分析",
            Self::Trend => "EMA 趋势",
            Self::Levels => "支撑与压力",
            Self::Momentum => "RSI 动量",
            Self::Volatility => "ATR 波动",
        }
    }
}

#[derive(Default)]
pub struct Panel {
    pub open: bool,
    pub method: Method,
    pub key: String,
    pub pending: Option<mpsc::Receiver<Result<String, &'static str>>>,
    pub result: Option<Result<String, &'static str>>,
    pub request_label: String,
}

pub fn report(
    method: Method,
    candles: &[Candle],
    averages: [Option<f64>; 4],
    levels: (Option<f64>, Option<f64>),
) -> Vec<String> {
    if method == Method::Patterns {
        return patterns::report(candles);
    }
    if method == Method::Synthesis {
        return synthesis(candles, averages, levels).map_or_else(
            || vec!["趋势总览至少需要 15 根已收盘 K 线。".into()],
            |mut summary| {
                summary.facts.push(
                    summary
                        .signals
                        .iter()
                        .map(|(name, signal)| {
                            format!("{name} {}", signal.map_or("数据不足", Bias::label))
                        })
                        .collect::<Vec<_>>()
                        .join(" · "),
                );
                summary.facts
            },
        );
    }
    let Some(last) = candles.last() else {
        return vec!["历史数据不足".into()];
    };
    let mut lines = Vec::new();
    let price = |v: Option<f64>| v.map(chart::price).unwrap_or_else(|| "—".into());
    if matches!(method, Method::Overview | Method::Trend) {
        let [fast, middle, slow, long] = averages;
        let structure = match (fast, middle, slow, long) {
            (Some(a), Some(b), Some(c), Some(d)) if a > b && b > c && c > d => "多头排列",
            (Some(a), Some(b), Some(c), Some(d)) if a < b && b < c && c < d => "空头排列",
            _ if averages.iter().any(Option::is_none) => "部分均线历史不足",
            _ => "均线交错",
        };
        lines.push(format!(
            "{structure}。EMA 144 / 166 / 200 / 360：{} / {} / {} / {}。",
            price(fast),
            price(middle),
            price(slow),
            price(long)
        ));
    }
    if matches!(method, Method::Overview | Method::Levels) {
        lines.push(format!(
            "摆动支撑 {}，压力 {}。基于近期高低点。",
            price(levels.0),
            price(levels.1)
        ));
    }
    if matches!(method, Method::Overview | Method::Momentum) {
        lines.push(match rsi(candles) {
            Some(value) => format!(
                "RSI(14) {value:.1}，{}。",
                if value >= 70.0 {
                    "进入超买区"
                } else if value <= 30.0 {
                    "进入超卖区"
                } else {
                    "处于中性区"
                }
            ),
            None => "RSI(14) 需要至少 15 根已结束 K 线。".into(),
        });
    }
    if matches!(method, Method::Overview | Method::Volatility) {
        lines.push(match atr(candles) {
            Some(value) => format!(
                "ATR(14) {}，约为收盘价的 {:.2}%。",
                chart::price(value),
                value / last.close * 100.0
            ),
            None => "ATR(14) 需要至少 15 根已结束 K 线。".into(),
        });
    }
    lines
}

pub struct Synthesis {
    pub facts: Vec<String>,
    pub signals: [(&'static str, Option<Bias>); 7],
    pub heat: Option<VolumeHeat>,
}

pub struct VolumeHeat {
    pub bands: Vec<VolumeBand>,
    pub exact_side: bool,
    pub total: f64,
}

pub struct VolumeBand {
    pub low: f64,
    pub high: f64,
    pub buy: f64,
    pub sell: f64,
    pub flat: f64,
}

impl VolumeBand {
    pub fn volume(&self) -> f64 {
        self.buy + self.sell + self.flat
    }
}

pub fn synthesis(
    bars: &[Candle],
    ema: [Option<f64>; 4],
    levels: (Option<f64>, Option<f64>),
) -> Option<Synthesis> {
    use Bias::{Down, Neutral, Up};
    let last = bars.last()?;
    let rsi_value = rsi(bars)?;
    let recent = &bars[bars.len().saturating_sub(60)..];
    let pivots = |is_high| {
        recent
            .windows(5)
            .enumerate()
            .filter_map(move |(i, window)| {
                let value = |bar: &Candle| if is_high { bar.high } else { -bar.low };
                let point = value(&window[2]);
                [0, 1, 3, 4]
                    .into_iter()
                    .all(|i| point > value(&window[i]))
                    .then_some((bars.len() - recent.len() + i + 2, point))
            })
            .rev()
            .take(2)
            .collect::<Vec<_>>()
    };
    let highs = pivots(true);
    let lows = pivots(false);
    let structure = match (highs.as_slice(), lows.as_slice()) {
        ([(_, high), (_, former_high)], [(_, low), (_, former_low)]) => {
            Some(if high > former_high && low < former_low {
                Up
            } else if high < former_high && low > former_low {
                Down
            } else {
                Neutral
            })
        }
        _ => None,
    };
    let diverges = |points: &[(usize, f64)], high| -> Option<bool> {
        let [(new, price), (old, prior)] = points else {
            return None;
        };
        let change = rsi(&bars[..=*new])? - rsi(&bars[..=*old])?;
        Some(price > prior && if high { change <= -2.0 } else { change >= 2.0 })
    };
    let divergence = match (diverges(&highs, true), diverges(&lows, false)) {
        (Some(true), Some(true)) => Some(Neutral),
        (Some(true), _) => Some(Down),
        (_, Some(true)) => Some(Up),
        (Some(_), Some(_)) => Some(Neutral),
        _ => None,
    };
    let wy = wyckoff::read(bars);
    let wy_bias = wy.volume_ratio.map(|_| wy.bias);
    let ema_bias = match ema {
        [Some(a), Some(b), Some(c), Some(d)] => {
            Some(if a > b && b > c && c > d && last.close > a {
                Up
            } else if a < b && b < c && c < d && last.close < a {
                Down
            } else {
                Neutral
            })
        }
        _ => None,
    };
    let momentum = if rsi_value >= 55.0 {
        Up
    } else if rsi_value <= 45.0 {
        Down
    } else {
        Neutral
    };
    let prior = &bars[bars.len().saturating_sub(21)..bars.len() - 1];
    let average = prior
        .iter()
        .map(|bar| bar.volume)
        .sum::<Option<f64>>()
        .map(|sum| sum / prior.len() as f64)
        .filter(|avg| *avg > 0.0);
    let relative = last.volume.zip(average).map(|(vol, avg)| vol / avg);
    let volume_bias = relative.map(|ratio| {
        if ratio < 1.25 {
            Neutral
        } else if last.close > last.open && last.close > bars[bars.len() - 2].close {
            Up
        } else if last.close < last.open && last.close < bars[bars.len() - 2].close {
            Down
        } else {
            Neutral
        }
    });
    let heat = volume_bands(&bars[bars.len().saturating_sub(40)..]);
    let peak = heat.as_ref().and_then(|heat| {
        heat.bands
            .iter()
            .max_by(|a, b| a.volume().total_cmp(&b.volume()))
    });
    let heat_bias = peak.map(|band| {
        if last.close > band.high {
            Up
        } else if last.close < band.low {
            Down
        } else {
            Neutral
        }
    });
    let signals = [
        ("K 线结构", structure),
        ("量价配合", volume_bias),
        ("威科夫", wy_bias),
        ("EMA", ema_bias),
        ("RSI", Some(momentum)),
        ("RSI 背离", divergence),
        ("成交密集区", heat_bias),
    ];
    let up = signals
        .iter()
        .filter(|(_, signal)| *signal == Some(Up))
        .count();
    let down = signals
        .iter()
        .filter(|(_, signal)| *signal == Some(Down))
        .count();
    let direction = |bias, agrees, opposed| {
        agrees >= 3
            && agrees > opposed + 1
            && [wy_bias, divergence]
                .into_iter()
                .all(|signal| signal != Some(if bias == Up { Down } else { Up }))
    };
    let conclusion = if direction(Up, up, down) {
        Up
    } else if direction(Down, down, up) {
        Down
    } else {
        Neutral
    };
    let price = |value: Option<f64>| value.map_or_else(|| "—".into(), chart::price);
    let divergence_text = match (diverges(&highs, true), diverges(&lows, false), divergence) {
        (Some(true), Some(true), _) => "顶、底背离同时出现，方向待确认",
        (_, _, Some(Up)) => "底背离候选，价格创新低时 RSI 抬升",
        (_, _, Some(Down)) => "顶背离候选，价格创新高时 RSI 回落",
        (_, _, Some(Neutral)) => "近端已确认摆动点无明显 RSI 背离",
        _ => "已确认摆动点不足，暂无法比较背离",
    };
    let mut facts = vec![
        format!(
            "趋势总览 · {}    偏多 {up} 项 / 偏空 {down} 项",
            conclusion.label()
        ),
        format!("威科夫 · {}，{}", wy.phase, wy.evidence),
        format!(
            "结构与成交量 · {} · 收盘量比 {}",
            match structure {
                Some(Up) => "高低点抬升",
                Some(Down) => "高低点下移",
                Some(Neutral) => "高低点方向分化",
                _ => "摆动点不足",
            },
            relative.map_or_else(|| "—".into(), |v| format!("{v:.2}×"))
        ),
        format!(
            "前高 {} · 前低 {} · 支撑 {} · 压力 {}",
            price(highs.first().map(|point| point.1)),
            price(lows.first().map(|point| -point.1)),
            price(levels.0),
            price(levels.1)
        ),
        format!("RSI(14) {rsi_value:.1} · {divergence_text}"),
    ];
    if let (Some(peak), Some(heat)) = (peak, &heat) {
        facts.push(format!(
            "成交密集区 {}–{}，约占 {:.0}% 成交量",
            chart::price(peak.low),
            chart::price(peak.high),
            100.0 * peak.volume() / heat.total
        ));
        let totals = heat
            .bands
            .iter()
            .fold((0.0, 0.0, 0.0), |(buy, sell, flat), band| {
                (buy + band.buy, sell + band.sell, flat + band.flat)
            });
        facts.push(format!(
            "{} · {} {:.1}% / {} {:.1}% / 平盘 {:.1}%",
            if heat.exact_side {
                "主动成交量"
            } else {
                "按 K 线涨跌归类"
            },
            if heat.exact_side {
                "主动买入"
            } else {
                "上涨 K 线"
            },
            100.0 * totals.0 / heat.total,
            if heat.exact_side {
                "主动卖出"
            } else {
                "下跌 K 线"
            },
            100.0 * totals.1 / heat.total,
            100.0 * totals.2 / heat.total,
        ));
    }
    Some(Synthesis {
        facts,
        signals,
        heat,
    })
}

fn volume_bands(bars: &[Candle]) -> Option<VolumeHeat> {
    const BINS: usize = 8;
    let total = bars
        .iter()
        .map(|bar| bar.volume)
        .sum::<Option<f64>>()
        .filter(|v| v.is_finite() && *v > 0.0)?;
    let min = bars.iter().map(|bar| bar.low).fold(f64::INFINITY, f64::min);
    let max = bars
        .iter()
        .map(|bar| bar.high)
        .fold(f64::NEG_INFINITY, f64::max);
    let width = (max - min) / BINS as f64;
    if width <= 0.0 {
        return None;
    }
    // Keep the methodology consistent across every price band in one chart.
    let exact_side = bars
        .iter()
        .all(|bar| bar.volume == Some(0.0) || bar.taker_buy_volume.is_some());
    let mut volume = [[0.0; 3]; BINS];
    for bar in bars {
        let index = (((bar.close - min) / width) as usize).min(BINS - 1);
        let total = bar.volume.unwrap_or_default();
        if exact_side {
            let buy = bar.taker_buy_volume.unwrap_or_default();
            volume[index][0] += buy;
            volume[index][1] += total - buy;
        } else if bar.close > bar.open {
            volume[index][0] += total;
        } else if bar.close < bar.open {
            volume[index][1] += total;
        } else {
            volume[index][2] += total;
        }
    }
    let bands = volume
        .into_iter()
        .enumerate()
        .rev()
        .map(|(i, [buy, sell, flat])| VolumeBand {
            low: min + i as f64 * width,
            high: min + (i + 1) as f64 * width,
            buy,
            sell,
            flat,
        })
        .collect();
    Some(VolumeHeat {
        bands,
        exact_side,
        total,
    })
}

fn rsi(candles: &[Candle]) -> Option<f64> {
    let mut moves = candles.windows(2).map(|pair| pair[1].close - pair[0].close);
    let (mut gain, mut loss) = (0.0, 0.0);
    for _ in 0..14 {
        let change = moves.next()?;
        gain += change.max(0.0) / 14.0;
        loss += (-change).max(0.0) / 14.0;
    }
    for change in moves {
        gain = (13.0 * gain + change.max(0.0)) / 14.0;
        loss = (13.0 * loss + (-change).max(0.0)) / 14.0;
    }
    Some(if gain == 0.0 && loss == 0.0 {
        50.0
    } else {
        100.0 * gain / (gain + loss)
    })
}

fn atr(candles: &[Candle]) -> Option<f64> {
    let mut ranges = candles.windows(2).map(|pair| {
        let previous = pair[0].close;
        let bar = pair[1];
        bar.high.max(previous) - bar.low.min(previous)
    });
    let mut value = 0.0;
    for _ in 0..14 {
        value += ranges.next()? / 14.0;
    }
    for range in ranges {
        value = (13.0 * value + range) / 14.0;
    }
    Some(value)
}

const OPENAI_URL: &str = "https://api.openai.com/v1/responses";

fn openai_agent() -> ureq::Agent {
    let builder = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        .redirects(0)
        .https_only(true);
    let proxy = ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"]
        .into_iter()
        .find_map(|key| {
            std::env::var(key)
                .ok()
                .and_then(|url| ureq::Proxy::new(&url).ok())
        });
    #[cfg(windows)]
    let proxy = proxy.or_else(windows_openai_proxy);
    match proxy {
        Some(proxy) => builder.proxy(proxy).build(),
        None => builder.build(),
    }
}

#[cfg(windows)]
fn windows_openai_proxy() -> Option<ureq::Proxy> {
    use windows_sys::Win32::{
        Foundation::GlobalFree,
        Networking::WinHttp::{
            WinHttpGetIEProxyConfigForCurrentUser, WINHTTP_CURRENT_USER_IE_PROXY_CONFIG,
        },
    };

    fn read_wide(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        // WinHTTP returns a null-terminated UTF-16 string valid until GlobalFree.
        unsafe {
            let length = (0..).take_while(|&offset| *ptr.add(offset) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(ptr, length))
        }
    }

    let mut config: WINHTTP_CURRENT_USER_IE_PROXY_CONFIG = unsafe { std::mem::zeroed() };
    let success = unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut config) } != 0;
    let server = read_wide(config.lpszProxy);
    let bypass = read_wide(config.lpszProxyBypass);
    for ptr in [
        config.lpszProxy,
        config.lpszProxyBypass,
        config.lpszAutoConfigUrl,
    ] {
        if !ptr.is_null() {
            unsafe { GlobalFree(ptr.cast()) };
        }
    }
    const HOST: &str = "api.openai.com";
    let bypasses_host = bypass
        .split(|c: char| c == ';' || c.is_whitespace())
        .any(|entry| {
            let entry = entry.to_ascii_lowercase();
            let hostname = entry.strip_prefix("https://").unwrap_or(&entry);
            let hostname = hostname.strip_suffix(":443").unwrap_or(hostname);
            hostname == HOST
                || hostname == "*"
                || hostname
                    .strip_prefix('*')
                    .is_some_and(|suffix| HOST.ends_with(suffix))
        });
    if !success || bypasses_host {
        return None;
    }
    let address = server
        .split(';')
        .map(str::trim)
        .find_map(|entry| {
            entry
                .split_once('=')
                .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("https"))
                .map(|(_, value)| value.trim())
        })
        .or_else(|| (!server.contains('=')).then_some(server.trim()))?;
    if address.is_empty() {
        return None;
    }
    if address.contains("://") {
        ureq::Proxy::new(address).ok()
    } else {
        ureq::Proxy::new(&format!("http://{address}")).ok()
    }
}

pub fn analyze(
    key: &str,
    label: &str,
    method: Method,
    facts: &[String],
    candles: &[Candle],
) -> Result<String, &'static str> {
    let recent: Vec<_> = candles[candles.len().saturating_sub(48)..]
        .iter()
        .map(|bar| json!([bar.stamp, bar.open, bar.high, bar.low, bar.close]))
        .collect();
    let input =
        json!({"snapshot":label,"method":method.label(),"local_facts":facts,"ohlc_ms":recent});
    let result = openai_agent().post(OPENAI_URL)
        .set("Authorization", &format!("Bearer {key}"))
        .send_json(json!({
            "model": "gpt-5-mini",
            "store": false,
            "reasoning": {"effort":"minimal"},
            "max_output_tokens": 1100,
            "instructions": "你负责解读公开现货行情。用简体中文纯文本，简短说明现有数据支持的观察、相反情景和需要进一步确认的条件。不要编造数据、新闻或实时价格，不给下单指令或确定性预测。OHLC 只有已结束的K线，每行为UTC毫秒时间戳、开、高、低、收。仅使用提供的资料。",
            "input": input.to_string()
        }));
    match result {
        Ok(response) => response
            .into_json::<Value>()
            .ok()
            .and_then(|value| response_text(&value))
            .ok_or("AI 未返回可显示的解读。"),
        Err(ureq::Error::Status(401, _)) => Err("API 密钥无效或已失效。"),
        Err(ureq::Error::Status(403, _)) => Err("OpenAI 拒绝访问，请检查项目或地区权限。"),
        Err(ureq::Error::Status(429, response)) => {
            let quota = response
                .into_json::<Value>()
                .ok()
                .is_some_and(|value| value["error"]["code"] == "insufficient_quota");
            Err(if quota {
                "OpenAI API 额度不足，请检查 API 账单。"
            } else {
                "OpenAI 请求过于频繁，请稍后重试。"
            })
        }
        Err(ureq::Error::Status(_, _)) => Err("AI 接口暂时无法完成请求。"),
        Err(_) => Err("暂时无法连接 OpenAI。"),
    }
}

fn response_text(value: &Value) -> Option<String> {
    let text = value["output"]
        .as_array()?
        .iter()
        .filter(|item| item["type"] == "message")
        .filter_map(|item| item["content"].as_array())
        .flatten()
        .filter(|part| part["type"] == "output_text")
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    (!text.trim().is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthesis_reports_volume_bands_and_preserves_missing_data() {
        let mut bars: Vec<_> = (0..30)
            .map(|i| Candle {
                stamp: i,
                open: 100.0 + i as f64,
                high: 102.0 + i as f64,
                low: 99.0 + i as f64,
                close: 101.0 + i as f64,
                volume: Some(10.0),
                taker_buy_volume: None,
            })
            .collect();
        let summary = synthesis(&bars, [None; 4], (Some(105.0), None)).unwrap();
        assert!(summary
            .facts
            .iter()
            .any(|line| line.contains("支撑 105.00")));
        let heat = summary.heat.unwrap();
        assert_eq!(heat.bands.len(), 8);
        assert!(!heat.exact_side);
        assert_eq!(heat.bands.iter().map(|band| band.buy).sum::<f64>(), 300.0);
        for bar in &mut bars {
            bar.taker_buy_volume = Some(4.0);
        }
        let heat = synthesis(&bars, [None; 4], (None, None))
            .unwrap()
            .heat
            .unwrap();
        assert!(heat.exact_side);
        assert_eq!(heat.bands.iter().map(|band| band.buy).sum::<f64>(), 120.0);
        assert_eq!(heat.bands.iter().map(|band| band.sell).sum::<f64>(), 180.0);
        bars[0].taker_buy_volume = None;
        bars[0].open = bars[0].close;
        bars[1].open = bars[1].high;
        let heat = synthesis(&bars, [None; 4], (None, None))
            .unwrap()
            .heat
            .unwrap();
        assert!(!heat.exact_side);
        assert_eq!(heat.bands.iter().map(|band| band.flat).sum::<f64>(), 10.0);
        assert_eq!(heat.bands.iter().map(|band| band.sell).sum::<f64>(), 10.0);
        bars.last_mut().unwrap().volume = None;
        let summary = synthesis(&bars, [None; 4], (None, None)).unwrap();
        assert!(summary.heat.is_none());
        assert_eq!(summary.signals[1].1, None);
        assert_eq!(summary.signals[2].1, None);
    }

    #[test]
    #[ignore = "requires network access to OpenAI"]
    fn official_endpoint_is_reachable_without_a_key() {
        let reply = openai_agent().post(OPENAI_URL).send_json(json!({}));
        assert!(
            matches!(reply, Err(ureq::Error::Status(401, _))),
            "expected an authentication response from OpenAI"
        );
    }

    #[test]
    fn flat_trend_and_api_response() {
        let bar = Candle {
            stamp: 0,
            open: 10.0,
            high: 11.0,
            low: 9.0,
            close: 10.0,
            volume: None,
            taker_buy_volume: None,
        };
        assert_eq!(rsi(&[bar; 15]), Some(50.0));
        assert!((atr(&[bar; 15]).unwrap() - 2.0).abs() < 1e-10);
        assert!(rsi(&[bar; 14]).is_none());
        assert_eq!(response_text(&json!({"output":[{"type":"reasoning"},{"type":"message","content":[{"type":"output_text","text":"走势"}]}]})).as_deref(), Some("走势"));
    }
}
