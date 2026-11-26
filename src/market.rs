use crate::model::EXCHANGES;
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use serde_json::Value;
use std::{
    collections::HashMap,
    sync::{mpsc, Arc, Mutex},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub struct Quote {
    pub price: f64,
    pub change: f64,
    pub high: f64,
    pub low: f64,
    pub stamp: i64,
}

type Quotes = HashMap<String, Quote>;

#[derive(Clone, Default)]
pub struct Selection {
    pub preferred: String,
    pub actual: String,
    pub assets: Vec<String>,
    pub chart_asset: String,
    pub chart_revision: u64,
    pub chart_period: Period,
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
    Chart {
        revision: u64,
        requested: String,
        source: String,
        asset: String,
        candles: Vec<Candle>,
    },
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

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(4))
        .build()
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
                get(
                    agent,
                    &format!("{host}/market/ticker"),
                    &[("instId", &symbols[0])],
                )?
            } else {
                get(
                    agent,
                    &format!("{host}/market/tickers"),
                    &[("instType", "SPOT")],
                )?
            };
            (result["code"] == "0")
                .then(|| result["data"].as_array().cloned())
                .flatten()
        }),
        "Gate" => {
            if symbols.len() == 1 {
                get(
                    agent,
                    &format!("{GATE}/spot/tickers"),
                    &[("currency_pair", &symbols[0])],
                )?
                .as_array()
                .cloned()
            } else if symbols.len() <= 8 {
                Some(thread::scope(|scope| {
                    let requests: Vec<_> = symbols
                        .iter()
                        .map(|symbol| {
                            scope.spawn(move || {
                                get(
                                    agent,
                                    &format!("{GATE}/spot/tickers"),
                                    &[("currency_pair", symbol)],
                                )?
                                .as_array()
                                .cloned()
                            })
                        })
                        .collect();
                    requests
                        .into_iter()
                        .filter_map(|job| job.join().ok().flatten())
                        .flatten()
                        .collect()
                }))
            } else {
                get(agent, &format!("{GATE}/spot/tickers"), &[])?
                    .as_array()
                    .cloned()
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
                    // Isolate invalid symbols so one delisting does not suppress the entire list.
                    rows.extend(thread::scope(|scope| {
                        let requests: Vec<_> = batch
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
                        requests
                            .into_iter()
                            .filter_map(|job| job.join().ok().flatten())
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
    (price > 0.0 && high > 0.0 && low > 0.0 && now - stamp <= 60_000).then_some(Quote {
        price,
        change,
        high,
        low,
        stamp,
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
        .filter_map(|row| Some((row[name].as_str()?, row)))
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

const DAY_MS: i64 = 86_400_000;
const HISTORY_LIMIT: usize = 900;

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
}

fn parse_candle(row: &Value, market: &str, inverse_rate: Option<f64>) -> Option<Candle> {
    let (fields, time_scale) = if market == "Gate" {
        ([5, 3, 4, 2], 1000)
    } else {
        ([1, 2, 3, 4], 1)
    };
    let price = |index: usize| float(&row[index]).filter(|value| *value > 0.0);
    let [open, high, low, close] = fields;
    let mut candle = Candle {
        stamp: (float(&row[0])? as i64).checked_mul(time_scale)?,
        open: price(open)?,
        high: price(high)?,
        low: price(low)?,
        close: price(close)?,
    };
    if candle.high < candle.open.max(candle.close) || candle.low > candle.open.min(candle.close) {
        return None;
    }
    if let Some(rate) = inverse_rate {
        candle.open = rate / candle.open;
        candle.close = rate / candle.close;
        (candle.low, candle.high) = (rate / candle.high, rate / candle.low);
    }
    Some(candle)
}

fn okx_candles(agent: &ureq::Agent, asset: &str, interval: &str, pages: usize) -> Vec<Value> {
    let pair = symbol(asset, "-");
    let mut rows = Vec::new();
    let mut cursor = String::new();
    for _ in 0..pages {
        let mut params = vec![
            ("instId", pair.as_str()),
            ("bar", interval),
            ("limit", "300"),
        ];
        if !cursor.is_empty() {
            params.push(("after", cursor.as_str()));
        }
        let Some(page) = OKX.into_iter().find_map(|host| {
            let result = get(agent, &format!("{host}/market/candles"), &params)?;
            result["data"]
                .as_array()
                .filter(|rows| !rows.is_empty())
                .cloned()
        }) else {
            break;
        };
        let Some(oldest) = page
            .iter()
            .filter_map(|row| float(&row[0]).map(|v| v as i64))
            .min()
        else {
            break;
        };
        let next = oldest.to_string();
        if next == cursor {
            break;
        }
        rows.extend(page);
        cursor = next;
    }
    rows
}

fn binance_candles(
    agent: &ureq::Agent,
    asset: &str,
    interval: &str,
    limit: usize,
    pages: usize,
) -> Vec<Value> {
    let pair = symbol(asset, "");
    let mut rows = Vec::new();
    let mut end = String::new();
    let requested = limit.to_string();
    for _ in 0..pages {
        let mut params = vec![
            ("symbol", pair.as_str()),
            ("interval", interval),
            ("limit", requested.as_str()),
        ];
        if !end.is_empty() {
            params.push(("endTime", end.as_str()));
        }
        let Some(page) = BINANCE.into_iter().find_map(|host| {
            get(agent, &format!("{host}/api/v3/klines"), &params)?
                .as_array()
                .cloned()
        }) else {
            break;
        };
        let oldest = page
            .first()
            .and_then(|row| float(&row[0]))
            .map(|v| v as i64);
        let short = page.len() < limit;
        rows.extend(page);
        let Some(oldest) = oldest.filter(|_| !short) else {
            break;
        };
        end = (oldest - 1).to_string();
    }
    rows
}

fn gate_candles(
    agent: &ureq::Agent,
    asset: &str,
    interval: &str,
    limit: usize,
    pages: usize,
) -> Vec<Value> {
    let pair = symbol(asset, "_");
    let url = format!("{GATE}/spot/candlesticks");
    let mut rows: Vec<Value> = get(
        agent,
        &url,
        &[
            ("currency_pair", &pair),
            ("interval", interval),
            ("limit", &limit.to_string()),
        ],
    )
    .and_then(|value| value.as_array().cloned())
    .unwrap_or_default();
    for _ in 1..pages {
        let Some(oldest) = rows
            .iter()
            .filter_map(|row| float(&row[0]).map(|v| v as i64))
            .min()
        else {
            break;
        };
        let from = (oldest - limit as i64 * 86400).to_string();
        let to = (oldest - 1).to_string();
        let Some(page) = get(
            agent,
            &url,
            &[
                ("currency_pair", &pair),
                ("interval", interval),
                ("from", &from),
                ("to", &to),
            ],
        )
        .and_then(|value| value.as_array().filter(|rows| !rows.is_empty()).cloned()) else {
            break;
        };
        rows.extend(page);
    }
    rows
}

fn history(
    agent: &ureq::Agent,
    market: &str,
    asset: &str,
    period: Period,
    fx: Option<f64>,
    limit: usize,
) -> Vec<Candle> {
    let Some(interval) = period.interval(market) else {
        return Vec::new();
    };
    let inverse_rate = if asset == "USDT" {
        let Some(rate) = fx else { return Vec::new() };
        Some(rate)
    } else {
        None
    };
    let rows = match market {
        "OKX" => okx_candles(
            agent,
            asset,
            interval,
            if period == Period::FourDays { 9 } else { 3 },
        ),
        "Gate" => gate_candles(
            agent,
            asset,
            interval,
            limit,
            if period == Period::FourDays { 3 } else { 1 },
        ),
        _ => binance_candles(
            agent,
            asset,
            interval,
            limit,
            if period == Period::FourDays { 3 } else { 1 },
        ),
    };
    let mut candles: Vec<_> = rows
        .iter()
        .filter_map(|row| parse_candle(row, market, inverse_rate))
        .collect();
    candles.sort_unstable_by_key(|candle| candle.stamp);
    candles.dedup_by_key(|candle| candle.stamp);
    period.aggregate(candles)
}

fn update_seconds(
    agent: &ureq::Agent,
    market: &str,
    asset: &str,
    rate: Option<f64>,
    cached: &mut Vec<Candle>,
) -> Vec<Candle> {
    let mut recent = history(
        agent,
        market,
        asset,
        Period::Second,
        rate,
        if cached.is_empty() { HISTORY_LIMIT } else { 16 },
    );
    if let (Some(first), Some(last)) = (recent.first(), cached.last()) {
        if first.stamp > last.stamp + 1000 {
            recent = history(agent, market, asset, Period::Second, rate, HISTORY_LIMIT);
        }
    }
    let Some(first) = recent.first() else {
        return Vec::new();
    };
    cached.truncate(cached.partition_point(|bar| bar.stamp < first.stamp));
    cached.extend(recent);
    let excess = cached.len().saturating_sub(HISTORY_LIMIT);
    cached.drain(..excess);
    cached.clone()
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
    ctx: eframe::egui::Context,
) -> mpsc::Receiver<Event> {
    let (tx, rx) = mpsc::channel();
    let fx = Arc::new(Mutex::new(None));
    {
        let (tx, ctx, selection, fx) = (tx.clone(), ctx.clone(), selection.clone(), fx.clone());
        thread::spawn(move || {
            let agent = agent();
            let mut actual = String::new();
            let mut desired = String::new();
            let mut retry = Instant::now();
            let mut probe: Option<mpsc::Receiver<(String, Quotes)>> = None;
            let mut supplement_at = Instant::now();
            loop {
                let start = Instant::now();
                let request = selection.lock().unwrap().clone();
                let rate = *fx.lock().unwrap();
                if request.assets.is_empty() {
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
                    // Let the preferred exchange start first, then race a backup source.
                    let (send, recv) = mpsc::channel();
                    let (first, assets, agent_copy) =
                        (desired.clone(), request.assets.clone(), agent.clone());
                    let first_sender = send.clone();
                    thread::spawn(move || {
                        let data = quotes(&agent_copy, &first, &assets, rate);
                        let _ = first_sender.send((first, data));
                    });
                    if let Ok((source, data)) = recv.recv_timeout(Duration::from_millis(400)) {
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
                        let (assets, agent_copy) = (request.assets.clone(), agent.clone());
                        thread::spawn(move || {
                            let data = quotes(&agent_copy, &backup, &assets, rate);
                            let _ = send.send((backup, data));
                        });
                        for (source, data) in recv.iter() {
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
                            (desired.clone(), request.assets.clone(), agent.clone());
                        thread::spawn(move || {
                            let data = quotes(&agent_copy, &source, &assets, rate);
                            let _ = send.send((source, data));
                        });
                        probe = Some(recv);
                    }
                    if response.is_empty() {
                        response = quotes(&agent, &actual, &request.assets, rate);
                    }
                }
                if response.is_empty() {
                    for market in EXCHANGES
                        .into_iter()
                        .filter(|name| *name != actual && *name != desired)
                    {
                        response = quotes(&agent, market, &request.assets, rate);
                        if !response.is_empty() {
                            actual = market.to_owned();
                            break;
                        }
                    }
                }
                let missing: Vec<_> = request
                    .assets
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
                if !missing.is_empty() && Instant::now() >= supplement_at {
                    supplement_at = Instant::now() + Duration::from_secs(25);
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
                        emit(&tx, &ctx, Event::Supplement(result));
                    });
                }
                thread::sleep(Duration::from_secs(1).saturating_sub(start.elapsed()));
            }
        });
    }
    {
        let (tx, ctx, fx) = (tx.clone(), ctx.clone(), fx.clone());
        thread::spawn(move || {
            let agent = agent();
            let mut fx_at = Instant::now();
            let mut reference_at = Instant::now();
            let mut fear_at = Instant::now();
            loop {
                if Instant::now() >= fx_at {
                    let rate = get(&agent, "https://api.frankfurter.dev/v2/rate/USD/CNY", &[])
                        .and_then(|data| {
                            let date = chrono::NaiveDate::parse_from_str(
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
                        *fx.lock().unwrap() = Some(rate);
                        reference_at = Instant::now();
                    }
                    fx_at = Instant::now()
                        + Duration::from_secs(if rate.is_some() { 1800 } else { 30 });
                }
                let usd = *fx.lock().unwrap();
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
    thread::spawn(move || {
        let agent = agent();
        let mut previous = (String::new(), String::new(), 0);
        let mut next = Instant::now();
        let mut seconds: Vec<Candle> = Vec::new();
        let mut second_source = String::new();
        let mut cached_rate = None;
        loop {
            let choice = selection.lock().unwrap().clone();
            let requested = if choice.actual.is_empty() {
                choice.preferred
            } else {
                choice.actual
            };
            let key = (requested, choice.chart_asset, choice.chart_revision);
            if !key.1.is_empty() && (previous != key || Instant::now() >= next) {
                let rate = *fx.lock().unwrap();
                let period = choice.chart_period;
                let mut source = key.0.clone();
                if previous != key {
                    second_source.clear();
                }
                if previous != key || (key.1 == "USDT" && rate != cached_rate) {
                    seconds.clear();
                }
                cached_rate = rate;
                let mut candles = if period == Period::Second {
                    if !second_source.is_empty() {
                        source.clone_from(&second_source);
                    } else if period.interval(&source).is_none() {
                        source = "Binance".into();
                    }
                    let mut candles = update_seconds(&agent, &source, &key.1, rate, &mut seconds);
                    if candles.is_empty() {
                        let fallback = if source == "Gate" { "Binance" } else { "Gate" };
                        let mut fresh = Vec::new();
                        candles = update_seconds(&agent, fallback, &key.1, rate, &mut fresh);
                        if !candles.is_empty() {
                            source = fallback.into();
                            seconds = fresh;
                        }
                    }
                    if !candles.is_empty() {
                        second_source.clone_from(&source);
                    }
                    candles
                } else {
                    history(&agent, &source, &key.1, period, rate, HISTORY_LIMIT)
                };
                if candles.is_empty() && period != Period::Second {
                    for fallback in EXCHANGES.into_iter().filter(|market| *market != key.0) {
                        candles = history(&agent, fallback, &key.1, period, rate, HISTORY_LIMIT);
                        if !candles.is_empty() {
                            source = fallback.into();
                            break;
                        }
                    }
                }
                next = Instant::now()
                    + Duration::from_secs(if candles.is_empty() {
                        10
                    } else if period == Period::Second {
                        1
                    } else {
                        30
                    });
                previous = key.clone();
                if !emit(
                    &tx,
                    &ctx,
                    Event::Chart {
                        revision: key.2,
                        requested: key.0,
                        source,
                        asset: key.1,
                        candles,
                    },
                ) {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(250));
        }
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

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
    }
    #[test]
    fn normalizes_candle_fields_and_inverts_usdt_range() {
        let gate = serde_json::json!(["1700000000", "100", "4", "5", "2", "3", "50", "true"]);
        let okx = serde_json::json!(["1700000000000", "3", "5", "2", "4"]);
        let binance = serde_json::json!([1700000000000_i64, "3", "5", "2", "4"]);
        for (market, row) in [("Gate", gate), ("OKX", okx), ("Binance", binance)] {
            let candle = parse_candle(&row, market, Some(10.0)).unwrap();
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
}
