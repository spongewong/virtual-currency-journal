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
use std::collections::{BTreeMap, HashMap};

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

fn clean_credential_str(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control() && !matches!(*c, '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{FEFF}'))
        .collect::<String>()
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .to_owned()
}

impl ExchangeCredentials {
    pub fn new(
        api_key: impl Into<String>,
        api_secret: impl Into<String>,
        passphrase: Option<String>,
    ) -> Self {
        let key_raw = api_key.into();
        let sec_raw = api_secret.into();
        Self {
            api_key: clean_credential_str(&key_raw),
            api_secret: clean_credential_str(&sec_raw),
            passphrase: passphrase
                .map(|p| clean_credential_str(&p))
                .filter(|p| !p.is_empty()),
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

    fn binance_issue(&self) -> Option<&'static str> {
        if self.api_key.is_empty() {
            Some("请填写 Binance API Key")
        } else if self.api_secret.is_empty() {
            Some("缺少 Binance Secret，请填写与 API Key 配对的 Secret")
        } else if self.api_secret.contains("PRIVATE KEY") || self.api_key.contains("PRIVATE KEY") {
            Some("目前仅支持 Binance 系统生成的 HMAC 密钥，请勿粘贴 RSA 或 Ed25519 私钥")
        } else if self.api_key == self.api_secret {
            Some("Binance API Key 和 Secret 不能相同")
        } else if !self.api_key.bytes().chain(self.api_secret.bytes()).all(|b| b.is_ascii_graphic()) {
            Some("Binance API Key 或 Secret 含空格或非 ASCII 字符，请重新复制")
        } else {
            None
        }
    }

    pub fn is_valid(&self, exchange: ExchangeKind) -> bool {
        if exchange == ExchangeKind::Binance {
            return self.binance_issue().is_none();
        }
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

    pub fn binance_issue(&self) -> Option<&'static str> {
        ExchangeCredentials::new(&self.binance.api_key, &self.binance.api_secret, None).binance_issue()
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
    /// True when the position belongs to a dual/hedge position-mode account.
    #[serde(default)]
    pub dual_mode: bool,
    /// Active exchange-side Take-Profit trigger price if detected.
    #[serde(default)]
    pub tp_price: Option<f64>,
    /// Active exchange-side Stop-Loss trigger price if detected.
    #[serde(default)]
    pub sl_price: Option<f64>,
}

/// Open orders are exchange snapshots, independent of this session's receipts.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LiveOpenOrder {
    pub id: String,
    pub instrument: String,
    pub buy: bool,
    pub reduce_only: bool,
    pub kind: String,
    pub price: Option<f64>,
    pub total: f64,
    pub filled: f64,
    pub created_ms: i64,
}

fn parse_open_order(ex: ExchangeKind, row: &Value) -> Option<LiveOpenOrder> {
    let (id, instrument, qty, filled, price, kind, created_ms) = match ex {
        ExchangeKind::Gate => {
            let size = parse_num(&row["size"])?;
            let left = parse_num(&row["left"])?.abs();
            (&row["id"], "contract", size, size.abs() - left, "price", "order_type",
                parse_num(&row["create_time_ms"]).or_else(|| parse_num(&row["create_time"]).map(|v| v * 1000.0)))
        }
        ExchangeKind::Binance => (
            &row["orderId"], "symbol", parse_num(&row["origQty"])?,
            parse_num(&row["executedQty"])?, "price", "type", parse_num(&row["time"]),
        ),
        ExchangeKind::Okx => (
            &row["ordId"], "instId", parse_num(&row["sz"])?,
            parse_num(&row["accFillSz"])?, "px", "ordType", parse_num(&row["cTime"]),
        ),
    };
    let id = match id {
        Value::Number(n) => n.to_string(),
        Value::String(s) if !s.is_empty() => s.clone(),
        _ => return None,
    };
    let buy = match row["side"].as_str() {
        Some("buy" | "BUY") => true,
        Some("sell" | "SELL") => false,
        _ if ex == ExchangeKind::Gate && qty != 0.0 => qty > 0.0,
        _ => return None,
    };
    let price = parse_num(&row[price]).filter(|v| *v > 0.0);
    let kind = match row[kind].as_str().unwrap_or_default() {
        "limit" | "LIMIT" => "限价",
        "market" | "MARKET" => "市价",
        "post_only" => "只挂单",
        "" if price.is_some() => "限价",
        "" => "委托",
        other => other,
    };
    Some(LiveOpenOrder {
        id,
        instrument: row[instrument].as_str()?.to_owned(),
        buy,
        reduce_only: ["reduceOnly", "is_reduce_only", "reduce_only", "is_close"]
            .iter().any(|k| row[*k] == true || row[*k] == "true"),
        kind: kind.to_owned(),
        price,
        total: qty.abs(),
        filled: filled.clamp(0.0, qty.abs()),
        created_ms: created_ms.unwrap_or_default() as i64,
    })
}

fn open_order_pages(
    exchange: ExchangeKind,
    mut fetch: impl FnMut(usize, &str) -> Option<Value>,
) -> Option<Vec<LiveOpenOrder>> {
    let mut orders = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut cursor = String::new();
    // A failed or looping page must not masquerade as an empty account.
    for page in 0..50 {
        let body = fetch(page * 100, &cursor)?;
        let rows = if exchange == ExchangeKind::Okx {
            if body["code"] != "0" {
                return None;
            }
            body["data"].as_array()?
        } else {
            body.as_array()?
        };
        let previous = orders.len();
        for row in rows {
            let order = parse_open_order(exchange, row)?;
            cursor.clone_from(&order.id);
            if seen.insert((order.instrument.clone(), order.id.clone())) {
                orders.push(order);
            }
        }
        if exchange == ExchangeKind::Binance || rows.len() < 100 {
            orders.sort_by_key(|o| std::cmp::Reverse(o.created_ms));
            return Some(orders);
        }
        if orders.len() == previous {
            return None;
        }
    }
    None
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
    pub open_orders: Option<Vec<LiveOpenOrder>>,
    #[serde(default)]
    pub dual_mode: bool,
    #[serde(default)]
    pub contract_spec: ContractSpec,
    pub updated_ms: i64,
}

/// Request to place exchange-side Take-Profit / Stop-Loss trigger orders on a perpetual position.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LiveTpSlRequest {
    pub exchange: ExchangeKind,
    pub symbol: String,
    pub is_long: bool,
    pub margin_mode: MarginMode,
    #[serde(default)]
    pub dual_mode: bool,
    pub ref_price: f64,
    pub take_profit: Option<f64>,
    pub stop_loss: Option<f64>,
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

/// Only explicit exchange responses qualify. An empty book, timeout or rejected
/// key cannot establish whether an instrument exists.
pub const MISSING_INSTRUMENT: &str = "交易对不存在";

fn missing_instrument(body: &Value) -> bool {
    matches!(parse_i64(&body["code"]), Some(51001 | -1121))
        || matches!(body["label"].as_str(), Some("CONTRACT_NOT_FOUND" | "INVALID_CURRENCY" | "INVALID_CURRENCY_PAIR"))
}

pub fn market_json(response: Result<ureq::Response, ureq::Error>) -> Result<Value, String> {
    let (resp, status) = match response {
        Ok(resp) => (resp, None),
        Err(ureq::Error::Status(code, resp)) => (resp, Some(code)),
        Err(ureq::Error::Transport(e)) => return Err(format!("网络错误 {:?}，请检查代理", e.kind())),
    };
    let value = resp.into_json::<Value>();
    if value.as_ref().is_ok_and(missing_instrument) {
        return Err(MISSING_INSTRUMENT.into());
    }
    if let Some(code) = status {
        return Err(format!("HTTP {code}"));
    }
    value.map_err(|_| "响应解析失败".into())
}

fn okx_error_hint(body: &Value) -> Option<&'static str> {
    let detail = body.get("data").and_then(|d| d.get(0)).and_then(|row| parse_i64(&row["sCode"]));
    match detail.filter(|code| *code != 0).or_else(|| parse_i64(&body["code"])) {
        Some(50123) => Some("OKX 50123 · 当前 API Key 无权交易该币种。请在 OKX 核对该密钥的交易权限及账户可交易范围。"),
        Some(51001) => Some("OKX 51001 · 当前市场不存在该交易对，请切换币种或交易所。"),
        _ => None,
    }
}

fn binance_depth(depth: usize) -> usize {
    match depth {
        0..=5 => 5,
        6..=10 => 10,
        11..=20 => 20,
        _ => 50,
    }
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
        market_json(
            self.agent.get(url)
                .set("Accept", "application/json")
                .set("User-Agent", "virtual-diary/2.22")
                .call(),
        )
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
            match self.get_json(&url).and_then(|v| parse_binance_klines(&v)) {
                Ok(candles) if !candles.is_empty() => return Ok(candles),
                Ok(_) => last_err = "Binance 现货 K 线为空".to_owned(),
                Err(e) => last_err = e,
            }
        }
        let fapi_url = format!(
            "{BINANCE_FUTURES_HOST}/fapi/v1/klines?symbol={pair}&interval={}&limit={limit}",
            interval.binance_code()
        );
        match self
            .get_json(&fapi_url)
            .and_then(|v| parse_binance_klines(&v))
        {
            Ok(candles) if !candles.is_empty() => Ok(candles),
            Ok(_) => Err(last_err),
            Err(e) => Err(if last_err.is_empty() { e } else { last_err }),
        }
    }

    fn fetch_okx_klines(
        &self,
        symbol: &str,
        interval: KlineInterval,
        limit: usize,
    ) -> Result<Vec<MarketCandle>, String> {
        let spot_pair = format_symbol(ExchangeKind::Okx, symbol);
        let swap_pair = format_perpetual_symbol(ExchangeKind::Okx, symbol);
        let limit = limit.min(300);
        let mut last_err = String::new();
        for inst_id in [spot_pair.as_str(), swap_pair.as_str()] {
            for host in OKX_HOSTS {
                let url = format!(
                    "{host}/api/v5/market/candles?instId={inst_id}&bar={}&limit={limit}",
                    interval.okx_code()
                );
                match self.get_json(&url).and_then(|v| parse_okx_klines(&v)) {
                    Ok(candles) if !candles.is_empty() => return Ok(candles),
                    Ok(_) => last_err = "OKX K 线为空".to_owned(),
                    Err(e) => last_err = e,
                }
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
        let spot_url = format!(
            "{GATE_HOST}/api/v4/spot/candlesticks?currency_pair={pair}&interval={}&limit={limit}",
            interval.gate_code()
        );
        if let Ok(candles) = self.get_json(&spot_url).and_then(|v| parse_gate_klines(&v)) {
            if !candles.is_empty() {
                return Ok(candles);
            }
        }
        let fut_url = format!(
            "{GATE_HOST}/api/v4/futures/usdt/candlesticks?contract={pair}&interval={}&limit={limit}",
            interval.gate_code()
        );
        let val = self.get_json(&fut_url)?;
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
                Err(e) if e == MISSING_INSTRUMENT => return Err(e),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    fn fetch_binance_futures_book(&self, symbol: &str, depth: usize) -> Result<OrderBook, String> {
        let pair = format_perpetual_symbol(ExchangeKind::Binance, symbol);
        let limit = binance_depth(depth);
        let url = format!("{BINANCE_FUTURES_HOST}/fapi/v1/depth?symbol={pair}&limit={limit}");
        let mut book = parse_binance_book(&self.get_json(&url)?, symbol)?;
        book.bids.truncate(depth);
        book.asks.truncate(depth);
        Ok(book)
    }

    fn fetch_okx_book(&self, symbol: &str, depth: usize) -> Result<OrderBook, String> {
        let pair = format_symbol(ExchangeKind::Okx, symbol);
        let mut last_err = String::new();
        for host in OKX_HOSTS {
            let url = format!("{host}/api/v5/market/books?instId={pair}&sz={depth}");
            match self.get_json(&url) {
                Ok(val) => return parse_okx_book(&val, symbol),
                Err(e) if e == MISSING_INSTRUMENT => return Err(e),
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
                Err(e) if e == MISSING_INSTRUMENT => return Err(e),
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

    fn check_short_funding(&self, req: &OrderRequest) -> Result<(), String> {
        if req.market_kind != MarketKind::Perpetual || req.side != OrderSide::Sell || req.reduce_only {
            return Ok(());
        }
        let (base, quote) = normalize_pair(&req.symbol);
        if quote != "USDT" || !is_scannable_altcoin(&base) {
            return Ok(());
        }
        let contract = format_perpetual_symbol(req.exchange, &req.symbol);
        let rate = match req.exchange {
            ExchangeKind::Gate => self.get_json(&format!(
                "{GATE_HOST}/api/v4/futures/usdt/tickers?contract={contract}"
            )).ok().and_then(|v| market_funding(req.exchange, &v).remove(&base)),
            ExchangeKind::Binance => self.get_json(&format!(
                "{BINANCE_FUTURES_HOST}/fapi/v1/premiumIndex?symbol={contract}"
            )).ok().filter(|v| v["symbol"] == contract)
                .and_then(|v| parse_num(&v["lastFundingRate"])),
            ExchangeKind::Okx => OKX_HOSTS.iter().find_map(|host| {
                let body = self.get_json(&format!(
                    "{host}/api/v5/public/funding-rate?instId={contract}"
                )).ok()?;
                market_funding(req.exchange, &body).remove(&base)
            }),
        };
        match funding_state(rate) {
            ShortFunding::Blocked => Err(format!("{contract} 费率 ≤ -2%，禁止开空，未发送委托")),
            ShortFunding::Missing => Err(format!("{contract} 费率核验失败，未发送开空委托")),
            _ => Ok(()),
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
        self.check_short_funding(req)?;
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
            open_orders: None,
            dual_mode: false,
            contract_spec: ContractSpec::default(),
            updated_ms: now_ms,
        })
    }

    fn gate_signed_get(
        &self,
        path: &str,
        query: &str,
        creds: &ExchangeCredentials,
    ) -> Result<Value, String> {
        let ts_sec = (Utc::now().timestamp_millis() / 1000).to_string();
        let empty_hash = sha512_hex("");
        let sig = hmac_sha512_hex(
            &creds.api_secret,
            &format!("GET\n{path}\n{query}\n{empty_hash}\n{ts_sec}"),
        );
        let mut headers = BTreeMap::new();
        headers.insert("KEY".into(), creds.api_key.clone());
        headers.insert("Timestamp".into(), ts_sec);
        headers.insert("SIGN".into(), sig);
        headers.insert("Accept".into(), "application/json".into());
        let url = if query.is_empty() {
            format!("{GATE_HOST}{path}")
        } else {
            format!("{GATE_HOST}{path}?{query}")
        };
        let req = SignedRequest {
            exchange: ExchangeKind::Gate,
            method: "GET".into(),
            url,
            headers,
            body: String::new(),
            dry_run: false,
        };
        let (_, body) = self.execute_signed(&req)?;
        Ok(body)
    }

    fn fetch_live_perpetual_state(
        &self,
        exchange: ExchangeKind,
        base: &str,
        creds: &ExchangeCredentials,
        now_ms: i64,
    ) -> Result<LiveBalance, String> {
        let spec = self.fetch_contract_spec(exchange, base);
        let (usdt_available, positions, open_orders, dual_mode) = match exchange {
            ExchangeKind::Binance => {
                let bal_query = format!("recvWindow=5000&timestamp={}", Utc::now().timestamp_millis());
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
                    headers: headers.clone(),
                    body: String::new(),
                    dry_run: false,
                };
                let mut positions = parse_binance_futures_positions(&self.execute_signed(&pos_req)?.1)?;
                let dual_mode = positions.iter().any(|p| p.dual_mode);

                // Query open orders (also extracts active STOP_MARKET / TAKE_PROFIT_MARKET TP/SL!)
                let ord_query = format!(
                    "recvWindow=5000&timestamp={}",
                    Utc::now().timestamp_millis()
                );
                let ord_sig = hex::encode(hmac_sha256_bytes(&creds.api_secret, &ord_query));
                let ord_req = SignedRequest {
                    exchange,
                    method: "GET".into(),
                    url: format!(
                        "{BINANCE_FUTURES_HOST}/fapi/v1/openOrders?{ord_query}&signature={ord_sig}"
                    ),
                    headers,
                    body: String::new(),
                    dry_run: false,
                };
                let open_orders = open_order_pages(exchange, |_, _| {
                    let (_, body) = self.execute_signed(&ord_req).ok()?;
                    attach_binance_open_tpsl(&body, &mut positions);
                    Some(body)
                });
                (usdt, positions, open_orders, dual_mode)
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
                let positions = parse_okx_swap_positions(&self.execute_signed(&pos_req)?.1)?;
                let dual_mode = positions.iter().any(|p| p.dual_mode);
                let open_orders = open_order_pages(exchange, |_, after| {
                    let mut path = "/api/v5/trade/orders-pending?instType=SWAP&limit=100".to_owned();
                    if !after.is_empty() {
                        if !after.bytes().all(|c| c.is_ascii_digit()) {
                            return None;
                        }
                        path.push_str("&after=");
                        path.push_str(after);
                    }
                    let ts = Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
                    let sign = BASE64.encode(hmac_sha256_bytes(&creds.api_secret, &format!("{ts}GET{path}")));
                    let mut headers = pos_req.headers.clone();
                    headers.insert("OK-ACCESS-SIGN".into(), sign);
                    headers.insert("OK-ACCESS-TIMESTAMP".into(), ts);
                    let req = SignedRequest {
                        exchange, method: "GET".into(), url: format!("{}{path}", OKX_HOSTS[0]),
                        headers, body: String::new(), dry_run: false,
                    };
                    self.execute_signed(&req).ok().map(|(_, body)| body)
                });
                (usdt, positions, open_orders, dual_mode)
            }
            ExchangeKind::Gate => {
                let bal_body = self.gate_signed_get("/api/v4/futures/usdt/accounts", "", creds)?;
                let usdt = parse_gate_futures_balance(&bal_body)?;
                let account_dual_mode = bal_body["in_dual_mode"].as_bool().unwrap_or(false);

                // Gate.io GET /futures/usdt/positions MUST pass `holding=true` (and paginate
                // limit/offset) so closed historical contracts (size=0) never crowd out or
                // truncate currently open positions!
                let mut positions: Vec<LivePerpPosition> = Vec::new();
                let mut fetched_ok = false;
                for page in 0..5usize {
                    let offset = page * 100;
                    let query = format!("holding=true&limit=100&offset={offset}");
                    match self.gate_signed_get("/api/v4/futures/usdt/positions", &query, creds) {
                        Ok(body) if body.is_array() => {
                            fetched_ok = true;
                            let raw_len = body.as_array().map(|a| a.len()).unwrap_or(0);
                            if let Ok(mut parsed) = parse_gate_futures_positions(&body) {
                                for p in &mut parsed {
                                    if account_dual_mode {
                                        p.dual_mode = true;
                                    }
                                }
                                positions.extend(parsed);
                            }
                            if raw_len < 100 {
                                break;
                            }
                        }
                        _ if fetched_ok => return Err("合约持仓分页查询失败".into()),
                        _ => break,
                    }
                }
                if !fetched_ok {
                    // Fallback: bare holding=true, then legacy unparameterized query.
                    let body = self
                        .gate_signed_get("/api/v4/futures/usdt/positions", "holding=true", creds)
                        .or_else(|_| {
                            self.gate_signed_get("/api/v4/futures/usdt/positions", "", creds)
                        });
                    positions = parse_gate_futures_positions(&body?)?;
                    for p in &mut positions {
                        p.dual_mode |= account_dual_mode;
                    }
                }

                // Attach active TP/SL price-triggered orders to their matching positions.
                if let Ok(po_body) = self.gate_signed_get(
                    "/api/v4/futures/usdt/price_orders",
                    "status=open&limit=100",
                    creds,
                ) {
                    attach_gate_open_tpsl(&po_body, &mut positions);
                }

                let open_orders = open_order_pages(exchange, |offset, _| {
                    let query = format!("status=open&limit=100&offset={offset}");
                    self.gate_signed_get("/api/v4/futures/usdt/orders", &query, creds).ok()
                });
                let dual_mode = account_dual_mode || positions.iter().any(|p| p.dual_mode);
                (usdt, positions, open_orders, dual_mode)
            }
        };
        Ok(LiveBalance {
            exchange,
            market_kind: MarketKind::Perpetual,
            base_symbol: base.to_owned(),
            usdt_available,
            base_available: 0.0,
            positions,
            open_orders,
            dual_mode,
            contract_spec: spec,
            updated_ms: Utc::now().timestamp_millis(),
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
                if signed.exchange == ExchangeKind::Okx {
                    if let Some(hint) = okx_error_hint(&body) {
                        return Err(hint.into());
                    }
                }
                Ok((status, body))
            }
            Err(ureq::Error::Status(code, resp)) => {
                let text = resp.into_string().unwrap_or_default();
                if signed.exchange == ExchangeKind::Okx {
                    if let Some(hint) = serde_json::from_str(&text).ok().as_ref().and_then(okx_error_hint) {
                        return Err(hint.into());
                    }
                }
                let short: String = text.chars().take(240).collect();
                if signed.exchange == ExchangeKind::Binance {
                    let error = serde_json::from_str::<Value>(&text).unwrap_or_default();
                    if let Some(reason) = parse_i64(&error["code"]).and_then(binance_error_hint) {
                        return Err(format!("Binance {}（HTTP {code}）{reason}", error["code"]));
                    }
                }
                let sig_hint = match signed.exchange {
                    ExchangeKind::Gate if short.contains("INVALID_SIGNATURE") || short.contains("Signature mismatch") =>
                        "（请核对 Gate.io APIv4 密钥配对和系统时间）",
                    ExchangeKind::Okx if short.contains("50113") =>
                        "（请核对 OKX API Key、Secret 和口令）",
                    _ => "",
                };
                Err(format!(
                    "{} API 返回错误 (HTTP {code}): {short}{sig_hint}",
                    signed.exchange.label()
                ))
            }
            Err(ureq::Error::Transport(e)) => Err(format!(
                "{} API 网络请求失败（{:?}），请检查网络与代理", signed.exchange.label(), e.kind()
            )),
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

fn binance_error_hint(code: i64) -> Option<&'static str> {
    match code {
        -1022 => Some("签名失败，请在设置与说明中重新填写同一对 Binance HMAC API Key 和 Secret，再保存并测试连接。"),
        -1021 => Some("请求时间超出允许范围，请同步系统时间并检查网络延迟。"),
        -2014 => Some("API Key 格式不正确，请检查是否粘贴了多余字符。"),
        -2015 => Some("请核对 API Key、IP 白名单及账户的接口访问权限。"),
        _ => None,
    }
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
            return parse_num(&row["availableBalance"])
                .ok_or_else(|| "Binance 未返回有效的 USDT 可用保证金".to_owned());
        }
    }
    Err("Binance 合约余额响应缺少 USDT 记录".to_owned())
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
        let pos_side = row["positionSide"].as_str().unwrap_or("BOTH");
        let dual_mode = pos_side.eq_ignore_ascii_case("LONG")
            || pos_side.eq_ignore_ascii_case("SHORT");
        let is_long = if pos_side.eq_ignore_ascii_case("LONG") {
            true
        } else if pos_side.eq_ignore_ascii_case("SHORT") {
            false
        } else {
            amt > 0.0
        };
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
            is_long,
            size: amt.abs(),
            entry_price: parse_num(&row["entryPrice"]).unwrap_or(0.0),
            mark_price: parse_num(&row["markPrice"]).unwrap_or(0.0),
            unrealized_pnl: parse_num(&row["unRealizedProfit"]).unwrap_or(0.0),
            leverage: parse_num(&row["leverage"]).unwrap_or(1.0).max(1.0),
            liquidation_price: parse_num(&row["liquidationPrice"]).filter(|v| *v > 0.0),
            margin_mode,
            dual_mode,
            tp_price: None,
            sl_price: None,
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
        let dual_mode = pos_side == "long" || pos_side == "short";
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
            dual_mode,
            tp_price: None,
            sl_price: None,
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
        let mode = row["mode"].as_str().unwrap_or("single");
        let dual_mode = mode == "dual_long"
            || mode == "dual_short"
            || row["dual_mode"].as_bool().unwrap_or(false);
        let is_long = match mode {
            "dual_long" => true,
            "dual_short" => false,
            _ => sz > 0.0,
        };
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
            is_long,
            size: sz.abs(),
            entry_price: parse_num(&row["entry_price"]).unwrap_or(0.0),
            mark_price: parse_num(&row["mark_price"]).unwrap_or(0.0),
            unrealized_pnl: parse_num(&row["unrealised_pnl"]).unwrap_or(0.0),
            leverage: effective_lev,
            liquidation_price: parse_num(&row["liq_price"]).filter(|v| *v > 0.0),
            margin_mode,
            dual_mode,
            tp_price: None,
            sl_price: None,
        });
    }
    Ok(out)
}

/// Attaches active Gate.io price-triggered TP/SL orders onto matching positions.
pub fn attach_gate_open_tpsl(val: &Value, positions: &mut [LivePerpPosition]) {
    let Some(rows) = val.as_array() else {
        return;
    };
    for row in rows {
        let initial = &row["initial"];
        let trigger = &row["trigger"];
        let contract = initial["contract"].as_str().unwrap_or_default();
        if contract.is_empty() {
            continue;
        }
        let sym = normalize_pair(contract).0;
        let Some(trig_px) = parse_num(&trigger["price"]).filter(|p| *p > 0.0) else {
            continue;
        };
        let rule = parse_i64(&trigger["rule"]).unwrap_or(0);
        let ord_type = row["order_type"].as_str().unwrap_or_default();
        let auto_size = initial["auto_size"].as_str().unwrap_or_default();
        let init_sz = parse_num(&initial["size"]).unwrap_or(0.0);
        let targets_long = if ord_type.contains("long") || auto_size == "close_long" {
            Some(true)
        } else if ord_type.contains("short") || auto_size == "close_short" {
            Some(false)
        } else if init_sz < 0.0 {
            Some(true)
        } else if init_sz > 0.0 {
            Some(false)
        } else {
            None
        };
        for pos in positions.iter_mut() {
            if pos.symbol != sym {
                continue;
            }
            if let Some(tl) = targets_long {
                if pos.is_long != tl {
                    continue;
                }
            }
            let is_tp = if pos.is_long {
                rule == 1 || (rule == 0 && trig_px > pos.entry_price)
            } else {
                rule == 2 || (rule == 0 && trig_px < pos.entry_price)
            };
            if is_tp {
                pos.tp_price = Some(trig_px);
            } else {
                pos.sl_price = Some(trig_px);
            }
        }
    }
}

/// Attaches active Binance USD-M STOP_MARKET / TAKE_PROFIT_MARKET orders onto matching positions.
pub fn attach_binance_open_tpsl(val: &Value, positions: &mut [LivePerpPosition]) {
    let Some(rows) = val.as_array() else {
        return;
    };
    for row in rows {
        let otype = row["type"].as_str().unwrap_or_default();
        let is_tp = otype.starts_with("TAKE_PROFIT");
        let is_sl = otype == "STOP" || otype == "STOP_MARKET";
        if !is_tp && !is_sl {
            continue;
        }
        let raw_sym = row["symbol"].as_str().unwrap_or_default();
        let sym = normalize_pair(raw_sym).0;
        let Some(stop_px) = parse_num(&row["stopPrice"]).filter(|p| *p > 0.0) else {
            continue;
        };
        let side = row["side"].as_str().unwrap_or_default();
        let pos_side = row["positionSide"].as_str().unwrap_or("BOTH");
        let targets_long = if pos_side.eq_ignore_ascii_case("LONG") {
            Some(true)
        } else if pos_side.eq_ignore_ascii_case("SHORT") {
            Some(false)
        } else if side.eq_ignore_ascii_case("SELL") {
            Some(true)
        } else if side.eq_ignore_ascii_case("BUY") {
            Some(false)
        } else {
            None
        };
        for pos in positions.iter_mut() {
            if pos.symbol != sym {
                continue;
            }
            if let Some(tl) = targets_long {
                if pos.is_long != tl {
                    continue;
                }
            }
            if is_tp {
                pos.tp_price = Some(stop_px);
            } else {
                pos.sl_price = Some(stop_px);
            }
        }
    }
}

/// Validates Take-Profit & Stop-Loss trigger prices relative to position side & reference price.
pub fn validate_tpsl_prices(
    is_long: bool,
    ref_price: f64,
    take_profit: Option<f64>,
    stop_loss: Option<f64>,
) -> Result<(), String> {
    let tp = take_profit.filter(|v| v.is_finite() && *v > 0.0);
    let sl = stop_loss.filter(|v| v.is_finite() && *v > 0.0);
    if tp.is_none() && sl.is_none() {
        return Err("请至少填写一个有效的止盈价或止损价".to_owned());
    }
    if ref_price.is_finite() && ref_price > 0.0 {
        if is_long {
            if let Some(t) = tp {
                if t <= ref_price {
                    return Err(format!(
                        "做多止盈价 ({t}) 必须高于当前参考价 ({ref_price})"
                    ));
                }
            }
            if let Some(s) = sl {
                if s >= ref_price {
                    return Err(format!(
                        "做多止损价 ({s}) 必须低于当前参考价 ({ref_price})"
                    ));
                }
            }
        } else {
            if let Some(t) = tp {
                if t >= ref_price {
                    return Err(format!(
                        "做空止盈价 ({t}) 必须低于当前参考价 ({ref_price})"
                    ));
                }
            }
            if let Some(s) = sl {
                if s <= ref_price {
                    return Err(format!(
                        "做空止损价 ({s}) 必须高于当前参考价 ({ref_price})"
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Builds cryptographically signed perpetual TP/SL trigger order requests for Binance, OKX, or Gate.io.
pub fn build_signed_futures_tpsl_requests(
    req: &LiveTpSlRequest,
    creds: &ExchangeCredentials,
    now_ms: i64,
    dry_run: bool,
) -> Result<Vec<(String, SignedRequest)>, String> {
    if !creds.is_valid(req.exchange) {
        return Err(format!("{} API 凭证不完整，无法签署止盈止损委托", req.exchange.label()));
    }
    validate_tpsl_prices(req.is_long, req.ref_price, req.take_profit, req.stop_loss)?;
    let tp = req.take_profit.filter(|v| v.is_finite() && *v > 0.0);
    let sl = req.stop_loss.filter(|v| v.is_finite() && *v > 0.0);

    let mut out = Vec::new();
    match req.exchange {
        ExchangeKind::Binance => {
            let pair = format_perpetual_symbol(ExchangeKind::Binance, &req.symbol);
            let close_side = if req.is_long { "SELL" } else { "BUY" };
            let pos_side_param = if req.dual_mode {
                if req.is_long {
                    "&positionSide=LONG"
                } else {
                    "&positionSide=SHORT"
                }
            } else {
                ""
            };
            let specs: [(&str, &str, Option<f64>); 2] = [
                ("止盈", "TAKE_PROFIT_MARKET", tp),
                ("止损", "STOP_MARKET", sl),
            ];
            for (i, (label, ord_type, px_opt)) in specs.into_iter().enumerate() {
                let Some(px) = px_opt else { continue };
                let ts = now_ms + i as i64;
                let query = format!(
                    "symbol={pair}&side={close_side}&type={ord_type}&stopPrice={}&closePosition=true&workingType=MARK_PRICE&priceProtect=true{pos_side_param}&recvWindow=5000&timestamp={ts}",
                    fmt_decimal(px)
                );
                let sig = hex::encode(hmac_sha256_bytes(&creds.api_secret, &query));
                let mut headers = BTreeMap::new();
                headers.insert("X-MBX-APIKEY".into(), creds.api_key.clone());
                headers.insert(
                    "Content-Type".into(),
                    "application/x-www-form-urlencoded".into(),
                );
                out.push((
                    label.to_owned(),
                    SignedRequest {
                        exchange: ExchangeKind::Binance,
                        method: "POST".into(),
                        url: format!("{BINANCE_FUTURES_HOST}/fapi/v1/order?{query}&signature={sig}"),
                        headers,
                        body: String::new(),
                        dry_run,
                    },
                ));
            }
        }
        ExchangeKind::Okx => {
            let inst_id = format_perpetual_symbol(ExchangeKind::Okx, &req.symbol);
            let close_side = if req.is_long { "sell" } else { "buy" };
            let ord_type = if tp.is_some() && sl.is_some() {
                "oco"
            } else {
                "conditional"
            };
            let mut map = serde_json::Map::new();
            map.insert("instId".into(), json!(inst_id));
            map.insert("tdMode".into(), json!(req.margin_mode.okx_code()));
            map.insert("side".into(), json!(close_side));
            map.insert("ordType".into(), json!(ord_type));
            map.insert("closeFraction".into(), json!("1"));
            map.insert("reduceOnly".into(), json!(true));
            if req.dual_mode {
                map.insert(
                    "posSide".into(),
                    json!(if req.is_long { "long" } else { "short" }),
                );
            }
            if let Some(t) = tp {
                map.insert("tpTriggerPx".into(), json!(fmt_decimal(t)));
                map.insert("tpOrdPx".into(), json!("-1"));
                map.insert("tpTriggerPxType".into(), json!("last"));
            }
            if let Some(s) = sl {
                map.insert("slTriggerPx".into(), json!(fmt_decimal(s)));
                map.insert("slOrdPx".into(), json!("-1"));
                map.insert("slTriggerPxType".into(), json!("last"));
            }
            let body = Value::Object(map).to_string();
            let path = "/api/v5/trade/order-algo";
            let ts_iso = DateTime::<Utc>::from_timestamp_millis(now_ms)
                .unwrap_or_else(Utc::now)
                .format("%Y-%m-%dT%H:%M:%S%.3fZ")
                .to_string();
            let prehash = format!("{ts_iso}POST{path}{body}");
            let sig = BASE64.encode(hmac_sha256_bytes(&creds.api_secret, &prehash));
            let mut headers = BTreeMap::new();
            headers.insert("OK-ACCESS-KEY".into(), creds.api_key.clone());
            headers.insert("OK-ACCESS-SIGN".into(), sig);
            headers.insert("OK-ACCESS-TIMESTAMP".into(), ts_iso);
            headers.insert(
                "OK-ACCESS-PASSPHRASE".into(),
                creds.passphrase.clone().unwrap_or_default(),
            );
            headers.insert("Content-Type".into(), "application/json".into());
            let label = match (tp.is_some(), sl.is_some()) {
                (true, true) => "止盈+止损",
                (true, false) => "止盈",
                _ => "止损",
            };
            out.push((
                label.to_owned(),
                SignedRequest {
                    exchange: ExchangeKind::Okx,
                    method: "POST".into(),
                    url: format!("{}{path}", OKX_HOSTS[0]),
                    headers,
                    body,
                    dry_run,
                },
            ));
        }
        ExchangeKind::Gate => {
            let contract = format_perpetual_symbol(ExchangeKind::Gate, &req.symbol);
            let order_type = if req.is_long {
                "close-long-position"
            } else {
                "close-short-position"
            };
            let path = "/api/v4/futures/usdt/price_orders";
            let specs: [(&str, Option<f64>, i32); 2] = [
                ("止盈", tp, if req.is_long { 1 } else { 2 }),
                ("止损", sl, if req.is_long { 2 } else { 1 }),
            ];
            for (label, px_opt, rule) in specs {
                let Some(px) = px_opt else { continue };
                let mut initial = serde_json::Map::new();
                initial.insert("contract".into(), json!(contract));
                initial.insert("size".into(), json!(0));
                initial.insert("price".into(), json!("0"));
                initial.insert("tif".into(), json!("ioc"));
                initial.insert("reduce_only".into(), json!(true));
                if req.dual_mode {
                    initial.insert(
                        "auto_size".into(),
                        json!(if req.is_long {
                            "close_long"
                        } else {
                            "close_short"
                        }),
                    );
                } else {
                    initial.insert("close".into(), json!(true));
                }
                let body = json!({
                    "initial": Value::Object(initial),
                    "trigger": {
                        "strategy_type": 0,
                        "price_type": 0,
                        "price": fmt_decimal(px),
                        "rule": rule,
                        "expiration": 2592000
                    },
                    "order_type": order_type
                })
                .to_string();
                let ts_sec = (now_ms / 1000).to_string();
                let body_hash = sha512_hex(&body);
                let sign_payload = format!("POST\n{path}\n\n{body_hash}\n{ts_sec}");
                let sig = hmac_sha512_hex(&creds.api_secret, &sign_payload);
                let mut headers = BTreeMap::new();
                headers.insert("KEY".into(), creds.api_key.clone());
                headers.insert("Timestamp".into(), ts_sec);
                headers.insert("SIGN".into(), sig);
                headers.insert("Content-Type".into(), "application/json".into());
                headers.insert("Accept".into(), "application/json".into());
                out.push((
                    label.to_owned(),
                    SignedRequest {
                        exchange: ExchangeKind::Gate,
                        method: "POST".into(),
                        url: format!("{GATE_HOST}{path}"),
                        headers,
                        body,
                        dry_run,
                    },
                ));
            }
        }
    }
    Ok(out)
}

/// Determines whether a Gate.io `POST /futures/usdt/price_orders` error specifically indicates
/// a single-position vs. dual-position mode mismatch, returning the target `dual_mode` to retry
/// with. Crucially, when `current_dual` is already `true`, generic `AUTO_INVALID_*` or `close`
/// errors must NEVER flip back to single mode (`close: true`), which would otherwise trigger
/// Gate.io HTTP 400 `1018 / AUTO_INVALID_PARAM_CLOSE` and hide the real underlying error.
fn gate_tpsl_mode_mismatch_target(current_dual: bool, err: &str) -> Option<bool> {
    let lower = err.to_ascii_lowercase();
    if !current_dual {
        if err.contains("AUTO_INVALID_PARAM_CLOSE")
            || lower.contains("in dual mode")
            || lower.contains("dual mode")
            || lower.contains("auto_size")
        {
            return Some(true);
        }
    } else if lower.contains("single mode")
        || lower.contains("not in dual mode")
        || (lower.contains("auto_size") && lower.contains("single"))
    {
        return Some(false);
    }
    None
}

fn quantize_price_to_tick(price: f64, tick: f64) -> f64 {
    if !price.is_finite() || price <= 0.0 || !tick.is_finite() || tick <= 0.0 {
        return price;
    }
    let steps = (price / tick).round();
    if steps <= 0.0 {
        return price;
    }
    // Round to 10 significant decimal places to strip IEEE-754 noise (e.g. 43.120000000000005).
    ((steps * tick) * 1e10).round() / 1e10
}

impl ExchangeClient {
    /// Submits real exchange-side Take-Profit / Stop-Loss trigger orders for a live perpetual
    /// position on Gate.io, Binance, or OKX. For Gate.io, queries `/futures/usdt/accounts`
    /// (`in_dual_mode`) authoritatively first, aligns trigger prices to `order_price_round`, and
    /// only retries on genuine single/dual mode mismatches so dual-mode accounts never send
    /// `close: true`.
    pub fn place_futures_tpsl_confirmed(
        &self,
        req: &LiveTpSlRequest,
        creds: &ExchangeCredentials,
    ) -> Result<Vec<LiveOrderReceipt>, String> {
        let mut effective_req = req.clone();
        if effective_req.exchange == ExchangeKind::Gate {
            if let Ok(bal_body) = self.gate_signed_get("/api/v4/futures/usdt/accounts", "", creds) {
                if bal_body["in_dual_mode"].as_bool() == Some(true) {
                    effective_req.dual_mode = true;
                }
            }
            let contract = format_perpetual_symbol(ExchangeKind::Gate, &effective_req.symbol);
            let contract_url = format!("{GATE_HOST}/api/v4/futures/usdt/contracts/{contract}");
            if let Ok(c_val) = self.get_json(&contract_url) {
                if let Some(tick) = parse_num(&c_val["order_price_round"]).filter(|t| *t > 0.0) {
                    if let Some(tp) = effective_req.take_profit {
                        effective_req.take_profit = Some(quantize_price_to_tick(tp, tick));
                    }
                    if let Some(sl) = effective_req.stop_loss {
                        effective_req.stop_loss = Some(quantize_price_to_tick(sl, tick));
                    }
                }
            }
        }
        let signed_list = build_signed_futures_tpsl_requests(
            &effective_req,
            creds,
            Utc::now().timestamp_millis(),
            false,
        )?;
        let base = normalize_pair(&effective_req.symbol).0;
        let close_side = if effective_req.is_long {
            OrderSide::Sell
        } else {
            OrderSide::Buy
        };
        let mut receipts = Vec::new();
        for (label, signed) in signed_list {
            let res = self.execute_signed(&signed);
            let (_, body) = match res {
                Ok(v) => v,
                Err(err) if effective_req.exchange == ExchangeKind::Gate => {
                    if let Some(target_dual) =
                        gate_tpsl_mode_mismatch_target(effective_req.dual_mode, &err)
                    {
                        let mut flipped = effective_req.clone();
                        flipped.dual_mode = target_dual;
                        let retry_list = build_signed_futures_tpsl_requests(
                            &flipped,
                            creds,
                            Utc::now().timestamp_millis(),
                            false,
                        )?;
                        let retry_req = retry_list
                            .into_iter()
                            .find(|(l, _)| l == &label)
                            .map(|(_, s)| s)
                            .ok_or_else(|| format!("{label}委托失败: {err}"))?;
                        self.execute_signed(&retry_req)
                            .map_err(|retry_err| format!("{label}委托失败: {retry_err}"))?
                    } else {
                        return Err(format!("{label}委托失败: {err}"));
                    }
                }
                Err(err) => return Err(format!("{label}委托失败: {err}")),
            };
            let order_id = match req.exchange {
                ExchangeKind::Binance => {
                    if let Some(msg) = body["msg"].as_str() {
                        return Err(format!("Binance {label}委托被拒: {msg}"));
                    }
                    body["orderId"]
                        .as_i64()
                        .map(|n| n.to_string())
                        .unwrap_or_else(|| "OK".into())
                }
                ExchangeKind::Okx => {
                    let code = body["code"].as_str().unwrap_or("0");
                    if code != "0" {
                        let msg = body["data"]
                            .get(0)
                            .and_then(|d| d["sMsg"].as_str())
                            .filter(|s| !s.is_empty())
                            .or_else(|| body["msg"].as_str())
                            .unwrap_or("未知错误");
                        return Err(format!("OKX {label}委托被拒: {msg}"));
                    }
                    body["data"]
                        .get(0)
                        .and_then(|d| d["algoId"].as_str())
                        .unwrap_or("OK")
                        .to_owned()
                }
                ExchangeKind::Gate => {
                    if let Some(msg) = body["message"].as_str() {
                        return Err(format!("Gate.io {label}委托被拒: {msg}"));
                    }
                    body["id"]
                        .as_i64()
                        .map(|n| n.to_string())
                        .or_else(|| body["id"].as_str().map(str::to_owned))
                        .unwrap_or_else(|| "OK".into())
                }
            };
            let px_note = match label.as_str() {
                "止盈" => req
                    .take_profit
                    .map(|p| format!(" @ ${}", fmt_decimal(p)))
                    .unwrap_or_default(),
                "止损" => req
                    .stop_loss
                    .map(|p| format!(" @ ${}", fmt_decimal(p)))
                    .unwrap_or_default(),
                _ => {
                    let tp_s = req
                        .take_profit
                        .map(|p| format!("TP ${}", fmt_decimal(p)))
                        .unwrap_or_default();
                    let sl_s = req
                        .stop_loss
                        .map(|p| format!("SL ${}", fmt_decimal(p)))
                        .unwrap_or_default();
                    format!(" ({tp_s} / {sl_s})")
                }
            };
            let pos_zh = if req.is_long { "多单" } else { "空单" };
            receipts.push(LiveOrderReceipt {
                exchange: req.exchange,
                order_id: order_id.clone(),
                status: "OPEN".into(),
                symbol: base.clone(),
                side: close_side,
                summary: format!(
                    "{} {base}{pos_zh}{label}挂单成功{px_note} | 单号 #{order_id}",
                    req.exchange.label()
                ),
                raw_body: body,
            });
        }
        Ok(receipts)
    }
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

impl ExchangeClient {
    /// Scans full-market USDT altcoin gainers on the requested exchange, classifying each coin
    /// into [`AltCapitalClass::Normal`] vs [`AltCapitalClass::Extreme`] using funding rate,
    /// futures-spot basis, liquidity-to-move ratio, 24h amplitude, and spread.
    pub fn fetch_alt_gainers(
        &self,
        exchange: ExchangeKind,
    ) -> Result<(ExchangeKind, MarketKind, Vec<AltGainerTicker>), String> {
        self.scan_market(exchange, &mut HashMap::new())
    }

    fn scan_market(
        &self,
        exchange: ExchangeKind,
        rates: &mut HashMap<String, f64>,
    ) -> Result<(ExchangeKind, MarketKind, Vec<AltGainerTicker>), String> {
        rates.clear();
        match exchange {
            ExchangeKind::Gate => self.fetch_gate_alt_gainers(rates),
            ExchangeKind::Binance => self.fetch_binance_alt_gainers(rates),
            ExchangeKind::Okx => self.fetch_okx_alt_gainers(rates),
        }
    }

    /// Scans altcoin gainers preferring `preferred` (defaulting to Gate.io perpetual when
    /// another venue is geo-blocked or unreachable so real funding rates are preserved).
    pub fn fetch_alt_gainers_with_fallback(
        &self,
        preferred: ExchangeKind,
    ) -> Result<(ExchangeKind, MarketKind, Vec<AltGainerTicker>), String> {
        self.scan_with_rates(preferred, &mut HashMap::new())
    }

    pub fn scan_with_rates(
        &self,
        preferred: ExchangeKind,
        rates: &mut HashMap<String, f64>,
    ) -> Result<(ExchangeKind, MarketKind, Vec<AltGainerTicker>), String> {
        let (src, mkt, mut items) = self.scan_before_breakouts(preferred, rates)?;
        self.enrich_alt_breakouts(src, &mut items);
        Ok((src, mkt, items))
    }

    /// Let the UI notify on rates before the slower per-symbol K-line requests.
    pub fn scan_before_breakouts(
        &self,
        preferred: ExchangeKind,
        rates: &mut HashMap<String, f64>,
    ) -> Result<(ExchangeKind, MarketKind, Vec<AltGainerTicker>), String> {
        let mut order = vec![preferred];
        for ex in [ExchangeKind::Gate, ExchangeKind::Okx, ExchangeKind::Binance] {
            if !order.contains(&ex) {
                order.push(ex);
            }
        }
        let mut last_err = String::new();
        for ex in order {
            match self.scan_market(ex, rates) {
                Ok((src, mkt, items)) if !items.is_empty() => return Ok((src, mkt, items)),
                Ok(_) => last_err = format!("{} 未返回有效山寨币涨幅数据", ex.label()),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    /// Enriches the top candidate altcoins with real 4H / 1D / 1W previous-high breakout flags
    /// and recalculates their short-worthiness score & grade.
    pub fn enrich_alt_breakouts(&self, exchange: ExchangeKind, items: &mut [AltGainerTicker]) {
        // Enrich up to top 12 gainers by 24h change to keep scan latency snappy (~1-2s).
        let mut indices: Vec<usize> = (0..items.len()).collect();
        indices.sort_by(|&a, &b| {
            items[b]
                .change_24h_pct
                .partial_cmp(&items[a].change_24h_pct)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        for &idx in indices.iter().take(12) {
            let sym = items[idx].symbol.clone();
            let last = items[idx].last_price;
            if last <= 0.0 {
                continue;
            }
            if let Ok(k4h) = self.fetch_klines(exchange, &sym, KlineInterval::H4, 12) {
                if k4h.len() >= 3 {
                    let prev_high = k4h[..k4h.len() - 1]
                        .iter()
                        .map(|c| c.high)
                        .fold(0.0_f64, f64::max);
                    if prev_high > 0.0 && last >= prev_high * 0.998 {
                        items[idx].broke_4h_high = true;
                    }
                }
            }
            if let Ok(k1d) = self.fetch_klines(exchange, &sym, KlineInterval::D1, 16) {
                if k1d.len() >= 3 {
                    let prev_1d = k1d[k1d.len() - 2].high;
                    if prev_1d > 0.0 && last >= prev_1d * 0.998 {
                        items[idx].broke_1d_high = true;
                    }
                    let prev_1w = k1d[..k1d.len() - 1]
                        .iter()
                        .rev()
                        .take(7)
                        .map(|c| c.high)
                        .fold(0.0_f64, f64::max);
                    if prev_1w > 0.0 && last >= prev_1w * 0.998 {
                        items[idx].broke_1w_high = true;
                    }
                }
            }
            items[idx].broke_prev_high = items[idx].broke_4h_high
                || items[idx].broke_1d_high
                || items[idx].broke_1w_high
                || items[idx].pullback_from_high_pct.abs() <= 1.2;
            let (sc, gr, rs) = score_short_worthiness(&items[idx]);
            items[idx].short_score = sc;
            items[idx].short_grade = gr;
            items[idx].short_reason = rs;
        }
    }

    fn fetch_gate_alt_gainers(
        &self,
        rates: &mut HashMap<String, f64>,
    ) -> Result<(ExchangeKind, MarketKind, Vec<AltGainerTicker>), String> {
        let url = format!("{GATE_HOST}/api/v4/futures/usdt/tickers");
        let val = self.get_json(&url)?;
        *rates = market_funding(ExchangeKind::Gate, &val);
        let items = parse_gate_futures_alt_gainers(&val)?;
        if !items.is_empty() {
            return Ok((ExchangeKind::Gate, MarketKind::Perpetual, items));
        }
        let spot_url = format!("{GATE_HOST}/api/v4/spot/tickers");
        let spot_val = self.get_json(&spot_url)?;
        let spot_items = parse_gate_spot_alt_gainers(&spot_val)?;
        Ok((ExchangeKind::Gate, MarketKind::Spot, spot_items))
    }

    fn fetch_gate_funding_map(&self) -> std::collections::HashMap<String, (f64, Option<f64>, Option<f64>)> {
        let mut map = std::collections::HashMap::new();
        let url = format!("{GATE_HOST}/api/v4/futures/usdt/tickers");
        let Ok(val) = self.get_json(&url) else {
            return map;
        };
        let Some(rows) = val.as_array() else {
            return map;
        };
        for row in rows {
            let Some(contract) = row["contract"].as_str() else {
                continue;
            };
            let Some(base) = contract.strip_suffix("_USDT") else {
                continue;
            };
            let Some(fr) = parse_num(&row["funding_rate"]) else {
                continue;
            };
            let mark = parse_num(&row["mark_price"]);
            let index = parse_num(&row["index_price"]);
            let basis = match (mark, index) {
                (Some(m), Some(i)) if i > 0.0 => Some(((m - i) / i) * 100.0),
                _ => None,
            };
            let last = parse_num(&row["last"]).unwrap_or(0.0);
            let oi = parse_num(&row["total_size"])
                .zip(parse_num(&row["quanto_multiplier"]))
                .map(|(sz, mult)| sz * mult * last)
                .filter(|v| *v > 0.0);
            map.insert(base.to_ascii_uppercase(), (fr, basis, oi));
        }
        map
    }

    fn fetch_binance_alt_gainers(
        &self,
        rates: &mut HashMap<String, f64>,
    ) -> Result<(ExchangeKind, MarketKind, Vec<AltGainerTicker>), String> {
        // 1. Prefer Binance USD-M Futures (24h ticker + premiumIndex for funding & basis).
        let ticker_url = format!("{BINANCE_FUTURES_HOST}/fapi/v1/ticker/24hr");
        if let Ok(ticker_val) = self.get_json(&ticker_url) {
            if ticker_val.is_array() {
                let prem_url = format!("{BINANCE_FUTURES_HOST}/fapi/v1/premiumIndex");
                let prem_val = self.get_json(&prem_url).ok();
                if let Some(body) = &prem_val {
                    *rates = market_funding(ExchangeKind::Binance, body);
                }
                if let Ok(items) =
                    parse_binance_alt_gainers(&ticker_val, prem_val.as_ref(), MarketKind::Perpetual)
                {
                    if !items.is_empty() {
                        return Ok((ExchangeKind::Binance, MarketKind::Perpetual, items));
                    }
                }
            }
        }
        // 2. Fallback to Binance Spot data-api + enrich perpetual funding/basis from Gate.io.
        let mut last_err = String::new();
        for host in BINANCE_DATA_HOSTS {
            let url = format!("{host}/api/v3/ticker/24hr");
            match self.get_json(&url) {
                Ok(val) => {
                    let mut items = parse_binance_alt_gainers(&val, None, MarketKind::Spot)?;
                    let funding_map = self.fetch_gate_funding_map();
                    if !funding_map.is_empty() {
                        for item in &mut items {
                            if let Some(&(fr, basis, oi)) = funding_map.get(&item.symbol) {
                                item.funding_rate = Some(fr);
                                if item.basis_pct.is_none() {
                                    item.basis_pct = basis;
                                }
                                if item.open_interest_usdt.is_none() {
                                    item.open_interest_usdt = oi;
                                }
                                reclassify_alt_gainer(item);
                            }
                        }
                    }
                    return Ok((ExchangeKind::Binance, MarketKind::Spot, items));
                }
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    fn fetch_okx_alt_gainers(
        &self,
        rates: &mut HashMap<String, f64>,
    ) -> Result<(ExchangeKind, MarketKind, Vec<AltGainerTicker>), String> {
        let mut last_err = String::new();
        for host in OKX_HOSTS {
            let url = format!("{host}/api/v5/market/tickers?instType=SWAP");
            match self.get_json(&url) {
                Ok(val) => {
                    let mark_url = format!("{host}/api/v5/public/mark-price?instType=SWAP");
                    let mark_val = self.get_json(&mark_url).ok();
                    let mut items = parse_okx_swap_alt_gainers(&val, mark_val.as_ref())?;
                    // Funding is contract-specific. Never substitute another venue's rate.
                    let url = format!("{host}/api/v5/public/funding-rate?instId=ANY");
                    if let Ok(body) = self.get_json(&url) {
                        *rates = market_funding(ExchangeKind::Okx, &body);
                        for item in &mut items {
                            item.funding_rate = rates.get(&item.symbol).copied();
                            reclassify_alt_gainer(item);
                            (item.short_score, item.short_grade, item.short_reason) = score_short_worthiness(item);
                        }
                    }
                    return Ok((ExchangeKind::Okx, MarketKind::Perpetual, items));
                }
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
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
    // Gate futures candlestick row: {"t": ts_sec, "o": "...", "h": "...", "l": "...", "c": "...", "v": 123, "sum": "..."}
    let rows = val
        .as_array()
        .ok_or_else(|| "Gate.io K 线响应不是数组".to_owned())?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        if row.is_object() {
            let (Some(ts_s), Some(o), Some(h), Some(l), Some(c)) = (
                parse_i64(&row["t"]),
                parse_num(&row["o"]),
                parse_num(&row["h"]),
                parse_num(&row["l"]),
                parse_num(&row["c"]),
            ) else {
                continue;
            };
            let vol = parse_num(&row["v"])
                .or_else(|| parse_num(&row["sum"]))
                .unwrap_or(0.0);
            out.push(MarketCandle {
                open_time_ms: ts_s * 1000,
                open: o,
                high: h,
                low: l,
                close: c,
                volume: vol,
            });
            continue;
        }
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
        let vol = arr
            .get(6)
            .and_then(parse_num)
            .or_else(|| parse_num(&arr[1]))
            .unwrap_or(0.0);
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

/// Capital-flow classification for rapidly rising altcoins: separates healthy organic
/// rallies (`Normal`) from funding-squeeze / thin-liquidity / parabolic whale moves (`Extreme`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum AltCapitalClass {
    /// 正常资金：流动性充足、资金费率温和、基差正常、结构相对稳健
    Normal,
    /// 极端资金：极端费率/轧空、大幅期现基差、低量控盘爆拉、极端拉升或宽幅滑点
    Extreme,
}

impl AltCapitalClass {
    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "正常资金",
            Self::Extreme => "极端资金",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Normal => "正常",
            Self::Extreme => "极端",
        }
    }
}

// Read rates before volume/gain filters so a coin leaving the leaderboard
// cannot hide a floor touch or a later recovery.
fn market_funding(exchange: ExchangeKind, body: &Value) -> HashMap<String, f64> {
    let (rows, key, suffix, field) = match exchange {
        ExchangeKind::Gate => (body, "contract", "_USDT", "funding_rate"),
        ExchangeKind::Binance => (body, "symbol", "USDT", "lastFundingRate"),
        ExchangeKind::Okx if body["code"] == "0" => (&body["data"], "instId", "-USDT-SWAP", "fundingRate"),
        ExchangeKind::Okx => return HashMap::new(),
    };
    rows.as_array().into_iter().flatten().filter_map(|row| {
        let base = row[key].as_str()?.strip_suffix(suffix)?;
        Some((base.to_owned(), parse_num(&row[field])?))
    }).collect()
}

const SHORT_FUNDING_FLOOR: f64 = -0.02;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShortFunding {
    #[default]
    Normal,
    Blocked,
    Waiting,
    Recovering,
    Missing,
}

fn funding_state(rate: Option<f64>) -> ShortFunding {
    match rate.filter(|rate| rate.is_finite()) {
        None => ShortFunding::Missing,
        Some(rate) if rate <= SHORT_FUNDING_FLOOR => ShortFunding::Blocked,
        _ => ShortFunding::Normal,
    }
}

impl ShortFunding {
    pub fn restriction(self) -> Option<&'static str> {
        match self {
            Self::Blocked => Some("费率 ≤ -2% · 禁空"),
            Self::Waiting => Some("费率未继续回升 · 禁空"),
            Self::Missing => Some("费率缺失 · 暂停开空"),
            Self::Normal | Self::Recovering => None,
        }
    }
}

/// Track the last valid negative sample only after a contract touches the floor.
/// Missing samples cannot lift a restriction. A nonnegative rate ends the episode.
#[derive(Default)]
pub struct FundingWatch {
    recovering: std::collections::HashMap<(ExchangeKind, String), f64>,
    states: std::collections::HashMap<(ExchangeKind, String), ShortFunding>,
}

impl FundingWatch {
    pub fn state(&self, exchange: ExchangeKind, symbol: &str) -> ShortFunding {
        self.states.get(&(exchange, symbol.to_owned())).copied().unwrap_or_default()
    }

    pub fn update(&mut self, exchange: ExchangeKind, rates: HashMap<String, f64>, items: &mut [AltGainerTicker]) {
        for ((venue, _), state) in &mut self.states {
            if *venue == exchange {
                *state = ShortFunding::Missing;
            }
        }
        for (symbol, rate) in rates {
            if is_scannable_altcoin(&symbol) {
                self.observe((exchange, symbol), Some(rate));
            }
        }
        for item in items {
            if item.market_kind != MarketKind::Perpetual || item.exchange != exchange {
                continue;
            }
            if item.funding_rate.is_none() {
                self.observe((exchange, item.symbol.clone()), None);
            }
            item.short_funding = self.state(exchange, &item.symbol);
            (item.short_score, item.short_grade, item.short_reason) = score_short_worthiness(item);
        }
    }

    fn observe(&mut self, key: (ExchangeKind, String), rate: Option<f64>) {
        let state = match rate.filter(|f| f.is_finite()) {
            None => ShortFunding::Missing,
            Some(rate) if rate <= SHORT_FUNDING_FLOOR => {
                self.recovering.insert(key.clone(), rate);
                ShortFunding::Blocked
            }
            Some(rate) if rate >= 0.0 => {
                self.recovering.remove(&key);
                ShortFunding::Normal
            }
            Some(rate) => match self.recovering.get_mut(&key) {
                Some(previous) => {
                    let rising = rate > *previous;
                    *previous = rate;
                    if rising { ShortFunding::Recovering } else { ShortFunding::Waiting }
                }
                None => ShortFunding::Normal,
            },
        };
        self.states.insert(key, state);
    }
}

/// Normalized altcoin gainer snapshot enriched with capital-flow & microstructure diagnostics.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AltGainerTicker {
    pub symbol: String,
    pub exchange: ExchangeKind,
    pub market_kind: MarketKind,
    pub last_price: f64,
    pub change_24h_pct: f64,
    pub quote_volume_24h: f64,
    pub high_24h: f64,
    pub low_24h: f64,
    pub amplitude_24h_pct: f64,
    pub pullback_from_high_pct: f64,
    pub funding_rate: Option<f64>,
    pub basis_pct: Option<f64>,
    pub spread_bps: Option<f64>,
    pub open_interest_usdt: Option<f64>,
    pub capital_class: AltCapitalClass,
    pub extreme_score: u8,
    pub reason_tags: Vec<String>,
    pub broke_4h_high: bool,
    pub broke_1d_high: bool,
    pub broke_1w_high: bool,
    pub broke_prev_high: bool,
    #[serde(skip)]
    pub short_funding: ShortFunding,
    pub short_score: u8,
    pub short_grade: String,
    pub short_reason: String,
}

/// Filters out stablecoins, blue-chip majors, and leveraged ETF tokens so the scanner
/// stays focused on tradable altcoins.
pub fn is_scannable_altcoin(raw_base: &str) -> bool {
    let base = raw_base.trim().to_ascii_uppercase();
    if base.is_empty() || base.len() > 18 {
        return false;
    }
    if !base.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return false;
    }
    // Exclude blue-chip majors & wrapped majors
    const MAJORS: &[&str] = &[
        "BTC", "ETH", "BNB", "SOL", "XRP", "TRX", "TON", "ADA", "WBTC", "WETH", "STETH", "BETH",
        "CBETH", "WSTETH",
    ];
    // Exclude stablecoins & fiat/gold pegged tokens
    const STABLES: &[&str] = &[
        "USDT", "USDC", "FDUSD", "TUSD", "BUSD", "DAI", "USDE", "USDP", "PYUSD", "EUR", "AEUR",
        "USD1", "RLUSD", "USTC", "PAXG", "XAUT", "BFUSD", "USDD", "GUSD", "FRAX", "CRVUSD", "GHO",
        "EURI", "XUSD", "SUSD", "TGBP", "AUD", "GBP",
    ];
    if MAJORS.contains(&base.as_str()) || STABLES.contains(&base.as_str()) {
        return false;
    }
    // Exclude leveraged / bull-bear ETF tokens (e.g. BTC3L, ETH5S, ADAUP)
    if base.len() > 3 {
        for suffix in ["3L", "3S", "5L", "5S", "UP", "DOWN", "BULL", "BEAR"] {
            if base.ends_with(suffix) {
                return false;
            }
        }
    }
    true
}

/// Evaluates whether a rising altcoin is driven by extreme/abnormal capital or normal capital.
#[allow(clippy::too_many_arguments)]
pub fn classify_alt_capital(
    change_24h_pct: f64,
    quote_volume_24h: f64,
    amplitude_24h_pct: f64,
    pullback_from_high_pct: f64,
    funding_rate: Option<f64>,
    basis_pct: Option<f64>,
    spread_bps: Option<f64>,
    open_interest_usdt: Option<f64>,
) -> (AltCapitalClass, u8, Vec<String>) {
    let mut score: u32 = 0;
    let mut extreme_tags: Vec<String> = Vec::new();

    if let Some(fr) = funding_rate.filter(|v| v.is_finite()) {
        if fr <= -0.0005 {
            score += 45;
            extreme_tags.push(format!("轧空费率 {:.2}%", fr * 100.0));
        } else if fr >= 0.0006 {
            score += 40;
            extreme_tags.push(format!("过热费率 +{:.2}%", fr * 100.0));
        } else if fr.abs() >= 0.0003 {
            score += 18;
            extreme_tags.push(format!("费率偏高 {:+.2}%", fr * 100.0));
        }
    }

    if let Some(basis) = basis_pct.filter(|v| v.is_finite()) {
        if basis.abs() >= 0.8 {
            score += 35;
            if basis < 0.0 {
                extreme_tags.push(format!("深度贴水 {:.1}%", basis));
            } else {
                extreme_tags.push(format!("大幅升水 +{:.1}%", basis));
            }
        } else if basis.abs() >= 0.45 {
            score += 15;
        }
    }

    if change_24h_pct >= 12.0 && quote_volume_24h < 5_000_000.0 {
        score += 45;
        extreme_tags.push("低量爆拉".to_owned());
    } else if change_24h_pct >= 20.0 && quote_volume_24h < 15_000_000.0 {
        score += 30;
        extreme_tags.push("筹码偏轻".to_owned());
    }

    if change_24h_pct >= 35.0 {
        score += 40;
        extreme_tags.push("极端拉升".to_owned());
    }
    if amplitude_24h_pct >= 45.0 {
        score += 30;
        extreme_tags.push("剧烈振幅".to_owned());
    }
    if pullback_from_high_pct <= -15.0 && change_24h_pct >= 10.0 {
        score += 30;
        extreme_tags.push("冲高剧烈回落".to_owned());
    }
    if let Some(spread) = spread_bps.filter(|v| v.is_finite()) {
        if spread >= 35.0 {
            score += 35;
            extreme_tags.push("盘口点差宽".to_owned());
        }
    }
    if let Some(oi) = open_interest_usdt.filter(|v| v.is_finite() && *v >= 1_000_000.0) {
        if quote_volume_24h / oi >= 25.0 && change_24h_pct >= 12.0 {
            score += 25;
            extreme_tags.push("高频爆量换手".to_owned());
        }
    }

    let clamped = score.min(100) as u8;
    if clamped >= 35 {
        if extreme_tags.is_empty() {
            extreme_tags.push("异动资金".to_owned());
        }
        (AltCapitalClass::Extreme, clamped, extreme_tags)
    } else {
        let mut normal_tags = Vec::new();
        if quote_volume_24h >= 30_000_000.0 {
            normal_tags.push("主力放量".to_owned());
        } else if quote_volume_24h >= 10_000_000.0 {
            normal_tags.push("流动性佳".to_owned());
        } else {
            normal_tags.push("常规成交".to_owned());
        }
        if pullback_from_high_pct >= -4.5 {
            normal_tags.push("贴近高点".to_owned());
        }
        if funding_rate.is_some_and(|fr| fr.is_finite() && fr.abs() < 0.00025) {
            normal_tags.push("费率温和".to_owned());
        }
        if normal_tags.is_empty() {
            normal_tags.push("稳健走强".to_owned());
        }
        (AltCapitalClass::Normal, clamped, normal_tags)
    }
}

fn reclassify_alt_gainer(item: &mut AltGainerTicker) {
    let (cls, score, tags) = classify_alt_capital(
        item.change_24h_pct,
        item.quote_volume_24h,
        item.amplitude_24h_pct,
        item.pullback_from_high_pct,
        item.funding_rate,
        item.basis_pct,
        item.spread_bps,
        item.open_interest_usdt,
    );
    item.capital_class = cls;
    item.extreme_score = score;
    item.reason_tags = tags;
}

#[allow(clippy::too_many_arguments)]
fn build_alt_gainer(
    symbol: String,
    exchange: ExchangeKind,
    market_kind: MarketKind,
    last_price: f64,
    change_24h_pct: f64,
    quote_volume_24h: f64,
    high_24h: f64,
    low_24h: f64,
    funding_rate: Option<f64>,
    basis_pct: Option<f64>,
    spread_bps: Option<f64>,
    open_interest_usdt: Option<f64>,
) -> Option<AltGainerTicker> {
    if !is_scannable_altcoin(&symbol)
        || !last_price.is_finite()
        || last_price <= 0.0
        || !change_24h_pct.is_finite()
        || change_24h_pct < 1.5
        || !quote_volume_24h.is_finite()
        || quote_volume_24h < 100_000.0
    {
        return None;
    }
    let hi = high_24h.max(last_price);
    let lo = if low_24h > 0.0 {
        low_24h.min(last_price)
    } else {
        last_price
    };
    let amplitude_24h_pct = if lo > 0.0 {
        ((hi - lo) / lo * 100.0).max(0.0)
    } else {
        0.0
    };
    let pullback_from_high_pct = if hi > 0.0 {
        ((last_price - hi) / hi * 100.0).min(0.0)
    } else {
        0.0
    };
    let (capital_class, extreme_score, reason_tags) = classify_alt_capital(
        change_24h_pct,
        quote_volume_24h,
        amplitude_24h_pct,
        pullback_from_high_pct,
        funding_rate,
        basis_pct,
        spread_bps,
        open_interest_usdt,
    );
    let broke_prev_high = pullback_from_high_pct.abs() <= 1.5;
    let mut ticker = AltGainerTicker {
        symbol: symbol.to_ascii_uppercase(),
        exchange,
        market_kind,
        last_price,
        change_24h_pct,
        quote_volume_24h,
        high_24h: hi,
        low_24h: lo,
        amplitude_24h_pct,
        pullback_from_high_pct,
        funding_rate,
        basis_pct,
        spread_bps,
        open_interest_usdt,
        capital_class,
        extreme_score,
        reason_tags,
        broke_4h_high: false,
        broke_1d_high: false,
        broke_1w_high: false,
        broke_prev_high,
        short_funding: ShortFunding::Normal,
        short_score: 0,
        short_grade: "C".to_owned(),
        short_reason: String::new(),
    };
    let (sc, gr, rs) = score_short_worthiness(&ticker);
    ticker.short_score = sc;
    ticker.short_grade = gr;
    ticker.short_reason = rs;
    Some(ticker)
}

/// Quantitative AI short-worthiness scorer (0-100) for overextended altcoin gainers.
/// Higher scores indicate stronger blow-off top / exhaustion / crowded-long short setups.
pub fn score_short_worthiness(t: &AltGainerTicker) -> (u8, String, String) {
    if t.market_kind == MarketKind::Perpetual {
        let state = match funding_state(t.funding_rate) {
            ShortFunding::Normal => t.short_funding,
            other => other,
        };
        if let Some(reason) = state.restriction() {
            return (0, "禁空".into(), reason.into());
        }
    }
    let mut score: f64 = 18.0;
    let mut reasons: Vec<&'static str> = Vec::new();
    let pb = t.pullback_from_high_pct.abs();

    if t.change_24h_pct >= 40.0 {
        score += 30.0;
        reasons.push("24h暴涨超买");
    } else if t.change_24h_pct >= 22.0 {
        score += 22.0;
        reasons.push("短线拉升过陡");
    } else if t.change_24h_pct >= 12.0 {
        score += 12.0;
    }

    if t.capital_class == AltCapitalClass::Extreme {
        score += 18.0;
        reasons.push("极端资金异动");
    } else if t.extreme_score >= 40 {
        score += 8.0;
    }

    if let Some(fr) = t.funding_rate {
        if fr >= 0.0004 {
            score += 14.0;
            reasons.push("多头费率拥挤");
        } else if fr <= -0.0005 {
            score -= 6.0;
            reasons.push("负费率防逼空");
        }
    }

    if t.broke_1w_high {
        score += 10.0;
        reasons.push("破周线前高诱多");
    } else if t.broke_1d_high {
        score += 8.0;
        reasons.push("破日线前高");
    } else if t.broke_4h_high {
        score += 6.0;
        reasons.push("破4H前高");
    }

    if (2.5..=10.0).contains(&pb) {
        score += 10.0;
        reasons.push("冲高回落滞涨");
    } else if t.amplitude_24h_pct >= 30.0 {
        score += 6.0;
        reasons.push("振幅过热");
    }

    let final_score = score.round().clamp(5.0, 99.0) as u8;
    let grade = if final_score >= 82 {
        "S"
    } else if final_score >= 68 {
        "A"
    } else if final_score >= 52 {
        "B"
    } else if final_score >= 36 {
        "C"
    } else {
        "D"
    };
    let reason = if reasons.is_empty() {
        "温和上涨·暂观望".to_owned()
    } else {
        reasons.into_iter().take(2).collect::<Vec<_>>().join(" · ")
    };
    (final_score, grade.to_owned(), reason)
}

pub fn parse_gate_futures_alt_gainers(val: &Value) -> Result<Vec<AltGainerTicker>, String> {
    let rows = val
        .as_array()
        .ok_or_else(|| "Gate.io 永续行情响应不是数组".to_owned())?;
    let mut out = Vec::new();
    for row in rows {
        let Some(contract) = row["contract"].as_str() else {
            continue;
        };
        let Some(base) = contract.strip_suffix("_USDT") else {
            continue;
        };
        let Some(last) = parse_num(&row["last"]) else {
            continue;
        };
        let Some(chg) = parse_num(&row["change_percentage"]) else {
            continue;
        };
        let qvol = parse_num(&row["volume_24h_settle"])
            .or_else(|| parse_num(&row["volume_24h_quote"]))
            .unwrap_or(0.0);
        let hi = parse_num(&row["high_24h"]).unwrap_or(last);
        let lo = parse_num(&row["low_24h"]).unwrap_or(last);
        let fr = parse_num(&row["funding_rate"]);
        let mark = parse_num(&row["mark_price"]);
        let index = parse_num(&row["index_price"]);
        let basis = match (mark, index) {
            (Some(m), Some(i)) if i > 0.0 => Some(((m - i) / i) * 100.0),
            _ => None,
        };
        let bid = parse_num(&row["highest_bid"]).filter(|v| *v > 0.0);
        let ask = parse_num(&row["lowest_ask"]).filter(|v| *v > 0.0);
        let spread = match (bid, ask) {
            (Some(b), Some(a)) if a >= b => {
                let mid = (a + b) * 0.5;
                (mid > 0.0).then_some(((a - b) / mid) * 10_000.0)
            }
            _ => None,
        };
        let oi = parse_num(&row["total_size"])
            .zip(parse_num(&row["quanto_multiplier"]))
            .map(|(sz, mult)| sz * mult * last)
            .filter(|v| *v > 0.0);
        if let Some(item) = build_alt_gainer(
            base.to_owned(),
            ExchangeKind::Gate,
            MarketKind::Perpetual,
            last,
            chg,
            qvol,
            hi,
            lo,
            fr,
            basis,
            spread,
            oi,
        ) {
            out.push(item);
        }
    }
    out.sort_by(|a, b| b.change_24h_pct.total_cmp(&a.change_24h_pct));
    Ok(out)
}

pub fn parse_gate_spot_alt_gainers(val: &Value) -> Result<Vec<AltGainerTicker>, String> {
    let rows = val
        .as_array()
        .ok_or_else(|| "Gate.io 现货行情响应不是数组".to_owned())?;
    let mut out = Vec::new();
    for row in rows {
        let Some(pair) = row["currency_pair"].as_str() else {
            continue;
        };
        let Some(base) = pair.strip_suffix("_USDT") else {
            continue;
        };
        let Some(last) = parse_num(&row["last"]) else {
            continue;
        };
        let Some(chg) = parse_num(&row["change_percentage"]) else {
            continue;
        };
        let qvol = parse_num(&row["quote_volume"]).unwrap_or(0.0);
        let hi = parse_num(&row["high_24h"]).unwrap_or(last);
        let lo = parse_num(&row["low_24h"]).unwrap_or(last);
        let bid = parse_num(&row["highest_bid"]).filter(|v| *v > 0.0);
        let ask = parse_num(&row["lowest_ask"]).filter(|v| *v > 0.0);
        let spread = match (bid, ask) {
            (Some(b), Some(a)) if a >= b => {
                let mid = (a + b) * 0.5;
                (mid > 0.0).then_some(((a - b) / mid) * 10_000.0)
            }
            _ => None,
        };
        if let Some(item) = build_alt_gainer(
            base.to_owned(),
            ExchangeKind::Gate,
            MarketKind::Spot,
            last,
            chg,
            qvol,
            hi,
            lo,
            None,
            None,
            spread,
            None,
        ) {
            out.push(item);
        }
    }
    out.sort_by(|a, b| b.change_24h_pct.total_cmp(&a.change_24h_pct));
    Ok(out)
}

pub fn parse_binance_alt_gainers(
    ticker_val: &Value,
    premium_val: Option<&Value>,
    market_kind: MarketKind,
) -> Result<Vec<AltGainerTicker>, String> {
    let rows = ticker_val
        .as_array()
        .ok_or_else(|| "Binance 行情响应不是数组".to_owned())?;
    let mut prem_map: std::collections::HashMap<String, (Option<f64>, Option<f64>)> =
        std::collections::HashMap::new();
    if let Some(arr) = premium_val.and_then(Value::as_array) {
        for p in arr {
            let Some(sym) = p["symbol"].as_str() else {
                continue;
            };
            let fr = parse_num(&p["lastFundingRate"]);
            let mark = parse_num(&p["markPrice"]);
            let idx = parse_num(&p["indexPrice"]);
            let basis = match (mark, idx) {
                (Some(m), Some(i)) if i > 0.0 => Some(((m - i) / i) * 100.0),
                _ => None,
            };
            prem_map.insert(sym.to_ascii_uppercase(), (fr, basis));
        }
    }
    let mut out = Vec::new();
    for row in rows {
        let Some(sym) = row["symbol"].as_str() else {
            continue;
        };
        let Some(base) = sym.strip_suffix("USDT") else {
            continue;
        };
        let Some(last) = parse_num(&row["lastPrice"]) else {
            continue;
        };
        let Some(chg) = parse_num(&row["priceChangePercent"]) else {
            continue;
        };
        let qvol = parse_num(&row["quoteVolume"]).unwrap_or(0.0);
        let hi = parse_num(&row["highPrice"]).unwrap_or(last);
        let lo = parse_num(&row["lowPrice"]).unwrap_or(last);
        let bid = parse_num(&row["bidPrice"]).filter(|v| *v > 0.0);
        let ask = parse_num(&row["askPrice"]).filter(|v| *v > 0.0);
        let spread = match (bid, ask) {
            (Some(b), Some(a)) if a >= b => {
                let mid = (a + b) * 0.5;
                (mid > 0.0).then_some(((a - b) / mid) * 10_000.0)
            }
            _ => None,
        };
        let (fr, basis) = prem_map.get(sym).copied().unwrap_or((None, None));
        if let Some(item) = build_alt_gainer(
            base.to_owned(),
            ExchangeKind::Binance,
            market_kind,
            last,
            chg,
            qvol,
            hi,
            lo,
            fr,
            basis,
            spread,
            None,
        ) {
            out.push(item);
        }
    }
    out.sort_by(|a, b| b.change_24h_pct.total_cmp(&a.change_24h_pct));
    Ok(out)
}

pub fn parse_okx_swap_alt_gainers(
    ticker_val: &Value,
    mark_val: Option<&Value>,
) -> Result<Vec<AltGainerTicker>, String> {
    let rows = ticker_val["data"]
        .as_array()
        .ok_or_else(|| "OKX 永续行情缺少 data 数组".to_owned())?;
    let mut mark_map: std::collections::HashMap<String, f64> = std::collections::HashMap::new();
    if let Some(arr) = mark_val.and_then(|v| v["data"].as_array()) {
        for m in arr {
            if let (Some(id), Some(px)) = (m["instId"].as_str(), parse_num(&m["markPx"])) {
                if px > 0.0 {
                    mark_map.insert(id.to_owned(), px);
                }
            }
        }
    }
    let mut out = Vec::new();
    for row in rows {
        let Some(inst) = row["instId"].as_str() else {
            continue;
        };
        let Some(base) = inst.strip_suffix("-USDT-SWAP") else {
            continue;
        };
        let Some(last) = parse_num(&row["last"]).filter(|v| *v > 0.0) else {
            continue;
        };
        let Some(open24h) = parse_num(&row["open24h"]).filter(|v| *v > 0.0) else {
            continue;
        };
        let chg = ((last - open24h) / open24h) * 100.0;
        let qvol = parse_num(&row["volCcy24h"]).unwrap_or(0.0) * last;
        let hi = parse_num(&row["high24h"]).unwrap_or(last);
        let lo = parse_num(&row["low24h"]).unwrap_or(last);
        let bid = parse_num(&row["bidPx"]).filter(|v| *v > 0.0);
        let ask = parse_num(&row["askPx"]).filter(|v| *v > 0.0);
        let spread = match (bid, ask) {
            (Some(b), Some(a)) if a >= b => {
                let mid = (a + b) * 0.5;
                (mid > 0.0).then_some(((a - b) / mid) * 10_000.0)
            }
            _ => None,
        };
        let basis = mark_map
            .get(inst)
            .map(|&m| ((last - m) / m) * 100.0);
        if let Some(item) = build_alt_gainer(
            base.to_owned(),
            ExchangeKind::Okx,
            MarketKind::Perpetual,
            last,
            chg,
            qvol,
            hi,
            lo,
            None,
            basis,
            spread,
            None,
        ) {
            out.push(item);
        }
    }
    out.sort_by(|a, b| b.change_24h_pct.total_cmp(&a.change_24h_pct));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn funding_floor_is_two_percent_not_two_basis_points() {
        assert_eq!(funding_state(Some(-0.02)), ShortFunding::Blocked);
        assert_eq!(funding_state(Some(-0.025)), ShortFunding::Blocked);
        assert_eq!(funding_state(Some(-0.0002)), ShortFunding::Normal);
        assert_eq!(funding_state(None), ShortFunding::Missing);
        assert_eq!(funding_state(Some(f64::NAN)), ShortFunding::Missing);
    }

    #[test]
    fn funding_recovery_is_per_contract_and_venue_and_survives_missing_scans() {
        use ShortFunding::*;
        let mut watch = FundingWatch::default();
        let ex = ExchangeKind::Gate;
        let mut items = parse_gate_futures_alt_gainers(&json!([{
            "contract":"MEMEX_USDT", "last":"10", "change_percentage":"78",
            "volume_24h_settle":"9000000","funding_rate":"-0.02"
        }])).unwrap();
        assert_eq!(items[0].short_score, 0);
        // Even if the instrument was not on the leaderboard when the floor was hit.
        watch.update(ex, HashMap::from([("MEMEX".into(), -0.02)]), &mut []);
        assert_eq!(watch.state(ex, "MEMEX"), Blocked);
        assert_eq!(watch.state(ex, "AEON"), Normal);
        assert_eq!(watch.state(ExchangeKind::Binance, "MEMEX"), Normal);
        for (rate, expected) in [
            (Some(-0.024), Blocked), (Some(-0.020), Blocked), (None, Missing),
            (Some(-0.018), Recovering), (Some(-0.018), Waiting),
            (Some(-0.019), Waiting), (Some(-0.012), Recovering),
            (Some(0.0), Normal), (Some(-0.001), Normal),
            (Some(-0.02), Blocked), (Some(0.001), Normal),
        ] {
            items[0].funding_rate = rate;
            let rates = rate.map(|r| HashMap::from([("MEMEX".into(),r)])).unwrap_or_default();
            watch.update(ex, rates, &mut items);
            assert_eq!(items[0].short_funding, expected);
            assert_eq!(items[0].short_score == 0, expected.restriction().is_some());
        }
    }

    #[test]
    fn funding_maps_match_only_usdt_perpetuals() {
        let okx = json!({"code":"0","data":[
            {"instId":"AEON-USDT-SWAP","fundingRate":"-0.02"},
            {"instId":"AEON-USD-SWAP","fundingRate":"0.01"}
        ]});
        let gate = json!([{"contract":"AEON_USDT","funding_rate":"-0.02"}]);
        let binance = json!([{"symbol":"AEONUSDT","lastFundingRate":"-0.02"}]);
        for (exchange, body) in [(ExchangeKind::Gate, gate), (ExchangeKind::Okx, okx), (ExchangeKind::Binance, binance)] {
            assert_eq!(market_funding(exchange, &body), HashMap::from([("AEON".into(), -0.02)]));
        }
    }

    #[test]
    fn live_orders_decode_gate_signed_sizes_and_partial_fills() {
        let order = parse_open_order(ExchangeKind::Gate, &json!({
            "id": 1234567890123456789_i64, "contract":"BTC_USDT", "size":-26,
            "left":-20, "price":"54868.73", "create_time":1700000000,
            "is_reduce_only":true
        })).unwrap();
        assert_eq!(order.id, "1234567890123456789");
        assert!(!order.buy && order.reduce_only);
        assert_eq!((order.total, order.filled), (26.0, 6.0));
        assert_eq!(order.price, Some(54868.73));
        assert_eq!(order.created_ms, 1700000000000);
    }

    #[test]
    fn live_orders_preserve_native_units_and_distinguish_failure_from_empty() {
        let rows = open_order_pages(ExchangeKind::Binance, |_, _| Some(json!([{
            "orderId":12, "symbol":"ETHUSDT", "side":"BUY", "origQty":"0.125",
            "executedQty":"0.025", "type":"LIMIT", "price":"1900"
        }]))).unwrap();
        assert_eq!((rows[0].total, rows[0].filled), (0.125, 0.025));
        assert!(rows[0].buy);
        let okx = open_order_pages(ExchangeKind::Okx, |_, _| Some(json!({
            "code":"0","data":[{"ordId":"9","instId":"ETH-USDT-SWAP","sz":"8",
            "accFillSz":"3","px":"2000","side":"sell","reduceOnly":"true","ordType":"limit"}]
        }))).unwrap();
        assert!(okx[0].reduce_only && !okx[0].buy);
        assert_eq!(okx[0].total - okx[0].filled, 5.0);
        assert!(open_order_pages(ExchangeKind::Gate, |_, _| Some(json!([]))).unwrap().is_empty());
        assert!(open_order_pages(ExchangeKind::Gate, |_, _| None).is_none());
        assert!(open_order_pages(ExchangeKind::Okx, |_, _| Some(json!({"code":"50113","data":[]}))).is_none());
        assert!(open_order_pages(ExchangeKind::Binance, |_, _| Some(json!([{}]))).is_none());
    }

    #[test]
    fn live_orders_page_and_deduplicate_without_publishing_incomplete_results() {
        let page = |start: usize, end: usize| Value::Array((start..end).map(|id|
            json!({"id":id, "contract":"BTC_USDT","size":1,"left":1,"create_time":id})
        ).collect());
        let rows = open_order_pages(ExchangeKind::Gate, |offset, _| match offset {
            0 => Some(page(0, 100)),
            100 => Some(page(99, 102)),
            _ => panic!("unexpected pagination"),
        }).unwrap();
        assert_eq!(rows.len(), 102);
        assert_eq!(rows[0].id, "101");
        assert!(open_order_pages(ExchangeKind::Gate, |offset, _| (offset == 0).then(|| page(0, 100))).is_none());
        assert!(open_order_pages(ExchangeKind::Gate, |_, _| Some(page(0,100))).is_none());
    }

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
    fn missing_instruments_are_distinct_from_permission_and_depth_errors() {
        for body in [json!({"code":"51001","data":[]}), json!({"code":-1121}),
                     json!({"label":"CONTRACT_NOT_FOUND"}), json!({"label":"INVALID_CURRENCY"})] {
            assert!(missing_instrument(&body));
        }
        for body in [json!({"code":"50123"}), json!({"code":"1","data":[{"sCode":"50123"}]})] {
            assert!(!missing_instrument(&body));
            assert!(okx_error_hint(&body).unwrap().contains("无权交易"));
        }
        assert!(!missing_instrument(&json!({"code":"0","data":[]})));
        assert!(!missing_instrument(&json!({"code":-4021})));
        assert_eq!(binance_depth(12), 20);
        assert_eq!(binance_depth(20), 20);
    }

    #[test]
    fn binance_distinguishes_missing_credentials_and_balance_from_zero() {
        let mut keys = ExchangeKeyStore::default();
        keys.binance.api_key = "mock-key".into();
        assert!(keys.binance_issue().unwrap().contains("缺少 Binance Secret"));
        for bad in ["mock-key", "a b", "-----BEGIN PRIVATE KEY-----"] {
            keys.binance.api_secret = bad.into();
            assert!(!keys.is_configured(ExchangeKind::Binance));
        }
        keys.binance.api_secret = "mock-secret".into();
        assert!(keys.is_configured(ExchangeKind::Binance));
        assert!(binance_error_hint(-1022).unwrap().contains("HMAC"));
        assert!(binance_error_hint(-1021).unwrap().contains("时间"));
        for bad in [json!([]), json!([{"asset":"USDT","balance":"123"}]),
                    json!([{"asset":"USDT","availableBalance":"NaN"}])] {
            assert!(parse_binance_futures_balance(&bad).is_err());
        }
        let zero = json!([{"asset":"USDT","availableBalance":"0"}]);
        assert_eq!(parse_binance_futures_balance(&zero).unwrap(), 0.0);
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

    #[test]
    fn filters_and_classifies_altcoin_capital_flows() {
        assert!(!is_scannable_altcoin("BTC"));
        assert!(!is_scannable_altcoin("ETH"));
        assert!(!is_scannable_altcoin("USDC"));
        assert!(!is_scannable_altcoin("BTC3L"));
        assert!(is_scannable_altcoin("SUI"));
        assert!(is_scannable_altcoin("TAO"));
        assert!(is_scannable_altcoin("1000PEPE"));

        // Healthy liquid altcoin rally -> Normal
        let (cls_n, score_n, tags_n) = classify_alt_capital(
            12.4,
            85_000_000.0,
            15.0,
            -2.1,
            Some(0.0001),
            Some(0.08),
            Some(3.0),
            Some(40_000_000.0),
        );
        assert_eq!(cls_n, AltCapitalClass::Normal);
        assert!(score_n < 35);
        assert!(tags_n.iter().any(|t| t.contains("主力放量")));

        // Negative short-squeeze funding -> Extreme
        let (cls_sq, score_sq, tags_sq) = classify_alt_capital(
            18.0,
            45_000_000.0,
            22.0,
            -3.0,
            Some(-0.0018),
            Some(-1.1),
            Some(8.0),
            Some(12_000_000.0),
        );
        assert_eq!(cls_sq, AltCapitalClass::Extreme);
        assert!(score_sq >= 70);
        assert!(tags_sq.iter().any(|t| t.contains("轧空费率")));

        // Thin-liquidity pump -> Extreme
        let (cls_thin, _, tags_thin) = classify_alt_capital(
            16.5,
            2_100_000.0,
            24.0,
            -4.0,
            Some(0.0001),
            Some(0.05),
            Some(10.0),
            None,
        );
        assert_eq!(cls_thin, AltCapitalClass::Extreme);
        assert!(tags_thin.iter().any(|t| t.contains("低量爆拉")));
    }

    #[test]
    fn parses_gate_binance_okx_alt_gainers() {
        let gate_json = json!([
            {
                "contract": "BTC_USDT",
                "last": "95000",
                "change_percentage": "8.0",
                "volume_24h_settle": "500000000",
                "high_24h": "96000",
                "low_24h": "88000",
                "funding_rate": "0.0001",
                "mark_price": "95010",
                "index_price": "95000"
            },
            {
                "contract": "TAO_USDT",
                "last": "420.0",
                "change_percentage": "14.5",
                "volume_24h_settle": "65000000",
                "high_24h": "425.0",
                "low_24h": "365.0",
                "funding_rate": "0.0001",
                "mark_price": "420.2",
                "index_price": "420.0",
                "highest_bid": "419.9",
                "lowest_ask": "420.1"
            },
            {
                "contract": "MEMEX_USDT",
                "last": "0.18",
                "change_percentage": "48.0",
                "volume_24h_settle": "3200000",
                "high_24h": "0.21",
                "low_24h": "0.11",
                "funding_rate": "-0.0022",
                "mark_price": "0.178",
                "index_price": "0.181"
            }
        ]);
        let gate_items = parse_gate_futures_alt_gainers(&gate_json).unwrap();
        assert_eq!(gate_items.len(), 2); // BTC excluded
        assert_eq!(gate_items[0].symbol, "MEMEX");
        assert_eq!(gate_items[0].capital_class, AltCapitalClass::Extreme);
        assert_eq!(gate_items[1].symbol, "TAO");
        assert_eq!(gate_items[1].capital_class, AltCapitalClass::Normal);

        let bn_tickers = json!([
            {
                "symbol": "SUIUSDT",
                "lastPrice": "3.45",
                "priceChangePercent": "11.2",
                "quoteVolume": "120000000",
                "highPrice": "3.50",
                "lowPrice": "3.05"
            }
        ]);
        let bn_prem = json!([
            {
                "symbol": "SUIUSDT",
                "lastFundingRate": "0.0001",
                "markPrice": "3.451",
                "indexPrice": "3.450"
            }
        ]);
        let bn_items =
            parse_binance_alt_gainers(&bn_tickers, Some(&bn_prem), MarketKind::Perpetual).unwrap();
        assert_eq!(bn_items.len(), 1);
        assert_eq!(bn_items[0].symbol, "SUI");
        assert_eq!(bn_items[0].capital_class, AltCapitalClass::Normal);

        let okx_json = json!({
            "data": [{
                "instId": "NEAR-USDT-SWAP",
                "last": "5.5",
                "open24h": "5.0",
                "high24h": "5.6",
                "low24h": "4.9",
                "volCcy24h": "4000000",
                "bidPx": "5.499",
                "askPx": "5.501"
            }]
        });
        let okx_items = parse_okx_swap_alt_gainers(&okx_json, None).unwrap();
        assert_eq!(okx_items.len(), 1);
        assert_eq!(okx_items[0].symbol, "NEAR");
        assert!((okx_items[0].change_24h_pct - 10.0).abs() < 1e-6);
    }

    #[test]
    fn parses_gate_dual_mode_positions_and_tpsl_orders() {
        let gt_pos = json!([
            {
                "contract": "BTC_USDT", "size": 5, "mode": "dual_long",
                "entry_price": "90000", "mark_price": "92000",
                "unrealised_pnl": "10.0", "leverage": "5", "liq_price": "75000"
            },
            {
                "contract": "BTC_USDT", "size": -3, "mode": "dual_short",
                "entry_price": "91000", "mark_price": "92000",
                "unrealised_pnl": "-3.0", "leverage": "5", "liq_price": "105000"
            },
            {
                "contract": "ETH_USDT", "size": 10, "mode": "dual_long",
                "entry_price": "3000", "mark_price": "3100",
                "unrealised_pnl": "10.0", "leverage": "0", "cross_leverage_limit": "10", "liq_price": "2200"
            }
        ]);
        let mut gp = parse_gate_futures_positions(&gt_pos).unwrap();
        assert_eq!(gp.len(), 3);
        assert!(gp[0].is_long && gp[0].dual_mode);
        assert!(!gp[1].is_long && gp[1].dual_mode);
        assert_eq!(gp[2].margin_mode, MarginMode::Cross);

        let po = json!([
            {
                "initial": {"contract": "BTC_USDT", "size": 0, "auto_size": "close_long"},
                "trigger": {"price": "98000", "rule": 1},
                "order_type": "close-long-position"
            },
            {
                "initial": {"contract": "BTC_USDT", "size": 0, "auto_size": "close_long"},
                "trigger": {"price": "86000", "rule": 2},
                "order_type": "close-long-position"
            }
        ]);
        attach_gate_open_tpsl(&po, &mut gp);
        assert_eq!(gp[0].tp_price, Some(98000.0));
        assert_eq!(gp[0].sl_price, Some(86000.0));
        assert_eq!(gp[1].tp_price, None);
    }

    #[test]
    fn validates_and_signs_perpetual_tpsl_across_exchanges() {
        assert!(validate_tpsl_prices(true, 100.0, Some(95.0), None).is_err());
        assert!(validate_tpsl_prices(true, 100.0, None, Some(105.0)).is_err());
        assert!(validate_tpsl_prices(false, 100.0, Some(105.0), None).is_err());
        assert!(validate_tpsl_prices(false, 100.0, None, Some(95.0)).is_err());
        assert!(validate_tpsl_prices(true, 100.0, Some(115.0), Some(92.0)).is_ok());

        // Gate.io dual-mode TP+SL
        let gt_creds = ExchangeCredentials::new("gt_k", "gt_s", None);
        let gt_req = LiveTpSlRequest {
            exchange: ExchangeKind::Gate,
            symbol: "ETH".into(),
            is_long: true,
            margin_mode: MarginMode::Isolated,
            dual_mode: true,
            ref_price: 3000.0,
            take_profit: Some(3400.0),
            stop_loss: Some(2800.0),
        };
        let gt_signed =
            build_signed_futures_tpsl_requests(&gt_req, &gt_creds, 1_700_000_000_000, true).unwrap();
        assert_eq!(gt_signed.len(), 2);
        assert!(gt_signed[0].1.url.ends_with("/api/v4/futures/usdt/price_orders"));
        assert!(gt_signed[0].1.body.contains("\"auto_size\":\"close_long\""));
        assert!(!gt_signed[0].1.body.contains("\"close\":true"));
        assert!(gt_signed[0].1.body.contains("\"rule\":1"));
        assert!(gt_signed[1].1.body.contains("\"rule\":2"));
        assert!(!gt_signed[1].1.body.contains("\"close\":true"));

        // Gate.io single-mode TP+SL uses close:true and omits auto_size
        let mut gt_single_req = gt_req.clone();
        gt_single_req.dual_mode = false;
        let gt_single =
            build_signed_futures_tpsl_requests(&gt_single_req, &gt_creds, 1_700_000_000_000, true)
                .unwrap();
        assert!(gt_single[0].1.body.contains("\"close\":true"));
        assert!(!gt_single[0].1.body.contains("\"auto_size\""));

        // Gate.io mode-mismatch retry classifier:
        // single -> dual on AUTO_INVALID_PARAM_CLOSE / in dual mode
        assert_eq!(
            gate_tpsl_mode_mismatch_target(
                false,
                r#"Gate.io API 返回错误 (HTTP 400): {"code":"1018","label":"AUTO_INVALID_PARAM_CLOSE","message":"the value of isclose in dual mode cannot be true"}"#
            ),
            Some(true)
        );
        // dual -> NEVER flip back to single (close:true) on generic AUTO_INVALID or close errors
        assert_eq!(
            gate_tpsl_mode_mismatch_target(
                true,
                r#"Gate.io API 返回错误 (HTTP 400): {"label":"AUTO_INVALID_PARAM_PRICE","message":"invalid trigger price"}"#
            ),
            None
        );
        assert_eq!(
            gate_tpsl_mode_mismatch_target(
                true,
                r#"Gate.io API 返回错误 (HTTP 400): {"label":"AUTO_INVALID_PARAM_ORDER_TYPE","message":"close-long-position already exists"}"#
            ),
            None
        );
        // dual -> single only when Gate explicitly reports single mode
        assert_eq!(
            gate_tpsl_mode_mismatch_target(
                true,
                r#"Gate.io API 返回错误 (HTTP 400): {"message":"auto_size is not supported in single mode"}"#
            ),
            Some(false)
        );

        // Binance USD-M TP+SL
        let bn_creds = ExchangeCredentials::new("bn_k", "bn_s", None);
        let bn_req = LiveTpSlRequest {
            exchange: ExchangeKind::Binance,
            symbol: "BTC".into(),
            is_long: false,
            margin_mode: MarginMode::Cross,
            dual_mode: false,
            ref_price: 90000.0,
            take_profit: Some(85000.0),
            stop_loss: Some(93000.0),
        };
        let bn_signed =
            build_signed_futures_tpsl_requests(&bn_req, &bn_creds, 1_700_000_000_000, true).unwrap();
        assert_eq!(bn_signed.len(), 2);
        assert!(bn_signed[0].1.url.contains("type=TAKE_PROFIT_MARKET"));
        assert!(bn_signed[0].1.url.contains("side=BUY"));
        assert!(bn_signed[1].1.url.contains("type=STOP_MARKET"));

        // OKX SWAP OCO TP+SL
        let okx_creds = ExchangeCredentials::new("ok_k", "ok_s", Some("pass".into()));
        let okx_req = LiveTpSlRequest {
            exchange: ExchangeKind::Okx,
            symbol: "SOL".into(),
            is_long: true,
            margin_mode: MarginMode::Isolated,
            dual_mode: false,
            ref_price: 180.0,
            take_profit: Some(210.0),
            stop_loss: Some(168.0),
        };
        let okx_signed =
            build_signed_futures_tpsl_requests(&okx_req, &okx_creds, 1_700_000_000_000, true)
                .unwrap();
        assert_eq!(okx_signed.len(), 1);
        assert!(okx_signed[0].1.url.ends_with("/api/v5/trade/order-algo"));
        assert!(okx_signed[0].1.body.contains("\"ordType\":\"oco\""));
        assert!(okx_signed[0].1.body.contains("\"tpTriggerPx\":\"210\""));
        assert!(okx_signed[0].1.body.contains("\"slTriggerPx\":\"168\""));

        // Gate.io futures object candlestick parsing (e.g. CRWV_USDT perpetual-only contract)
        let gate_fut = json!([
            {"t": 1700000000, "o": "47.80", "h": "48.10", "l": "47.50", "c": "47.91", "v": 1234, "sum": "59100.5"}
        ]);
        let parsed_fut = parse_gate_klines(&gate_fut).unwrap();
        assert_eq!(parsed_fut.len(), 1);
        assert_eq!(parsed_fut[0].open_time_ms, 1_700_000_000_000);
        assert!((parsed_fut[0].close - 47.91).abs() < 1e-9);
        assert!((parsed_fut[0].volume - 1234.0).abs() < 1e-9);

        // Price tick quantization for Gate.io order_price_round
        assert_eq!(fmt_decimal(quantize_price_to_tick(43.1190, 0.01)), "43.12");
        assert_eq!(fmt_decimal(quantize_price_to_tick(50.3055, 0.01)), "50.31");
        assert_eq!(fmt_decimal(quantize_price_to_tick(0.123456, 0.0001)), "0.1235");
    }
}
