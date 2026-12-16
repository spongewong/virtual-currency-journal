//! AI decision engine and 24/7 market sentinel.
//!
//! Periodically fetches K-lines, order books, and crypto news/liquidation context,
//! feeds structured Playbook prompts into Gemini / DeepSeek / OpenAI (with deterministic
//! Playbook rule fallback), validates signals against Playbook + RiskEngine guardrails,
//! executes in SQLite PaperEngine (and optional dry-run/explicit-opt-in exchange signing),
//! and logs every signal decision for full auditability.

use crate::exchange::{
    normalize_pair, ExchangeClient, ExchangeCredentials, ExchangeKind, KlineInterval, MarketCandle,
    OrderBook, OrderRequest, OrderSide, OrderSubmission, OrderType, TimeInForce,
};
use crate::paper::{PaperEngine, PaperOrderRequest, SignalRecord, TickEvent};
use crate::risk::{evaluate_order, PositionSide, RiskCheckInput, RiskConfig};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PlaybookKind {
    #[default]
    TrendBreakout,
    MeanReversion,
    DefensiveSwing,
}

impl PlaybookKind {
    pub const ALL: [Self; 3] = [Self::TrendBreakout, Self::MeanReversion, Self::DefensiveSwing];

    pub fn id(self) -> &'static str {
        match self {
            Self::TrendBreakout => "trend_breakout",
            Self::MeanReversion => "mean_reversion",
            Self::DefensiveSwing => "defensive_swing",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::TrendBreakout => "顺势突破 Playbook",
            Self::MeanReversion => "均值回归 Playbook",
            Self::DefensiveSwing => "低杠杆防守 Playbook",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "trend" | "trend_breakout" | "breakout" => Some(Self::TrendBreakout),
            "reversion" | "mean_reversion" | "mean" => Some(Self::MeanReversion),
            "defensive" | "defensive_swing" | "swing" => Some(Self::DefensiveSwing),
            _ => None,
        }
    }

    pub fn definition(self) -> Playbook {
        match self {
            Self::TrendBreakout => Playbook {
                kind: self,
                name: "顺势突破 Playbook".into(),
                rules_prompt: "仅在 EMA20 > EMA50 且量比 >= 1.15、订单簿失衡偏向同向时考虑做多；反之 EMA20 < EMA50 且卖盘占优时才考虑做空。止损放于 1.5x ATR 或近 20 根结构低点/高点外侧，目标至少 2.0R。震荡无方向或遇到高影响监管/黑客利空消息时一律输出 HOLD。".into(),
                min_confidence: 0.70,
                max_leverage: 3.0,
                min_risk_reward: 1.8,
                allow_short: true,
                allow_news_minefield_entry: false,
                cooldown_secs: 900,
            },
            Self::MeanReversion => Playbook {
                kind: self,
                name: "均值回归 Playbook".into(),
                rules_prompt: "仅在极端超卖 (RSI14 <= 30) 且出现多头爆仓尖峰或盘口买单明显托底时尝试低吸做多；或在极端超买 (RSI14 >= 72) 且量价背离/盘口卖压占优时尝试轻仓做空。止损严格控制在 1.3x ATR，目标回归 EMA20 或 >= 1.8R。".into(),
                min_confidence: 0.68,
                max_leverage: 2.0,
                min_risk_reward: 1.7,
                allow_short: true,
                allow_news_minefield_entry: false,
                cooldown_secs: 1200,
            },
            Self::DefensiveSwing => Playbook {
                kind: self,
                name: "低杠杆防守 Playbook".into(),
                rules_prompt: "以保本和低回撤为最高优先级：仅做多不做空，杠杆 <= 1.5x，需要 EMA20 > EMA50、RSI14 位于 42~65 健康区间且无重大利空雷区。止损设于 1.8x ATR，目标 >= 2.2R；任何不确定情形一律 HOLD。".into(),
                min_confidence: 0.75,
                max_leverage: 1.5,
                min_risk_reward: 2.0,
                allow_short: false,
                allow_news_minefield_entry: false,
                cooldown_secs: 1800,
            },
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Playbook {
    pub kind: PlaybookKind,
    pub name: String,
    pub rules_prompt: String,
    pub min_confidence: f64,
    pub max_leverage: f64,
    pub min_risk_reward: f64,
    pub allow_short: bool,
    pub allow_news_minefield_entry: bool,
    pub cooldown_secs: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AiProviderKind {
    #[default]
    Auto,
    Gemini,
    DeepSeek,
    OpenAI,
    RuleOnly,
}

impl AiProviderKind {
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::Gemini,
        Self::DeepSeek,
        Self::OpenAI,
        Self::RuleOnly,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "自动 (AI 优先 + 规则兜底)",
            Self::Gemini => "Gemini",
            Self::DeepSeek => "DeepSeek",
            Self::OpenAI => "OpenAI",
            Self::RuleOnly => "仅本地 Playbook 规则",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "gemini" => Some(Self::Gemini),
            "deepseek" => Some(Self::DeepSeek),
            "openai" | "gpt" => Some(Self::OpenAI),
            "rule" | "rules" | "rule_only" | "local" => Some(Self::RuleOnly),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AiCredentials {
    pub gemini_key: String,
    pub deepseek_key: String,
    pub openai_key: String,
    pub gemini_model: String,
    pub deepseek_model: String,
    pub openai_model: String,
}

impl AiCredentials {
    /// Loads API keys from environment variables first, falling back to local `ai_keys.json`.
    pub fn load_default() -> Self {
        let mut creds = Self {
            gemini_model: "gemini-2.5-flash".into(),
            deepseek_model: "deepseek-chat".into(),
            openai_model: "gpt-4.1-mini".into(),
            ..Default::default()
        };
        // Read saved local keys file if present.
        if let Ok(raw) = std::fs::read_to_string(crate::default_ai_keys_path()) {
            if let Ok(val) = serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')) {
                if let Some(k) = val["gemini"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    creds.gemini_key = k.to_owned();
                }
                if let Some(k) = val["deepseek"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    creds.deepseek_key = k.to_owned();
                }
                if let Some(k) = val["openai"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    creds.openai_key = k.to_owned();
                }
            }
        }
        // Env vars override saved file if explicitly provided.
        for var in ["GEMINI_API_KEY", "GOOGLE_API_KEY"] {
            if let Ok(k) = std::env::var(var) {
                if !k.trim().is_empty() {
                    creds.gemini_key = k.trim().to_owned();
                    break;
                }
            }
        }
        if let Ok(k) = std::env::var("DEEPSEEK_API_KEY") {
            if !k.trim().is_empty() {
                creds.deepseek_key = k.trim().to_owned();
            }
        }
        if let Ok(k) = std::env::var("OPENAI_API_KEY") {
            if !k.trim().is_empty() {
                creds.openai_key = k.trim().to_owned();
            }
        }
        creds
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TechnicalSummary {
    pub last_price: f64,
    pub high_bar: f64,
    pub low_bar: f64,
    pub ema20: f64,
    pub ema50: f64,
    pub rsi14: f64,
    pub atr14: f64,
    pub volume_ratio: f64,
    pub change_24_bars_pct: f64,
    pub swing_high_20: f64,
    pub swing_low_20: f64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct IntelContext {
    pub headlines: Vec<String>,
    pub long_liq_1h_usd: f64,
    pub short_liq_1h_usd: f64,
    pub minefield_warning: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MarketContext {
    pub symbol: String,
    pub exchange: ExchangeKind,
    pub interval: KlineInterval,
    pub timestamp_ms: i64,
    pub tech: TechnicalSummary,
    pub order_book: Option<OrderBook>,
    pub intel: IntelContext,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum TradeAction {
    #[default]
    Hold,
    OpenLong,
    OpenShort,
    CloseLong,
    CloseShort,
}

impl TradeAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hold => "HOLD",
            Self::OpenLong => "OPEN_LONG",
            Self::OpenShort => "OPEN_SHORT",
            Self::CloseLong => "CLOSE_LONG",
            Self::CloseShort => "CLOSE_SHORT",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Hold => "观望 HOLD",
            Self::OpenLong => "开多 OPEN_LONG",
            Self::OpenShort => "开空 OPEN_SHORT",
            Self::CloseLong => "平多 CLOSE_LONG",
            Self::CloseShort => "平空 CLOSE_SHORT",
        }
    }

    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_uppercase().replace('-', "_").as_str() {
            "OPEN_LONG" | "LONG" | "BUY" => Self::OpenLong,
            "OPEN_SHORT" | "SHORT" | "SELL" => Self::OpenShort,
            "CLOSE_LONG" | "EXIT_LONG" => Self::CloseLong,
            "CLOSE_SHORT" | "EXIT_SHORT" => Self::CloseShort,
            _ => Self::Hold,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TradeSignal {
    pub action: TradeAction,
    pub confidence: f64,
    pub entry_price: f64,
    pub stop_loss: Option<f64>,
    pub take_profit: Option<f64>,
    pub leverage: f64,
    pub rationale: String,
    pub risk_warnings: Vec<String>,
    pub provider_used: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SentinelConfig {
    pub symbols: Vec<String>,
    pub exchange: ExchangeKind,
    pub interval: KlineInterval,
    pub playbook: PlaybookKind,
    pub provider: AiProviderKind,
    pub poll_interval_secs: u64,
    pub auto_execute_paper: bool,
    /// When true, also constructs a dry-run signed exchange payload (never sends live unless
    /// `live_exchange_enabled == true` AND `VIRTUAL_DIARY_ALLOW_LIVE=1`).
    pub sign_exchange_dry_run: bool,
    pub live_exchange_enabled: bool,
    pub manual_proxy: Option<String>,
}

impl Default for SentinelConfig {
    fn default() -> Self {
        Self {
            symbols: vec!["BTC".into(), "ETH".into(), "SOL".into()],
            exchange: ExchangeKind::Binance,
            interval: KlineInterval::H1,
            playbook: PlaybookKind::TrendBreakout,
            provider: AiProviderKind::Auto,
            poll_interval_secs: 60,
            auto_execute_paper: true,
            sign_exchange_dry_run: false,
            live_exchange_enabled: false,
            manual_proxy: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CycleReport {
    pub symbol: String,
    pub exchange: ExchangeKind,
    pub price: f64,
    pub tick_events: Vec<TickEvent>,
    pub signal: TradeSignal,
    pub risk_approved: bool,
    pub risk_notes: Vec<String>,
    pub execution_status: String,
    pub dry_run_signature: Option<String>,
}

/// Computes EMA, RSI14, ATR14, volume ratio, and 20-bar swing high/low from sorted OHLCV candles.
pub fn compute_technicals(candles: &[MarketCandle]) -> Result<TechnicalSummary, String> {
    if candles.len() < 20 {
        return Err(format!("K 线数量不足（{} < 20）", candles.len()));
    }
    let closes: Vec<f64> = candles.iter().map(|c| c.close).collect();
    let ema20 = calc_ema(&closes, 20);
    let ema50 = calc_ema(&closes, 50.min(closes.len()));
    let rsi14 = calc_rsi(&closes, 14);
    let atr14 = calc_atr(candles, 14);

    let last = candles.last().unwrap();
    let lookback_vol = candles.len().saturating_sub(1).min(20);
    let avg_vol = if lookback_vol > 0 {
        candles[candles.len() - 1 - lookback_vol..candles.len() - 1]
            .iter()
            .map(|c| c.volume)
            .sum::<f64>()
            / lookback_vol as f64
    } else {
        last.volume.max(1e-9)
    };
    let volume_ratio = if avg_vol > 0.0 {
        last.volume / avg_vol
    } else {
        1.0
    };

    let ref_idx = candles.len().saturating_sub(25);
    let ref_close = candles[ref_idx].close.max(1e-9);
    let change_24_bars_pct = ((last.close - ref_close) / ref_close) * 100.0;

    let recent_20 = &candles[candles.len() - 20..];
    let swing_high_20 = recent_20
        .iter()
        .map(|c| c.high)
        .fold(f64::NEG_INFINITY, f64::max);
    let swing_low_20 = recent_20
        .iter()
        .map(|c| c.low)
        .fold(f64::INFINITY, f64::min);

    Ok(TechnicalSummary {
        last_price: last.close,
        high_bar: last.high,
        low_bar: last.low,
        ema20,
        ema50,
        rsi14,
        atr14,
        volume_ratio,
        change_24_bars_pct,
        swing_high_20,
        swing_low_20,
    })
}

fn calc_ema(values: &[f64], period: usize) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let k = 2.0 / (period.max(1) as f64 + 1.0);
    let mut ema = values[0];
    for &v in &values[1..] {
        ema = v * k + ema * (1.0 - k);
    }
    ema
}

fn calc_rsi(closes: &[f64], period: usize) -> f64 {
    if closes.len() <= period {
        return 50.0;
    }
    let start = closes.len() - period - 1;
    let mut gains = 0.0;
    let mut losses = 0.0;
    for w in closes[start..].windows(2) {
        let diff = w[1] - w[0];
        if diff > 0.0 {
            gains += diff;
        } else {
            losses -= diff;
        }
    }
    let avg_gain = gains / period as f64;
    let avg_loss = losses / period as f64;
    if avg_loss <= 1e-12 {
        return if avg_gain > 0.0 { 100.0 } else { 50.0 };
    }
    let rs = avg_gain / avg_loss;
    100.0 - (100.0 / (1.0 + rs))
}

fn calc_atr(candles: &[MarketCandle], period: usize) -> f64 {
    if candles.len() < 2 {
        return 0.0;
    }
    let start = candles.len().saturating_sub(period + 1);
    let mut sum = 0.0;
    let mut count = 0usize;
    for w in candles[start..].windows(2) {
        let prev_close = w[0].close;
        let cur = &w[1];
        let tr = (cur.high - cur.low)
            .max((cur.high - prev_close).abs())
            .max((cur.low - prev_close).abs());
        sum += tr;
        count += 1;
    }
    if count > 0 {
        sum / count as f64
    } else {
        0.0
    }
}

/// Fetches lightweight live crypto headlines + Gate.io 1H liquidations for AI context.
/// Never fails hard — returns empty `IntelContext` if external feeds are unreachable.
pub fn fetch_intel_context(symbol: &str, manual_proxy: Option<&str>) -> IntelContext {
    let base = normalize_pair(symbol).0;
    let agent = crate::build_http_agent(6, manual_proxy);
    let mut ctx = IntelContext::default();

    // 1. Gate.io futures 1h liquidations
    let liq_url = format!(
        "https://api.gateio.ws/api/v4/futures/usdt/liq_orders?contract={base}_USDT&limit=50"
    );
    if let Ok(resp) = agent.get(&liq_url).call() {
        if let Ok(Value::Array(rows)) = resp.into_json::<Value>() {
            let cutoff_sec = Utc::now().timestamp() - 3600;
            for row in rows {
                let ts = row["time"].as_i64().unwrap_or(0);
                if ts < cutoff_sec {
                    continue;
                }
                let size = row["size"].as_f64().unwrap_or(0.0);
                let fill = row["fill_price"]
                    .as_str()
                    .and_then(|s| s.parse::<f64>().ok())
                    .or_else(|| row["fill_price"].as_f64())
                    .unwrap_or(0.0);
                let usd = size.abs() * fill * 0.0001;
                if size < 0.0 {
                    ctx.long_liq_1h_usd += usd;
                } else if size > 0.0 {
                    ctx.short_liq_1h_usd += usd;
                }
            }
        }
    }

    // 2. CryptoCompare latest news headlines
    let news_url = format!(
        "https://min-api.cryptocompare.com/data/v2/news/?lang=EN&categories={base},Trading,Regulation"
    );
    if let Ok(resp) = agent.get(&news_url).call() {
        if let Ok(val) = resp.into_json::<Value>() {
            if let Some(items) = val["Data"].as_array() {
                let minefield_terms = [
                    "hack",
                    "exploit",
                    "sec ",
                    "lawsuit",
                    "ban",
                    "bankrupt",
                    "insolv",
                    "delist",
                    "halted",
                ];
                for item in items.iter().take(5) {
                    if let Some(title) = item["title"].as_str() {
                        let clean = title.trim();
                        if !clean.is_empty() {
                            let lower = clean.to_ascii_lowercase();
                            if ctx.minefield_warning.is_none()
                                && minefield_terms.iter().any(|t| lower.contains(t))
                            {
                                ctx.minefield_warning = Some(format!("检测到高危消息面风险: {clean}"));
                            }
                            ctx.headlines.push(clean.to_owned());
                        }
                    }
                }
            }
        }
    }

    ctx
}

/// Builds the structured (system_prompt, user_prompt) pair for controlled AI trade decisions.
pub fn build_structured_prompt(
    ctx: &MarketContext,
    playbook: &Playbook,
    risk_cfg: &RiskConfig,
    account_equity: f64,
    drawdown_pct: f64,
    open_position_desc: &str,
    paper_feedback: Option<&str>,
) -> (String, String) {
    let system_prompt = format!(
        "你是一位严谨的加密货币量化交易决策引擎（Virtual Diary 24/7 Sentinel）。\n\
         你必须严格遵守给定的 Playbook 与风控规则，只输出合法 JSON 对象，不要输出任何额外解释或 Markdown。\n\
         若提供了【本地模拟盘实战复盘数据】，你必须结合历史多空胜率偏差、连亏警示、止损触发频率与最近平仓样本来校准判断：弱势方向提高入场门槛，频繁扫损时避免窄止损追单，避免重复踩坑。\n\
         Playbook: {} \n\
         规则: {}\n\
         硬性风控上限: 单笔风险 <= {:.2}%、最大杠杆 <= {:.1}x、最低盈亏比 >= {:.2}R、最大回撤熔断 {:.1}%。\n\
         输出 JSON Schema:\n\
         {{\n\
           \"action\": \"HOLD\" | \"OPEN_LONG\" | \"OPEN_SHORT\" | \"CLOSE_LONG\" | \"CLOSE_SHORT\",\n\
           \"confidence\": 0.0~1.0 浮点数,\n\
           \"entry_price\": 当前或建议入场价,\n\
           \"stop_loss\": 止损价（开仓必填，HOLD 可为 null）,\n\
           \"take_profit\": 止盈价（开仓必填，HOLD 可为 null）,\n\
           \"leverage\": 1.0~{:.1} 浮点数,\n\
           \"rationale\": \"不超过 120 字的中文核心依据\",\n\
           \"risk_warnings\": [\"主要风险提示\"]\n\
         }}",
        playbook.name,
        playbook.rules_prompt,
        risk_cfg.max_risk_per_trade_pct,
        playbook.max_leverage.min(risk_cfg.max_leverage),
        playbook.min_risk_reward.max(risk_cfg.min_risk_reward),
        risk_cfg.max_drawdown_pct,
        playbook.max_leverage.min(risk_cfg.max_leverage),
    );

    let book_text = match &ctx.order_book {
        Some(b) => format!(
            "买一 {:.4} / 卖一 {:.4} | 点差 {:.2} bps | Top20 盘口失衡 {:+.2}",
            b.best_bid().unwrap_or(0.0),
            b.best_ask().unwrap_or(0.0),
            b.spread_bps().unwrap_or(0.0),
            b.depth_imbalance(20).unwrap_or(0.0)
        ),
        None => "暂无订单簿数据".into(),
    };
    let news_text = if ctx.intel.headlines.is_empty() {
        "暂无最新快讯".into()
    } else {
        ctx.intel.headlines.join(" | ")
    };
    let minefield = ctx
        .intel
        .minefield_warning
        .as_deref()
        .unwrap_or("无高危雷区");
    let feedback_section = paper_feedback
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("");

    let user_prompt = format!(
        "标的: {}/USDT | 交易所: {} | 周期: {}\n\
         最新价: {:.4} (本K高 {:.4} / 低 {:.4}) | 近24根涨跌: {:+.2}%\n\
         技术指标: EMA20={:.4} | EMA50={:.4} | RSI14={:.2} | ATR14={:.4} | 量比={:.2}x | 20根高点={:.4} / 低点={:.4}\n\
         订单簿微结构: {}\n\
         爆仓与资讯: 1H多爆 ${:.1}k / 空爆 ${:.1}k | 雷区: {} | 快讯: {}\n\
         账户风控状态: 当前权益 ${:.2} | 当前回撤 {:.2}% | 当前持仓: {}{}\n\
         请严格按 JSON Schema 输出交易信号：",
        ctx.symbol,
        ctx.exchange.label(),
        ctx.interval.label(),
        ctx.tech.last_price,
        ctx.tech.high_bar,
        ctx.tech.low_bar,
        ctx.tech.change_24_bars_pct,
        ctx.tech.ema20,
        ctx.tech.ema50,
        ctx.tech.rsi14,
        ctx.tech.atr14,
        ctx.tech.volume_ratio,
        ctx.tech.swing_high_20,
        ctx.tech.swing_low_20,
        book_text,
        ctx.intel.long_liq_1h_usd / 1000.0,
        ctx.intel.short_liq_1h_usd / 1000.0,
        minefield,
        news_text,
        account_equity,
        drawdown_pct,
        open_position_desc,
        feedback_section,
    );

    (system_prompt, user_prompt)
}

/// Parses a raw LLM text response into a strictly validated `TradeSignal`.
/// Strips markdown code fences and falls back cleanly on invalid structure.
pub fn parse_ai_signal(
    raw: &str,
    fallback_price: f64,
    provider_label: &str,
) -> Result<TradeSignal, String> {
    let trimmed = raw.trim();
    let json_slice = extract_json_object(trimmed)
        .ok_or_else(|| "AI 返回内容未包含合法 JSON 对象".to_owned())?;
    let val: Value =
        serde_json::from_str(json_slice).map_err(|e| format!("AI 信号 JSON 解析失败: {e}"))?;

    let action = val["action"]
        .as_str()
        .map(TradeAction::parse)
        .unwrap_or(TradeAction::Hold);
    let confidence = val["confidence"]
        .as_f64()
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);
    let entry_price = val["entry_price"]
        .as_f64()
        .filter(|p| p.is_finite() && *p > 0.0)
        .unwrap_or(fallback_price);
    let stop_loss = val["stop_loss"]
        .as_f64()
        .filter(|p| p.is_finite() && *p > 0.0);
    let take_profit = val["take_profit"]
        .as_f64()
        .filter(|p| p.is_finite() && *p > 0.0);
    let leverage = val["leverage"]
        .as_f64()
        .filter(|l| l.is_finite() && *l >= 1.0)
        .unwrap_or(1.0)
        .clamp(1.0, 20.0);
    let rationale = val["rationale"]
        .as_str()
        .unwrap_or("无说明")
        .trim()
        .to_owned();
    let risk_warnings = val["risk_warnings"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_owned()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    Ok(TradeSignal {
        action,
        confidence,
        entry_price,
        stop_loss,
        take_profit,
        leverage,
        rationale,
        risk_warnings,
        provider_used: provider_label.to_owned(),
    })
}

fn extract_json_object(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    (end > start).then_some(&text[start..=end])
}

/// Deterministic Playbook signal generator used when `RuleOnly` is selected or no AI key is available.
pub fn evaluate_rule_based_signal(
    ctx: &MarketContext,
    playbook: &Playbook,
    has_long: bool,
    has_short: bool,
) -> TradeSignal {
    let t = &ctx.tech;
    let price = t.last_price;
    let atr = t.atr14.max(price * 0.006);
    let imb = ctx
        .order_book
        .as_ref()
        .and_then(|b| b.depth_imbalance(20))
        .unwrap_or(0.0);
    let mut warnings = Vec::new();
    if let Some(ref w) = ctx.intel.minefield_warning {
        warnings.push(w.clone());
    }

    match playbook.kind {
        PlaybookKind::TrendBreakout => {
            if has_long && (price < t.ema20 && t.rsi14 < 45.0) {
                return TradeSignal {
                    action: TradeAction::CloseLong,
                    confidence: 0.78,
                    entry_price: price,
                    stop_loss: None,
                    take_profit: None,
                    leverage: 1.0,
                    rationale: "跌破 EMA20 且 RSI 走弱，执行顺势保护平多".into(),
                    risk_warnings: warnings,
                    provider_used: "Playbook-Rules".into(),
                };
            }
            if has_short && (price > t.ema20 && t.rsi14 > 55.0) {
                return TradeSignal {
                    action: TradeAction::CloseShort,
                    confidence: 0.78,
                    entry_price: price,
                    stop_loss: None,
                    take_profit: None,
                    leverage: 1.0,
                    rationale: "站回 EMA20 且动量转强，执行保护平空".into(),
                    risk_warnings: warnings,
                    provider_used: "Playbook-Rules".into(),
                };
            }
            if !has_long
                && t.ema20 > t.ema50
                && price > t.ema20
                && t.rsi14 >= 50.0
                && t.rsi14 <= 68.0
                && t.volume_ratio >= 1.15
                && imb >= 0.05
            {
                let sl = (price - 1.5 * atr).max(price * 0.85);
                let tp = price + (price - sl) * playbook.min_risk_reward.max(2.0);
                return TradeSignal {
                    action: TradeAction::OpenLong,
                    confidence: 0.76,
                    entry_price: price,
                    stop_loss: Some(sl),
                    take_profit: Some(tp),
                    leverage: playbook.max_leverage.min(2.0),
                    rationale: format!(
                        "EMA20>EMA50 多头排列，量比 {:.2}x，盘口买盘失衡 {:+.2}，顺势做多",
                        t.volume_ratio, imb
                    ),
                    risk_warnings: warnings,
                    provider_used: "Playbook-Rules".into(),
                };
            }
            if playbook.allow_short
                && !has_short
                && t.ema20 < t.ema50
                && price < t.ema20
                && t.rsi14 >= 32.0
                && t.rsi14 <= 50.0
                && t.volume_ratio >= 1.15
                && imb <= -0.05
            {
                let sl = price + 1.5 * atr;
                let tp = (price - (sl - price) * playbook.min_risk_reward.max(2.0)).max(price * 0.5);
                return TradeSignal {
                    action: TradeAction::OpenShort,
                    confidence: 0.74,
                    entry_price: price,
                    stop_loss: Some(sl),
                    take_profit: Some(tp),
                    leverage: playbook.max_leverage.min(2.0),
                    rationale: format!(
                        "EMA20<EMA50 空头排列，量比 {:.2}x，盘口卖压 {:+.2}，顺势做空",
                        t.volume_ratio, imb
                    ),
                    risk_warnings: warnings,
                    provider_used: "Playbook-Rules".into(),
                };
            }
        }
        PlaybookKind::MeanReversion => {
            if !has_long && t.rsi14 <= 30.0 && imb >= -0.05 {
                let sl = (price - 1.3 * atr).max(price * 0.85);
                let tp = (price + (price - sl) * playbook.min_risk_reward.max(1.8)).max(t.ema20);
                return TradeSignal {
                    action: TradeAction::OpenLong,
                    confidence: 0.74,
                    entry_price: price,
                    stop_loss: Some(sl),
                    take_profit: Some(tp),
                    leverage: playbook.max_leverage.min(2.0),
                    rationale: format!(
                        "RSI14={:.1} 进入超卖区且盘口承接稳定({:+.2})，触发均值回归低吸",
                        t.rsi14, imb
                    ),
                    risk_warnings: warnings,
                    provider_used: "Playbook-Rules".into(),
                };
            }
            if playbook.allow_short && !has_short && t.rsi14 >= 72.0 && imb <= 0.05 {
                let sl = price + 1.3 * atr;
                let tp = (price - (sl - price) * playbook.min_risk_reward.max(1.8))
                    .min(t.ema20)
                    .max(price * 0.5);
                return TradeSignal {
                    action: TradeAction::OpenShort,
                    confidence: 0.72,
                    entry_price: price,
                    stop_loss: Some(sl),
                    take_profit: Some(tp),
                    leverage: playbook.max_leverage.min(2.0),
                    rationale: format!(
                        "RSI14={:.1} 处于极端超买区且卖压显现({:+.2})，触发均值回归做空",
                        t.rsi14, imb
                    ),
                    risk_warnings: warnings,
                    provider_used: "Playbook-Rules".into(),
                };
            }
        }
        PlaybookKind::DefensiveSwing => {
            if !has_long
                && t.ema20 > t.ema50
                && price >= t.ema20
                && t.rsi14 >= 44.0
                && t.rsi14 <= 62.0
                && imb >= 0.08
                && ctx.intel.minefield_warning.is_none()
            {
                let sl = (price - 1.8 * atr).max(price * 0.85);
                let tp = price + (price - sl) * 2.2;
                return TradeSignal {
                    action: TradeAction::OpenLong,
                    confidence: 0.78,
                    entry_price: price,
                    stop_loss: Some(sl),
                    take_profit: Some(tp),
                    leverage: 1.5,
                    rationale: format!(
                        "趋势稳健且 RSI={:.1} 健康，盘口买盘显著({:+.2})，低杠杆波段开多",
                        t.rsi14, imb
                    ),
                    risk_warnings: warnings,
                    provider_used: "Playbook-Rules".into(),
                };
            }
        }
    }

    TradeSignal {
        action: TradeAction::Hold,
        confidence: 0.55,
        entry_price: price,
        stop_loss: None,
        take_profit: None,
        leverage: 1.0,
        rationale: format!(
            "当前结构未满足 {} 共振开仓条件（RSI={:.1}，量比={:.2}x，盘口={:+.2}），维持观望",
            playbook.name, t.rsi14, t.volume_ratio, imb
        ),
        risk_warnings: warnings,
        provider_used: "Playbook-Rules".into(),
    }
}

fn call_gemini_json(
    agent: &ureq::Agent,
    api_key: &str,
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, String> {
    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent"
    );
    let body = json!({
        "system_instruction": { "parts": [{ "text": system_prompt }] },
        "contents": [{ "role": "user", "parts": [{ "text": user_prompt }] }],
        "generationConfig": {
            "temperature": 0.2,
            "responseMimeType": "application/json"
        }
    });
    let resp = agent
        .post(&url)
        .set("x-goog-api-key", api_key)
        .set("Content-Type", "application/json")
        .send_json(body)
        .map_err(|e| format!("Gemini 请求失败: {e}"))?;
    let val = resp.into_json::<Value>().map_err(|e| e.to_string())?;
    val["candidates"][0]["content"]["parts"][0]["text"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "Gemini 返回缺少文本内容".into())
}

fn call_openai_compat_json(
    agent: &ureq::Agent,
    url: &str,
    api_key: &str,
    model: &str,
    system_prompt: &str,
    user_prompt: &str,
) -> Result<String, String> {
    let body = json!({
        "model": model,
        "temperature": 0.2,
        "response_format": { "type": "json_object" },
        "messages": [
            { "role": "system", "content": system_prompt },
            { "role": "user", "content": user_prompt }
        ]
    });
    let resp = agent
        .post(url)
        .set("Authorization", &format!("Bearer {api_key}"))
        .set("Content-Type", "application/json")
        .send_json(body)
        .map_err(|e| format!("LLM 请求失败 ({url}): {e}"))?;
    let val = resp.into_json::<Value>().map_err(|e| e.to_string())?;
    val["choices"][0]["message"]["content"]
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| "LLM 返回缺少 choices[0].message.content".into())
}

/// Requests an AI trade signal using configured provider(s), falling back to Playbook rules if
/// `provider == RuleOnly` or all configured providers fail/lack API keys.
#[allow(clippy::too_many_arguments)]
pub fn decide_signal(
    ctx: &MarketContext,
    playbook: &Playbook,
    risk_cfg: &RiskConfig,
    provider: AiProviderKind,
    creds: &AiCredentials,
    account_equity: f64,
    drawdown_pct: f64,
    has_long: bool,
    has_short: bool,
    open_position_desc: &str,
    paper_feedback: Option<&str>,
    manual_proxy: Option<&str>,
) -> TradeSignal {
    if provider == AiProviderKind::RuleOnly {
        return evaluate_rule_based_signal(ctx, playbook, has_long, has_short);
    }
    let (sys_p, user_p) = build_structured_prompt(
        ctx,
        playbook,
        risk_cfg,
        account_equity,
        drawdown_pct,
        open_position_desc,
        paper_feedback,
    );
    let agent = crate::build_http_agent(20, manual_proxy);

    let mut chain: Vec<AiProviderKind> = match provider {
        AiProviderKind::Auto => vec![
            AiProviderKind::Gemini,
            AiProviderKind::DeepSeek,
            AiProviderKind::OpenAI,
        ],
        other => vec![other],
    };
    chain.retain(|p| match p {
        AiProviderKind::Gemini => !creds.gemini_key.trim().is_empty(),
        AiProviderKind::DeepSeek => !creds.deepseek_key.trim().is_empty(),
        AiProviderKind::OpenAI => !creds.openai_key.trim().is_empty(),
        _ => false,
    });

    for p in chain {
        let res = match p {
            AiProviderKind::Gemini => call_gemini_json(
                &agent,
                &creds.gemini_key,
                &creds.gemini_model,
                &sys_p,
                &user_p,
            )
            .and_then(|raw| parse_ai_signal(&raw, ctx.tech.last_price, "Gemini")),
            AiProviderKind::DeepSeek => call_openai_compat_json(
                &agent,
                "https://api.deepseek.com/chat/completions",
                &creds.deepseek_key,
                &creds.deepseek_model,
                &sys_p,
                &user_p,
            )
            .and_then(|raw| parse_ai_signal(&raw, ctx.tech.last_price, "DeepSeek")),
            AiProviderKind::OpenAI => call_openai_compat_json(
                &agent,
                "https://api.openai.com/v1/chat/completions",
                &creds.openai_key,
                &creds.openai_model,
                &sys_p,
                &user_p,
            )
            .and_then(|raw| parse_ai_signal(&raw, ctx.tech.last_price, "OpenAI")),
            _ => continue,
        };
        if let Ok(sig) = res {
            return sig;
        }
    }

    // Failover cleanly to deterministic local Playbook rules.
    let mut fallback = evaluate_rule_based_signal(ctx, playbook, has_long, has_short);
    fallback
        .risk_warnings
        .push("未配置有效 AI Key 或远端暂不可用，已降级为本地 Playbook 规则引擎".into());
    fallback
}

/// Orchestrates 24/7 market polling, AI/Playbook decisions, RiskEngine gating, and PaperEngine execution.
pub struct SentinelRunner {
    pub config: SentinelConfig,
    pub creds: AiCredentials,
    client: ExchangeClient,
    last_trade_at: HashMap<String, Instant>,
}

impl SentinelRunner {
    pub fn new(config: SentinelConfig, creds: AiCredentials) -> Self {
        let client = ExchangeClient::new(config.manual_proxy.as_deref());
        Self {
            config,
            creds,
            client,
            last_trade_at: HashMap::new(),
        }
    }

    /// Executes one full sentinel cycle across all configured symbols.
    pub fn run_cycle(&mut self, paper: &PaperEngine) -> Vec<CycleReport> {
        let playbook = self.config.playbook.definition();
        let risk_cfg = paper.load_risk_config();
        let mut reports = Vec::new();
        let symbols = self.config.symbols.clone();

        for raw_sym in symbols {
            let symbol = normalize_pair(&raw_sym).0;
            match self.process_symbol(&symbol, &playbook, &risk_cfg, paper) {
                Ok(rep) => reports.push(rep),
                Err(err) => {
                    reports.push(CycleReport {
                        symbol,
                        exchange: self.config.exchange,
                        price: 0.0,
                        tick_events: Vec::new(),
                        signal: TradeSignal {
                            action: TradeAction::Hold,
                            confidence: 0.0,
                            entry_price: 0.0,
                            stop_loss: None,
                            take_profit: None,
                            leverage: 1.0,
                            rationale: format!("行情/巡检异常: {err}"),
                            risk_warnings: vec![err.clone()],
                            provider_used: "Error".into(),
                        },
                        risk_approved: false,
                        risk_notes: vec![err],
                        execution_status: "SKIPPED_ERROR".into(),
                        dry_run_signature: None,
                    });
                }
            }
        }
        reports
    }

    fn process_symbol(
        &mut self,
        symbol: &str,
        playbook: &Playbook,
        risk_cfg: &RiskConfig,
        paper: &PaperEngine,
    ) -> Result<CycleReport, String> {
        let (used_ex, candles) = self.client.fetch_klines_with_fallback(
            self.config.exchange,
            symbol,
            self.config.interval,
            80,
        )?;
        let tech = compute_technicals(&candles)?;
        let book = self
            .client
            .fetch_order_book_with_fallback(used_ex, symbol, 20)
            .ok();
        let intel = fetch_intel_context(symbol, self.config.manual_proxy.as_deref());

        let ctx = MarketContext {
            symbol: symbol.to_owned(),
            exchange: used_ex,
            interval: self.config.interval,
            timestamp_ms: Utc::now().timestamp_millis(),
            tech,
            order_book: book,
            intel,
        };
        self.evaluate_and_execute(&ctx, playbook, risk_cfg, paper)
    }

    /// Pure-ish core step accepting a pre-built `MarketContext` (also used directly by unit tests!).
    pub fn evaluate_and_execute(
        &mut self,
        ctx: &MarketContext,
        playbook: &Playbook,
        risk_cfg: &RiskConfig,
        paper: &PaperEngine,
    ) -> Result<CycleReport, String> {
        // 1. Tick paper engine first (limit fills, SL/TP, liquidation, equity snapshot).
        let tick_events = paper.on_market_tick(
            &ctx.symbol,
            ctx.tech.last_price,
            ctx.tech.high_bar,
            ctx.tech.low_bar,
            risk_cfg,
        )?;

        let long_pos = paper.position(&ctx.symbol, PositionSide::Long)?;
        let short_pos = paper.position(&ctx.symbol, PositionSide::Short)?;
        let open_desc = match (&long_pos, &short_pos) {
            (Some(l), _) => format!(
                "持多 {:.5} @ {:.4} ({:.1}x)",
                l.quantity, l.entry_price, l.leverage
            ),
            (_, Some(s)) => format!(
                "持空 {:.5} @ {:.4} ({:.1}x)",
                s.quantity, s.entry_price, s.leverage
            ),
            _ => "空仓".into(),
        };

        let mut prices = HashMap::new();
        prices.insert(ctx.symbol.clone(), ctx.tech.last_price);
        let summary = paper.account_summary(&prices)?;
        let paper_feedback_block = paper
            .ai_learning_digest(Some(&ctx.symbol))
            .ok()
            .filter(|d| d.has_data())
            .map(|d| d.to_prompt_block());

        // 2. Ask AI / Playbook engine for structured signal (enriched with paper trade feedback).
        let mut signal = decide_signal(
            ctx,
            playbook,
            risk_cfg,
            self.config.provider,
            &self.creds,
            summary.equity,
            summary.drawdown_pct,
            long_pos.is_some(),
            short_pos.is_some(),
            &open_desc,
            paper_feedback_block.as_deref(),
            self.config.manual_proxy.as_deref(),
        );

        // 3. Enforce Playbook & Sentinel safety guardrails.
        let mut risk_notes = Vec::new();
        let mut risk_approved = true;
        let mut exec_status = "HOLD".to_owned();
        let mut dry_run_sig = None;

        let is_open_action = matches!(signal.action, TradeAction::OpenLong | TradeAction::OpenShort);
        if is_open_action {
            if signal.confidence < playbook.min_confidence {
                risk_approved = false;
                risk_notes.push(format!(
                    "置信度 {:.0}% 低于 Playbook 阈值 {:.0}%，降级为观望",
                    signal.confidence * 100.0,
                    playbook.min_confidence * 100.0
                ));
                signal.action = TradeAction::Hold;
            } else if signal.action == TradeAction::OpenShort && !playbook.allow_short {
                risk_approved = false;
                risk_notes.push("当前 Playbook 禁止做空，已拦截".into());
                signal.action = TradeAction::Hold;
            } else if !playbook.allow_news_minefield_entry && ctx.intel.minefield_warning.is_some()
            {
                risk_approved = false;
                risk_notes.push("高危消息面雷区生效，暂停自动开仓".into());
                signal.action = TradeAction::Hold;
            } else if let Some(last_at) = self.last_trade_at.get(&ctx.symbol) {
                if last_at.elapsed().as_secs() < playbook.cooldown_secs {
                    risk_approved = false;
                    risk_notes.push(format!(
                        "冷却保护中（距上次成交不足 {} 秒）",
                        playbook.cooldown_secs
                    ));
                    signal.action = TradeAction::Hold;
                }
            }
        }

        // 4. Execute approved action through RiskEngine + PaperEngine.
        match signal.action {
            TradeAction::Hold => {
                if !risk_approved {
                    exec_status = "BLOCKED_PLAYBOOK".into();
                }
            }
            TradeAction::CloseLong => {
                if long_pos.is_some() && self.config.auto_execute_paper {
                    paper.close_position(
                        &ctx.symbol,
                        PositionSide::Long,
                        None,
                        ctx.tech.last_price,
                        "SENTINEL_CLOSE",
                        &signal.rationale,
                        risk_cfg,
                    )?;
                    self.last_trade_at.insert(ctx.symbol.clone(), Instant::now());
                    exec_status = "PAPER_CLOSED_LONG".into();
                } else {
                    exec_status = "NO_POSITION_TO_CLOSE".into();
                }
            }
            TradeAction::CloseShort => {
                if short_pos.is_some() && self.config.auto_execute_paper {
                    paper.close_position(
                        &ctx.symbol,
                        PositionSide::Short,
                        None,
                        ctx.tech.last_price,
                        "SENTINEL_CLOSE",
                        &signal.rationale,
                        risk_cfg,
                    )?;
                    self.last_trade_at.insert(ctx.symbol.clone(), Instant::now());
                    exec_status = "PAPER_CLOSED_SHORT".into();
                } else {
                    exec_status = "NO_POSITION_TO_CLOSE".into();
                }
            }
            TradeAction::OpenLong | TradeAction::OpenShort => {
                let pos_side = if signal.action == TradeAction::OpenLong {
                    PositionSide::Long
                } else {
                    PositionSide::Short
                };
                let capped_lev = signal
                    .leverage
                    .min(playbook.max_leverage)
                    .min(risk_cfg.max_leverage)
                    .max(1.0);
                let risk_state = paper.build_risk_state(&prices)?;
                let check = RiskCheckInput {
                    symbol: ctx.symbol.clone(),
                    side: pos_side,
                    entry_price: ctx.tech.last_price,
                    stop_loss: signal.stop_loss,
                    take_profit: signal.take_profit,
                    leverage: capped_lev,
                    requested_qty: None, // auto-size strictly to risk budget
                    reduce_only: false,
                };
                let decision = evaluate_order(&check, &risk_state, risk_cfg);
                risk_approved = decision.approved;
                risk_notes.extend(decision.reasons.clone());

                if !decision.approved {
                    exec_status = "REJECTED_RISK".into();
                } else if self.config.auto_execute_paper {
                    let req = PaperOrderRequest {
                        symbol: ctx.symbol.clone(),
                        exchange: ctx.exchange,
                        position_side: pos_side,
                        order_type: OrderType::Market,
                        quantity: Some(decision.adjusted_qty),
                        limit_price: None,
                        stop_loss: signal.stop_loss,
                        take_profit: signal.take_profit,
                        leverage: capped_lev,
                        source: format!("sentinel:{}", signal.provider_used),
                        note: signal.rationale.clone(),
                    };
                    let res = paper.submit_open_order(
                        &req,
                        ctx.tech.last_price,
                        ctx.order_book.as_ref(),
                        risk_cfg,
                    )?;
                    self.last_trade_at.insert(ctx.symbol.clone(), Instant::now());
                    exec_status = format!("PAPER_{}", res.order.status);

                    // Optional exchange order signing (Dry-Run by default; live only with explicit double opt-in).
                    if self.config.sign_exchange_dry_run || self.config.live_exchange_enabled {
                        if let Some(ex_creds) = ExchangeCredentials::from_env(ctx.exchange) {
                            let ex_req = OrderRequest {
                                exchange: ctx.exchange,
                                market_kind: crate::exchange::MarketKind::Spot,
                                symbol: ctx.symbol.clone(),
                                side: match pos_side {
                                    PositionSide::Long => OrderSide::Buy,
                                    PositionSide::Short => OrderSide::Sell,
                                },
                                order_type: OrderType::Market,
                                quantity: decision.adjusted_qty,
                                price: None,
                                time_in_force: TimeInForce::Ioc,
                                reduce_only: false,
                                margin_mode: crate::exchange::MarginMode::Isolated,
                                leverage: None,
                                client_order_id: Some(res.order.client_order_id.clone()),
                            };
                            match self.client.place_order(
                                &ex_req,
                                &ex_creds,
                                self.config.live_exchange_enabled,
                            ) {
                                Ok(OrderSubmission::DryRun(signed)) => {
                                    dry_run_sig = Some(
                                        serde_json::to_string(&signed.redacted())
                                            .unwrap_or_default(),
                                    );
                                    exec_status.push_str("+EXCHANGE_DRY_RUN");
                                }
                                Ok(OrderSubmission::LiveResponse { status, .. }) => {
                                    exec_status.push_str(&format!("+LIVE_HTTP_{status}"));
                                }
                                Err(e) => {
                                    risk_notes.push(format!("交易所发单/签名未执行: {e}"));
                                }
                            }
                        } else {
                            risk_notes.push(format!(
                                "未检测到 {} API 环境变量，跳过实盘/演练签名",
                                ctx.exchange.label()
                            ));
                        }
                    }
                } else {
                    exec_status = "SIGNAL_ONLY".into();
                }
            }
        }

        // 5. Persist signal record to SQLite audit table.
        let rec = SignalRecord {
            id: 0,
            timestamp_ms: ctx.timestamp_ms,
            symbol: ctx.symbol.clone(),
            exchange: ctx.exchange.label().to_owned(),
            timeframe: ctx.interval.label().to_owned(),
            action: signal.action.as_str().to_owned(),
            confidence: signal.confidence,
            entry_price: signal.entry_price,
            stop_loss: signal.stop_loss,
            take_profit: signal.take_profit,
            leverage: signal.leverage,
            playbook: playbook.name.clone(),
            ai_provider: signal.provider_used.clone(),
            rationale: signal.rationale.clone(),
            risk_approved,
            risk_notes: risk_notes.join("；"),
            execution_status: exec_status.clone(),
        };
        let _ = paper.save_signal(&rec);

        Ok(CycleReport {
            symbol: ctx.symbol.clone(),
            exchange: ctx.exchange,
            price: ctx.tech.last_price,
            tick_events,
            signal,
            risk_approved,
            risk_notes,
            execution_status: exec_status,
            dry_run_signature: dry_run_sig,
        })
    }

    /// Runs the 24/7 sentinel loop until `stop` becomes true.
    pub fn run_forever(
        &mut self,
        paper: &PaperEngine,
        stop: Arc<AtomicBool>,
        mut on_cycle: impl FnMut(Vec<CycleReport>),
    ) {
        let sleep_secs = self.config.poll_interval_secs.max(10);
        while !stop.load(Ordering::Relaxed) {
            let reports = self.run_cycle(paper);
            on_cycle(reports);
            for _ in 0..sleep_secs {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exchange::OrderBookLevel;

    fn sample_uptrend_candles() -> Vec<MarketCandle> {
        (0..60)
            .map(|i| {
                let base = 50_000.0 + i as f64 * 120.0;
                let vol = if i == 59 { 260.0 } else { 100.0 };
                MarketCandle {
                    open_time_ms: 1_700_000_000_000 + i * 3_600_000,
                    open: base - 40.0,
                    high: base + 150.0,
                    low: base - 100.0,
                    close: base + 60.0,
                    volume: vol,
                }
            })
            .collect()
    }

    #[test]
    fn parses_fenced_ai_json_signal_safely() {
        let raw = "```json\n{\n  \"action\": \"OPEN_LONG\",\n  \"confidence\": 0.82,\n  \"entry_price\": 68000,\n  \"stop_loss\": 66800,\n  \"take_profit\": 71000,\n  \"leverage\": 2.0,\n  \"rationale\": \"量价共振突破\",\n  \"risk_warnings\": [\"注意晚间CPI\"]\n}\n```";
        let sig = parse_ai_signal(raw, 67900.0, "Gemini").unwrap();
        assert_eq!(sig.action, TradeAction::OpenLong);
        assert!((sig.confidence - 0.82).abs() < 1e-6);
        assert_eq!(sig.stop_loss, Some(66800.0));
        assert_eq!(sig.take_profit, Some(71000.0));
    }

    #[test]
    fn sentinel_executes_rule_based_paper_trade_and_blocks_minefield() {
        let paper = PaperEngine::open_in_memory(10_000.0).unwrap();
        let risk_cfg = RiskConfig::default();
        let candles = sample_uptrend_candles();
        let mut tech = compute_technicals(&candles).unwrap();
        tech.rsi14 = 58.0; // steady trend zone

        let book = OrderBook {
            exchange: ExchangeKind::Binance,
            symbol: "BTC".into(),
            timestamp_ms: 0,
            bids: vec![OrderBookLevel { price: tech.last_price - 5.0, size: 10.0 }],
            asks: vec![OrderBookLevel { price: tech.last_price + 5.0, size: 4.0 }],
        };

        let mut runner = SentinelRunner::new(
            SentinelConfig {
                provider: AiProviderKind::RuleOnly,
                playbook: PlaybookKind::TrendBreakout,
                auto_execute_paper: true,
                ..Default::default()
            },
            AiCredentials::default(),
        );

        // 1. With minefield warning active -> blocked by Playbook guardrail!
        let minefield_ctx = MarketContext {
            symbol: "BTC".into(),
            exchange: ExchangeKind::Binance,
            interval: KlineInterval::H1,
            timestamp_ms: Utc::now().timestamp_millis(),
            tech: tech.clone(),
            order_book: Some(book.clone()),
            intel: IntelContext {
                minefield_warning: Some("Exchange hack alert".into()),
                ..Default::default()
            },
        };
        let rep_blocked = runner
            .evaluate_and_execute(&minefield_ctx, &PlaybookKind::TrendBreakout.definition(), &risk_cfg, &paper)
            .unwrap();
        assert_eq!(rep_blocked.execution_status, "BLOCKED_PLAYBOOK");
        assert!(paper.open_positions().unwrap().is_empty());

        // 2. Clear minefield -> opens paper long and logs audit signal!
        let clean_ctx = MarketContext {
            intel: IntelContext::default(),
            ..minefield_ctx
        };
        let rep_ok = runner
            .evaluate_and_execute(&clean_ctx, &PlaybookKind::TrendBreakout.definition(), &risk_cfg, &paper)
            .unwrap();
        assert_eq!(rep_ok.execution_status, "PAPER_FILLED");
        assert_eq!(paper.open_positions().unwrap().len(), 1);
        assert_eq!(paper.recent_signals(10).unwrap().len(), 2);
    }

    #[test]
    fn structured_prompt_includes_paper_learning_feedback() {
        let ctx = MarketContext {
            symbol: "BTC".into(),
            exchange: ExchangeKind::Binance,
            interval: KlineInterval::H1,
            timestamp_ms: 0,
            tech: TechnicalSummary {
                last_price: 50_000.0,
                high_bar: 50_500.0,
                low_bar: 49_500.0,
                ema20: 49_800.0,
                ema50: 49_200.0,
                rsi14: 58.0,
                atr14: 420.0,
                volume_ratio: 1.4,
                change_24_bars_pct: 2.5,
                swing_high_20: 50_600.0,
                swing_low_20: 48_800.0,
            },
            order_book: None,
            intel: IntelContext::default(),
        };
        let feedback = "\n【本地模拟盘实战复盘数据】\n- 模拟实战复盘: 胜率 40.0% · 当前连亏 3 笔\n";
        let (sys_p, user_p) = build_structured_prompt(
            &ctx,
            &PlaybookKind::TrendBreakout.definition(),
            &RiskConfig::default(),
            9_500.0,
            5.0,
            "空仓",
            Some(feedback),
        );
        assert!(sys_p.contains("本地模拟盘实战复盘数据"));
        assert!(user_p.contains("当前连亏 3 笔"));
    }
}
