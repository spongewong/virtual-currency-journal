use crate::model::EXCHANGES;
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use virtual_diary::exchange::{market_json, ExchangeKind, MarketKind, MISSING_INSTRUMENT};

#[derive(Clone, Debug)]
pub struct Quote {
    pub price: f64,
    pub change: f64,
    pub high: f64,
    pub low: f64,
    pub stamp: i64,
    pub received: Instant,
}

#[derive(Clone, Debug, Default)]
pub struct DerivativesSnapshot {
    pub source: String,
    pub funding_rate: f64,
    pub recent_rates: Vec<f64>,
    pub open_interest_usd: Option<f64>,
    /// Top-20 spot order book depth imbalance `(bid_usd - ask_usd) / (bid_usd + ask_usd)` in `[-1.0, 1.0]`.
    pub orderbook_imbalance: Option<f64>,
    /// Top-trader / whale long-short position ratio (e.g. `1.45` = 1.45x long vs short).
    pub top_ls_ratio: Option<f64>,
    /// Global account long-short ratio.
    pub global_ls_ratio: Option<f64>,
    pub updated_stamp: i64,
}

#[derive(Clone, Debug)]
pub struct ScanSnapshot {
    pub asset: String,
    pub period: Period,
    pub price: f64,
    pub checklist: crate::resonance::OpportunityChecklist,
    pub opportunity: Option<crate::resonance::EntryOpportunity>,
    pub pillars_aligned: [bool; 3],
    pub had_prz: bool,
    pub recent_bars: Vec<Candle>,
    pub updated_stamp: i64,
}

type Quotes = HashMap<String, Quote>;

#[derive(Clone, Default)]
pub struct Selection {
    pub preferred: String,
    pub actual: String,
    pub assets: Vec<String>,
    pub chart_asset: String,
    pub live_chart: Option<(ExchangeKind, MarketKind)>,
    pub chart_proxy: Option<String>,
    pub chart_revision: u64,
    pub chart_period: Period,
}

impl Selection {
    pub fn chart_exchange(&self) -> &str {
        match self.live_chart {
            Some((ExchangeKind::Gate, _)) => "Gate",
            Some((exchange, _)) => exchange.label(),
            None if self.actual.is_empty() => &self.preferred,
            None => &self.actual,
        }
    }

    pub fn accepts_chart(&self, asset: &str, requested: &str, revision: u64) -> bool {
        self.chart_revision == revision
            && self.chart_asset == asset
            && self.chart_exchange() == requested
    }

    pub fn set_chart_route(
        &mut self,
        live: Option<(ExchangeKind, MarketKind)>,
        proxy: Option<String>,
    ) -> bool {
        let changed = self.live_chart != live;
        if changed || self.chart_proxy != proxy {
            self.live_chart = live;
            self.chart_proxy = proxy;
            self.chart_revision += 1;
        }
        changed
    }
}

pub enum Event {
    Quotes {
        preferred: String,
        actual: String,
        quotes: Quotes,
    },
    Error(String),
    Supplement(Quotes),
    Rate(Option<f64>),
    Fear(Option<(u8, String, i64)>),
    Wyckoff {
        asset: String,
        index: usize,
        period: Period,
        source: String,
        bars: Vec<Candle>,
        reading: crate::wyckoff::Reading,
    },
    Chart {
        revision: u64,
        missing: bool,
        requested: String,
        error: Option<String>,
        source: String,
        asset: String,
        candles: Vec<Candle>,
    },
    Derivatives {
        asset: String,
        snapshot: DerivativesSnapshot,
    },
    Intel(crate::intel::IntelSnapshot),
    Scan(ScanSnapshot),
}

const BINANCE: [&str; 2] = [
    "https://data-api.binance.vision",
    "https://data-api.binance.com",
];
const OKX: [&str; 2] = [
    "https://openapi.okx.com/api/v5",
    "https://www.okx.com/api/v5",
];
const GATE: &str = "https://api.gateio.ws/api/v4";

const DAY_MS: i64 = 86_400_000;
const HISTORY_LIMIT: usize = 1000;
const RECENT_LIMIT: usize = 16;
const CHART_REFRESH: Duration = Duration::from_secs(1);

#[inline]
fn lock_mut<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(any(target_os = "macos", test))]
fn parse_macos_scutil_proxy(output: &str) -> Option<String> {
    let mut http_enable = false;
    let mut https_enable = false;
    let mut http_host = String::new();
    let mut http_port = String::new();
    let mut https_host = String::new();
    let mut https_port = String::new();
    for line in output.lines() {
        let Some((key, val)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let val = val.trim();
        match key {
            "HTTPEnable" => http_enable = val == "1",
            "HTTPSEnable" => https_enable = val == "1",
            "HTTPProxy" => http_host = val.to_owned(),
            "HTTPPort" => http_port = val.to_owned(),
            "HTTPSProxy" => https_host = val.to_owned(),
            "HTTPSPort" => https_port = val.to_owned(),
            _ => {}
        }
    }
    if https_enable && !https_host.is_empty() && !https_port.is_empty() {
        Some(format!("http://{https_host}:{https_port}"))
    } else if http_enable && !http_host.is_empty() && !http_port.is_empty() {
        Some(format!("http://{http_host}:{http_port}"))
    } else {
        None
    }
}

/// Detects an HTTP/HTTPS proxy URL string from environment variables or OS system proxy settings
/// (Windows WinHTTP/IE settings & macOS `/usr/sbin/scutil`).
/// Uses absolute `/usr/sbin/scutil` on macOS so `.app` bundles launched from Finder (without
/// `/usr/sbin` in PATH) always detect the system proxy reliably.
pub fn system_proxy_url() -> Option<String> {
    let from_env = [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ]
    .into_iter()
    .find_map(|key| {
        let val = std::env::var(key).ok()?;
        let trimmed = val.trim();
        if trimmed.is_empty() {
            return None;
        }
        let candidate = if trimmed.contains("://") {
            trimmed.to_owned()
        } else {
            format!("http://{trimmed}")
        };
        if candidate.to_ascii_lowercase().starts_with("socks") {
            return None;
        }
        ureq::Proxy::new(&candidate).ok()?;
        Some(candidate)
    });
    if from_env.is_some() {
        return from_env;
    }
    #[cfg(windows)]
    {
        if let Some(url) = windows_system_proxy_url() {
            if ureq::Proxy::new(&url).is_ok() {
                return Some(url);
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        for bin in ["/usr/sbin/scutil", "scutil"] {
            let Ok(output) = std::process::Command::new(bin).arg("--proxy").output() else {
                continue;
            };
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout);
                if let Some(url) = parse_macos_scutil_proxy(&text) {
                    if ureq::Proxy::new(&url).is_ok() {
                        return Some(url);
                    }
                }
            }
            break;
        }
    }
    None
}

#[cfg(any(windows, test))]
fn parse_windows_proxy_server(server: &str) -> Option<String> {
    let server = server.trim().trim_matches('"');
    if server.is_empty() {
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
        .or_else(|| {
            server.split(';').map(str::trim).find_map(|entry| {
                entry
                    .split_once('=')
                    .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("http"))
                    .map(|(_, value)| value.trim())
            })
        })
        .or_else(|| (!server.contains('=')).then_some(server))?;
    let address = address.trim().trim_matches('"');
    if address.is_empty() {
        return None;
    }
    let url = if address.contains("://") {
        address.to_owned()
    } else {
        format!("http://{address}")
    };
    if url.to_ascii_lowercase().starts_with("socks") {
        return None;
    }
    Some(url)
}

#[cfg(windows)]
fn windows_system_proxy_url() -> Option<String> {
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
        unsafe {
            let length = (0..).take_while(|&offset| *ptr.add(offset) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(ptr, length))
        }
    }

    let mut config: WINHTTP_CURRENT_USER_IE_PROXY_CONFIG = unsafe { std::mem::zeroed() };
    let success = unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut config) } != 0;
    let server = read_wide(config.lpszProxy);
    for ptr in [
        config.lpszProxy,
        config.lpszProxyBypass,
        config.lpszAutoConfigUrl,
    ] {
        if !ptr.is_null() {
            unsafe { GlobalFree(ptr.cast()) };
        }
    }
    if !success {
        return None;
    }
    parse_windows_proxy_server(&server)
}

/// On macOS, detects whether ONLY a SOCKS proxy is configured (without HTTP/HTTPS proxy)
/// so the UI and error messages can give a crystal-clear actionable hint.
pub fn socks_only_proxy_detected() -> Option<String> {
    if system_proxy_url().is_some() {
        return None;
    }
    #[cfg(target_os = "macos")]
    {
        for bin in ["/usr/sbin/scutil", "scutil"] {
            let Ok(output) = std::process::Command::new(bin).arg("--proxy").output() else {
                continue;
            };
            if output.status.success() {
                let text = String::from_utf8_lossy(&output.stdout);
                return parse_macos_scutil_socks(&text);
            }
            break;
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn parse_macos_scutil_socks(output: &str) -> Option<String> {
    let mut socks_enable = false;
    let mut host = String::new();
    let mut port = String::new();
    for line in output.lines() {
        let Some((key, val)) = line.split_once(':') else {
            continue;
        };
        match key.trim() {
            "SOCKSEnable" => socks_enable = val.trim() == "1",
            "SOCKSProxy" => host = val.trim().to_owned(),
            "SOCKSPort" => port = val.trim().to_owned(),
            _ => {}
        }
    }
    if socks_enable && !host.is_empty() && !port.is_empty() {
        Some(format!("socks5://{host}:{port}"))
    } else {
        None
    }
}

/// Detects an HTTP/HTTPS proxy from environment variables or macOS system proxy settings.
pub fn system_proxy() -> Option<ureq::Proxy> {
    let url = system_proxy_url()?;
    ureq::Proxy::new(&url).ok()
}

fn agent() -> ureq::Agent {
    let builder = ureq::AgentBuilder::new().timeout(Duration::from_secs(8));
    match system_proxy() {
        Some(proxy) => builder.proxy(proxy).build(),
        None => builder.build(),
    }
}

fn get(agent: &ureq::Agent, base: &str, params: &[(&str, &str)]) -> Option<Value> {
    let mut request = agent.get(base);
    for (name, value) in params {
        request = request.query(name, value);
    }
    request.call().ok()?.into_json().ok()
}

fn float(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse().ok())
        .filter(|v| v.is_finite())
}

fn symbol(asset: &str, separator: &str) -> String {
    let base = if asset == "USDT" { "USDC" } else { asset };
    format!("{base}{separator}USDT")
}

fn provider(agent: &ureq::Agent, market: &str, symbols: &[String]) -> Option<Vec<Value>> {
    match market {
        "OKX" => OKX.into_iter().find_map(|host| {
            let result = if symbols.len() == 1 {
                get(agent, &format!("{host}/market/ticker"), &[("instId", &symbols[0])])?
            } else {
                get(agent, &format!("{host}/market/tickers"), &[("instType", "SPOT")])?
            };
            (result["code"] == "0")
                .then(|| result["data"].as_array().cloned())
                .flatten()
        }),
        "Gate" => {
            let fetch_one = |sym: &str| {
                get(
                    agent,
                    &format!("{GATE}/spot/tickers"),
                    &[("currency_pair", sym)],
                )
                .and_then(|v| v.as_array().filter(|a| !a.is_empty()).cloned())
                .or_else(|| {
                    get(
                        agent,
                        &format!("{GATE}/futures/usdt/tickers"),
                        &[("contract", sym)],
                    )
                    .and_then(|v| v.as_array().filter(|a| !a.is_empty()).cloned())
                })
            };
            if symbols.len() == 1 {
                fetch_one(&symbols[0])
            } else if symbols.len() <= 8 {
                Some(thread::scope(|scope| {
                    let jobs: Vec<_> = symbols
                        .iter()
                        .map(|sym| scope.spawn(move || fetch_one(sym)))
                        .collect();
                    jobs.into_iter()
                        .filter_map(|j| j.join().ok().flatten())
                        .flatten()
                        .collect()
                }))
            } else {
                let mut rows = get(agent, &format!("{GATE}/spot/tickers"), &[])
                    .and_then(|v| v.as_array().cloned())
                    .unwrap_or_default();
                let spot_pairs: std::collections::HashSet<&str> = rows
                    .iter()
                    .filter_map(|r| r["currency_pair"].as_str())
                    .collect();
                let missing_any = symbols.iter().any(|s| !spot_pairs.contains(s.as_str()));
                if missing_any {
                    if let Some(fut_rows) = get(agent, &format!("{GATE}/futures/usdt/tickers"), &[])
                        .and_then(|v| v.as_array().cloned())
                    {
                        rows.extend(fut_rows);
                    }
                }
                (!rows.is_empty()).then_some(rows)
            }
        }
        _ => {
            let mut rows = Vec::new();
            for batch in symbols.chunks(20) {
                let params = serde_json::to_string(batch).ok()?;
                let response = BINANCE.into_iter().find_map(|host| {
                    get(
                        agent,
                        &format!("{host}/api/v3/ticker/24hr"),
                        &[("symbols", &params)],
                    )
                });
                if let Some(values) = response.and_then(|value| value.as_array().cloned()) {
                    rows.extend(values);
                } else if batch.len() > 1 {
                    rows.extend(thread::scope(|scope| {
                        let jobs: Vec<_> = batch
                            .iter()
                            .map(|item| {
                                scope.spawn(move || {
                                    get(
                                        agent,
                                        &format!("{}/api/v3/ticker/24hr", BINANCE[0]),
                                        &[("symbol", item)],
                                    )
                                })
                            })
                            .collect();
                        jobs.into_iter()
                            .filter_map(|j| j.join().ok().flatten())
                            .collect::<Vec<_>>()
                    }));
                }
            }
            Some(rows)
        }
    }
}

fn parse_row(row: &Value, market: &str, now: i64) -> Option<Quote> {
    let (price, change, high, low, stamp) = match market {
        "OKX" => {
            let price = float(&row["last"])?;
            let open = float(&row["open24h"]).filter(|v| *v > 0.0)?;
            (
                price,
                (price / open - 1.0) * 100.0,
                float(&row["high24h"])?,
                float(&row["low24h"])?,
                row["ts"].as_str()?.parse().ok()?,
            )
        }
        "Gate" => (
            float(&row["last"])?,
            float(&row["change_percentage"])?,
            float(&row["high_24h"])?,
            float(&row["low_24h"])?,
            now,
        ),
        _ => (
            float(&row["lastPrice"])?,
            float(&row["priceChangePercent"])?,
            float(&row["highPrice"])?,
            float(&row["lowPrice"])?,
            row["closeTime"].as_i64()?,
        ),
    };
    (price > 0.0 && high > 0.0 && low > 0.0 && now - stamp <= 60_000).then(|| Quote {
        price,
        change,
        high,
        low,
        stamp,
        received: Instant::now(),
    })
}

fn quotes(agent: &ureq::Agent, market: &str, assets: &[String], fx: Option<f64>) -> Quotes {
    let (name, separator) = match market {
        "OKX" => ("instId", "-"),
        "Gate" => ("currency_pair", "_"),
        _ => ("symbol", ""),
    };
    let mut symbols: Vec<_> = assets
        .iter()
        .filter(|asset| *asset != "USDT" || fx.is_some())
        .map(|asset| symbol(asset, separator))
        .collect();
    symbols.sort();
    symbols.dedup();
    if symbols.is_empty() {
        return Quotes::new();
    }
    let data = provider(agent, market, &symbols).unwrap_or_default();
    let indexed: HashMap<_, _> = data
        .iter()
        .filter_map(|row| {
            let key = row[name]
                .as_str()
                .or_else(|| (market == "Gate").then(|| row["contract"].as_str()).flatten())?;
            Some((key, row))
        })
        .collect();
    let now = Utc::now().timestamp_millis();
    assets
        .iter()
        .filter_map(|asset| {
            let mut quote =
                parse_row(indexed.get(symbol(asset, separator).as_str())?, market, now)?;
            if asset == "USDT" {
                let rate = fx?;
                quote.price = rate / quote.price;
                (quote.low, quote.high) = (rate / quote.high, rate / quote.low);
                quote.change = (1.0 / (1.0 + quote.change / 100.0) - 1.0) * 100.0;
            }
            Some((asset.clone(), quote))
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Period {
    Second,
    Minute,
    FiveMinutes,
    #[default]
    HalfHour,
    Hour,
    FourHours,
    Day,
    FourDays,
    Week,
    Month,
    FourMonths,
    Year,
}

impl Period {
    pub const ALL: [Self; 12] = [
        Self::Second,
        Self::Minute,
        Self::FiveMinutes,
        Self::HalfHour,
        Self::Hour,
        Self::FourHours,
        Self::Day,
        Self::FourDays,
        Self::Week,
        Self::Month,
        Self::FourMonths,
        Self::Year,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Second => "1秒钟",
            Self::Minute => "1分钟",
            Self::FiveMinutes => "5分钟",
            Self::HalfHour => "30分钟",
            Self::Hour => "1小时",
            Self::FourHours => "4小时",
            Self::Day => "1日",
            Self::FourDays => "4日",
            Self::Week => "1周",
            Self::Month => "1月",
            Self::FourMonths => "4月",
            Self::Year => "1年",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Second => "1s",
            Self::Minute => "1m",
            Self::FiveMinutes => "5m",
            Self::HalfHour => "30m",
            Self::Hour => "1h",
            Self::FourHours => "4h",
            Self::Day => "1d",
            Self::FourDays => "4d",
            Self::Week => "1w",
            Self::Month => "1M",
            Self::FourMonths => "4M",
            Self::Year => "1y",
        }
    }

    pub fn time_format(self) -> &'static str {
        match self {
            Self::Second => "%H:%M:%S",
            Self::Day | Self::FourDays | Self::Week => "%Y-%m-%d",
            Self::Month | Self::FourMonths => "%Y-%m",
            Self::Year => "%Y",
            _ => "%m-%d %H:%M",
        }
    }

    fn base_step_secs(self) -> i64 {
        match self {
            Self::Second => 1,
            Self::Minute => 60,
            Self::FiveMinutes => 300,
            Self::HalfHour => 1_800,
            Self::Hour => 3_600,
            Self::FourHours => 14_400,
            Self::Day | Self::FourDays => 86_400,
            Self::Week => 7 * 86_400,
            Self::Month | Self::FourMonths | Self::Year => 30 * 86_400,
        }
    }

    pub fn duration_ms(self) -> i64 {
        self.base_step_secs() * 1000
    }

    fn interval(self, market: &str) -> Option<&'static str> {
        let base = match self {
            Self::FourDays => Self::Day,
            Self::FourMonths | Self::Year => Self::Month,
            _ => self,
        };
        match (market, base) {
            ("OKX", Self::Second) => None,
            ("Gate", Self::Week) => Some("7d"),
            ("Gate", Self::Month) => Some("30d"),
            ("OKX", Self::Hour) => Some("1H"),
            ("OKX", Self::FourHours) => Some("4H"),
            ("OKX", Self::Day) => Some("1Dutc"),
            ("OKX", Self::Week) => Some("1Wutc"),
            ("OKX", Self::Month) => Some("1Mutc"),
            _ => Some(base.id()),
        }
    }

    fn bucket(self, stamp: i64) -> Option<i64> {
        match self {
            Self::FourDays => Some(stamp.div_euclid(4 * DAY_MS) * 4 * DAY_MS),
            Self::FourMonths | Self::Year => {
                let date = DateTime::from_timestamp_millis(stamp)?;
                let month = if self == Self::Year {
                    1
                } else {
                    date.month0() / 4 * 4 + 1
                };
                Some(
                    NaiveDate::from_ymd_opt(date.year(), month, 1)?
                        .and_hms_opt(0, 0, 0)?
                        .and_utc()
                        .timestamp_millis(),
                )
            }
            _ => Some(stamp),
        }
    }

    fn aggregate(self, candles: Vec<Candle>) -> Vec<Candle> {
        if !matches!(self, Self::FourDays | Self::FourMonths | Self::Year) {
            return candles;
        }
        let mut grouped: Vec<Candle> = Vec::new();
        for mut candle in candles {
            let Some(stamp) = self.bucket(candle.stamp) else {
                continue;
            };
            if let Some(last) = grouped.last_mut().filter(|last| last.stamp == stamp) {
                last.high = last.high.max(candle.high);
                last.low = last.low.min(candle.low);
                last.close = candle.close;
                last.volume = last.volume.zip(candle.volume).map(|(a, b)| a + b);
                last.taker_buy_volume = last
                    .taker_buy_volume
                    .zip(candle.taker_buy_volume)
                    .map(|(a, b)| a + b);
            } else {
                candle.stamp = stamp;
                grouped.push(candle);
            }
        }
        grouped
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Candle {
    pub stamp: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: Option<f64>,
    pub taker_buy_volume: Option<f64>,
}

impl Candle {
    fn inverted(self, rate: f64) -> Self {
        Self {
            stamp: self.stamp,
            open: rate / self.open,
            high: rate / self.low,
            low: rate / self.high,
            close: rate / self.close,
            volume: None,
            taker_buy_volume: None,
        }
    }
}

fn parse_candle(row: &Value, market: &str) -> Option<Candle> {
    if market == "Gate" && row.is_object() {
        let stamp = (float(&row["t"])? as i64).checked_mul(1000)?;
        let open = float(&row["o"]).filter(|value| *value > 0.0)?;
        let high = float(&row["h"]).filter(|value| *value > 0.0)?;
        let low = float(&row["l"]).filter(|value| *value > 0.0)?;
        let close = float(&row["c"]).filter(|value| *value > 0.0)?;
        let volume = float(&row["v"])
            .or_else(|| float(&row["sum"]))
            .filter(|v| *v >= 0.0);
        if high < open.max(close) || low > open.min(close) {
            return None;
        }
        return Some(Candle {
            stamp,
            open,
            high,
            low,
            close,
            volume,
            taker_buy_volume: None,
        });
    }
    let (fields, time_scale) = if market == "Gate" {
        ([5, 3, 4, 2], 1000)
    } else {
        ([1, 2, 3, 4], 1)
    };
    let price = |index: usize| float(&row[index]).filter(|value| *value > 0.0);
    let [open, high, low, close] = fields;
    let volume = float(&row[if market == "Gate" { 6 } else { 5 }]).filter(|v| *v >= 0.0);
    let taker_buy_volume = if market == "Binance" {
        volume.and_then(|total| float(&row[9]).filter(|buy| (0.0..=total).contains(buy)))
    } else {
        None
    };
    let candle = Candle {
        stamp: (float(&row[0])? as i64).checked_mul(time_scale)?,
        open: price(open)?,
        high: price(high)?,
        low: price(low)?,
        close: price(close)?,
        volume,
        taker_buy_volume,
    };
    if candle.high < candle.open.max(candle.close) || candle.low > candle.open.min(candle.close) {
        return None;
    }
    Some(candle)
}

fn fetch_raw_candles(
    mut get: impl FnMut(&str, &[(&str, &str)]) -> Option<Value>,
    (market, kind): (&str, Option<MarketKind>),
    asset: &str,
    period: Period,
    interval: &str,
    limit: usize,
    pages: usize,
) -> Vec<Value> {
    let mut rows = Vec::new();
    let mut prev_oldest = i64::MAX;
    let limit_str = limit.to_string();
    match market {
        "OKX" => {
            let spot_pair = symbol(asset, "-");
            let swap_pair = format!("{spot_pair}-SWAP");
            let mut active_pair = if kind == Some(MarketKind::Perpetual) {
                swap_pair.as_str()
            } else {
                spot_pair.as_str()
            };
            let mut cursor = String::new();
            for page_idx in 0..pages {
                let mut fetch_okx = |inst_id: &str| {
                    let mut params = vec![
                        ("instId", inst_id),
                        ("bar", interval),
                        ("limit", limit_str.as_str()),
                    ];
                    if !cursor.is_empty() {
                        params.push(("after", cursor.as_str()));
                    }
                    OKX.into_iter().find_map(|host| {
                        let res = get(&format!("{host}/market/candles"), &params)?;
                        res["data"].as_array().filter(|r| !r.is_empty()).cloned()
                    })
                };
                let page = fetch_okx(active_pair).or_else(|| {
                    if kind.is_none() && page_idx == 0 && active_pair == spot_pair.as_str() {
                        active_pair = swap_pair.as_str();
                        fetch_okx(active_pair)
                    } else {
                        None
                    }
                });
                let Some(page) = page else {
                    break;
                };
                let Some(oldest) = page
                    .iter()
                    .filter_map(|r| float(&r[0]).map(|v| v as i64))
                    .min()
                else {
                    break;
                };
                if oldest >= prev_oldest {
                    break;
                }
                prev_oldest = oldest;
                cursor = oldest.to_string();
                rows.extend(page);
            }
        }
        "Gate" => {
            let pair = symbol(asset, "_");
            let spot_url = format!("{GATE}/spot/candlesticks");
            let fut_url = format!("{GATE}/futures/usdt/candlesticks");
            let mut use_futures = kind == Some(MarketKind::Perpetual);
            let step = period.base_step_secs();
            for page_idx in 0..pages {
                let mut fetch_gate_page = |futures: bool, oldest_ts: i64| {
                    let url = if futures { &fut_url } else { &spot_url };
                    let key = if futures { "contract" } else { "currency_pair" };
                    if page_idx == 0 {
                        get(
                            url,
                            &[
                                (key, pair.as_str()),
                                ("interval", interval),
                                ("limit", limit_str.as_str()),
                            ],
                        )
                    } else {
                        let from = oldest_ts.saturating_sub(limit as i64 * step).to_string();
                        let to = oldest_ts.saturating_sub(1).to_string();
                        get(
                            url,
                            &[
                                (key, pair.as_str()),
                                ("interval", interval),
                                ("from", from.as_str()),
                                ("to", to.as_str()),
                            ],
                        )
                    }
                    .and_then(|v| v.as_array().filter(|r| !r.is_empty()).cloned())
                };
                let page = fetch_gate_page(use_futures, prev_oldest).or_else(|| {
                    if kind.is_none() && page_idx == 0 && !use_futures {
                        use_futures = true;
                        fetch_gate_page(true, prev_oldest)
                    } else {
                        None
                    }
                });
                let Some(page) = page else { break };
                let Some(oldest) = page
                    .iter()
                    .filter_map(|r| {
                        let ts_val = if r.is_object() { &r["t"] } else { &r[0] };
                        float(ts_val).map(|v| v as i64)
                    })
                    .min()
                else {
                    break;
                };
                if oldest >= prev_oldest {
                    break;
                }
                prev_oldest = oldest;
                rows.extend(page);
            }
        }
        _ => {
            let pair = symbol(asset, "");
            let mut use_futures = kind == Some(MarketKind::Perpetual);
            let mut end = String::new();
            for page_idx in 0..pages {
                let mut params = vec![
                    ("symbol", pair.as_str()),
                    ("interval", interval),
                    ("limit", limit_str.as_str()),
                ];
                if !end.is_empty() {
                    params.push(("endTime", end.as_str()));
                }
                let mut fetch_bn = |futures: bool| {
                    if futures {
                        get("https://fapi.binance.com/fapi/v1/klines", &params)?
                            .as_array()
                            .filter(|r| !r.is_empty())
                            .cloned()
                    } else {
                        BINANCE.into_iter().find_map(|host| {
                            get(&format!("{host}/api/v3/klines"), &params)?
                                .as_array()
                                .filter(|r| !r.is_empty())
                                .cloned()
                        })
                    }
                };
                let page = fetch_bn(use_futures).or_else(|| {
                    if kind.is_none() && page_idx == 0 && !use_futures {
                        use_futures = true;
                        fetch_bn(true)
                    } else {
                        None
                    }
                });
                let Some(page) = page else {
                    break;
                };
                let oldest = page.first().and_then(|r| float(&r[0])).map(|v| v as i64);
                let short = page.len() < limit;
                rows.extend(page);
                let Some(oldest) = oldest.filter(|&ts| !short && ts < prev_oldest) else {
                    break;
                };
                prev_oldest = oldest;
                end = (oldest - 1).to_string();
            }
        }
    }
    rows
}

struct CandleHttp<'a> {
    agent: &'a ureq::Agent,
    kind: Option<MarketKind>,
    error: Option<String>,
}

impl CandleHttp<'_> {
    fn get(&mut self, url: &str, params: &[(&str, &str)]) -> Option<Value> {
        let mut req = self.agent.get(url);
        for (key, val) in params {
            req = req.query(key, val);
        }
        // Never expose URLs, proxy credentials or raw response bodies in the UI.
        if self.kind.is_some() && self.error.as_deref() == Some(MISSING_INSTRUMENT) {
            return None;
        }
        match market_json(req.call()) {
            Ok(value) => Some(value),
            Err(reason) => {
                self.error = Some(reason);
                None
            }
        }
    }
}

fn candle_window(
    agent: &ureq::Agent,
    market: &str,
    asset: &str,
    period: Period,
    limit: usize,
    okx_pages: usize,
    other_pages: usize,
) -> Vec<Candle> {
    let mut http = CandleHttp {
        agent,
        kind: None,
        error: None,
    };
    chart_window(
        &mut http,
        market,
        asset,
        period,
        limit,
        okx_pages,
        other_pages,
    )
}

fn chart_window(
    http: &mut CandleHttp<'_>,
    market: &str,
    asset: &str,
    period: Period,
    limit: usize,
    okx_pages: usize,
    other_pages: usize,
) -> Vec<Candle> {
    http.error = None;
    let Some(interval) = period.interval(market) else {
        http.error = Some("该市场不支持此周期".into());
        return Vec::new();
    };
    let (eff_limit, pages) = if market == "OKX" {
        (limit.min(300), okx_pages)
    } else {
        (limit, other_pages)
    };
    let kind = http.kind;
    let rows = fetch_raw_candles(
        |url, params| http.get(url, params),
        (market, kind),
        asset,
        period,
        interval,
        eff_limit,
        pages,
    );
    let mut candles: Vec<_> = rows
        .iter()
        .filter_map(|row| parse_candle(row, market))
        .collect();
    if candles.is_empty() && http.error.is_none() {
        http.error = Some(
            if rows.is_empty() {
                "未返回行情"
            } else {
                "K 线格式异常"
            }
            .into(),
        );
    }
    candles.sort_unstable_by_key(|candle| candle.stamp);
    candles.dedup_by_key(|candle| candle.stamp);
    candles
}

fn fetch_candles(
    http: &mut CandleHttp<'_>,
    market: &str,
    asset: &str,
    period: Period,
    full_history: bool,
) -> Vec<Candle> {
    let limit = if full_history {
        HISTORY_LIMIT
    } else {
        RECENT_LIMIT
    };
    let extended = full_history && period == Period::FourDays;
    chart_window(
        http,
        market,
        asset,
        period,
        limit,
        if extended {
            10
        } else if full_history {
            4
        } else {
            1
        },
        if extended { 3 } else { 1 },
    )
}

/// Multi-page deep historical candle loader (up to `target_bars`, e.g. 3000 bars across
/// Binance / OKX / Gate failover) for expanded Walk-Forward blind testing & AI self-verification.
pub fn fetch_deep_history_extended(
    preferred: &str,
    asset: &str,
    period: Period,
    target_bars: usize,
) -> Option<(String, Vec<Candle>)> {
    if asset.is_empty() || asset == "USDT" {
        return None;
    }
    let desired = target_bars.clamp(HISTORY_LIMIT, 3600);
    let other_pages = desired.div_ceil(HISTORY_LIMIT).clamp(1, 4);
    let okx_pages = desired.div_ceil(300).clamp(4, 12);
    let agent = agent();
    for market in std::iter::once(preferred)
        .chain(EXCHANGES.into_iter().filter(|m| *m != preferred))
        .filter(|m| period.interval(m).is_some())
    {
        let raw = candle_window(
            &agent,
            market,
            asset,
            period,
            HISTORY_LIMIT,
            okx_pages,
            other_pages,
        );
        let bars = period.aggregate(raw);
        if bars.len() >= 2 {
            return Some((market.into(), bars));
        }
    }
    None
}

/// On-demand deep historical candle loader (default up to 3000 bars across Binance/OKX/Gate)
/// for K-line chart & Walk-Forward AI self-verification.
pub fn fetch_deep_history(
    preferred: &str,
    asset: &str,
    period: Period,
) -> Option<(String, Vec<Candle>)> {
    let target = match period {
        Period::Hour | Period::FourHours => 3000,
        Period::Day => 2000,
        _ => HISTORY_LIMIT,
    };
    fetch_deep_history_extended(preferred, asset, period, target)
}

#[derive(Default)]
struct ChartFeed {
    source: String,
    candles: Vec<Candle>,
}

impl ChartFeed {
    fn refresh(
        &mut self,
        http: &mut CandleHttp<'_>,
        requested: &str,
        asset: &str,
        period: Period,
    ) -> bool {
        if !self.source.is_empty() {
            let recent = fetch_candles(http, &self.source, asset, period, false);
            if let (Some(first), Some(last), Some(current)) =
                (recent.first(), recent.last(), self.candles.last())
            {
                if last.stamp >= current.stamp && first.stamp <= current.stamp {
                    merge_recent(&mut self.candles, recent, period);
                    return true;
                }
                if first.stamp > current.stamp {
                    let full = fetch_candles(http, &self.source, asset, period, true);
                    if full.last().is_some_and(|bar| bar.stamp >= last.stamp) {
                        self.candles = full;
                        return true;
                    }
                }
            }
        }
        // Only dashboard charts may fail over across venues.
        let live = http.kind.is_some();
        for market in std::iter::once(requested)
            .chain(
                EXCHANGES
                    .into_iter()
                    .filter(|market| !live && *market != requested),
            )
            .filter(|market| live || period.interval(market).is_some())
        {
            if market == self.source {
                continue;
            }
            let candles = fetch_candles(http, market, asset, period, true);
            if !candles.is_empty() {
                self.source = market.into();
                self.candles = candles;
                return true;
            }
        }
        false
    }

    fn display(&self, asset: &str, period: Period, fx: Option<f64>) -> Vec<Candle> {
        let mut candles = period.aggregate(self.candles.clone());
        if asset == "USDT" {
            let Some(rate) = fx else { return Vec::new() };
            candles
                .iter_mut()
                .for_each(|candle| *candle = candle.inverted(rate));
        }
        candles
    }
}

fn merge_recent(cached: &mut Vec<Candle>, recent: Vec<Candle>, period: Period) {
    let start = recent[0].stamp;
    cached.truncate(cached.partition_point(|bar| bar.stamp < start));
    cached.extend(recent);
    let limit = if period == Period::FourDays {
        3 * HISTORY_LIMIT
    } else {
        HISTORY_LIMIT
    };
    cached.drain(..cached.len().saturating_sub(limit));
}

fn parse_gate_derivatives(contract: &Value, history: Option<&Value>, now_ms: i64) -> Option<DerivativesSnapshot> {
    let funding = float(&contract["funding_rate_indicative"])
        .or_else(|| float(&contract["funding_rate"]))?;
    let mark = float(&contract["mark_price"]).or_else(|| float(&contract["index_price"]));
    let pos_size = float(&contract["position_size"]);
    let mult = float(&contract["quanto_multiplier"]).unwrap_or(1.0);
    let oi_usd = match (pos_size, mark) {
        (Some(sz), Some(px)) if sz > 0.0 && px > 0.0 => Some(sz * mult * px),
        _ => None,
    };
    let mut recent = Vec::new();
    if let Some(rows) = history.and_then(Value::as_array) {
        for row in rows.iter().take(4) {
            if let Some(r) = float(&row["r"]) {
                recent.push(r);
            }
        }
    }
    Some(DerivativesSnapshot {
        source: "Gate".into(),
        funding_rate: funding,
        recent_rates: recent,
        open_interest_usd: oi_usd,
        orderbook_imbalance: None,
        top_ls_ratio: None,
        global_ls_ratio: None,
        updated_stamp: now_ms,
    })
}

fn parse_okx_derivatives(
    current: &Value,
    oi_val: Option<&Value>,
    history: Option<&Value>,
    now_ms: i64,
) -> Option<DerivativesSnapshot> {
    let row = current["data"].as_array()?.first()?;
    let funding = float(&row["fundingRate"])?;
    let oi_usd = oi_val
        .and_then(|v| v["data"].as_array())
        .and_then(|arr| arr.first())
        .and_then(|r| float(&r["oiUsd"]))
        .filter(|v| *v > 0.0);
    let mut recent = Vec::new();
    if let Some(rows) = history.and_then(|v| v["data"].as_array()) {
        for r in rows.iter().take(4) {
            if let Some(rate) = float(&r["fundingRate"]) {
                recent.push(rate);
            }
        }
    }
    Some(DerivativesSnapshot {
        source: "OKX".into(),
        funding_rate: funding,
        recent_rates: recent,
        open_interest_usd: oi_usd,
        orderbook_imbalance: None,
        top_ls_ratio: None,
        global_ls_ratio: None,
        updated_stamp: now_ms,
    })
}

fn fetch_derivatives_from(
    agent: &ureq::Agent,
    market: &str,
    asset: &str,
) -> Option<DerivativesSnapshot> {
    let now_ms = Utc::now().timestamp_millis();
    match market {
        "Gate" => {
            let contract_name = format!("{asset}_USDT");
            let url = format!("{GATE}/futures/usdt/contracts/{contract_name}");
            let contract = get(agent, &url, &[])?;
            let hist = get(
                agent,
                &format!("{GATE}/futures/usdt/funding_rate"),
                &[("contract", contract_name.as_str()), ("limit", "4")],
            );
            parse_gate_derivatives(&contract, hist.as_ref(), now_ms)
        }
        "OKX" => {
            let inst_id = format!("{asset}-USDT-SWAP");
            let cur = OKX.into_iter().find_map(|base| {
                get(
                    agent,
                    &format!("{base}/public/funding-rate"),
                    &[("instId", inst_id.as_str())],
                )
                .filter(|v| v["code"] == "0")
            })?;
            let oi = OKX.into_iter().find_map(|base| {
                get(
                    agent,
                    &format!("{base}/public/open-interest"),
                    &[("instType", "SWAP"), ("instId", inst_id.as_str())],
                )
                .filter(|v| v["code"] == "0")
            });
            let hist = OKX.into_iter().find_map(|base| {
                get(
                    agent,
                    &format!("{base}/public/funding-rate-history"),
                    &[("instId", inst_id.as_str()), ("limit", "4")],
                )
                .filter(|v| v["code"] == "0")
            });
            parse_okx_derivatives(&cur, oi.as_ref(), hist.as_ref(), now_ms)
        }
        "Binance" => {
            let pair = format!("{asset}USDT");
            let prem = get(
                agent,
                "https://fapi.binance.com/fapi/v1/premiumIndex",
                &[("symbol", pair.as_str())],
            )?;
            let funding = float(&prem["lastFundingRate"])?;
            let mark = float(&prem["markPrice"]);
            let oi_usd = get(
                agent,
                "https://fapi.binance.com/fapi/v1/openInterest",
                &[("symbol", pair.as_str())],
            )
            .and_then(|v| float(&v["openInterest"]))
            .zip(mark)
            .filter(|(oi, px)| *oi > 0.0 && *px > 0.0)
            .map(|(oi, px)| oi * px);
            let mut recent = Vec::new();
            if let Some(rows) = get(
                agent,
                "https://fapi.binance.com/fapi/v1/fundingRate",
                &[("symbol", pair.as_str()), ("limit", "4")],
            )
            .and_then(|v| v.as_array().cloned())
            {
                for r in rows.iter().rev().take(4) {
                    if let Some(rate) = float(&r["fundingRate"]) {
                        recent.push(rate);
                    }
                }
            }
            Some(DerivativesSnapshot {
                source: "Binance".into(),
                funding_rate: funding,
                recent_rates: recent,
                open_interest_usd: oi_usd,
                orderbook_imbalance: None,
                top_ls_ratio: None,
                global_ls_ratio: None,
                updated_stamp: now_ms,
            })
        }
        _ => None,
    }
}

fn parse_orderbook_imbalance(bids: &[Value], asks: &[Value]) -> Option<f64> {
    let sum_side = |levels: &[Value]| -> f64 {
        levels
            .iter()
            .take(20)
            .filter_map(|lvl| {
                let arr = lvl.as_array()?;
                let px = float(arr.first()?)?;
                let qty = float(arr.get(1)?)?;
                (px > 0.0 && qty > 0.0).then_some(px * qty)
            })
            .sum()
    };
    let bid_usd = sum_side(bids);
    let ask_usd = sum_side(asks);
    let total = bid_usd + ask_usd;
    (total > 0.0).then_some(((bid_usd - ask_usd) / total).clamp(-1.0, 1.0))
}

fn fetch_orderbook_imbalance(agent: &ureq::Agent, market: &str, asset: &str) -> Option<f64> {
    match market {
        "Gate" => {
            let pair = format!("{asset}_USDT");
            let val = get(
                agent,
                &format!("{GATE}/spot/order_book"),
                &[("currency_pair", pair.as_str()), ("limit", "20")],
            )?;
            parse_orderbook_imbalance(val["bids"].as_array()?, val["asks"].as_array()?)
        }
        "OKX" => {
            let inst = format!("{asset}-USDT");
            let val = OKX.into_iter().find_map(|base| {
                get(
                    agent,
                    &format!("{base}/market/books"),
                    &[("instId", inst.as_str()), ("sz", "20")],
                )
                .filter(|v| v["code"] == "0")
            })?;
            let first = val["data"].as_array()?.first()?;
            parse_orderbook_imbalance(first["bids"].as_array()?, first["asks"].as_array()?)
        }
        "Binance" => {
            let pair = format!("{asset}USDT");
            let val = BINANCE.into_iter().find_map(|base| {
                get(
                    agent,
                    &format!("{base}/api/v3/depth"),
                    &[("symbol", pair.as_str()), ("limit", "20")],
                )
            })?;
            parse_orderbook_imbalance(val["bids"].as_array()?, val["asks"].as_array()?)
        }
        _ => None,
    }
}

fn fetch_ls_ratios(agent: &ureq::Agent, market: &str, asset: &str) -> (Option<f64>, Option<f64>) {
    match market {
        "Gate" => {
            let contract = format!("{asset}_USDT");
            let rows = get(
                agent,
                &format!("{GATE}/futures/usdt/contract_stats"),
                &[("contract", contract.as_str()), ("interval", "1h"), ("limit", "1")],
            )
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
            let Some(last) = rows.last() else {
                return (None, None);
            };
            let top = float(&last["top_lsr_size"])
                .or_else(|| float(&last["top_lsr_account"]))
                .filter(|v| *v > 0.0);
            let global = float(&last["lsr_account"])
                .or_else(|| float(&last["lsr_taker"]))
                .filter(|v| *v > 0.0);
            (top, global)
        }
        "OKX" => {
            let inst = format!("{asset}-USDT-SWAP");
            let top = OKX
                .into_iter()
                .find_map(|base| {
                    get(
                        agent,
                        &format!("{base}/rubik/stat/contracts/long-short-position-ratio-contract-top-trader"),
                        &[("instId", inst.as_str()), ("period", "1H")],
                    )
                    .filter(|v| v["code"] == "0")
                })
                .and_then(|v| {
                    v["data"]
                        .as_array()?
                        .first()?
                        .as_array()?
                        .get(1)
                        .and_then(float)
                })
                .filter(|v| *v > 0.0);
            let global = OKX
                .into_iter()
                .find_map(|base| {
                    get(
                        agent,
                        &format!("{base}/rubik/stat/contracts/long-short-account-ratio"),
                        &[("ccy", asset), ("period", "1H")],
                    )
                    .filter(|v| v["code"] == "0")
                })
                .and_then(|v| {
                    v["data"]
                        .as_array()?
                        .first()?
                        .as_array()?
                        .get(1)
                        .and_then(float)
                })
                .filter(|v| *v > 0.0);
            (top, global)
        }
        "Binance" => {
            let pair = format!("{asset}USDT");
            let top = get(
                agent,
                "https://fapi.binance.com/futures/data/topLongShortPositionRatio",
                &[("symbol", pair.as_str()), ("period", "1h"), ("limit", "1")],
            )
            .and_then(|v| float(&v.as_array()?.last()?["longShortRatio"]))
            .filter(|v| *v > 0.0);
            let global = get(
                agent,
                "https://fapi.binance.com/futures/data/globalLongShortAccountRatio",
                &[("symbol", pair.as_str()), ("period", "1h"), ("limit", "1")],
            )
            .and_then(|v| float(&v.as_array()?.last()?["longShortRatio"]))
            .filter(|v| *v > 0.0);
            (top, global)
        }
        _ => (None, None),
    }
}

fn fetch_derivatives(agent: &ureq::Agent, preferred: &str, asset: &str) -> Option<DerivativesSnapshot> {
    if asset.is_empty() || asset == "USDT" {
        return None;
    }
    let order = ["Gate", "OKX", "Binance"];
    let mut snap = std::iter::once(preferred)
        .chain(order.into_iter().filter(|m| *m != preferred))
        .find_map(|market| fetch_derivatives_from(agent, market, asset))?;
    snap.orderbook_imbalance = fetch_orderbook_imbalance(agent, &snap.source, asset).or_else(|| {
        order
            .into_iter()
            .filter(|&m| m != snap.source)
            .find_map(|m| fetch_orderbook_imbalance(agent, m, asset))
    });
    let (mut top_ls, mut global_ls) = fetch_ls_ratios(agent, &snap.source, asset);
    if top_ls.is_none() && global_ls.is_none() {
        for m in order.into_iter().filter(|&m| m != snap.source) {
            let (t, g) = fetch_ls_ratios(agent, m, asset);
            if t.is_some() || g.is_some() {
                top_ls = t;
                global_ls = g;
                break;
            }
        }
    }
    snap.top_ls_ratio = top_ls;
    snap.global_ls_ratio = global_ls;
    Some(snap)
}

fn emit(tx: &mpsc::Sender<Event>, ctx: &eframe::egui::Context, event: Event) -> bool {
    if tx.send(event).is_err() {
        return false;
    }
    ctx.request_repaint();
    true
}

pub fn start(
    selection: Arc<Mutex<Selection>>,
    stop: Arc<AtomicBool>,
    ctx: eframe::egui::Context,
) -> mpsc::Receiver<Event> {
    let (tx, rx) = mpsc::channel();
    let fx = Arc::new(Mutex::new(None));

    // 1) Consolidated single Wyckoff scheduler thread (replaces 3 separate idle threads).
    {
        let (tx, ctx, selection, stop) = (
            tx.clone(),
            ctx.clone(),
            selection.clone(),
            stop.clone(),
        );
        thread::spawn(move || {
            let agent = agent();
            let periods = [
                (Period::Hour, 3_u64),
                (Period::FourHours, 6_u64),
                (Period::Day, 10_u64),
                (Period::Week, 30_u64),
                (Period::Month, 60_u64),
            ];
            let mut previous = (String::new(), String::new());
            let mut next_at = [Instant::now(); 5];
            let mut next_deriv = Instant::now();
            let mut next_intel = Instant::now();
            while !stop.load(Ordering::Relaxed) {
                let key = {
                    let choice = lock_mut(&selection);
                    let req = if choice.actual.is_empty() {
                        &choice.preferred
                    } else {
                        &choice.actual
                    };
                    (req.clone(), choice.chart_asset.clone())
                };
                if key != previous {
                    next_at = [Instant::now(); 5];
                    next_deriv = Instant::now();
                    next_intel = Instant::now();
                    previous = key.clone();
                }
                let now = Instant::now();
                // Fetch 5-period K-lines FIRST so 1H/4H/日K/周K/月K are ready immediately on startup
                // (never blocked behind derivatives endpoints, and never overwrite good cache with 0 bars).
                for (index, (period, refresh_secs)) in periods.into_iter().enumerate() {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    if now < next_at[index] {
                        continue;
                    }
                    if !key.1.is_empty() && key.1 != "USDT" {
                        let mut source = String::new();
                        let mut found_bars = Vec::new();
                        let mut reading = crate::wyckoff::read(&[]);
                        for market in std::iter::once(key.0.as_str())
                            .chain(EXCHANGES.into_iter().filter(|m| *m != key.0))
                        {
                            let (limit, okx_pages) = match period {
                                Period::Hour | Period::FourHours | Period::Day => (600, 2),
                                Period::Week => (300, 2),
                                Period::Month => (150, 1),
                                _ => (240, 1),
                            };
                            let bars = candle_window(&agent, market, &key.1, period, limit, okx_pages, 1);
                            if bars.len() >= 2 {
                                let now_ms = Utc::now().timestamp_millis();
                                reading = crate::wyckoff::read_live(&bars, period.duration_ms(), now_ms);
                                source = market.into();
                                found_bars = bars;
                                break;
                            }
                        }
                        next_at[index] = Instant::now()
                            + Duration::from_secs(if source.is_empty() { 5 } else { refresh_secs });
                        if !source.is_empty()
                            && !found_bars.is_empty()
                            && !emit(
                                &tx,
                                &ctx,
                                Event::Wyckoff {
                                    asset: key.1.clone(),
                                    index,
                                    period,
                                    source,
                                    bars: found_bars,
                                    reading,
                                },
                            )
                        {
                            return;
                        }
                    } else {
                        next_at[index] = Instant::now() + Duration::from_secs(10);
                    }
                }
                if now >= next_deriv {
                    if !key.1.is_empty() && key.1 != "USDT" {
                        if let Some(snapshot) = fetch_derivatives(&agent, &key.0, &key.1) {
                            next_deriv = Instant::now() + Duration::from_secs(30);
                            if !emit(
                                &tx,
                                &ctx,
                                Event::Derivatives {
                                    asset: key.1.clone(),
                                    snapshot,
                                },
                            ) {
                                return;
                            }
                        } else {
                            next_deriv = Instant::now() + Duration::from_secs(20);
                        }
                    } else {
                        next_deriv = Instant::now() + Duration::from_secs(15);
                    }
                }
                if now >= next_intel {
                    if !key.1.is_empty() && key.1 != "USDT" {
                        let intel = crate::intel::fetch_intel(&key.1);
                        next_intel = Instant::now() + Duration::from_secs(180);
                        if !emit(&tx, &ctx, Event::Intel(intel)) {
                            return;
                        }
                    } else {
                        next_intel = Instant::now() + Duration::from_secs(30);
                    }
                }
                thread::sleep(Duration::from_millis(200));
            }
        });
    }

    // 2) Live quote poller with failover & probe.
    {
        let (tx, ctx, selection, fx, stop) = (
            tx.clone(),
            ctx.clone(),
            selection.clone(),
            fx.clone(),
            stop.clone(),
        );
        thread::spawn(move || {
            let agent = agent();
            let mut actual = String::new();
            let mut desired = String::new();
            let mut retry = Instant::now();
            let mut probe: Option<mpsc::Receiver<(String, Quotes)>> = None;
            let mut supplement_at = Instant::now();
            let mut last_missing: Vec<String> = Vec::new();
            while !stop.load(Ordering::Relaxed) {
                let start = Instant::now();
                let request = lock_mut(&selection).clone();
                let rate = *lock_mut(&fx);
                let poll_assets: Vec<String> = if !request.assets.is_empty() {
                    request.assets.clone()
                } else if !request.chart_asset.is_empty() {
                    vec![request.chart_asset.clone()]
                } else {
                    Vec::new()
                };
                if poll_assets.is_empty() {
                    thread::sleep(Duration::from_millis(250));
                    continue;
                }
                if desired != request.preferred {
                    desired = request.preferred.clone();
                    actual.clear();
                    probe = None;
                    retry = Instant::now();
                }
                let mut response = Quotes::new();
                if actual.is_empty() {
                    let (send, recv) = mpsc::channel();
                    let (first, assets, agent_copy) =
                        (desired.clone(), poll_assets.clone(), agent.clone());
                    let first_sender = send.clone();
                    thread::spawn(move || {
                        let _ = first_sender.send((first.clone(), quotes(&agent_copy, &first, &assets, rate)));
                    });
                    if let Ok((source, data)) = recv.recv_timeout(Duration::from_millis(600)) {
                        if !data.is_empty() {
                            actual = source;
                            response = data;
                        }
                    }
                    if response.is_empty() {
                        let backup = if desired == "Binance" {
                            "Gate"
                        } else {
                            "Binance"
                        }
                        .to_owned();
                        let (assets, agent_copy) = (poll_assets.clone(), agent.clone());
                        thread::spawn(move || {
                            let _ = send.send((backup.clone(), quotes(&agent_copy, &backup, &assets, rate)));
                        });
                        for _ in 0..2 {
                            let Ok((source, data)) = recv.recv_timeout(Duration::from_secs(8)) else {
                                break;
                            };
                            if !data.is_empty() {
                                actual = source;
                                response = data;
                                break;
                            }
                        }
                    }
                } else {
                    if let Some(receiver) = &probe {
                        if let Ok((source, data)) = receiver.try_recv() {
                            if !data.is_empty() {
                                actual = source;
                                response = data;
                            }
                            probe = None;
                        }
                    }
                    if actual != desired && probe.is_none() && Instant::now() >= retry {
                        retry = Instant::now() + Duration::from_secs(30);
                        let (send, recv) = mpsc::channel();
                        let (source, assets, agent_copy) =
                            (desired.clone(), poll_assets.clone(), agent.clone());
                        thread::spawn(move || {
                            let _ = send.send((source.clone(), quotes(&agent_copy, &source, &assets, rate)));
                        });
                        probe = Some(recv);
                    }
                    if response.is_empty() {
                        response = quotes(&agent, &actual, &poll_assets, rate);
                    }
                }
                if response.is_empty() {
                    for market in EXCHANGES
                        .into_iter()
                        .filter(|name| *name != actual && *name != desired)
                    {
                        response = quotes(&agent, market, &poll_assets, rate);
                        if !response.is_empty() {
                            actual = market.to_owned();
                            break;
                        }
                    }
                }
                let missing: Vec<_> = poll_assets
                    .iter()
                    .filter(|asset| {
                        !response.contains_key(*asset) && (*asset != "USDT" || rate.is_some())
                    })
                    .cloned()
                    .collect();
                let event = if response.is_empty() {
                    Event::Error(desired.clone())
                } else {
                    Event::Quotes {
                        preferred: desired.clone(),
                        actual: actual.clone(),
                        quotes: response,
                    }
                };
                if !emit(&tx, &ctx, event) {
                    break;
                }
                let missing_changed = missing != last_missing;
                if !missing.is_empty() && (missing_changed || Instant::now() >= supplement_at) {
                    last_missing = missing.clone();
                    supplement_at = Instant::now() + Duration::from_secs(3);
                    let (tx, ctx, agent, actual) =
                        (tx.clone(), ctx.clone(), agent.clone(), actual.clone());
                    thread::spawn(move || {
                        let mut result = Quotes::new();
                        for source in EXCHANGES.into_iter().filter(|source| *source != actual) {
                            let remaining: Vec<_> = missing
                                .iter()
                                .filter(|asset| !result.contains_key(*asset))
                                .cloned()
                                .collect();
                            if remaining.is_empty() {
                                break;
                            }
                            result.extend(quotes(&agent, source, &remaining, rate));
                        }
                        if !result.is_empty() {
                            emit(&tx, &ctx, Event::Supplement(result));
                        }
                    });
                } else if missing.is_empty() {
                    last_missing.clear();
                }
                thread::sleep(Duration::from_secs(1).saturating_sub(start.elapsed()));
            }
        });
    }

    // 3) FX rate & Fear/Greed poller.
    {
        let (tx, ctx, fx, stop) = (tx.clone(), ctx.clone(), fx.clone(), stop.clone());
        thread::spawn(move || {
            let agent = agent();
            let mut fx_at = Instant::now();
            let mut reference_at = Instant::now();
            let mut fear_at = Instant::now();
            while !stop.load(Ordering::Relaxed) {
                if Instant::now() >= fx_at {
                    let rate = get(&agent, "https://api.frankfurter.dev/v2/rate/USD/CNY", &[])
                        .and_then(|data| {
                            let date = NaiveDate::parse_from_str(
                                data["date"].as_str()?,
                                "%Y-%m-%d",
                            )
                            .ok()?;
                            let age = (Utc::now().date_naive() - date).num_days();
                            (-1..=7)
                                .contains(&age)
                                .then(|| float(&data["rate"]))
                                .flatten()
                        })
                        .filter(|v| *v > 0.0);
                    if let Some(rate) = rate {
                        *lock_mut(&fx) = Some(rate);
                        reference_at = Instant::now();
                    }
                    fx_at = Instant::now()
                        + Duration::from_secs(if rate.is_some() { 1800 } else { 30 });
                }
                let usd = *lock_mut(&fx);
                if usd.is_some() && Instant::now() >= reference_at {
                    let reference = ["Binance", "Gate"].into_iter().find_map(|source| {
                        quotes(&agent, source, &["USDT".into()], usd)
                            .get("USDT")
                            .map(|q| q.price)
                    });
                    reference_at = Instant::now()
                        + Duration::from_secs(if reference.is_some() { 30 } else { 10 });
                    if !emit(&tx, &ctx, Event::Rate(reference)) {
                        break;
                    }
                }
                if Instant::now() >= fear_at {
                    let sentiment =
                        get(&agent, "https://api.alternative.me/fng/", &[("limit", "1")]).and_then(
                            |value| {
                                let row = &value["data"][0];
                                let score: u8 = row["value"].as_str()?.parse().ok()?;
                                (score <= 100).then_some((
                                    score,
                                    row["value_classification"].as_str()?.into(),
                                    row["timestamp"].as_str()?.parse().ok()?,
                                ))
                            },
                        );
                    fear_at = Instant::now()
                        + Duration::from_secs(if sentiment.is_some() { 900 } else { 60 });
                    if !emit(&tx, &ctx, Event::Fear(sentiment)) {
                        break;
                    }
                }
                thread::sleep(Duration::from_secs(1));
            }
        });
    }

    // 3.5) Multi-asset high-frequency opportunity radar & forward-verification scanner (1H + 4H + 1D macro).
    {
        let (tx, ctx, selection, stop) = (
            tx.clone(),
            ctx.clone(),
            selection.clone(),
            stop.clone(),
        );
        thread::spawn(move || {
            let agent = agent();
            let mut next_scan: HashMap<String, Instant> = HashMap::new();
            // Gentle startup delay so primary quotes & active chart load immediately first.
            thread::sleep(Duration::from_secs(3));
            while !stop.load(Ordering::Relaxed) {
                let (market, active_asset, targets) = {
                    let choice = lock_mut(&selection);
                    let req = if choice.actual.is_empty() {
                        choice.preferred.clone()
                    } else {
                        choice.actual.clone()
                    };
                    let list: Vec<String> = choice
                        .assets
                        .iter()
                        .filter(|a| a.as_str() != "USDT" && a.as_str() != choice.chart_asset.as_str())
                        .take(16)
                        .cloned()
                        .collect();
                    (req, choice.chart_asset.clone(), list)
                };
                if targets.is_empty() {
                    thread::sleep(Duration::from_secs(3));
                    continue;
                }
                let mut scanned_any = false;
                for asset in targets {
                    if stop.load(Ordering::Relaxed) {
                        return;
                    }
                    if asset == active_asset {
                        continue;
                    }
                    let now = Instant::now();
                    if next_scan.get(&asset).is_some_and(|due| now < *due) {
                        continue;
                    }
                    scanned_any = true;
                    let mut h1_bars = Vec::new();
                    let mut h4_bars = Vec::new();
                    let mut d1_bars = Vec::new();
                    for m in std::iter::once(market.as_str())
                        .chain(EXCHANGES.into_iter().filter(|e| *e != market.as_str()))
                    {
                        let bars = candle_window(&agent, m, &asset, Period::FourHours, 140, 1, 1);
                        if bars.len() >= 30 {
                            h4_bars = bars;
                            h1_bars = candle_window(&agent, m, &asset, Period::Hour, 140, 1, 1);
                            d1_bars = candle_window(&agent, m, &asset, Period::Day, 120, 1, 1);
                            break;
                        }
                    }
                    next_scan.insert(
                        asset.clone(),
                        Instant::now() + Duration::from_secs(if h4_bars.is_empty() { 30 } else { 35 }),
                    );
                    if h4_bars.len() >= 30 {
                        let now_ms = Utc::now().timestamp_millis();
                        let wy_4h = crate::wyckoff::read_live(&h4_bars, Period::FourHours.duration_ms(), now_ms);
                        let macro_bias_1d = if d1_bars.len() >= 24 {
                            let wy_1d = crate::wyckoff::read_live(&d1_bars, Period::Day.duration_ms(), now_ms);
                            if wy_1d.bias != crate::wyckoff::Bias::Neutral {
                                Some(wy_1d.bias)
                            } else {
                                let t = crate::wyckoff::macro_trend_bias(&d1_bars);
                                (t != crate::wyckoff::Bias::Neutral).then_some(t)
                            }
                        } else {
                            None
                        };
                        let macro_channel_1d = crate::resonance::macro_channel_levels(&d1_bars, true);
                        let deriv = fetch_derivatives(&agent, &market, &asset);

                        // Scan 1H fast verification slot (anchored by 4H macro)
                        if h1_bars.len() >= 30 {
                            let wy_1h = crate::wyckoff::read_live(&h1_bars, Period::Hour.duration_ms(), now_ms);
                            let macro_4h_bias = if wy_4h.bias != crate::wyckoff::Bias::Neutral {
                                Some(wy_4h.bias)
                            } else {
                                let t = crate::wyckoff::macro_trend_bias(&h4_bars);
                                (t != crate::wyckoff::Bias::Neutral).then_some(t)
                            };
                            let rctx_1h = crate::resonance::AnalysisContext {
                                macro_bias: macro_4h_bias,
                                macro_channel: crate::resonance::macro_channel_levels(&h4_bars, false),
                                macro_period: "4H",
                                derivatives: deriv.as_ref(),
                                use_log: false,
                                calibration: None,
                                direction: crate::resonance::TradeDirection::Long,
                            };
                            if let Some(rep) = crate::resonance::analyze_with_context(&h1_bars, &wy_1h, &rctx_1h, "1H") {
                                let dir_bias = rep.opportunity.as_ref().map_or(crate::wyckoff::Bias::Up, |o| {
                                    if o.bullish { crate::wyckoff::Bias::Up } else { crate::wyckoff::Bias::Down }
                                });
                                let tail_start = h1_bars.len().saturating_sub(48);
                                let snap_1h = ScanSnapshot {
                                    asset: asset.clone(),
                                    period: Period::Hour,
                                    price: h1_bars.last().map_or(0.0, |b| b.close),
                                    checklist: rep.checklist,
                                    opportunity: rep.opportunity,
                                    pillars_aligned: [
                                        rep.dimensions[0].bias == dir_bias,
                                        rep.dimensions[1].bias == dir_bias,
                                        rep.dimensions[2].bias == dir_bias,
                                    ],
                                    had_prz: rep.prz_in_zone,
                                    recent_bars: h1_bars[tail_start..].to_vec(),
                                    updated_stamp: now_ms,
                                };
                                if !emit(&tx, &ctx, Event::Scan(snap_1h)) {
                                    return;
                                }
                            }
                        }

                        // Scan 4H primary swing slot (anchored by 1D macro)
                        let rctx = crate::resonance::AnalysisContext {
                            macro_bias: macro_bias_1d,
                            macro_channel: macro_channel_1d,
                            macro_period: "日K",
                            derivatives: deriv.as_ref(),
                            use_log: true,
                            calibration: None,
                            direction: crate::resonance::TradeDirection::Long,
                        };
                        if let Some(rep) = crate::resonance::analyze_with_context(&h4_bars, &wy_4h, &rctx, "4H") {
                            let dir_bias = rep.opportunity.as_ref().map_or(crate::wyckoff::Bias::Up, |o| {
                                if o.bullish { crate::wyckoff::Bias::Up } else { crate::wyckoff::Bias::Down }
                            });
                            let tail_start = h4_bars.len().saturating_sub(48);
                            let snap = ScanSnapshot {
                                asset: asset.clone(),
                                period: Period::FourHours,
                                price: h4_bars.last().map_or(0.0, |b| b.close),
                                checklist: rep.checklist,
                                opportunity: rep.opportunity,
                                pillars_aligned: [
                                    rep.dimensions[0].bias == dir_bias,
                                    rep.dimensions[1].bias == dir_bias,
                                    rep.dimensions[2].bias == dir_bias,
                                ],
                                had_prz: rep.prz_in_zone,
                                recent_bars: h4_bars[tail_start..].to_vec(),
                                updated_stamp: now_ms,
                            };
                            if !emit(&tx, &ctx, Event::Scan(snap)) {
                                return;
                            }
                        }
                    }
                    // Polite pause between coins to keep CPU & API load light.
                    for _ in 0..6 {
                        if stop.load(Ordering::Relaxed) {
                            return;
                        }
                        thread::sleep(Duration::from_millis(200));
                    }
                }
                if !scanned_any {
                    thread::sleep(Duration::from_secs(2));
                }
            }
        });
    }

    // An in-flight multi-venue dashboard retry must not block entering Live.
    for live in [false, true] {
        let (selection, stop, tx, ctx, fx) = (
            selection.clone(),
            stop.clone(),
            tx.clone(),
            ctx.clone(),
            fx.clone(),
        );
        thread::spawn(move || {
            let mut client = None;
            let mut proxy = None;
            let mut previous = (String::new(), String::new(), 0);
            let mut next = Instant::now();
            let mut feed = ChartFeed::default();
            while !stop.load(Ordering::Relaxed) {
                let (key, period, kind, chart_proxy) = {
                    let choice = lock_mut(&selection);
                    if choice.live_chart.is_some() != live {
                        drop(choice);
                        thread::sleep(Duration::from_millis(250));
                        continue;
                    }
                    let key = (
                        choice.chart_exchange().to_owned(),
                        choice.chart_asset.clone(),
                        choice.chart_revision,
                    );
                    (
                        key,
                        choice.chart_period,
                        choice.live_chart.map(|(_, k)| k),
                        choice.chart_proxy.clone(),
                    )
                };
                let started = Instant::now();
                let has_asset = !key.1.is_empty();
                if has_asset && (previous != key || started >= next) {
                    if previous != key {
                        feed = ChartFeed::default();
                    }
                    if proxy != chart_proxy {
                        proxy = chart_proxy;
                        client = None;
                    }
                    let agent = client.get_or_insert_with(|| {
                        let effective = proxy.clone().or_else(system_proxy_url);
                        virtual_diary::build_http_agent(8, effective.as_deref())
                    });
                    let mut http = CandleHttp {
                        agent,
                        kind,
                        error: None,
                    };
                    let received = feed.refresh(&mut http, &key.0, &key.1, period);
                    let source = match kind {
                        Some(k) => format!("{} {}", key.0, k.label()),
                        None if feed.source.is_empty() => key.0.clone(),
                        None => feed.source.clone(),
                    };
                    let missing = live && !received && http.error.as_deref() == Some(MISSING_INSTRUMENT);
                    let error = if received || !live {
                        None
                    } else if missing {
                        Some(format!("{source} · {}/USDT 交易对不存在", key.1))
                    } else {
                        let reason = http.error.as_deref().unwrap_or("行情未更新");
                        let detail = format!("{source} · {reason}，正在重试");
                        Some(detail)
                    };
                    if !received {
                        client = None;
                    }
                    let candles = if received {
                        feed.display(&key.1, period, *lock_mut(&fx))
                    } else {
                        Vec::new()
                    };
                    next = if received {
                        started + CHART_REFRESH
                    } else if missing {
                        Instant::now() + Duration::from_secs(60)
                    } else {
                        Instant::now() + Duration::from_secs(3)
                    };
                    previous = key.clone();
                    if !emit(
                        &tx,
                        &ctx,
                        Event::Chart {
                            revision: key.2,
                            missing,
                            requested: key.0,
                            error,
                            source,
                            asset: key.1,
                            candles,
                        },
                    ) {
                        break;
                    }
                }
                let check_selection = Duration::from_millis(250);
                thread::sleep(if has_asset {
                    next.saturating_duration_since(Instant::now())
                        .min(check_selection)
                } else {
                    check_selection
                });
            }
        });
    }
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Requires live public market endpoints"]
    fn public_instrument_errors_and_depth() {
        use virtual_diary::exchange::ExchangeClient;
        let agent = virtual_diary::build_http_agent(10, None);
        let kind = MarketKind::Perpetual;
        let mut http = CandleHttp { agent: &agent, kind: Some(kind), error: None };
        let client = ExchangeClient::new(None);
        let bad = "ZZZQQW";
        for ex in [ExchangeKind::Okx, ExchangeKind::Gate, ExchangeKind::Binance] {
            let market = if ex == ExchangeKind::Gate { "Gate" } else { ex.label() };
            let bars = chart_window(&mut http, market, bad, Period::FourHours, 10, 1, 1);
            assert!(bars.is_empty());
            assert_eq!(http.error.as_deref(), Some(MISSING_INSTRUMENT), "{market}");
            assert_eq!(client.fetch_order_book_for_market(ex, kind, bad, 12).unwrap_err(), MISSING_INSTRUMENT);
            let bars = chart_window(&mut http, market, "BTC", Period::FourHours, 10, 1, 1);
            assert!(!bars.is_empty(), "{market} {:?}", http.error);
            let book = client.fetch_order_book_for_market(ex, kind, "BTC", 12).unwrap();
            assert!(book.best_bid().is_some() && book.best_ask().is_some());
            assert!(book.bids.len() <= 12 && book.asks.len() <= 12);
        }
    }

    #[test]
    fn live_route_is_independent_of_quotes_and_invalidates_old_requests() {
        let mut choice = Selection {
            preferred: "Binance".into(),
            chart_asset: "CRWV".into(),
            ..Default::default()
        };
        let gate = Some((ExchangeKind::Gate, MarketKind::Perpetual));
        assert!(choice.set_chart_route(gate, None));
        choice.actual = "OKX".into();
        assert_eq!(choice.chart_exchange(), "Gate");
        assert!(!choice.set_chart_route(gate, None));
        assert_eq!(choice.chart_revision, 1);
        assert!(choice.accepts_chart("CRWV", "Gate", 1));
        assert!(!choice.accepts_chart("BTC", "Gate", 1));
        assert!(!choice.accepts_chart("CRWV", "OKX", 1));
        assert!(!choice.set_chart_route(gate, Some("http://localhost:8000".into())));
        assert_eq!(choice.chart_revision, 2);
        assert!(choice.set_chart_route(Some((ExchangeKind::Gate, MarketKind::Spot)), None));
        assert_eq!(choice.chart_revision, 3);
        assert!(!choice.accepts_chart("CRWV", "Gate", 2));
        assert!(choice.set_chart_route(None, None));
        assert_eq!(choice.chart_exchange(), "OKX");
        assert_eq!(choice.chart_revision, 4);
    }

    #[test]
    fn failed_live_requests_never_substitute_another_instrument() {
        for (venue, kind, path, key, pair) in [
            (
                "Gate",
                MarketKind::Perpetual,
                "/futures/usdt/candlesticks",
                "contract",
                "CRWV_USDT",
            ),
            (
                "Gate",
                MarketKind::Spot,
                "/spot/candlesticks",
                "currency_pair",
                "CRWV_USDT",
            ),
            (
                "Binance",
                MarketKind::Perpetual,
                "/fapi/v1/klines",
                "symbol",
                "CRWVUSDT",
            ),
            (
                "Binance",
                MarketKind::Spot,
                "/api/v3/klines",
                "symbol",
                "CRWVUSDT",
            ),
            (
                "OKX",
                MarketKind::Perpetual,
                "/market/candles",
                "instId",
                "CRWV-USDT-SWAP",
            ),
            (
                "OKX",
                MarketKind::Spot,
                "/market/candles",
                "instId",
                "CRWV-USDT",
            ),
        ] {
            let mut count = 0;
            let rows = fetch_raw_candles(
                |url, params| {
                    count += 1;
                    assert!(url.ends_with(path));
                    assert!(params.contains(&(key, pair)));
                    None
                },
                (venue, Some(kind)),
                "CRWV",
                Period::Minute,
                "1m",
                16,
                1,
            );
            assert!(rows.is_empty());
            assert!(count > 0);
        }
    }

    #[test]
    fn gate_second_keeps_contract_across_pages_and_dashboard_still_falls_back() {
        for kind in [None, Some(MarketKind::Perpetual)] {
            let mut calls = Vec::new();
            let rows = fetch_raw_candles(
                |url, params| {
                    calls.push(url.to_owned());
                    if url.contains("/spot/") {
                        return None;
                    }
                    assert!(params.contains(&("contract", "CRWV_USDT")));
                    assert!(params.contains(&("interval", "1s")));
                    let t = if params.iter().any(|(k, _)| *k == "to") {
                        99
                    } else {
                        100
                    };
                    Some(serde_json::json!([{"t":t,"o":"48","h":"49","l":"47","c":"48","v":0}]))
                },
                ("Gate", kind),
                "CRWV",
                Period::Second,
                "1s",
                1,
                2,
            );
            assert_eq!(calls.len(), if kind.is_some() { 2 } else { 3 });
            assert_eq!(rows.len(), 2);
            assert_eq!(parse_candle(&rows[1], "Gate").unwrap().stamp, 99000);
        }
    }

    #[test]
    #[ignore = "Requires Gate public market data"]
    fn gate_live_crwv_history_and_incremental_refresh() {
        let proxy = system_proxy_url();
        let agent = virtual_diary::build_http_agent(8, proxy.as_deref());
        let mut http = CandleHttp {
            agent: &agent,
            kind: Some(MarketKind::Perpetual),
            error: None,
        };
        for period in [Period::Second, Period::Minute, Period::HalfHour] {
            let mut feed = ChartFeed::default();
            for _ in 0..2 {
                assert!(
                    feed.refresh(&mut http, "Gate", "CRWV", period),
                    "{period:?} {:?}",
                    http.error
                );
                let bars = feed.display("CRWV", period, None);
                assert!(bars.len() > 20);
                assert!(bars.windows(2).all(|w| w[0].stamp < w[1].stamp));
                assert_eq!(
                    bars.last().unwrap().stamp - bars[bars.len() - 2].stamp,
                    period.base_step_secs() * 1000
                );
            }
        }
    }

    #[test]
    fn parses_gate_and_okx_derivatives_snapshots() {
        let gate_contract = serde_json::json!({
            "mark_price": "50000.0",
            "funding_rate": "0.000036",
            "funding_rate_indicative": "0.000040",
            "position_size": 200000000,
            "quanto_multiplier": "0.0001"
        });
        let gate_hist = serde_json::json!([
            {"t": 1796860800, "r": "0.000036"},
            {"t": 1796832000, "r": "-0.000034"},
            {"t": 1796803200, "r": "-0.000071"}
        ]);
        let g = parse_gate_derivatives(&gate_contract, Some(&gate_hist), 123).expect("gate deriv");
        assert_eq!(g.source, "Gate");
        assert!((g.funding_rate - 0.000040).abs() < 1e-9);
        assert_eq!(g.recent_rates.len(), 3);
        assert!((g.open_interest_usd.unwrap() - 1_000_000_000.0).abs() < 1.0);

        let okx_cur = serde_json::json!({"code": "0", "data": [{"fundingRate": "-0.000042"}]});
        let okx_oi = serde_json::json!({"code": "0", "data": [{"oiUsd": "1541781494.1"}]});
        let okx_hist = serde_json::json!({"code": "0", "data": [{"fundingRate": "0.000020"}, {"fundingRate": "-0.000050"}]});
        let o = parse_okx_derivatives(&okx_cur, Some(&okx_oi), Some(&okx_hist), 456).expect("okx deriv");
        assert_eq!(o.source, "OKX");
        assert!((o.funding_rate + 0.000042).abs() < 1e-9);
        assert_eq!(o.recent_rates.len(), 2);
        assert!((o.open_interest_usd.unwrap() - 1_541_781_494.1).abs() < 1.0);
    }

    #[test]
    fn parses_macos_scutil_proxy_output() {
        let sample = r#"
<dictionary> {
  HTTPEnable : 1
  HTTPPort : 10901
  HTTPProxy : 127.0.0.1
  HTTPSEnable : 1
  HTTPSPort : 10901
  HTTPSProxy : 127.0.0.1
}
"#;
        assert_eq!(
            parse_macos_scutil_proxy(sample).as_deref(),
            Some("http://127.0.0.1:10901")
        );
        assert_eq!(parse_macos_scutil_proxy("HTTPEnable : 0\nHTTPSEnable : 0"), None);
    }

    #[test]
    fn incremental_daily_updates_rebuild_the_current_four_day_candle() {
        let bar = |day, high, close| Candle {
            stamp: day * DAY_MS,
            open: 10.0,
            high,
            low: 8.0,
            close,
            volume: Some(10.0),
            taker_buy_volume: None,
        };
        let mut cache = vec![bar(0, 14.0, 12.0), bar(1, 30.0, 13.0), bar(2, 18.0, 15.0)];
        merge_recent(&mut cache, vec![bar(2, 21.0, 20.0)], Period::FourDays);
        let feed = ChartFeed {
            source: "Binance".into(),
            candles: cache,
        };
        let chart = feed.display("BTC", Period::FourDays, None);
        assert_eq!(chart.len(), 1);
        assert_eq!(chart[0].volume, Some(30.0));
        assert_eq!(
            [chart[0].open, chart[0].high, chart[0].low, chart[0].close],
            [10.0, 30.0, 8.0, 20.0]
        );
        assert_eq!(feed.candles.len(), 3);
    }

    #[test]
    fn custom_periods_aggregate_using_calendar_boundaries_and_ohlc() {
        let candle = |date: &str, open, high, low, close| Candle {
            stamp: NaiveDate::parse_from_str(date, "%Y-%m-%d")
                .unwrap()
                .and_hms_opt(0, 0, 0)
                .unwrap()
                .and_utc()
                .timestamp_millis(),
            open,
            high,
            low,
            close,
            volume: Some(10.0),
            taker_buy_volume: None,
        };
        let jan = candle("2025-01-01", 10.0, 14.0, 9.0, 13.0);
        let apr = candle("2025-04-01", 13.0, 20.0, 8.0, 18.0);
        let may = candle("2025-05-01", 18.0, 21.0, 16.0, 19.0);
        let next_year = candle("2026-01-01", 19.0, 23.0, 17.0, 22.0);
        let monthly = Period::FourMonths.aggregate(vec![jan, apr, may, next_year]);
        assert_eq!(monthly.len(), 3);
        assert_eq!(monthly[0].stamp, jan.stamp);
        assert_eq!(
            [
                monthly[0].open,
                monthly[0].high,
                monthly[0].low,
                monthly[0].close
            ],
            [10.0, 20.0, 8.0, 18.0]
        );
        assert_eq!(monthly[1].stamp, may.stamp);
        let yearly = Period::Year.aggregate(vec![jan, apr, may, next_year]);
        assert_eq!(yearly.len(), 2);
        assert_eq!(yearly[0].close, may.close);
        assert_eq!(yearly[1].stamp, next_year.stamp);
        let daily = Period::FourDays.aggregate(
            (0..=4)
                .map(|i| Candle {
                    stamp: i * DAY_MS,
                    ..jan
                })
                .collect(),
        );
        assert_eq!(
            daily.iter().map(|bar| bar.stamp).collect::<Vec<_>>(),
            [0, 4 * DAY_MS]
        );
    }

    #[test]
    fn periods_select_provider_intervals_without_substituting_month_lengths() {
        assert_eq!(Period::Second.interval("Binance"), Some("1s"));
        assert_eq!(Period::Second.interval("OKX"), None);
        assert_eq!(Period::Second.interval("Gate"), Some("1s"));
        assert_eq!(Period::Month.interval("Gate"), Some("30d"));
        assert_eq!(Period::FourDays.interval("Gate"), Some("1d"));
        assert_eq!(Period::FourMonths.interval("OKX"), Some("1Mutc"));
        assert_eq!(Period::Year.interval("Binance"), Some("1M"));
        assert_eq!(Period::Hour.base_step_secs(), 3_600);
        assert_eq!(Period::FourDays.base_step_secs(), 86_400);
    }

    #[test]
    fn normalizes_candle_fields_and_inverts_usdt_range() {
        let gate = serde_json::json!(["1700000000", "100", "4", "5", "2", "3", "50", "true"]);
        let okx = serde_json::json!(["1700000000000", "3", "5", "2", "4", "50"]);
        let binance = serde_json::json!([
            1700000000000_i64,
            "3",
            "5",
            "2",
            "4",
            "50",
            1700000059999_i64,
            "200",
            37,
            "31"
        ]);
        for (market, row) in [("Gate", gate), ("OKX", okx), ("Binance", binance)] {
            let candle = parse_candle(&row, market).unwrap();
            assert_eq!(candle.volume, Some(50.0));
            assert_eq!(
                candle.taker_buy_volume,
                (market == "Binance").then_some(31.0)
            );
            let candle = candle.inverted(10.0);
            assert_eq!(candle.volume, None);
            assert_eq!(candle.taker_buy_volume, None);
            assert_eq!(candle.stamp, 1700000000000);
            assert_eq!(
                [candle.open, candle.high, candle.low, candle.close],
                [10.0 / 3.0, 5.0, 2.0, 2.5]
            );
        }
    }

    #[test]
    fn parses_three_exchanges() {
        let now = Utc::now().timestamp_millis();
        let gate = serde_json::json!({"last":"200","change_percentage":"-2","high_24h":"230","low_24h":"180"});
        let okx = serde_json::json!({"last":"200","open24h":"100","high24h":"230","low24h":"90","ts":now.to_string()});
        let bin = serde_json::json!({"lastPrice":"200","priceChangePercent":"1","highPrice":"230","lowPrice":"180","closeTime":now});
        assert_eq!(parse_row(&gate, "Gate", now).unwrap().change, -2.0);
        assert_eq!(parse_row(&okx, "OKX", now).unwrap().change, 100.0);
        assert!(parse_row(&bin, "Binance", now + 61_000).is_none());
    }

    #[test]
    fn parses_windows_proxy_server_variants() {
        assert_eq!(
            parse_windows_proxy_server("127.0.0.1:8800").as_deref(),
            Some("http://127.0.0.1:8800")
        );
        assert_eq!(
            parse_windows_proxy_server("http=127.0.0.1:7890;https=127.0.0.1:7891").as_deref(),
            Some("http://127.0.0.1:7891")
        );
        assert_eq!(
            parse_windows_proxy_server("http=127.0.0.1:7890;socks=127.0.0.1:1080").as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert_eq!(
            parse_windows_proxy_server("socks=127.0.0.1:1080"),
            None
        );
    }

    #[test]
    fn computes_orderbook_depth_imbalance() {
        let bids = vec![
            serde_json::json!(["100.0", "30.0"]),
            serde_json::json!(["99.5", "20.0"]),
        ];
        let asks = vec![
            serde_json::json!(["100.5", "10.0"]),
            serde_json::json!(["101.0", "10.0"]),
        ];
        let imb = parse_orderbook_imbalance(&bids, &asks).expect("imbalance");
        assert!(imb > 0.4 && imb < 0.5, "got {imb}");
    }
}
