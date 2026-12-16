//! Unified exchange connectivity layer for Gate.io, Binance, and OKX.
//!
//! Provides:
//! - Normalized market data fetching (K-lines, top-N order book, ticker) across all three venues.
//! - Cryptographic request signing for authenticated order placement:
//!   - Binance Spot v3: HMAC-SHA256 hex query signature (`X-MBX-APIKEY`)
//!   - OKX v5: HMAC-SHA256 Base64 signature (`OK-ACCESS-KEY` / `SIGN` / `TIMESTAMP` / `PASSPHRASE`)
//!   - Gate.io v4: HMAC-SHA512 hex signature over SHA-512 hashed payload (`KEY` / `Timestamp` / `SIGN`)
//! - Strict safety boundary: defaults to Dry-Run signed payload generation; sending a real order
//!   requires BOTH `live_enabled == true` AND the environment variable `VIRTUAL_DIARY_ALLOW_LIVE=1`.

use base64::{engine::general_purpose::STANDARD as BASE64, Engine as _};
use chrono::{DateTime, Utc};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256, Sha512};
use std::collections::BTreeMap;

type HmacSha256 = Hmac<Sha256>;
type HmacSha512 = Hmac<Sha512>;

const BINANCE_DATA_HOSTS: [&str; 2] = [
    "https://data-api.binance.vision",
    "https://api.binance.com",
];
const BINANCE_TRADE_HOST: &str = "https://api.binance.com";
const BINANCE_FUTURES_HOST: &str = "https://fapi.binance.com";
const OKX_HOSTS: [&str; 2] = ["https://www.okx.com", "https://openapi.okx.com"];
const GATE_HOST: &str = "https://api.gateio.ws";

/// Environment flag required in addition to `live_enabled == true` before any real order is sent.
pub const LIVE_UNLOCK_ENV: &str = "VIRTUAL_DIARY_ALLOW_LIVE";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MarketKind {
    #[default]
    Spot,
    Perpetual,
}

impl MarketKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Spot => "现货",
            Self::Perpetual => "永续合约",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum MarginMode {
    #[default]
    Isolated,
    Cross,
}

impl MarginMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Isolated => "逐仓",
            Self::Cross => "全仓",
        }
    }

    pub fn binance_code(self) -> &'static str {
        match self {
            Self::Isolated => "ISOLATED",
            Self::Cross => "CROSSED",
        }
    }

    pub fn okx_code(self) -> &'static str {
        match self {
            Self::Isolated => "isolated",
            Self::Cross => "cross",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ExchangeKind {
    #[default]
    Binance,
    Okx,
    Gate,
}

impl ExchangeKind {
    pub const ALL: [Self; 3] = [Self::Binance, Self::Okx, Self::Gate];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Binance => "binance",
            Self::Okx => "okx",
            Self::Gate => "gate",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Binance => "Binance",
            Self::Okx => "OKX",
            Self::Gate => "Gate.io",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "binance" | "bn" => Some(Self::Binance),
            "okx" | "okex" => Some(Self::Okx),
            "gate" | "gate.io" | "gateio" => Some(Self::Gate),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum KlineInterval {
    M1,
    M5,
    M15,
    #[default]
    H1,
    H4,
    D1,
}

impl KlineInterval {
    pub const ALL: [Self; 6] = [Self::M1, Self::M5, Self::M15, Self::H1, Self::H4, Self::D1];

    pub fn label(self) -> &'static str {
        match self {
            Self::M1 => "1m",
            Self::M5 => "5m",
            Self::M15 => "15m",
            Self::H1 => "1h",
            Self::H4 => "4h",
            Self::D1 => "1d",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "1m" => Some(Self::M1),
            "5m" => Some(Self::M5),
            "15m" => Some(Self::M15),
            "1h" => Some(Self::H1),
            "4h" => Some(Self::H4),
            "1d" | "1day" => Some(Self::D1),
            _ => None,
        }
    }

    pub fn binance_code(self) -> &'static str {
        self.label()
    }

    pub fn okx_code(self) -> &'static str {
        match self {
            Self::M1 => "1m",
            Self::M5 => "5m",
            Self::M15 => "15m",
            Self::H1 => "1H",
            Self::H4 => "4H",
            Self::D1 => "1D",
        }
    }

    pub fn gate_code(self) -> &'static str {
        self.label()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MarketCandle {
    pub open_time_ms: i64,
    pub open: f64,
    pub high: f64,
    pub low: f64,
    pub close: f64,
    pub volume: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OrderBookLevel {
    pub price: f64,
    pub size: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OrderBook {
    pub exchange: ExchangeKind,
    pub symbol: String,
    pub timestamp_ms: i64,
    /// Descending by price (best bid first).
    pub bids: Vec<OrderBookLevel>,
    /// Ascending by price (best ask first).
    pub asks: Vec<OrderBookLevel>,
}

impl OrderBook {
    pub fn best_bid(&self) -> Option<f64> {
        self.bids.first().map(|l| l.price).filter(|p| *p > 0.0)
    }

    pub fn best_ask(&self) -> Option<f64> {
        self.asks.first().map(|l| l.price).filter(|p| *p > 0.0)
    }

    pub fn mid_price(&self) -> Option<f64> {
        match (self.best_bid(), self.best_ask()) {
            (Some(b), Some(a)) => Some((b + a) * 0.5),
            (Some(b), None) => Some(b),
            (None, Some(a)) => Some(a),
            (None, None) => None,
        }
    }

    /// Bid-ask spread in basis points (`(ask - bid) / mid * 10_000`).
    pub fn spread_bps(&self) -> Option<f64> {
        let bid = self.best_bid()?;
        let ask = self.best_ask()?;
        let mid = (bid + ask) * 0.5;
        if mid <= 0.0 {
            return None;
        }
        Some(((ask - bid) / mid) * 10_000.0)
    }

    /// Top-N notional imbalance `(bid_usd - ask_usd) / (bid_usd + ask_usd)` in `[-1.0, 1.0]`.
    pub fn depth_imbalance(&self, levels: usize) -> Option<f64> {
        let bid_usd: f64 = self
            .bids
            .iter()
            .take(levels)
            .map(|l| l.price * l.size)
            .sum();
        let ask_usd: f64 = self
            .asks
            .iter()
            .take(levels)
            .map(|l| l.price * l.size)
            .sum();
        let total = bid_usd + ask_usd;
        if total <= 0.0 {
            return None;
        }
        Some(((bid_usd - ask_usd) / total).clamp(-1.0, 1.0))
    }

    /// Walks the book for a market order of `quantity` base units.
    /// Returns `(vwap_price, slippage_bps_vs_mid)`.
    pub fn estimate_vwap_fill(&self, side: OrderSide, quantity: f64) -> Option<(f64, f64)> {
        if quantity <= 0.0 || !quantity.is_finite() {
            return None;
        }
        let levels = match side {
            OrderSide::Buy => &self.asks,
            OrderSide::Sell => &self.bids,
        };
        if levels.is_empty() {
            return None;
        }
        let mut remaining = quantity;
        let mut total_notional = 0.0;
        let mut last_price = levels[0].price;
        for level in levels {
            if level.price <= 0.0 || level.size <= 0.0 {
                continue;
            }
            last_price = level.price;
            let take = remaining.min(level.size);
            total_notional += take * level.price;
            remaining -= take;
            if remaining <= 1e-12 {
                break;
            }
        }
        if remaining > 1e-12 {
            // If order exceeds visible depth, price tail at worst visible level + 15 bps impact.
            let penalty = match side {
                OrderSide::Buy => 1.0015,
                OrderSide::Sell => 0.9985,
            };
            total_notional += remaining * last_price * penalty;
        }
        let vwap = total_notional / quantity;
        let mid = self.mid_price().unwrap_or(vwap);
        let slippage_bps = if mid > 0.0 {
            match side {
                OrderSide::Buy => ((vwap - mid) / mid) * 10_000.0,
                OrderSide::Sell => ((mid - vwap) / mid) * 10_000.0,
            }
        } else {
            0.0
        };
        Some((vwap, slippage_bps.max(0.0)))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum OrderSide {
    Buy,
    Sell,
}

impl OrderSide {
    pub fn as_upper(self) -> &'static str {
        match self {
            Self::Buy => "BUY",
            Self::Sell => "SELL",
        }
    }

    pub fn as_lower(self) -> &'static str {
        match self {
            Self::Buy => "buy",
            Self::Sell => "sell",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum OrderType {
    #[default]
    Market,
    Limit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum TimeInForce {
    #[default]
    Gtc,
    Ioc,
    Fok,
}

impl TimeInForce {
    pub fn as_upper(self) -> &'static str {
        match self {
            Self::Gtc => "GTC",
            Self::Ioc => "IOC",
            Self::Fok => "FOK",
        }
    }

    pub fn as_lower(self) -> &'static str {
        match self {
            Self::Gtc => "gtc",
            Self::Ioc => "ioc",
            Self::Fok => "fok",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OrderRequest {
    pub exchange: ExchangeKind,
    #[serde(default)]
    pub market_kind: MarketKind,
    /// Normalized asset or pair, e.g. `"BTC"`, `"BTC/USDT"`, `"BTCUSDT"`.
    pub symbol: String,
    pub side: OrderSide,
    pub order_type: OrderType,
    /// Base coin quantity (Spot & Binance Futures) or contract count (OKX SWAP & Gate USDT Futures).
    pub quantity: f64,
    pub price: Option<f64>,
    pub time_in_force: TimeInForce,
    pub reduce_only: bool,
    #[serde(default)]
    pub margin_mode: MarginMode,
    #[serde(default)]
    pub leverage: Option<f64>,
    pub client_order_id: Option<String>,
}

/// API credentials for authenticated exchange order signing.
/// Secrets are zeroed on drop.
#[derive(Clone, Debug)]
pub struct ExchangeCredentials {
    pub api_key: String,
    pub api_secret: String,
    pub passphrase: Option<String>,
}

impl Drop for ExchangeCredentials {
    fn drop(&mut self) {
        self.api_key.clear();
        self.api_secret.clear();
        if let Some(ref mut p) = self.passphrase {
            p.clear();
        }
    }
}

impl ExchangeCredentials {
    pub fn new(
        api_key: impl Into<String>,
        api_secret: impl Into<String>,
        passphrase: Option<String>,
    ) -> Self {
        Self {
            api_key: api_key.into().trim().to_owned(),
            api_secret: api_secret.into().trim().to_owned(),
            passphrase: passphrase.map(|p| p.trim().to_owned()).filter(|p| !p.is_empty()),
        }
    }

    /// Loads API credentials from environment variables for the given exchange:
    /// - Binance: `BINANCE_API_KEY`, `BINANCE_API_SECRET`
    /// - OKX: `OKX_API_KEY`, `OKX_API_SECRET`, `OKX_API_PASSPHRASE`
    /// - Gate.io: `GATE_API_KEY`, `GATE_API_SECRET`
    pub fn from_env(exchange: ExchangeKind) -> Option<Self> {
        let (k_var, s_var, p_var) = match exchange {
            ExchangeKind::Binance => ("BINANCE_API_KEY", "BINANCE_API_SECRET", None),
            ExchangeKind::Okx => ("OKX_API_KEY", "OKX_API_SECRET", Some("OKX_API_PASSPHRASE")),
            ExchangeKind::Gate => ("GATE_API_KEY", "GATE_API_SECRET", None),
        };
        let api_key = std::env::var(k_var).ok()?;
        let api_secret = std::env::var(s_var).ok()?;
        if api_key.trim().is_empty() || api_secret.trim().is_empty() {
            return None;
        }
        let passphrase = p_var.and_then(|v| std::env::var(v).ok());
        Some(Self::new(api_key, api_secret, passphrase))
    }

    pub fn is_valid(&self, exchange: ExchangeKind) -> bool {
        if self.api_key.is_empty() || self.api_secret.is_empty() {
            return false;
        }
        if exchange == ExchangeKind::Okx {
            return self.passphrase.as_deref().is_some_and(|p| !p.is_empty());
        }
        true
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ExchangeKeyEntry {
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub api_secret: String,
    #[serde(default)]
    pub passphrase: String,
}

impl Drop for ExchangeKeyEntry {
    fn drop(&mut self) {
        self.api_key.clear();
        self.api_secret.clear();
        self.passphrase.clear();
    }
}

/// Local exchange API credentials store saved under `default_exchange_keys_path()` (0600 on Unix).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ExchangeKeyStore {
    #[serde(default)]
    pub binance: ExchangeKeyEntry,
    #[serde(default)]
    pub okx: ExchangeKeyEntry,
    #[serde(default)]
    pub gate: ExchangeKeyEntry,
}

impl ExchangeKeyStore {
    pub fn load_default() -> Self {
        let path = crate::default_exchange_keys_path();
        let mut store: Self = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        // Fall back to environment variables for any exchange not yet saved locally.
        for ex in ExchangeKind::ALL {
            let entry = store.entry_mut(ex);
            if entry.api_key.trim().is_empty() || entry.api_secret.trim().is_empty() {
                if let Some(env_c) = ExchangeCredentials::from_env(ex) {
                    entry.api_key = env_c.api_key.clone();
                    entry.api_secret = env_c.api_secret.clone();
                    entry.passphrase = env_c.passphrase.clone().unwrap_or_default();
                }
            }
        }
        store
    }

    pub fn save_default(&self) -> Result<(), String> {
        let path = crate::default_exchange_keys_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("创建密钥目录失败: {e}"))?;
        }
        let body = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&path, body).map_err(|e| format!("保存交易所 API 密钥失败: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    }

    pub fn entry(&self, exchange: ExchangeKind) -> &ExchangeKeyEntry {
        match exchange {
            ExchangeKind::Binance => &self.binance,
            ExchangeKind::Okx => &self.okx,
            ExchangeKind::Gate => &self.gate,
        }
    }

    pub fn entry_mut(&mut self, exchange: ExchangeKind) -> &mut ExchangeKeyEntry {
        match exchange {
            ExchangeKind::Binance => &mut self.binance,
            ExchangeKind::Okx => &mut self.okx,
            ExchangeKind::Gate => &mut self.gate,
        }
    }

    pub fn credentials(&self, exchange: ExchangeKind) -> Option<ExchangeCredentials> {
        let e = self.entry(exchange);
        let c = ExchangeCredentials::new(
            &e.api_key,
            &e.api_secret,
            (!e.passphrase.trim().is_empty()).then(|| e.passphrase.clone()),
        );
        c.is_valid(exchange).then_some(c)
    }

    pub fn is_configured(&self, exchange: ExchangeKind) -> bool {
        self.credentials(exchange).is_some()
    }
}

/// Live perpetual contract specification (base coin value per 1 contract).
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct ContractSpec {
    /// Amount of base asset represented by 1 exchange contract (1.0 for Binance USD-M).
    pub ct_val: f64,
    /// Minimum order quantity in exchange units (contracts for OKX/Gate, base for Binance).
    pub min_size: f64,
    /// True when the exchange requires integer contract counts (Gate.io USDT perpetual).
    pub integer_contracts: bool,
}

impl Default for ContractSpec {
    fn default() -> Self {
        Self {
            ct_val: 1.0,
            min_size: 0.001,
            integer_contracts: false,
        }
    }
}

/// Active live perpetual futures position returned by Binance / OKX / Gate.io private API.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LivePerpPosition {
    pub exchange: ExchangeKind,
    pub symbol: String,
    /// True for Long, false for Short.
    pub is_long: bool,
    /// Absolute size in exchange units (base coins on Binance, contracts on OKX/Gate).
    pub size: f64,
    pub entry_price: f64,
    pub mark_price: f64,
    pub unrealized_pnl: f64,
    pub leverage: f64,
    pub liquidation_price: Option<f64>,
    pub margin_mode: MarginMode,
}

/// Real-time spot or perpetual account balance snapshot returned by the exchange private API.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LiveBalance {
    pub exchange: ExchangeKind,
    #[serde(default)]
    pub market_kind: MarketKind,
    pub base_symbol: String,
    pub usdt_available: f64,
    pub base_available: f64,
    #[serde(default)]
    pub positions: Vec<LivePerpPosition>,
    #[serde(default)]
    pub contract_spec: ContractSpec,
    pub updated_ms: i64,
}

/// Parsed receipt returned after submitting a real order to Binance / OKX / Gate.io.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LiveOrderReceipt {
    pub exchange: ExchangeKind,
    pub order_id: String,
    pub status: String,
    pub symbol: String,
    pub side: OrderSide,
    pub summary: String,
    pub raw_body: Value,
}

/// Complete HTTP request with cryptographic exchange signature attached.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedRequest {
    pub exchange: ExchangeKind,
    pub method: String,
    pub url: String,
    pub headers: BTreeMap<String, String>,
    pub body: String,
    pub dry_run: bool,
}

impl SignedRequest {
    /// Returns a copy with sensitive API keys and passphrases masked for UI/CLI display.
    pub fn redacted(&self) -> Self {
        let mut copy = self.clone();
        for (k, v) in copy.headers.iter_mut() {
            let lower = k.to_ascii_lowercase();
            if lower.contains("key") || lower.contains("passphrase") {
                *v = mask_secret(v);
            }
        }
        copy
    }
}

fn mask_secret(val: &str) -> String {
    let chars: Vec<char> = val.chars().collect();
    if chars.len() <= 6 {
        "***".to_owned()
    } else {
        let head: String = chars[..3].iter().collect();
        let tail: String = chars[chars.len() - 3..].iter().collect();
        format!("{head}***{tail}")
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum OrderSubmission {
    /// Default safe mode: request was validated & signed locally, NOT transmitted to live venue.
    DryRun(SignedRequest),
    /// Sent to live exchange after explicit opt-in (`live_enabled && VIRTUAL_DIARY_ALLOW_LIVE=1`).
    LiveResponse {
        exchange: ExchangeKind,
        status: u16,
        body: Value,
    },
}

/// Splits a user symbol like `"BTC"`, `"BTC/USDT"`, `"BTC-USDT"`, `"BTC_USDT"`, or `"BTCUSDT"`
/// into uppercase `(base, quote)`. Defaults quote to `"USDT"`.
pub fn normalize_pair(raw: &str) -> (String, String) {
    let clean = raw.trim().to_ascii_uppercase();
    for sep in ['/', '-', '_'] {
        if let Some((base, quote)) = clean.split_once(sep) {
            let b = base.trim();
            let q = quote.trim();
            if !b.is_empty() && !q.is_empty() {
                return (b.to_owned(), q.to_owned());
            }
        }
    }
    for quote in ["USDT", "USDC", "USD", "BTC", "ETH"] {
        if clean.len() > quote.len() && clean.ends_with(quote) {
            let base = &clean[..clean.len() - quote.len()];
            return (base.to_owned(), quote.to_owned());
        }
    }
    (clean, "USDT".to_owned())
}

pub fn format_symbol(exchange: ExchangeKind, symbol: &str) -> String {
    let (base, quote) = normalize_pair(symbol);
    match exchange {
        ExchangeKind::Binance => format!("{base}{quote}"),
        ExchangeKind::Okx => format!("{base}-{quote}"),
        ExchangeKind::Gate => format!("{base}_{quote}"),
    }
}

pub fn format_perpetual_symbol(exchange: ExchangeKind, symbol: &str) -> String {
    let (base, quote) = normalize_pair(symbol);
    match exchange {
        ExchangeKind::Binance => format!("{base}{quote}"),
        ExchangeKind::Okx => format!("{base}-{quote}-SWAP"),
        ExchangeKind::Gate => format!("{base}_{quote}"),
    }
}

pub fn fmt_decimal(value: f64) -> String {
    let s = format!("{value:.8}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn hmac_sha256_bytes(secret: &str, payload: &str) -> Vec<u8> {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC-SHA256 accepts any key length");
    mac.update(payload.as_bytes());
    mac.finalize().into_bytes().to_vec()
}

fn hmac_sha512_hex(secret: &str, payload: &str) -> String {
    let mut mac =
        HmacSha512::new_from_slice(secret.as_bytes()).expect("HMAC-SHA512 accepts any key length");
    mac.update(payload.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

fn sha512_hex(payload: &str) -> String {
    let mut hasher = Sha512::new();
    hasher.update(payload.as_bytes());
    hex::encode(hasher.finalize())
}

/// Pure cryptographic signer for Gate.io, Binance, and OKX order requests.
/// Accepts explicit `timestamp_ms` so unit tests can assert deterministic signature vectors.
pub fn build_signed_order_request(
    req: &OrderRequest,
    creds: &ExchangeCredentials,
    timestamp_ms: i64,
    dry_run: bool,
) -> Result<SignedRequest, String> {
    if !req.quantity.is_finite() || req.quantity <= 0.0 {
        return Err("下单数量必须大于 0".into());
    }
    if req.order_type == OrderType::Limit {
        let Some(p) = req.price else {
            return Err("限价单必须指定委托价格".into());
        };
        if !p.is_finite() || p <= 0.0 {
            return Err("限价单委托价格必须大于 0".into());
        }
    }
    if !creds.is_valid(req.exchange) {
        return Err(format!(
            "{} API 凭证不完整（请检查 API Key / Secret{}）",
            req.exchange.label(),
            if req.exchange == ExchangeKind::Okx {
                " / Passphrase"
            } else {
                ""
            }
        ));
    }

    match req.exchange {
        ExchangeKind::Binance => sign_binance_order(req, creds, timestamp_ms, dry_run),
        ExchangeKind::Okx => sign_okx_order(req, creds, timestamp_ms, dry_run),
        ExchangeKind::Gate => sign_gate_order(req, creds, timestamp_ms, dry_run),
    }
}

fn sign_binance_order(
    req: &OrderRequest,
    creds: &ExchangeCredentials,
    timestamp_ms: i64,
    dry_run: bool,
) -> Result<SignedRequest, String> {
    let is_perp = req.market_kind == MarketKind::Perpetual;
    let symbol = if is_perp {
        format_perpetual_symbol(ExchangeKind::Binance, &req.symbol)
    } else {
        format_symbol(ExchangeKind::Binance, &req.symbol)
    };
    let mut params = vec![
        ("symbol", symbol),
        ("side", req.side.as_upper().to_owned()),
        (
            "type",
            match req.order_type {
                OrderType::Market => "MARKET".to_owned(),
                OrderType::Limit => "LIMIT".to_owned(),
            },
        ),
        ("quantity", fmt_decimal(req.quantity)),
    ];
    if req.order_type == OrderType::Limit {
        params.push(("timeInForce", req.time_in_force.as_upper().to_owned()));
        params.push(("price", fmt_decimal(req.price.unwrap_or(0.0))));
    }
    if is_perp && req.reduce_only {
        params.push(("reduceOnly", "true".to_owned()));
    }
    if let Some(ref cid) = req.client_order_id {
        if !cid.trim().is_empty() {
            params.push(("newClientOrderId", cid.trim().to_owned()));
        }
    }
    params.push(("recvWindow", "5000".to_owned()));
    params.push(("timestamp", timestamp_ms.to_string()));

    let query: String = params
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&");
    let signature = hex::encode(hmac_sha256_bytes(&creds.api_secret, &query));
    let signed_query = format!("{query}&signature={signature}");

    let (host, path) = if is_perp {
        (
            BINANCE_FUTURES_HOST,
            if dry_run {
                "/fapi/v1/order/test"
            } else {
                "/fapi/v1/order"
            },
        )
    } else {
        (
            BINANCE_TRADE_HOST,
            if dry_run {
                "/api/v3/order/test"
            } else {
                "/api/v3/order"
            },
        )
    };
    let mut headers = BTreeMap::new();
    headers.insert("X-MBX-APIKEY".into(), creds.api_key.clone());
    headers.insert(
        "Content-Type".into(),
        "application/x-www-form-urlencoded".into(),
    );

    Ok(SignedRequest {
        exchange: ExchangeKind::Binance,
        method: "POST".into(),
        url: format!("{host}{path}?{signed_query}"),
        headers,
        body: String::new(),
        dry_run,
    })
}

fn sign_okx_order(
    req: &OrderRequest,
    creds: &ExchangeCredentials,
    timestamp_ms: i64,
    dry_run: bool,
) -> Result<SignedRequest, String> {
    let is_perp = req.market_kind == MarketKind::Perpetual;
    let inst_id = if is_perp {
        format_perpetual_symbol(ExchangeKind::Okx, &req.symbol)
    } else {
        format_symbol(ExchangeKind::Okx, &req.symbol)
    };
    let td_mode = if is_perp {
        req.margin_mode.okx_code()
    } else {
        "cash"
    };
    let ts_iso = DateTime::<Utc>::from_timestamp_millis(timestamp_ms)
        .unwrap_or_else(Utc::now)
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string();
    let request_path = "/api/v5/trade/order";

    let mut payload = json!({
        "instId": inst_id,
        "tdMode": td_mode,
        "side": req.side.as_lower(),
        "ordType": match req.order_type {
            OrderType::Market => "market",
            OrderType::Limit => match req.time_in_force {
                TimeInForce::Gtc => "limit",
                TimeInForce::Ioc => "ioc",
                TimeInForce::Fok => "fok",
            },
        },
        "sz": fmt_decimal(req.quantity),
    });
    if req.order_type == OrderType::Limit {
        payload["px"] = json!(fmt_decimal(req.price.unwrap_or(0.0)));
    } else if !is_perp {
        payload["tgtCcy"] = json!("base_ccy");
    }
    if req.reduce_only {
        payload["reduceOnly"] = json!(true);
    }
    if let Some(ref cid) = req.client_order_id {
        if !cid.trim().is_empty() {
            payload["clOrdId"] = json!(cid.trim());
        }
    }
    let body = payload.to_string();
    let prehash = format!("{ts_iso}POST{request_path}{body}");
    let sign = BASE64.encode(hmac_sha256_bytes(&creds.api_secret, &prehash));

    let mut headers = BTreeMap::new();
    headers.insert("OK-ACCESS-KEY".into(), creds.api_key.clone());
    headers.insert("OK-ACCESS-SIGN".into(), sign);
    headers.insert("OK-ACCESS-TIMESTAMP".into(), ts_iso);
    headers.insert(
        "OK-ACCESS-PASSPHRASE".into(),
        creds.passphrase.clone().unwrap_or_default(),
    );
    headers.insert("Content-Type".into(), "application/json".into());
    if dry_run {
        headers.insert("x-simulated-trading".into(), "1".into());
    }

    Ok(SignedRequest {
        exchange: ExchangeKind::Okx,
        method: "POST".into(),
        url: format!("{}{request_path}", OKX_HOSTS[0]),
        headers,
        body,
        dry_run,
    })
}

fn sign_gate_order(
    req: &OrderRequest,
    creds: &ExchangeCredentials,
    timestamp_ms: i64,
    dry_run: bool,
) -> Result<SignedRequest, String> {
    let ts_sec = (timestamp_ms / 1000).to_string();
    let is_perp = req.market_kind == MarketKind::Perpetual;
    let (full_path, mut payload) = if is_perp {
        let contract = format_perpetual_symbol(ExchangeKind::Gate, &req.symbol);
        let contracts = req.quantity.round().max(1.0) as i64;
        let signed_size = match req.side {
            OrderSide::Buy => contracts,
            OrderSide::Sell => -contracts,
        };
        let mut p = json!({
            "contract": contract,
            "size": signed_size,
            "price": match req.order_type {
                OrderType::Market => "0".to_owned(),
                OrderType::Limit => fmt_decimal(req.price.unwrap_or(0.0)),
            },
            "tif": match req.order_type {
                OrderType::Market => "ioc",
                OrderType::Limit => req.time_in_force.as_lower(),
            },
        });
        if req.reduce_only {
            p["reduce_only"] = json!(true);
        }
        ("/api/v4/futures/usdt/orders", p)
    } else {
        let currency_pair = format_symbol(ExchangeKind::Gate, &req.symbol);
        // Gate.io spot market BUY requires `amount` in quote currency (USDT),
        // while market SELL and limit orders take base currency quantity.
        let gate_amount = if req.order_type == OrderType::Market && req.side == OrderSide::Buy {
            req.price
                .filter(|p| p.is_finite() && *p > 0.0)
                .map(|p| req.quantity * p)
                .unwrap_or(req.quantity)
        } else {
            req.quantity
        };
        let mut p = json!({
            "currency_pair": currency_pair,
            "type": match req.order_type {
                OrderType::Market => "market",
                OrderType::Limit => "limit",
            },
            "account": "spot",
            "side": req.side.as_lower(),
            "amount": fmt_decimal(gate_amount),
            "time_in_force": match req.order_type {
                OrderType::Market => "ioc",
                OrderType::Limit => req.time_in_force.as_lower(),
            },
        });
        if req.order_type == OrderType::Limit {
            p["price"] = json!(fmt_decimal(req.price.unwrap_or(0.0)));
        }
        ("/api/v4/spot/orders", p)
    };
    if let Some(ref cid) = req.client_order_id {
        if !cid.trim().is_empty() {
            let text = if cid.starts_with("t-") {
                cid.trim().to_owned()
            } else {
                format!("t-{}", cid.trim())
            };
            payload["text"] = json!(text);
        }
    }

    let body = payload.to_string();
    let hashed_body = sha512_hex(&body);
    let sign_payload = format!("POST\n{full_path}\n\n{hashed_body}\n{ts_sec}");
    let sign = hmac_sha512_hex(&creds.api_secret, &sign_payload);

    let mut headers = BTreeMap::new();
    headers.insert("KEY".into(), creds.api_key.clone());
    headers.insert("Timestamp".into(), ts_sec);
    headers.insert("SIGN".into(), sign);
    headers.insert("Accept".into(), "application/json".into());
    headers.insert("Content-Type".into(), "application/json".into());

    Ok(SignedRequest {
        exchange: ExchangeKind::Gate,
        method: "POST".into(),
        url: format!("{GATE_HOST}{full_path}"),
        headers,
        body,
        dry_run,
    })
}

/// Checks whether the process explicitly allows real live order transmission.
pub fn live_execution_unlocked() -> bool {
    std::env::var(LIVE_UNLOCK_ENV)
        .map(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes" | "YES"))
        .unwrap_or(false)
}

/// Unified HTTP client for Gate.io, Binance, and OKX market data and controlled order dispatch.
pub struct ExchangeClient {
    agent: ureq::Agent,
}

impl ExchangeClient {
    pub fn new(manual_proxy: Option<&str>) -> Self {
        Self {
            agent: crate::build_http_agent(10, manual_proxy),
        }
    }

    fn get_json(&self, url: &str) -> Result<Value, String> {
        let resp = self
            .agent
            .get(url)
            .set("Accept", "application/json")
            .set("User-Agent", "virtual-diary/2.22")
            .call()
            .map_err(|e| format!("HTTP 请求失败 ({url}): {e}"))?;
        resp.into_json::<Value>()
            .map_err(|e| format!("JSON 解析失败 ({url}): {e}"))
    }

    /// Fetches normalized K-lines from the requested exchange.
    pub fn fetch_klines(
        &self,
        exchange: ExchangeKind,
        symbol: &str,
        interval: KlineInterval,
        limit: usize,
    ) -> Result<Vec<MarketCandle>, String> {
        let limit = limit.clamp(5, 500);
        match exchange {
            ExchangeKind::Binance => self.fetch_binance_klines(symbol, interval, limit),
            ExchangeKind::Okx => self.fetch_okx_klines(symbol, interval, limit),
            ExchangeKind::Gate => self.fetch_gate_klines(symbol, interval, limit),
        }
    }

    /// Fetches K-lines starting with `preferred`, falling back to other venues on connectivity error.
    pub fn fetch_klines_with_fallback(
        &self,
        preferred: ExchangeKind,
        symbol: &str,
        interval: KlineInterval,
        limit: usize,
    ) -> Result<(ExchangeKind, Vec<MarketCandle>), String> {
        let mut order = vec![preferred];
        for ex in ExchangeKind::ALL {
            if ex != preferred {
                order.push(ex);
            }
        }
        let mut last_err = String::new();
        for ex in order {
            match self.fetch_klines(ex, symbol, interval, limit) {
                Ok(bars) if !bars.is_empty() => return Ok((ex, bars)),
                Ok(_) => last_err = format!("{} 返回空 K 线", ex.label()),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    fn fetch_binance_klines(
        &self,
        symbol: &str,
        interval: KlineInterval,
        limit: usize,
    ) -> Result<Vec<MarketCandle>, String> {
        let pair = format_symbol(ExchangeKind::Binance, symbol);
        let mut last_err = String::new();
        for host in BINANCE_DATA_HOSTS {
            let url = format!(
                "{host}/api/v3/klines?symbol={pair}&interval={}&limit={limit}",
                interval.binance_code()
            );
            match self.get_json(&url) {
                Ok(val) => return parse_binance_klines(&val),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    fn fetch_okx_klines(
        &self,
        symbol: &str,
        interval: KlineInterval,
        limit: usize,
    ) -> Result<Vec<MarketCandle>, String> {
        let pair = format_symbol(ExchangeKind::Okx, symbol);
        let limit = limit.min(300);
        let mut last_err = String::new();
        for host in OKX_HOSTS {
            let url = format!(
                "{host}/api/v5/market/candles?instId={pair}&bar={}&limit={limit}",
                interval.okx_code()
            );
            match self.get_json(&url) {
                Ok(val) => return parse_okx_klines(&val),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    fn fetch_gate_klines(
        &self,
        symbol: &str,
        interval: KlineInterval,
        limit: usize,
    ) -> Result<Vec<MarketCandle>, String> {
        let pair = format_symbol(ExchangeKind::Gate, symbol);
        let url = format!(
            "{GATE_HOST}/api/v4/spot/candlesticks?currency_pair={pair}&interval={}&limit={limit}",
            interval.gate_code()
        );
        let val = self.get_json(&url)?;
        parse_gate_klines(&val)
    }

    /// Fetches top-N spot order book from the requested exchange.
    pub fn fetch_order_book(
        &self,
        exchange: ExchangeKind,
        symbol: &str,
        depth: usize,
    ) -> Result<OrderBook, String> {
        self.fetch_order_book_for_market(exchange, MarketKind::Spot, symbol, depth)
    }

    /// Fetches top-N Spot or USDT Perpetual Futures order book from the requested exchange.
    pub fn fetch_order_book_for_market(
        &self,
        exchange: ExchangeKind,
        market_kind: MarketKind,
        symbol: &str,
        depth: usize,
    ) -> Result<OrderBook, String> {
        let depth = depth.clamp(5, 50);
        match (exchange, market_kind) {
            (ExchangeKind::Binance, MarketKind::Spot) => self.fetch_binance_book(symbol, depth),
            (ExchangeKind::Okx, MarketKind::Spot) => self.fetch_okx_book(symbol, depth),
            (ExchangeKind::Gate, MarketKind::Spot) => self.fetch_gate_book(symbol, depth),
            (ExchangeKind::Binance, MarketKind::Perpetual) => {
                self.fetch_binance_futures_book(symbol, depth)
            }
            (ExchangeKind::Okx, MarketKind::Perpetual) => {
                self.fetch_okx_futures_book(symbol, depth)
            }
            (ExchangeKind::Gate, MarketKind::Perpetual) => {
                self.fetch_gate_futures_book(symbol, depth)
            }
        }
    }

    pub fn fetch_order_book_with_fallback(
        &self,
        preferred: ExchangeKind,
        symbol: &str,
        depth: usize,
    ) -> Result<OrderBook, String> {
        self.fetch_order_book_for_market_with_fallback(preferred, MarketKind::Spot, symbol, depth)
    }

    pub fn fetch_order_book_for_market_with_fallback(
        &self,
        preferred: ExchangeKind,
        market_kind: MarketKind,
        symbol: &str,
        depth: usize,
    ) -> Result<OrderBook, String> {
        let mut order = vec![preferred];
        for ex in ExchangeKind::ALL {
            if ex != preferred {
                order.push(ex);
            }
        }
        let mut last_err = String::new();
        for ex in order {
            match self.fetch_order_book_for_market(ex, market_kind, symbol, depth) {
                Ok(book) if !book.bids.is_empty() && !book.asks.is_empty() => return Ok(book),
                Ok(_) => last_err = format!("{} 返回空订单簿", ex.label()),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    fn fetch_binance_book(&self, symbol: &str, depth: usize) -> Result<OrderBook, String> {
        let pair = format_symbol(ExchangeKind::Binance, symbol);
        let mut last_err = String::new();
        for host in BINANCE_DATA_HOSTS {
            let url = format!("{host}/api/v3/depth?symbol={pair}&limit={depth}");
            match self.get_json(&url) {
                Ok(val) => return parse_binance_book(&val, symbol),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    fn fetch_binance_futures_book(&self, symbol: &str, depth: usize) -> Result<OrderBook, String> {
        let pair = format_perpetual_symbol(ExchangeKind::Binance, symbol);
        let url = format!("{BINANCE_FUTURES_HOST}/fapi/v1/depth?symbol={pair}&limit={depth}");
        let val = self.get_json(&url)?;
        parse_binance_book(&val, symbol)
    }

    fn fetch_okx_book(&self, symbol: &str, depth: usize) -> Result<OrderBook, String> {
        let pair = format_symbol(ExchangeKind::Okx, symbol);
        let mut last_err = String::new();
        for host in OKX_HOSTS {
            let url = format!("{host}/api/v5/market/books?instId={pair}&sz={depth}");
            match self.get_json(&url) {
                Ok(val) => return parse_okx_book(&val, symbol),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    fn fetch_okx_futures_book(&self, symbol: &str, depth: usize) -> Result<OrderBook, String> {
        let pair = format_perpetual_symbol(ExchangeKind::Okx, symbol);
        let mut last_err = String::new();
        for host in OKX_HOSTS {
            let url = format!("{host}/api/v5/market/books?instId={pair}&sz={depth}");
            match self.get_json(&url) {
                Ok(val) => return parse_okx_book(&val, symbol),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    fn fetch_gate_book(&self, symbol: &str, depth: usize) -> Result<OrderBook, String> {
        let pair = format_symbol(ExchangeKind::Gate, symbol);
        let url = format!("{GATE_HOST}/api/v4/spot/order_book?currency_pair={pair}&limit={depth}");
        let val = self.get_json(&url)?;
        parse_gate_book(&val, symbol)
    }

    fn fetch_gate_futures_book(&self, symbol: &str, depth: usize) -> Result<OrderBook, String> {
        let contract = format_perpetual_symbol(ExchangeKind::Gate, symbol);
        let url =
            format!("{GATE_HOST}/api/v4/futures/usdt/order_book?contract={contract}&limit={depth}");
        let val = self.get_json(&url)?;
        parse_gate_futures_book(&val, symbol)
    }

    /// Fetches public contract multiplier spec for Perpetual Futures so base/USDT inputs map
    /// cleanly to OKX SWAP `sz` or Gate.io integer contract `size`.
    pub fn fetch_contract_spec(&self, exchange: ExchangeKind, symbol: &str) -> ContractSpec {
        match exchange {
            ExchangeKind::Binance => ContractSpec {
                ct_val: 1.0,
                min_size: 0.001,
                integer_contracts: false,
            },
            ExchangeKind::Okx => {
                let inst_id = format_perpetual_symbol(ExchangeKind::Okx, symbol);
                for host in OKX_HOSTS {
                    let url = format!(
                        "{host}/api/v5/public/instruments?instType=SWAP&instId={inst_id}"
                    );
                    if let Ok(val) = self.get_json(&url) {
                        if let Some(first) = val["data"].as_array().and_then(|a| a.first()) {
                            let ct_val = parse_num(&first["ctVal"])
                                .filter(|v| *v > 0.0)
                                .unwrap_or(1.0);
                            let min_size = parse_num(&first["minSz"])
                                .filter(|v| *v > 0.0)
                                .unwrap_or(1.0);
                            return ContractSpec {
                                ct_val,
                                min_size,
                                integer_contracts: false,
                            };
                        }
                    }
                }
                ContractSpec {
                    ct_val: 0.01,
                    min_size: 1.0,
                    integer_contracts: false,
                }
            }
            ExchangeKind::Gate => {
                let contract = format_perpetual_symbol(ExchangeKind::Gate, symbol);
                let url = format!("{GATE_HOST}/api/v4/futures/usdt/contracts/{contract}");
                if let Ok(val) = self.get_json(&url) {
                    let ct_val = parse_num(&val["quanto_multiplier"])
                        .filter(|v| *v > 0.0)
                        .unwrap_or(0.0001);
                    let min_size = parse_num(&val["order_size_min"])
                        .filter(|v| *v > 0.0)
                        .unwrap_or(1.0);
                    return ContractSpec {
                        ct_val,
                        min_size,
                        integer_contracts: true,
                    };
                }
                ContractSpec {
                    ct_val: 0.0001,
                    min_size: 1.0,
                    integer_contracts: true,
                }
            }
        }
    }

    /// Best-effort leverage & margin mode sync on the exchange before submitting a live perpetual open order.
    pub fn set_futures_leverage(
        &self,
        exchange: ExchangeKind,
        symbol: &str,
        leverage: f64,
        margin_mode: MarginMode,
        creds: &ExchangeCredentials,
    ) -> Result<(), String> {
        let lev_int = leverage.round().clamp(1.0, 125.0) as u32;
        let now_ms = Utc::now().timestamp_millis();
        match exchange {
            ExchangeKind::Binance => {
                let sym = format_perpetual_symbol(ExchangeKind::Binance, symbol);
                // 1. Margin mode (ignore -4046 "No need to change margin type")
                let m_query = format!(
                    "symbol={sym}&marginType={}&recvWindow=5000&timestamp={now_ms}",
                    margin_mode.binance_code()
                );
                let m_sig = hex::encode(hmac_sha256_bytes(&creds.api_secret, &m_query));
                let mut m_headers = BTreeMap::new();
                m_headers.insert("X-MBX-APIKEY".into(), creds.api_key.clone());
                let m_req = SignedRequest {
                    exchange,
                    method: "POST".into(),
                    url: format!(
                        "{BINANCE_FUTURES_HOST}/fapi/v1/marginType?{m_query}&signature={m_sig}"
                    ),
                    headers: m_headers.clone(),
                    body: String::new(),
                    dry_run: false,
                };
                let _ = self.execute_signed(&m_req);

                // 2. Leverage
                let l_query = format!(
                    "symbol={sym}&leverage={lev_int}&recvWindow=5000&timestamp={}",
                    Utc::now().timestamp_millis()
                );
                let l_sig = hex::encode(hmac_sha256_bytes(&creds.api_secret, &l_query));
                let l_req = SignedRequest {
                    exchange,
                    method: "POST".into(),
                    url: format!(
                        "{BINANCE_FUTURES_HOST}/fapi/v1/leverage?{l_query}&signature={l_sig}"
                    ),
                    headers: m_headers,
                    body: String::new(),
                    dry_run: false,
                };
                self.execute_signed(&l_req).map(|_| ())
            }
            ExchangeKind::Okx => {
                let inst_id = format_perpetual_symbol(ExchangeKind::Okx, symbol);
                let ts_iso = DateTime::<Utc>::from_timestamp_millis(now_ms)
                    .unwrap_or_else(Utc::now)
                    .format("%Y-%m-%dT%H:%M:%S%.3fZ")
                    .to_string();
                let path = "/api/v5/account/set-leverage";
                let body = json!({
                    "instId": inst_id,
                    "lever": lev_int.to_string(),
                    "mgnMode": margin_mode.okx_code(),
                })
                .to_string();
                let prehash = format!("{ts_iso}POST{path}{body}");
                let sign = BASE64.encode(hmac_sha256_bytes(&creds.api_secret, &prehash));
                let mut headers = BTreeMap::new();
                headers.insert("OK-ACCESS-KEY".into(), creds.api_key.clone());
                headers.insert("OK-ACCESS-SIGN".into(), sign);
                headers.insert("OK-ACCESS-TIMESTAMP".into(), ts_iso);
                headers.insert(
                    "OK-ACCESS-PASSPHRASE".into(),
                    creds.passphrase.clone().unwrap_or_default(),
                );
                headers.insert("Content-Type".into(), "application/json".into());
                let req = SignedRequest {
                    exchange,
                    method: "POST".into(),
                    url: format!("{}{path}", OKX_HOSTS[0]),
                    headers,
                    body,
                    dry_run: false,
                };
                self.execute_signed(&req).map(|_| ())
            }
            ExchangeKind::Gate => {
                let contract = format_perpetual_symbol(ExchangeKind::Gate, symbol);
                let ts_sec = (now_ms / 1000).to_string();
                let full_path = format!("/api/v4/futures/usdt/positions/{contract}/leverage");
                let query = if margin_mode == MarginMode::Cross {
                    format!("leverage=0&cross_leverage_limit={lev_int}")
                } else {
                    format!("leverage={lev_int}")
                };
                let empty_hash = sha512_hex("");
                let sign_payload = format!("POST\n{full_path}\n{query}\n{empty_hash}\n{ts_sec}");
                let sign = hmac_sha512_hex(&creds.api_secret, &sign_payload);
                let mut headers = BTreeMap::new();
                headers.insert("KEY".into(), creds.api_key.clone());
                headers.insert("Timestamp".into(), ts_sec);
                headers.insert("SIGN".into(), sign);
                headers.insert("Accept".into(), "application/json".into());
                let req = SignedRequest {
                    exchange,
                    method: "POST".into(),
                    url: format!("{GATE_HOST}{full_path}?{query}"),
                    headers,
                    body: String::new(),
                    dry_run: false,
                };
                self.execute_signed(&req).map(|_| ())
            }
        }
    }

    /// Signs and optionally dispatches an exchange order.
    ///
    /// Safety guard:
    /// - When `live_enabled == false`, returns `OrderSubmission::DryRun` without touching the network.
    /// - When `live_enabled == true`, STILL refuses to send unless `VIRTUAL_DIARY_ALLOW_LIVE=1` is set.
    pub fn place_order(
        &self,
        req: &OrderRequest,
        creds: &ExchangeCredentials,
        live_enabled: bool,
    ) -> Result<OrderSubmission, String> {
        let now_ms = Utc::now().timestamp_millis();
        if !live_enabled {
            let signed = build_signed_order_request(req, creds, now_ms, true)?;
            return Ok(OrderSubmission::DryRun(signed));
        }
        if !live_execution_unlocked() {
            return Err(format!(
                "安全保护：实盘下单已锁定。需同时启用 live_enabled 并设置环境变量 {LIVE_UNLOCK_ENV}=1 才允许发送真实委托。"
            ));
        }
        let signed = build_signed_order_request(req, creds, now_ms, false)?;
        let mut http_req = self.agent.request(&signed.method, &signed.url);
        for (k, v) in &signed.headers {
            http_req = http_req.set(k, v);
        }
        let response = if signed.body.is_empty() {
            http_req.call()
        } else {
            http_req.send_string(&signed.body)
        };
        match response {
            Ok(resp) => {
                let status = resp.status();
                let body = resp.into_json::<Value>().unwrap_or_else(|_| json!({}));
                Ok(OrderSubmission::LiveResponse {
                    exchange: signed.exchange,
                    status,
                    body,
                })
            }
            Err(ureq::Error::Status(code, resp)) => {
                let text = resp.into_string().unwrap_or_default();
                Err(format!(
                    "{} 实盘下单被拒 (HTTP {code}): {text}",
                    signed.exchange.label()
                ))
            }
            Err(e) => Err(format!("{} 实盘下单网络异常: {e}", signed.exchange.label())),
        }
    }

    /// Sends a real exchange order after explicit interactive confirmation in the desktop UI.
    /// When `user_confirmed_live == false`, returns a Dry-Run signed preview without sending.
    pub fn place_order_confirmed(
        &self,
        req: &OrderRequest,
        creds: &ExchangeCredentials,
        user_confirmed_live: bool,
    ) -> Result<LiveOrderReceipt, String> {
        let now_ms = Utc::now().timestamp_millis();
        if !user_confirmed_live {
            let signed = build_signed_order_request(req, creds, now_ms, true)?;
            return Ok(LiveOrderReceipt {
                exchange: signed.exchange,
                order_id: "DRY-RUN".into(),
                status: "DRY_RUN".into(),
                symbol: normalize_pair(&req.symbol).0,
                side: req.side,
                summary: format!(
                    "{} {}签名校验通过（未发送实盘）",
                    signed.exchange.label(),
                    req.market_kind.label()
                ),
                raw_body: serde_json::to_value(signed.redacted()).unwrap_or_else(|_| json!({})),
            });
        }
        if req.market_kind == MarketKind::Perpetual && !req.reduce_only {
            if let Some(lev) = req.leverage {
                let _ = self.set_futures_leverage(
                    req.exchange,
                    &req.symbol,
                    lev,
                    req.margin_mode,
                    creds,
                );
            }
        }
        let signed = build_signed_order_request(req, creds, Utc::now().timestamp_millis(), false)?;
        let (status, body) = self.execute_signed(&signed)?;
        parse_live_order_receipt(signed.exchange, req, status, body)
    }

    /// Queries the user's real available spot USDT and target base asset balances on the exchange.
    pub fn fetch_live_balance(
        &self,
        exchange: ExchangeKind,
        symbol: &str,
        creds: &ExchangeCredentials,
    ) -> Result<LiveBalance, String> {
        self.fetch_live_balance_for_market(exchange, MarketKind::Spot, symbol, creds)
    }

    /// Queries real available balance (and active perpetual positions + contract spec when `Perpetual`).
    pub fn fetch_live_balance_for_market(
        &self,
        exchange: ExchangeKind,
        market_kind: MarketKind,
        symbol: &str,
        creds: &ExchangeCredentials,
    ) -> Result<LiveBalance, String> {
        if !creds.is_valid(exchange) {
            return Err(format!(
                "{} API 凭证不完整，请先填写 API Key / Secret{}",
                exchange.label(),
                if exchange == ExchangeKind::Okx {
                    " / Passphrase"
                } else {
                    ""
                }
            ));
        }
        let base = normalize_pair(symbol).0;
        let now_ms = Utc::now().timestamp_millis();
        if market_kind == MarketKind::Perpetual {
            return self.fetch_live_perpetual_state(exchange, &base, creds, now_ms);
        }
        let signed = match exchange {
            ExchangeKind::Binance => {
                let query = format!("recvWindow=5000&timestamp={now_ms}");
                let sig = hex::encode(hmac_sha256_bytes(&creds.api_secret, &query));
                let mut headers = BTreeMap::new();
                headers.insert("X-MBX-APIKEY".into(), creds.api_key.clone());
                SignedRequest {
                    exchange,
                    method: "GET".into(),
                    url: format!("{BINANCE_TRADE_HOST}/api/v3/account?{query}&signature={sig}"),
                    headers,
                    body: String::new(),
                    dry_run: false,
                }
            }
            ExchangeKind::Okx => {
                let ts_iso = DateTime::<Utc>::from_timestamp_millis(now_ms)
                    .unwrap_or_else(Utc::now)
                    .format("%Y-%m-%dT%H:%M:%S%.3fZ")
                    .to_string();
                let path = "/api/v5/account/balance";
                let prehash = format!("{ts_iso}GET{path}");
                let sign = BASE64.encode(hmac_sha256_bytes(&creds.api_secret, &prehash));
                let mut headers = BTreeMap::new();
                headers.insert("OK-ACCESS-KEY".into(), creds.api_key.clone());
                headers.insert("OK-ACCESS-SIGN".into(), sign);
                headers.insert("OK-ACCESS-TIMESTAMP".into(), ts_iso);
                headers.insert(
                    "OK-ACCESS-PASSPHRASE".into(),
                    creds.passphrase.clone().unwrap_or_default(),
                );
                SignedRequest {
                    exchange,
                    method: "GET".into(),
                    url: format!("{}{path}", OKX_HOSTS[0]),
                    headers,
                    body: String::new(),
                    dry_run: false,
                }
            }
            ExchangeKind::Gate => {
                let ts_sec = (now_ms / 1000).to_string();
                let full_path = "/api/v4/spot/accounts";
                let empty_hash = sha512_hex("");
                let sign_payload = format!("GET\n{full_path}\n\n{empty_hash}\n{ts_sec}");
                let sign = hmac_sha512_hex(&creds.api_secret, &sign_payload);
                let mut headers = BTreeMap::new();
                headers.insert("KEY".into(), creds.api_key.clone());
                headers.insert("Timestamp".into(), ts_sec);
                headers.insert("SIGN".into(), sign);
                headers.insert("Accept".into(), "application/json".into());
                SignedRequest {
                    exchange,
                    method: "GET".into(),
                    url: format!("{GATE_HOST}{full_path}"),
                    headers,
                    body: String::new(),
                    dry_run: false,
                }
            }
        };
        let (_, body) = self.execute_signed(&signed)?;
        let (usdt_available, base_available) = match exchange {
            ExchangeKind::Binance => parse_binance_balance(&body, &base)?,
            ExchangeKind::Okx => parse_okx_balance(&body, &base)?,
            ExchangeKind::Gate => parse_gate_balance(&body, &base)?,
        };
        Ok(LiveBalance {
            exchange,
            market_kind: MarketKind::Spot,
            base_symbol: base,
            usdt_available,
            base_available,
            positions: Vec::new(),
            contract_spec: ContractSpec::default(),
            updated_ms: now_ms,
        })
    }

    fn fetch_live_perpetual_state(
        &self,
        exchange: ExchangeKind,
        base: &str,
        creds: &ExchangeCredentials,
        now_ms: i64,
    ) -> Result<LiveBalance, String> {
        let spec = self.fetch_contract_spec(exchange, base);
        let (usdt_available, positions) = match exchange {
            ExchangeKind::Binance => {
                let bal_query = format!("recvWindow=5000&timestamp={now_ms}");
                let bal_sig = hex::encode(hmac_sha256_bytes(&creds.api_secret, &bal_query));
                let mut headers = BTreeMap::new();
                headers.insert("X-MBX-APIKEY".into(), creds.api_key.clone());
                let bal_req = SignedRequest {
                    exchange,
                    method: "GET".into(),
                    url: format!(
                        "{BINANCE_FUTURES_HOST}/fapi/v2/balance?{bal_query}&signature={bal_sig}"
                    ),
                    headers: headers.clone(),
                    body: String::new(),
                    dry_run: false,
                };
                let (_, bal_body) = self.execute_signed(&bal_req)?;
                let usdt = parse_binance_futures_balance(&bal_body)?;

                let pos_query = format!(
                    "recvWindow=5000&timestamp={}",
                    Utc::now().timestamp_millis()
                );
                let pos_sig = hex::encode(hmac_sha256_bytes(&creds.api_secret, &pos_query));
                let pos_req = SignedRequest {
                    exchange,
                    method: "GET".into(),
                    url: format!(
                        "{BINANCE_FUTURES_HOST}/fapi/v2/positionRisk?{pos_query}&signature={pos_sig}"
                    ),
                    headers,
                    body: String::new(),
                    dry_run: false,
                };
                let positions = self
                    .execute_signed(&pos_req)
                    .ok()
                    .and_then(|(_, b)| parse_binance_futures_positions(&b).ok())
                    .unwrap_or_default();
                (usdt, positions)
            }
            ExchangeKind::Okx => {
                let ts_iso = DateTime::<Utc>::from_timestamp_millis(now_ms)
                    .unwrap_or_else(Utc::now)
                    .format("%Y-%m-%dT%H:%M:%S%.3fZ")
                    .to_string();
                let bal_path = "/api/v5/account/balance";
                let bal_sign = BASE64.encode(hmac_sha256_bytes(
                    &creds.api_secret,
                    &format!("{ts_iso}GET{bal_path}"),
                ));
                let mut headers = BTreeMap::new();
                headers.insert("OK-ACCESS-KEY".into(), creds.api_key.clone());
                headers.insert("OK-ACCESS-SIGN".into(), bal_sign);
                headers.insert("OK-ACCESS-TIMESTAMP".into(), ts_iso.clone());
                headers.insert(
                    "OK-ACCESS-PASSPHRASE".into(),
                    creds.passphrase.clone().unwrap_or_default(),
                );
                let bal_req = SignedRequest {
                    exchange,
                    method: "GET".into(),
                    url: format!("{}{bal_path}", OKX_HOSTS[0]),
                    headers,
                    body: String::new(),
                    dry_run: false,
                };
                let (_, bal_body) = self.execute_signed(&bal_req)?;
                let (usdt, _) = parse_okx_balance(&bal_body, base)?;

                let pos_path = "/api/v5/account/positions?instType=SWAP";
                let pos_sign = BASE64.encode(hmac_sha256_bytes(
                    &creds.api_secret,
                    &format!("{ts_iso}GET{pos_path}"),
                ));
                let mut pos_headers = BTreeMap::new();
                pos_headers.insert("OK-ACCESS-KEY".into(), creds.api_key.clone());
                pos_headers.insert("OK-ACCESS-SIGN".into(), pos_sign);
                pos_headers.insert("OK-ACCESS-TIMESTAMP".into(), ts_iso);
                pos_headers.insert(
                    "OK-ACCESS-PASSPHRASE".into(),
                    creds.passphrase.clone().unwrap_or_default(),
                );
                let pos_req = SignedRequest {
                    exchange,
                    method: "GET".into(),
                    url: format!("{}{pos_path}", OKX_HOSTS[0]),
                    headers: pos_headers,
                    body: String::new(),
                    dry_run: false,
                };
                let positions = self
                    .execute_signed(&pos_req)
                    .ok()
                    .and_then(|(_, b)| parse_okx_swap_positions(&b).ok())
                    .unwrap_or_default();
                (usdt, positions)
            }
            ExchangeKind::Gate => {
                let ts_sec = (now_ms / 1000).to_string();
                let empty_hash = sha512_hex("");
                let bal_path = "/api/v4/futures/usdt/accounts";
                let bal_sig = hmac_sha512_hex(
                    &creds.api_secret,
                    &format!("GET\n{bal_path}\n\n{empty_hash}\n{ts_sec}"),
                );
                let mut bal_headers = BTreeMap::new();
                bal_headers.insert("KEY".into(), creds.api_key.clone());
                bal_headers.insert("Timestamp".into(), ts_sec.clone());
                bal_headers.insert("SIGN".into(), bal_sig);
                bal_headers.insert("Accept".into(), "application/json".into());
                let bal_req = SignedRequest {
                    exchange,
                    method: "GET".into(),
                    url: format!("{GATE_HOST}{bal_path}"),
                    headers: bal_headers,
                    body: String::new(),
                    dry_run: false,
                };
                let (_, bal_body) = self.execute_signed(&bal_req)?;
                let usdt = parse_gate_futures_balance(&bal_body)?;

                let pos_path = "/api/v4/futures/usdt/positions";
                let pos_sig = hmac_sha512_hex(
                    &creds.api_secret,
                    &format!("GET\n{pos_path}\n\n{empty_hash}\n{ts_sec}"),
                );
                let mut pos_headers = BTreeMap::new();
                pos_headers.insert("KEY".into(), creds.api_key.clone());
                pos_headers.insert("Timestamp".into(), ts_sec);
                pos_headers.insert("SIGN".into(), pos_sig);
                pos_headers.insert("Accept".into(), "application/json".into());
                let pos_req = SignedRequest {
                    exchange,
                    method: "GET".into(),
                    url: format!("{GATE_HOST}{pos_path}"),
                    headers: pos_headers,
                    body: String::new(),
                    dry_run: false,
                };
                let positions = self
                    .execute_signed(&pos_req)
                    .ok()
                    .and_then(|(_, b)| parse_gate_futures_positions(&b).ok())
                    .unwrap_or_default();
                (usdt, positions)
            }
        };
        Ok(LiveBalance {
            exchange,
            market_kind: MarketKind::Perpetual,
            base_symbol: base.to_owned(),
            usdt_available,
            base_available: 0.0,
            positions,
            contract_spec: spec,
            updated_ms: now_ms,
        })
    }

    fn execute_signed(&self, signed: &SignedRequest) -> Result<(u16, Value), String> {
        let mut http_req = self.agent.request(&signed.method, &signed.url);
        for (k, v) in &signed.headers {
            http_req = http_req.set(k, v);
        }
        let response = if signed.body.is_empty() {
            http_req.call()
        } else {
            http_req.send_string(&signed.body)
        };
        match response {
            Ok(resp) => {
                let status = resp.status();
                let body = resp.into_json::<Value>().unwrap_or_else(|_| json!({}));
                Ok((status, body))
            }
            Err(ureq::Error::Status(code, resp)) => {
                let text = resp.into_string().unwrap_or_default();
                let short: String = text.chars().take(240).collect();
                Err(format!(
                    "{} API 返回错误 (HTTP {code}): {short}",
                    signed.exchange.label()
                ))
            }
            Err(e) => Err(format!("{} API 网络请求失败: {e}", signed.exchange.label())),
        }
    }
}

pub fn parse_binance_balance(val: &Value, base_symbol: &str) -> Result<(f64, f64), String> {
    let balances = val["balances"]
        .as_array()
        .ok_or_else(|| "Binance 账户响应缺少 balances（请确认 API 权限与服务器时间）".to_owned())?;
    let mut usdt = 0.0;
    let mut base = 0.0;
    for row in balances {
        let asset = row["asset"].as_str().unwrap_or_default();
        let free = parse_num(&row["free"]).unwrap_or(0.0);
        if asset.eq_ignore_ascii_case("USDT") {
            usdt = free;
        } else if asset.eq_ignore_ascii_case(base_symbol) {
            base = free;
        }
    }
    Ok((usdt, base))
}

pub fn parse_okx_balance(val: &Value, base_symbol: &str) -> Result<(f64, f64), String> {
    if let Some(code) = val["code"].as_str() {
        if code != "0" {
            let msg = val["msg"].as_str().unwrap_or("未知错误");
            return Err(format!("OKX API 拒绝 (code={code}): {msg}"));
        }
    }
    let details = val["data"]
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|row| row["details"].as_array())
        .ok_or_else(|| "OKX 账户响应缺少 details 数组".to_owned())?;
    let mut usdt = 0.0;
    let mut base = 0.0;
    for row in details {
        let ccy = row["ccy"].as_str().unwrap_or_default();
        let avail = parse_num(&row["availBal"])
            .or_else(|| parse_num(&row["cashBal"]))
            .unwrap_or(0.0);
        if ccy.eq_ignore_ascii_case("USDT") {
            usdt = avail;
        } else if ccy.eq_ignore_ascii_case(base_symbol) {
            base = avail;
        }
    }
    Ok((usdt, base))
}

pub fn parse_gate_balance(val: &Value, base_symbol: &str) -> Result<(f64, f64), String> {
    let rows = val
        .as_array()
        .ok_or_else(|| "Gate.io 账户响应不是数组（请检查 API Key 现货只读/交易权限）".to_owned())?;
    let mut usdt = 0.0;
    let mut base = 0.0;
    for row in rows {
        let ccy = row["currency"].as_str().unwrap_or_default();
        let avail = parse_num(&row["available"]).unwrap_or(0.0);
        if ccy.eq_ignore_ascii_case("USDT") {
            usdt = avail;
        } else if ccy.eq_ignore_ascii_case(base_symbol) {
            base = avail;
        }
    }
    Ok((usdt, base))
}

pub fn parse_binance_futures_balance(val: &Value) -> Result<f64, String> {
    let rows = val
        .as_array()
        .ok_or_else(|| "Binance 永续合约余额响应不是数组（请确认 API 已开启「合约交易」权限）".to_owned())?;
    for row in rows {
        if row["asset"]
            .as_str()
            .unwrap_or_default()
            .eq_ignore_ascii_case("USDT")
        {
            return Ok(parse_num(&row["availableBalance"])
                .or_else(|| parse_num(&row["balance"]))
                .unwrap_or(0.0));
        }
    }
    Ok(0.0)
}

pub fn parse_binance_futures_positions(val: &Value) -> Result<Vec<LivePerpPosition>, String> {
    let rows = val
        .as_array()
        .ok_or_else(|| "Binance 合约持仓响应不是数组".to_owned())?;
    let mut out = Vec::new();
    for row in rows {
        let amt = parse_num(&row["positionAmt"]).unwrap_or(0.0);
        if amt.abs() <= 1e-12 {
            continue;
        }
        let raw_sym = row["symbol"].as_str().unwrap_or_default();
        let sym = normalize_pair(raw_sym).0;
        let margin_mode = if row["marginType"]
            .as_str()
            .unwrap_or_default()
            .eq_ignore_ascii_case("cross")
        {
            MarginMode::Cross
        } else {
            MarginMode::Isolated
        };
        out.push(LivePerpPosition {
            exchange: ExchangeKind::Binance,
            symbol: sym,
            is_long: amt > 0.0,
            size: amt.abs(),
            entry_price: parse_num(&row["entryPrice"]).unwrap_or(0.0),
            mark_price: parse_num(&row["markPrice"]).unwrap_or(0.0),
            unrealized_pnl: parse_num(&row["unRealizedProfit"]).unwrap_or(0.0),
            leverage: parse_num(&row["leverage"]).unwrap_or(1.0).max(1.0),
            liquidation_price: parse_num(&row["liquidationPrice"]).filter(|v| *v > 0.0),
            margin_mode,
        });
    }
    Ok(out)
}

pub fn parse_okx_swap_positions(val: &Value) -> Result<Vec<LivePerpPosition>, String> {
    if let Some(code) = val["code"].as_str() {
        if code != "0" {
            let msg = val["msg"].as_str().unwrap_or("未知错误");
            return Err(format!("OKX 合约持仓查询失败 (code={code}): {msg}"));
        }
    }
    let rows = val["data"]
        .as_array()
        .ok_or_else(|| "OKX 合约持仓缺少 data".to_owned())?;
    let mut out = Vec::new();
    for row in rows {
        let pos = parse_num(&row["pos"]).unwrap_or(0.0);
        if pos.abs() <= 1e-12 {
            continue;
        }
        let inst_id = row["instId"].as_str().unwrap_or_default();
        let base = inst_id
            .split('-')
            .next()
            .unwrap_or(inst_id)
            .to_ascii_uppercase();
        let pos_side = row["posSide"].as_str().unwrap_or("net");
        let is_long = match pos_side {
            "long" => true,
            "short" => false,
            _ => pos > 0.0,
        };
        let margin_mode = if row["mgnMode"]
            .as_str()
            .unwrap_or_default()
            .eq_ignore_ascii_case("cross")
        {
            MarginMode::Cross
        } else {
            MarginMode::Isolated
        };
        out.push(LivePerpPosition {
            exchange: ExchangeKind::Okx,
            symbol: base,
            is_long,
            size: pos.abs(),
            entry_price: parse_num(&row["avgPx"]).unwrap_or(0.0),
            mark_price: parse_num(&row["markPx"]).unwrap_or(0.0),
            unrealized_pnl: parse_num(&row["upl"]).unwrap_or(0.0),
            leverage: parse_num(&row["lever"]).unwrap_or(1.0).max(1.0),
            liquidation_price: parse_num(&row["liqPx"]).filter(|v| *v > 0.0),
            margin_mode,
        });
    }
    Ok(out)
}

pub fn parse_gate_futures_balance(val: &Value) -> Result<f64, String> {
    if let Some(label) = val["label"].as_str() {
        let msg = val["message"].as_str().unwrap_or(label);
        return Err(format!("Gate.io 合约账户查询失败: {msg}"));
    }
    parse_num(&val["available"])
        .or_else(|| parse_num(&val["total"]))
        .ok_or_else(|| "Gate.io 永续合约余额缺少 available（请确认 API 已开启「合约」权限）".to_owned())
}

pub fn parse_gate_futures_positions(val: &Value) -> Result<Vec<LivePerpPosition>, String> {
    let rows = val
        .as_array()
        .ok_or_else(|| "Gate.io 合约持仓响应不是数组".to_owned())?;
    let mut out = Vec::new();
    for row in rows {
        let sz = parse_num(&row["size"]).unwrap_or(0.0);
        if sz.abs() <= 1e-12 {
            continue;
        }
        let contract = row["contract"].as_str().unwrap_or_default();
        let sym = normalize_pair(contract).0;
        let lev = parse_num(&row["leverage"]).unwrap_or(0.0);
        let (margin_mode, effective_lev) = if lev <= 0.0 {
            (
                MarginMode::Cross,
                parse_num(&row["cross_leverage_limit"]).unwrap_or(1.0).max(1.0),
            )
        } else {
            (MarginMode::Isolated, lev)
        };
        out.push(LivePerpPosition {
            exchange: ExchangeKind::Gate,
            symbol: sym,
            is_long: sz > 0.0,
            size: sz.abs(),
            entry_price: parse_num(&row["entry_price"]).unwrap_or(0.0),
            mark_price: parse_num(&row["mark_price"]).unwrap_or(0.0),
            unrealized_pnl: parse_num(&row["unrealised_pnl"]).unwrap_or(0.0),
            leverage: effective_lev,
            liquidation_price: parse_num(&row["liq_price"]).filter(|v| *v > 0.0),
            margin_mode,
        });
    }
    Ok(out)
}

pub fn parse_gate_futures_book(val: &Value, symbol: &str) -> Result<OrderBook, String> {
    let parse_side = |arr: &Vec<Value>| -> Vec<OrderBookLevel> {
        arr.iter()
            .filter_map(|row| {
                if let Some(obj) = row.as_object() {
                    let price = obj.get("p").and_then(parse_num)?;
                    let size = obj.get("s").and_then(parse_num)?;
                    (price > 0.0 && size > 0.0).then_some(OrderBookLevel { price, size })
                } else {
                    let pair = row.as_array()?;
                    if pair.len() < 2 {
                        return None;
                    }
                    let price = parse_num(&pair[0])?;
                    let size = parse_num(&pair[1])?;
                    (price > 0.0 && size > 0.0).then_some(OrderBookLevel { price, size })
                }
            })
            .collect()
    };
    let bids = parse_side(
        val["bids"]
            .as_array()
            .ok_or_else(|| "Gate.io 合约订单簿缺少 bids".to_owned())?,
    );
    let asks = parse_side(
        val["asks"]
            .as_array()
            .ok_or_else(|| "Gate.io 合约订单簿缺少 asks".to_owned())?,
    );
    let ts = parse_i64(&val["current"]).unwrap_or_else(|| Utc::now().timestamp_millis());
    Ok(OrderBook {
        exchange: ExchangeKind::Gate,
        symbol: normalize_pair(symbol).0,
        timestamp_ms: ts,
        bids,
        asks,
    })
}

fn parse_live_order_receipt(
    exchange: ExchangeKind,
    req: &OrderRequest,
    http_status: u16,
    body: Value,
) -> Result<LiveOrderReceipt, String> {
    let base = normalize_pair(&req.symbol).0;
    let mkt = req.market_kind.label();
    let side_zh = match (req.market_kind, req.reduce_only, req.side) {
        (MarketKind::Perpetual, false, OrderSide::Buy) => "开多",
        (MarketKind::Perpetual, false, OrderSide::Sell) => "开空",
        (MarketKind::Perpetual, true, OrderSide::Buy) => "平空",
        (MarketKind::Perpetual, true, OrderSide::Sell) => "平多",
        (MarketKind::Spot, _, OrderSide::Buy) => "买入",
        (MarketKind::Spot, _, OrderSide::Sell) => "卖出",
    };
    match exchange {
        ExchangeKind::Binance => {
            if let Some(msg) = body["msg"].as_str() {
                return Err(format!("Binance {mkt}实盘下单被拒: {msg}"));
            }
            let order_id = body["orderId"]
                .as_i64()
                .map(|v| v.to_string())
                .or_else(|| body["orderId"].as_str().map(str::to_owned))
                .unwrap_or_else(|| format!("HTTP-{http_status}"));
            let status = body["status"].as_str().unwrap_or("SUBMITTED").to_owned();
            Ok(LiveOrderReceipt {
                exchange,
                order_id: order_id.clone(),
                status: status.clone(),
                symbol: base.clone(),
                side: req.side,
                summary: format!(
                    "Binance {mkt}{side_zh} {base} 成功 | 订单号 #{order_id} | 状态 {status}"
                ),
                raw_body: body,
            })
        }
        ExchangeKind::Okx => {
            let code = body["code"].as_str().unwrap_or("");
            let first = body["data"].as_array().and_then(|a| a.first());
            let s_code = first.and_then(|r| r["sCode"].as_str()).unwrap_or(code);
            if code != "0" || (s_code != "0" && !s_code.is_empty()) {
                let s_msg = first
                    .and_then(|r| r["sMsg"].as_str())
                    .filter(|s| !s.is_empty())
                    .or_else(|| body["msg"].as_str())
                    .unwrap_or("未知错误");
                return Err(format!("OKX {mkt}实盘下单被拒 (code={s_code}): {s_msg}"));
            }
            let order_id = first
                .and_then(|r| r["ordId"].as_str())
                .unwrap_or("OK")
                .to_owned();
            Ok(LiveOrderReceipt {
                exchange,
                order_id: order_id.clone(),
                status: "SUBMITTED".into(),
                symbol: base.clone(),
                side: req.side,
                summary: format!("OKX {mkt}{side_zh} {base} 成功 | 订单号 #{order_id}"),
                raw_body: body,
            })
        }
        ExchangeKind::Gate => {
            if let Some(label) = body["label"].as_str() {
                let msg = body["message"].as_str().unwrap_or(label);
                return Err(format!("Gate.io {mkt}实盘下单被拒: {msg}"));
            }
            let order_id = body["id"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| body["id"].as_i64().map(|v| v.to_string()))
                .unwrap_or_else(|| format!("HTTP-{http_status}"));
            let status = body["status"].as_str().unwrap_or("SUBMITTED").to_owned();
            Ok(LiveOrderReceipt {
                exchange,
                order_id: order_id.clone(),
                status: status.clone(),
                symbol: base.clone(),
                side: req.side,
                summary: format!(
                    "Gate.io {mkt}{side_zh} {base} 成功 | 订单号 #{order_id} | 状态 {status}"
                ),
                raw_body: body,
            })
        }
    }
}

fn parse_num(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
        .filter(|n| n.is_finite())
}

fn parse_i64(v: &Value) -> Option<i64> {
    v.as_i64()
        .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
}

pub fn parse_binance_klines(val: &Value) -> Result<Vec<MarketCandle>, String> {
    let rows = val
        .as_array()
        .ok_or_else(|| "Binance K 线响应不是数组".to_owned())?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(arr) = row.as_array() else { continue };
        if arr.len() < 6 {
            continue;
        }
        let (Some(ts), Some(o), Some(h), Some(l), Some(c), Some(v)) = (
            parse_i64(&arr[0]),
            parse_num(&arr[1]),
            parse_num(&arr[2]),
            parse_num(&arr[3]),
            parse_num(&arr[4]),
            parse_num(&arr[5]),
        ) else {
            continue;
        };
        out.push(MarketCandle {
            open_time_ms: ts,
            open: o,
            high: h,
            low: l,
            close: c,
            volume: v,
        });
    }
    out.sort_by_key(|c| c.open_time_ms);
    Ok(out)
}

pub fn parse_okx_klines(val: &Value) -> Result<Vec<MarketCandle>, String> {
    let rows = val["data"]
        .as_array()
        .ok_or_else(|| "OKX K 线响应缺少 data 数组".to_owned())?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(arr) = row.as_array() else { continue };
        if arr.len() < 6 {
            continue;
        }
        let (Some(ts), Some(o), Some(h), Some(l), Some(c), Some(v)) = (
            parse_i64(&arr[0]),
            parse_num(&arr[1]),
            parse_num(&arr[2]),
            parse_num(&arr[3]),
            parse_num(&arr[4]),
            parse_num(&arr[5]),
        ) else {
            continue;
        };
        out.push(MarketCandle {
            open_time_ms: ts,
            open: o,
            high: h,
            low: l,
            close: c,
            volume: v,
        });
    }
    out.sort_by_key(|c| c.open_time_ms);
    Ok(out)
}

pub fn parse_gate_klines(val: &Value) -> Result<Vec<MarketCandle>, String> {
    // Gate spot candlestick row: [ts_sec, quote_vol, close, high, low, open, base_vol, closed]
    let rows = val
        .as_array()
        .ok_or_else(|| "Gate.io K 线响应不是数组".to_owned())?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(arr) = row.as_array() else { continue };
        if arr.len() < 6 {
            continue;
        }
        let (Some(ts_s), Some(c), Some(h), Some(l), Some(o)) = (
            parse_i64(&arr[0]),
            parse_num(&arr[2]),
            parse_num(&arr[3]),
            parse_num(&arr[4]),
            parse_num(&arr[5]),
        ) else {
            continue;
        };
        let vol = arr.get(6).and_then(parse_num).or_else(|| parse_num(&arr[1])).unwrap_or(0.0);
        out.push(MarketCandle {
            open_time_ms: ts_s * 1000,
            open: o,
            high: h,
            low: l,
            close: c,
            volume: vol,
        });
    }
    out.sort_by_key(|c| c.open_time_ms);
    Ok(out)
}

fn parse_book_levels(arr: &[Value]) -> Vec<OrderBookLevel> {
    arr.iter()
        .filter_map(|item| {
            let row = item.as_array()?;
            if row.len() < 2 {
                return None;
            }
            let price = parse_num(&row[0])?;
            let size = parse_num(&row[1])?;
            (price > 0.0 && size > 0.0).then_some(OrderBookLevel { price, size })
        })
        .collect()
}

pub fn parse_binance_book(val: &Value, symbol: &str) -> Result<OrderBook, String> {
    let bids = parse_book_levels(
        val["bids"]
            .as_array()
            .ok_or_else(|| "Binance 订单簿缺少 bids".to_owned())?,
    );
    let asks = parse_book_levels(
        val["asks"]
            .as_array()
            .ok_or_else(|| "Binance 订单簿缺少 asks".to_owned())?,
    );
    Ok(OrderBook {
        exchange: ExchangeKind::Binance,
        symbol: normalize_pair(symbol).0,
        timestamp_ms: Utc::now().timestamp_millis(),
        bids,
        asks,
    })
}

pub fn parse_okx_book(val: &Value, symbol: &str) -> Result<OrderBook, String> {
    let first = val["data"]
        .as_array()
        .and_then(|d| d.first())
        .ok_or_else(|| "OKX 订单簿缺少 data[0]".to_owned())?;
    let bids = parse_book_levels(
        first["bids"]
            .as_array()
            .ok_or_else(|| "OKX 订单簿缺少 bids".to_owned())?,
    );
    let asks = parse_book_levels(
        first["asks"]
            .as_array()
            .ok_or_else(|| "OKX 订单簿缺少 asks".to_owned())?,
    );
    let ts = parse_i64(&first["ts"]).unwrap_or_else(|| Utc::now().timestamp_millis());
    Ok(OrderBook {
        exchange: ExchangeKind::Okx,
        symbol: normalize_pair(symbol).0,
        timestamp_ms: ts,
        bids,
        asks,
    })
}

pub fn parse_gate_book(val: &Value, symbol: &str) -> Result<OrderBook, String> {
    let bids = parse_book_levels(
        val["bids"]
            .as_array()
            .ok_or_else(|| "Gate.io 订单簿缺少 bids".to_owned())?,
    );
    let asks = parse_book_levels(
        val["asks"]
            .as_array()
            .ok_or_else(|| "Gate.io 订单簿缺少 asks".to_owned())?,
    );
    let ts = parse_i64(&val["current"]).unwrap_or_else(|| Utc::now().timestamp_millis());
    Ok(OrderBook {
        exchange: ExchangeKind::Gate,
        symbol: normalize_pair(symbol).0,
        timestamp_ms: ts,
        bids,
        asks,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_symbols_across_exchanges() {
        assert_eq!(format_symbol(ExchangeKind::Binance, "btc"), "BTCUSDT");
        assert_eq!(format_symbol(ExchangeKind::Okx, "BTC/USDT"), "BTC-USDT");
        assert_eq!(format_symbol(ExchangeKind::Gate, "ETH-USDT"), "ETH_USDT");
        assert_eq!(format_symbol(ExchangeKind::Binance, "SOL_USDC"), "SOLUSDC");
    }

    #[test]
    fn signs_binance_limit_order_deterministically() {
        let creds = ExchangeCredentials::new("test_bn_key", "test_bn_secret", None);
        let req = OrderRequest {
            exchange: ExchangeKind::Binance,
            market_kind: MarketKind::Spot,
            symbol: "BTC".into(),
            side: OrderSide::Buy,
            order_type: OrderType::Limit,
            quantity: 0.05,
            price: Some(68500.0),
            time_in_force: TimeInForce::Gtc,
            reduce_only: false,
            margin_mode: MarginMode::Isolated,
            leverage: None,
            client_order_id: Some("vd-1001".into()),
        };
        let signed = build_signed_order_request(&req, &creds, 1_700_000_000_000, true).unwrap();
        assert!(signed.dry_run);
        assert!(signed.url.starts_with("https://api.binance.com/api/v3/order/test?"));
        assert!(signed.url.contains("symbol=BTCUSDT&side=BUY&type=LIMIT&quantity=0.05&timeInForce=GTC&price=68500&newClientOrderId=vd-1001&recvWindow=5000&timestamp=1700000000000&signature="));
        assert_eq!(signed.headers.get("X-MBX-APIKEY").map(String::as_str), Some("test_bn_key"));

        // Verify signature matches raw HMAC-SHA256 hex.
        let query = signed
            .url
            .split_once('?')
            .unwrap()
            .1
            .split_once("&signature=")
            .unwrap();
        let expected = hex::encode(hmac_sha256_bytes("test_bn_secret", query.0));
        assert_eq!(query.1, expected);
    }

    #[test]
    fn signs_okx_order_with_iso_timestamp_and_base64() {
        let creds = ExchangeCredentials::new("okx_key", "okx_secret", Some("my_pass".into()));
        let req = OrderRequest {
            exchange: ExchangeKind::Okx,
            market_kind: MarketKind::Spot,
            symbol: "ETH/USDT".into(),
            side: OrderSide::Sell,
            order_type: OrderType::Market,
            quantity: 1.25,
            price: None,
            time_in_force: TimeInForce::Ioc,
            reduce_only: false,
            margin_mode: MarginMode::Isolated,
            leverage: None,
            client_order_id: None,
        };
        let signed = build_signed_order_request(&req, &creds, 1_700_000_000_123, true).unwrap();
        assert_eq!(signed.headers.get("OK-ACCESS-KEY").map(String::as_str), Some("okx_key"));
        assert_eq!(
            signed.headers.get("OK-ACCESS-TIMESTAMP").map(String::as_str),
            Some("2023-11-14T22:13:20.123Z")
        );
        assert_eq!(
            signed.headers.get("x-simulated-trading").map(String::as_str),
            Some("1")
        );
        let prehash = format!("2023-11-14T22:13:20.123ZPOST/api/v5/trade/order{}", signed.body);
        let expected = BASE64.encode(hmac_sha256_bytes("okx_secret", &prehash));
        assert_eq!(
            signed.headers.get("OK-ACCESS-SIGN").map(String::as_str),
            Some(expected.as_str())
        );
    }

    #[test]
    fn signs_gate_order_with_sha512_body_and_hmac_sha512() {
        let creds = ExchangeCredentials::new("gate_key", "gate_secret", None);
        let req = OrderRequest {
            exchange: ExchangeKind::Gate,
            market_kind: MarketKind::Spot,
            symbol: "SOL".into(),
            side: OrderSide::Buy,
            order_type: OrderType::Limit,
            quantity: 10.0,
            price: Some(150.5),
            time_in_force: TimeInForce::Gtc,
            reduce_only: false,
            margin_mode: MarginMode::Isolated,
            leverage: None,
            client_order_id: Some("paper1".into()),
        };
        let signed = build_signed_order_request(&req, &creds, 1_700_000_000_000, false).unwrap();
        assert_eq!(signed.headers.get("KEY").map(String::as_str), Some("gate_key"));
        assert_eq!(signed.headers.get("Timestamp").map(String::as_str), Some("1700000000"));
        assert!(signed.body.contains("\"currency_pair\":\"SOL_USDT\""));
        assert!(signed.body.contains("\"text\":\"t-paper1\""));
        let expected_sign = hmac_sha512_hex(
            "gate_secret",
            &format!(
                "POST\n/api/v4/spot/orders\n\n{}\n1700000000",
                sha512_hex(&signed.body)
            ),
        );
        assert_eq!(
            signed.headers.get("SIGN").map(String::as_str),
            Some(expected_sign.as_str())
        );
    }

    #[test]
    fn orderbook_vwap_and_imbalance_work() {
        let book = OrderBook {
            exchange: ExchangeKind::Binance,
            symbol: "BTC".into(),
            timestamp_ms: 0,
            bids: vec![
                OrderBookLevel { price: 100.0, size: 2.0 },
                OrderBookLevel { price: 99.0, size: 5.0 },
            ],
            asks: vec![
                OrderBookLevel { price: 101.0, size: 1.0 },
                OrderBookLevel { price: 102.0, size: 3.0 },
            ],
        };
        assert_eq!(book.mid_price(), Some(100.5));
        let (vwap, slip) = book.estimate_vwap_fill(OrderSide::Buy, 2.0).unwrap();
        assert!((vwap - 101.5).abs() < 1e-9);
        assert!(slip > 90.0 && slip < 110.0);
        let imb = book.depth_imbalance(2).unwrap();
        assert!(imb > 0.0); // bids notional 695 vs asks notional 407
    }

    #[test]
    fn parses_klines_for_all_three_exchanges() {
        let bn = json!([[1700000000000i64, "100", "110", "95", "105", "12.5"]]);
        assert_eq!(parse_binance_klines(&bn).unwrap()[0].close, 105.0);

        let okx = json!({"code":"0","data":[["1700000000000","100","110","95","105","12.5"]]});
        assert_eq!(parse_okx_klines(&okx).unwrap()[0].high, 110.0);

        let gate = json!([["1700000000","1250","105","110","95","100","12.5","true"]]);
        let g = parse_gate_klines(&gate).unwrap();
        assert_eq!(g[0].open_time_ms, 1700000000000);
        assert_eq!(g[0].open, 100.0);
        assert_eq!(g[0].close, 105.0);
    }

    #[test]
    fn live_order_blocked_without_env_unlock() {
        let client = ExchangeClient::new(None);
        let creds = ExchangeCredentials::new("k", "s", None);
        let req = OrderRequest {
            exchange: ExchangeKind::Binance,
            market_kind: MarketKind::Spot,
            symbol: "BTC".into(),
            side: OrderSide::Buy,
            order_type: OrderType::Market,
            quantity: 0.01,
            price: None,
            time_in_force: TimeInForce::Ioc,
            reduce_only: false,
            margin_mode: MarginMode::Isolated,
            leverage: None,
            client_order_id: None,
        };
        // Dry-run succeeds
        assert!(matches!(
            client.place_order(&req, &creds, false).unwrap(),
            OrderSubmission::DryRun(_)
        ));
        // Live without env flag fails
        if !live_execution_unlocked() {
            assert!(client.place_order(&req, &creds, true).is_err());
        }
    }

    #[test]
    fn parses_live_balances_for_all_three_exchanges() {
        let binance = json!({
            "balances": [
                {"asset": "USDT", "free": "1234.56", "locked": "0"},
                {"asset": "BTC", "free": "0.025", "locked": "0"}
            ]
        });
        assert_eq!(parse_binance_balance(&binance, "BTC").unwrap(), (1234.56, 0.025));

        let okx = json!({
            "code": "0",
            "data": [{
                "details": [
                    {"ccy": "USDT", "availBal": "888.5"},
                    {"ccy": "ETH", "availBal": "1.25"}
                ]
            }]
        });
        assert_eq!(parse_okx_balance(&okx, "ETH").unwrap(), (888.5, 1.25));

        let gate = json!([
            {"currency": "USDT", "available": "500.25"},
            {"currency": "SOL", "available": "12.5"}
        ]);
        assert_eq!(parse_gate_balance(&gate, "SOL").unwrap(), (500.25, 12.5));
    }

    #[test]
    fn signs_perpetual_futures_orders_for_all_three_exchanges() {
        // 1. Binance USD-M Futures
        let bn_creds = ExchangeCredentials::new("bn_k", "bn_s", None);
        let bn_req = OrderRequest {
            exchange: ExchangeKind::Binance,
            market_kind: MarketKind::Perpetual,
            symbol: "BTC".into(),
            side: OrderSide::Sell,
            order_type: OrderType::Market,
            quantity: 0.02,
            price: None,
            time_in_force: TimeInForce::Ioc,
            reduce_only: true,
            margin_mode: MarginMode::Isolated,
            leverage: Some(5.0),
            client_order_id: Some("perp1".into()),
        };
        let bn_signed = build_signed_order_request(&bn_req, &bn_creds, 1_700_000_000_000, false).unwrap();
        assert!(bn_signed.url.starts_with("https://fapi.binance.com/fapi/v1/order?"));
        assert!(bn_signed.url.contains("symbol=BTCUSDT&side=SELL&type=MARKET&quantity=0.02&reduceOnly=true"));

        // 2. OKX USDT-SWAP
        let okx_creds = ExchangeCredentials::new("ok_k", "ok_s", Some("ok_p".into()));
        let okx_req = OrderRequest {
            exchange: ExchangeKind::Okx,
            market_kind: MarketKind::Perpetual,
            symbol: "ETH".into(),
            side: OrderSide::Buy,
            order_type: OrderType::Market,
            quantity: 3.0,
            price: None,
            time_in_force: TimeInForce::Ioc,
            reduce_only: false,
            margin_mode: MarginMode::Cross,
            leverage: Some(10.0),
            client_order_id: None,
        };
        let okx_signed = build_signed_order_request(&okx_req, &okx_creds, 1_700_000_000_000, true).unwrap();
        assert!(okx_signed.body.contains("\"instId\":\"ETH-USDT-SWAP\""));
        assert!(okx_signed.body.contains("\"tdMode\":\"cross\""));
        assert!(!okx_signed.body.contains("tgtCcy"));

        // 3. Gate.io USDT Perpetual (negative size for short)
        let gt_creds = ExchangeCredentials::new("gt_k", "gt_s", None);
        let gt_req = OrderRequest {
            exchange: ExchangeKind::Gate,
            market_kind: MarketKind::Perpetual,
            symbol: "SOL".into(),
            side: OrderSide::Sell,
            order_type: OrderType::Market,
            quantity: 12.0,
            price: None,
            time_in_force: TimeInForce::Ioc,
            reduce_only: false,
            margin_mode: MarginMode::Isolated,
            leverage: Some(5.0),
            client_order_id: Some("gperp".into()),
        };
        let gt_signed = build_signed_order_request(&gt_req, &gt_creds, 1_700_000_000_000, false).unwrap();
        assert_eq!(gt_signed.url, "https://api.gateio.ws/api/v4/futures/usdt/orders");
        assert!(gt_signed.body.contains("\"contract\":\"SOL_USDT\""));
        assert!(gt_signed.body.contains("\"size\":-12"));
        assert!(gt_signed.body.contains("\"price\":\"0\""));
    }

    #[test]
    fn parses_perpetual_balances_positions_and_gate_futures_book() {
        let bn_bal = json!([{"asset":"USDT","availableBalance":"2500.50"}]);
        assert_eq!(parse_binance_futures_balance(&bn_bal).unwrap(), 2500.5);

        let bn_pos = json!([{
            "symbol":"BTCUSDT","positionAmt":"-0.05","entryPrice":"90000","markPrice":"89500",
            "unRealizedProfit":"25.0","leverage":"5","liquidationPrice":"106000","marginType":"isolated"
        }]);
        let bp = parse_binance_futures_positions(&bn_pos).unwrap();
        assert_eq!(bp.len(), 1);
        assert!(!bp[0].is_long);
        assert_eq!(bp[0].symbol, "BTC");
        assert_eq!(bp[0].size, 0.05);

        let okx_pos = json!({"code":"0","data":[{
            "instId":"ETH-USDT-SWAP","pos":"4","posSide":"net","avgPx":"3000","markPx":"3050",
            "upl":"20.0","lever":"10","liqPx":"2720","mgnMode":"cross"
        }]});
        let op = parse_okx_swap_positions(&okx_pos).unwrap();
        assert_eq!(op.len(), 1);
        assert!(op[0].is_long);
        assert_eq!(op[0].margin_mode, MarginMode::Cross);

        let gt_bal = json!({"available":"777.25","total":"900.0"});
        assert_eq!(parse_gate_futures_balance(&gt_bal).unwrap(), 777.25);

        let gt_pos = json!([{
            "contract":"SOL_USDT","size":-10,"entry_price":"180","mark_price":"175",
            "unrealised_pnl":"5.0","leverage":"5","liq_price":"210"
        }]);
        let gp = parse_gate_futures_positions(&gt_pos).unwrap();
        assert_eq!(gp.len(), 1);
        assert!(!gp[0].is_long);
        assert_eq!(gp[0].size, 10.0);

        let gt_book = json!({
            "current": 1700000000,
            "bids": [{"p": "175.1", "s": 200}],
            "asks": [{"p": "175.2", "s": 150}]
        });
        let gb = parse_gate_futures_book(&gt_book, "SOL").unwrap();
        assert_eq!(gb.best_bid(), Some(175.1));
        assert_eq!(gb.best_ask(), Some(175.2));
    }
}
