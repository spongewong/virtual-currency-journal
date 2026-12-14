use chrono::Utc;
use serde_json::Value;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NewsSentiment {
    Bullish,
    Bearish,
    Neutral,
}

impl NewsSentiment {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bullish => "利好",
            Self::Bearish => "利空",
            Self::Neutral => "中性",
        }
    }
}

#[derive(Clone, Debug)]
pub struct NewsItem {
    pub source: String,
    pub title: String,
    pub published_ms: i64,
    pub sentiment: NewsSentiment,
    pub high_impact: bool,
    pub matched_asset: bool,
}

#[derive(Clone, Debug, Default)]
pub struct LiquidationSummary {
    pub source: String,
    pub long_liq_usd_1h: f64,
    pub short_liq_usd_1h: f64,
    pub long_liq_usd_4h: f64,
    pub short_liq_usd_4h: f64,
    pub long_spike: bool,
    pub short_spike: bool,
}

impl LiquidationSummary {
    pub fn sc_hint(&self) -> Option<String> {
        if self.long_spike {
            Some(format!(
                "⚡ 1H 多头爆仓尖峰 ${:.0}k（空头 ${:.0}k）· 强化威科夫 SC 恐慌抛售/向下扫损确认",
                self.long_liq_usd_1h / 1_000.0,
                self.short_liq_usd_1h / 1_000.0
            ))
        } else if self.short_spike {
            Some(format!(
                "⚡ 1H 空头轧空尖峰 ${:.0}k（多头 ${:.0}k）· 警惕冲高回落或加速突破延续",
                self.short_liq_usd_1h / 1_000.0,
                self.long_liq_usd_1h / 1_000.0
            ))
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct IntelSnapshot {
    pub asset: String,
    pub updated_ms: i64,
    pub liquidations: Option<LiquidationSummary>,
    pub items: Vec<NewsItem>,
    pub minefield_warning: Option<String>,
}

impl IntelSnapshot {
    pub fn fact_lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(ref liq) = self.liquidations {
            let tag = if liq.long_spike {
                "【多头连环爆仓尖峰·支持SC恐慌确认】"
            } else if liq.short_spike {
                "【空头连环轧空尖峰】"
            } else {
                "常态"
            };
            out.push(format!(
                "合约爆仓({}): 1H 多爆 ${:.1}k / 空爆 ${:.1}k · 4H 多爆 ${:.1}k / 空爆 ${:.1}k · {tag}",
                liq.source,
                liq.long_liq_usd_1h / 1_000.0,
                liq.short_liq_usd_1h / 1_000.0,
                liq.long_liq_usd_4h / 1_000.0,
                liq.short_liq_usd_4h / 1_000.0,
            ));
        }
        if let Some(ref warn) = self.minefield_warning {
            out.push(format!("消息面雷区警告: {warn}"));
        }
        for item in self.items.iter().take(4) {
            let imp = if item.high_impact { "[高影响]" } else { "" };
            out.push(format!(
                "币圈快讯({}·{}{imp}): {}",
                item.source,
                item.sentiment.label(),
                item.title
            ));
        }
        out
    }
}

fn intel_agent() -> ureq::Agent {
    let builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(6))
        .timeout_read(Duration::from_secs(8))
        .timeout(Duration::from_secs(10));
    match crate::market::system_proxy() {
        Some(proxy) => builder.proxy(proxy).build(),
        None => builder.build(),
    }
}

fn get_json(agent: &ureq::Agent, url: &str) -> Option<Value> {
    agent
        .get(url)
        .set("User-Agent", "VirtualDiary/2.22")
        .call()
        .ok()?
        .into_json::<Value>()
        .ok()
}

pub fn classify_headline(title: &str, asset: &str) -> (NewsSentiment, bool, bool) {
    let low = title.to_ascii_lowercase();
    let asset_low = asset.to_ascii_lowercase();
    let matched_asset = !asset_low.is_empty()
        && (low.contains(&asset_low)
            || (asset_low == "btc" && (low.contains("bitcoin") || title.contains("比特币")))
            || (asset_low == "eth" && (low.contains("ethereum") || title.contains("以太坊")))
            || (asset_low == "sol" && low.contains("solana")));

    const HIGH_IMPACT: [&str; 26] = [
        "sec ",
        "sec'",
        "cpi",
        "fomc",
        "fed ",
        "federal reserve",
        "etf",
        "hack",
        "exploit",
        "delist",
        "suspend",
        "maintenance",
        "upgrade",
        "bankrupt",
        "lawsuit",
        "tariff",
        "liquidation",
        "rate cut",
        "rate hike",
        "美联储",
        "加息",
        "降息",
        "下架",
        "维护",
        "暂停",
        "黑客",
    ];
    const BEARISH: [&str; 22] = [
        "hack",
        "exploit",
        "delist",
        "suspend",
        "lawsuit",
        "sue",
        "ban",
        "crash",
        "plunge",
        "dump",
        "outflow",
        "liquidation",
        "bankrupt",
        "tariff",
        "rate hike",
        "maintenance",
        "下架",
        "暂停",
        "暴跌",
        "黑客",
        "爆仓",
        "监管",
    ];
    const BULLISH: [&str; 16] = [
        "approve",
        "etf inflow",
        "inflow",
        "rally",
        "surge",
        "breakout",
        "rate cut",
        "partnership",
        "listing",
        "adoption",
        "buyback",
        "burn",
        "获批",
        "降息",
        "上线",
        "增持",
    ];

    let high_impact = HIGH_IMPACT.iter().any(|k| low.contains(k) || title.contains(k));
    let bear_hits = BEARISH.iter().filter(|k| low.contains(*k) || title.contains(*k)).count();
    let bull_hits = BULLISH.iter().filter(|k| low.contains(*k) || title.contains(*k)).count();
    let sentiment = if bear_hits > bull_hits {
        NewsSentiment::Bearish
    } else if bull_hits > bear_hits {
        NewsSentiment::Bullish
    } else {
        NewsSentiment::Neutral
    };
    (sentiment, high_impact, matched_asset)
}

/// Summarizes Gate Futures public liquidation orders (`order_size` > 0 = short liq buy-to-cover,
/// `order_size` < 0 = long liq sell-to-close) into 1H/4H buckets and spike flags.
pub fn parse_gate_liquidations(
    rows: &[Value],
    contract_multiplier: f64,
    asset: &str,
    now_ms: i64,
) -> Option<LiquidationSummary> {
    if rows.is_empty() {
        return None;
    }
    let mult = if contract_multiplier.is_finite() && contract_multiplier > 0.0 {
        contract_multiplier
    } else {
        1.0
    };
    let cutoff_1h = now_ms - 3_600_000;
    let cutoff_4h = now_ms - 14_400_000;
    let mut l1 = 0.0_f64;
    let mut s1 = 0.0_f64;
    let mut l4 = 0.0_f64;
    let mut s4 = 0.0_f64;

    for row in rows {
        let raw_time = row["time"].as_i64().unwrap_or(0);
        let ts_ms = if raw_time > 10_000_000_000 {
            raw_time
        } else {
            raw_time * 1_000
        };
        if ts_ms < cutoff_4h {
            continue;
        }
        let size = row["size"]
            .as_f64()
            .or_else(|| row["order_size"].as_f64())
            .or_else(|| row["size"].as_str().and_then(|s| s.parse::<f64>().ok()))
            .unwrap_or(0.0);
        let price = row["fill_price"]
            .as_str()
            .and_then(|s| s.parse::<f64>().ok())
            .or_else(|| row["order_price"].as_str().and_then(|s| s.parse::<f64>().ok()))
            .or_else(|| row["fill_price"].as_f64())
            .unwrap_or(0.0);
        if !(size.is_finite() && price.is_finite() && price > 0.0 && size.abs() > 0.0) {
            continue;
        }
        let usd = size.abs() * mult * price;
        // Gate convention: negative size = long liquidation (forced sell), positive = short liquidation (forced buy).
        let is_long_liq = size < 0.0;
        if is_long_liq {
            l4 += usd;
            if ts_ms >= cutoff_1h {
                l1 += usd;
            }
        } else {
            s4 += usd;
            if ts_ms >= cutoff_1h {
                s1 += usd;
            }
        }
    }

    let spike_floor = match asset {
        "BTC" | "ETH" => 150_000.0,
        "SOL" | "BNB" | "XRP" | "DOGE" => 40_000.0,
        _ => 12_000.0,
    };
    let long_spike = l1 >= spike_floor && l1 >= s1 * 1.8 && (l4 <= 0.0 || l1 >= l4 * 0.45);
    let short_spike = s1 >= spike_floor && s1 >= l1 * 1.8 && (s4 <= 0.0 || s1 >= s4 * 0.45);

    Some(LiquidationSummary {
        source: "Gate".into(),
        long_liq_usd_1h: l1,
        short_liq_usd_1h: s1,
        long_liq_usd_4h: l4,
        short_liq_usd_4h: s4,
        long_spike,
        short_spike,
    })
}

fn fetch_gate_liquidations(agent: &ureq::Agent, asset: &str, now_ms: i64) -> Option<LiquidationSummary> {
    if asset.is_empty() || asset == "USDT" {
        return None;
    }
    let contract = format!("{asset}_USDT");
    let mult = get_json(
        agent,
        &format!("https://api.gateio.ws/api/v4/futures/usdt/contracts/{contract}"),
    )
    .and_then(|v| {
        v["quanto_multiplier"]
            .as_str()
            .and_then(|s| s.parse::<f64>().ok())
            .or_else(|| v["quanto_multiplier"].as_f64())
    })
    .unwrap_or(1.0);
    let rows = get_json(
        agent,
        &format!("https://api.gateio.ws/api/v4/futures/usdt/liq_orders?contract={contract}&limit=50"),
    )?
    .as_array()?
    .clone();
    parse_gate_liquidations(&rows, mult, asset, now_ms)
}

fn fetch_okx_system_notices(agent: &ureq::Agent, asset: &str, now_ms: i64) -> Vec<NewsItem> {
    let mut items = Vec::new();
    let Some(val) = get_json(agent, "https://www.okx.com/api/v5/system/status") else {
        return items;
    };
    let Some(rows) = val["data"].as_array() else {
        return items;
    };
    for row in rows.iter().take(4) {
        let state = row["state"].as_str().unwrap_or("");
        if state == "completed" || state == "canceled" {
            continue;
        }
        let title = row["title"].as_str().unwrap_or("").trim();
        if title.is_empty() {
            continue;
        }
        let begin = row["begin"]
            .as_str()
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(now_ms);
        let (_, _, matched) = classify_headline(title, asset);
        items.push(NewsItem {
            source: "OKX公告".into(),
            title: format!("[{state}] {title}"),
            published_ms: begin,
            sentiment: NewsSentiment::Bearish,
            high_impact: true,
            matched_asset: matched,
        });
    }
    items
}

fn fetch_cryptocompare_news(agent: &ureq::Agent, asset: &str, now_ms: i64) -> Vec<NewsItem> {
    let mut items = Vec::new();
    let url = if asset.is_empty() || asset == "USDT" {
        "https://min-api.cryptocompare.com/data/v2/news/?lang=EN".to_owned()
    } else {
        format!("https://min-api.cryptocompare.com/data/v2/news/?lang=EN&categories={asset},BTC,Regulation,Market")
    };
    let Some(val) = get_json(agent, &url) else {
        return items;
    };
    let Some(rows) = val["Data"].as_array() else {
        return items;
    };
    let cutoff = now_ms - 86_400_000;
    for row in rows.iter().take(16) {
        let title = row["title"].as_str().unwrap_or("").trim();
        if title.is_empty() {
            continue;
        }
        let pub_ms = row["published_on"].as_i64().unwrap_or(0) * 1_000;
        if pub_ms > 0 && pub_ms < cutoff {
            continue;
        }
        let src = row["source_info"]["name"]
            .as_str()
            .or_else(|| row["source"].as_str())
            .unwrap_or("快讯")
            .to_owned();
        let (sentiment, high_impact, matched_asset) = classify_headline(title, asset);
        items.push(NewsItem {
            source: src,
            title: title.to_owned(),
            published_ms: if pub_ms > 0 { pub_ms } else { now_ms },
            sentiment,
            high_impact,
            matched_asset,
        });
    }
    items
}

pub fn fetch_intel(asset: &str) -> IntelSnapshot {
    let now_ms = Utc::now().timestamp_millis();
    let agent = intel_agent();
    let liquidations = fetch_gate_liquidations(&agent, asset, now_ms);

    let mut items = fetch_okx_system_notices(&agent, asset, now_ms);
    items.extend(fetch_cryptocompare_news(&agent, asset, now_ms));

    // Deduplicate by lowercase title prefix & rank high-impact / asset-matched items first.
    let mut seen = std::collections::HashSet::new();
    items.retain(|it| {
        let key: String = it.title.to_ascii_lowercase().chars().take(48).collect();
        seen.insert(key)
    });
    items.sort_by(|a, b| {
        (b.high_impact, b.matched_asset, b.published_ms)
            .cmp(&(a.high_impact, a.matched_asset, a.published_ms))
    });
    items.truncate(8);

    let minefield_warning = items
        .iter()
        .find(|it| it.high_impact && (it.sentiment == NewsSentiment::Bearish || it.source == "OKX公告"))
        .map(|it| format!("{} · {}", it.source, it.title));

    IntelSnapshot {
        asset: asset.to_owned(),
        updated_ms: now_ms,
        liquidations,
        items,
        minefield_warning,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn classifies_headlines_and_detects_liquidation_spikes() {
        let (sent, high, matched) =
            classify_headline("SEC delays BTC ETF decision amid sudden hack alert", "BTC");
        assert_eq!(sent, NewsSentiment::Bearish);
        assert!(high);
        assert!(matched);

        let (sent2, high2, _) = classify_headline("Fed rate cut sparks crypto ETF inflow rally", "ETH");
        assert_eq!(sent2, NewsSentiment::Bullish);
        assert!(high2);

        let now = 1_700_000_000_000_i64;
        let rows = vec![
            json!({"time": (now - 600_000) / 1000, "size": -2500, "fill_price": "95000"}),
            json!({"time": (now - 900_000) / 1000, "size": 200, "fill_price": "95000"}),
        ];
        // quanto_multiplier = 0.0001 BTC/contract => 2500 * 0.0001 * 95000 = $23,750 (for altcoin floor $12k -> spike!)
        let summary = parse_gate_liquidations(&rows, 0.0001, "WLD", now).unwrap();
        assert!(summary.long_spike);
        assert!(!summary.short_spike);
        assert!(summary.sc_hint().is_some());
    }
}
