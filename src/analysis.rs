use crate::{chart, market::Candle, patterns};
use serde_json::{json, Value};
use std::{sync::mpsc, time::Duration};

#[derive(Clone, Copy, Default, Eq, PartialEq)]
pub enum Method {
    #[default]
    Patterns,
    Overview,
    Trend,
    Levels,
    Momentum,
    Volatility,
}

impl Method {
    pub const ALL: [Self; 6] = [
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
        };
        assert_eq!(rsi(&[bar; 15]), Some(50.0));
        assert!((atr(&[bar; 15]).unwrap() - 2.0).abs() < 1e-10);
        assert!(rsi(&[bar; 14]).is_none());
        assert_eq!(response_text(&json!({"output":[{"type":"reasoning"},{"type":"message","content":[{"type":"output_text","text":"走势"}]}]})).as_deref(), Some("走势"));
    }
}
