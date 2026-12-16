//! Local SQLite Paper Trading engine with order matching, position/PnL tracking,
//! equity curve recording, and sentinel signal audit storage.

use crate::exchange::{normalize_pair, ExchangeKind, OrderBook, OrderSide, OrderType};
use crate::risk::{
    check_circuit_breaker, estimate_liquidation_price, evaluate_order, AccountRiskState,
    PositionSide, RiskCheckInput, RiskConfig, RiskDecision,
};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

const DEFAULT_INITIAL_CAPITAL: f64 = 10_000.0;
const DEFAULT_MAKER_FEE_BPS: f64 = 2.0;
const DEFAULT_TAKER_FEE_BPS: f64 = 5.0;
const DEFAULT_SLIPPAGE_BPS: f64 = 3.0;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PaperAccount {
    pub initial_capital: f64,
    pub cash_balance: f64,
    pub peak_equity: f64,
    pub day_start_equity: f64,
    pub day_key: String,
    pub maker_fee_bps: f64,
    pub taker_fee_bps: f64,
    pub slippage_bps: f64,
    pub circuit_breaker_tripped: bool,
    pub breaker_reason: Option<String>,
    pub updated_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AccountSummary {
    pub account: PaperAccount,
    pub margin_in_use: f64,
    pub unrealized_pnl: f64,
    pub realized_pnl_total: f64,
    pub equity: f64,
    pub total_return_pct: f64,
    pub drawdown_pct: f64,
    pub daily_loss_pct: f64,
    pub gross_exposure_notional: f64,
    pub open_position_count: usize,
    pub open_order_count: usize,
    pub total_trades: usize,
    pub win_rate_pct: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PaperPosition {
    pub id: i64,
    pub symbol: String,
    pub side: PositionSide,
    pub quantity: f64,
    pub entry_price: f64,
    pub leverage: f64,
    pub margin_used: f64,
    pub stop_loss: Option<f64>,
    pub take_profit: Option<f64>,
    pub liquidation_price: f64,
    pub realized_pnl: f64,
    pub opened_ms: i64,
    pub updated_ms: i64,
}

impl PaperPosition {
    pub fn unrealized_pnl(&self, mark_price: f64) -> f64 {
        if !mark_price.is_finite() || mark_price <= 0.0 {
            return 0.0;
        }
        match self.side {
            PositionSide::Long => (mark_price - self.entry_price) * self.quantity,
            PositionSide::Short => (self.entry_price - mark_price) * self.quantity,
        }
    }

    pub fn roe_pct(&self, mark_price: f64) -> f64 {
        if self.margin_used <= 0.0 {
            return 0.0;
        }
        (self.unrealized_pnl(mark_price) / self.margin_used) * 100.0
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PaperOrder {
    pub id: i64,
    pub client_order_id: String,
    pub symbol: String,
    pub exchange: ExchangeKind,
    pub side: OrderSide,
    pub position_side: PositionSide,
    pub order_type: OrderType,
    pub quantity: f64,
    pub limit_price: Option<f64>,
    pub stop_loss: Option<f64>,
    pub take_profit: Option<f64>,
    pub leverage: f64,
    pub status: String,
    pub fill_price: Option<f64>,
    pub fee_usd: f64,
    pub slippage_bps: f64,
    pub source: String,
    pub note: String,
    pub created_ms: i64,
    pub filled_ms: Option<i64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PaperTrade {
    pub id: i64,
    pub order_id: Option<i64>,
    pub symbol: String,
    pub side: OrderSide,
    pub position_side: PositionSide,
    pub action: String,
    pub quantity: f64,
    pub price: f64,
    pub fee_usd: f64,
    pub realized_pnl: f64,
    pub leverage: f64,
    pub balance_after: f64,
    pub executed_ms: i64,
    pub note: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct EquityPoint {
    pub id: i64,
    pub timestamp_ms: i64,
    pub cash_balance: f64,
    pub unrealized_pnl: f64,
    pub equity: f64,
    pub peak_equity: f64,
    pub drawdown_pct: f64,
    pub open_positions: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SignalRecord {
    pub id: i64,
    pub timestamp_ms: i64,
    pub symbol: String,
    pub exchange: String,
    pub timeframe: String,
    pub action: String,
    pub confidence: f64,
    pub entry_price: f64,
    pub stop_loss: Option<f64>,
    pub take_profit: Option<f64>,
    pub leverage: f64,
    pub playbook: String,
    pub ai_provider: String,
    pub rationale: String,
    pub risk_approved: bool,
    pub risk_notes: String,
    pub execution_status: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PaperOrderRequest {
    pub symbol: String,
    pub exchange: ExchangeKind,
    pub position_side: PositionSide,
    pub order_type: OrderType,
    /// Optional quantity. If `None`, sized automatically via `RiskConfig`.
    pub quantity: Option<f64>,
    pub limit_price: Option<f64>,
    pub stop_loss: Option<f64>,
    pub take_profit: Option<f64>,
    pub leverage: f64,
    pub source: String,
    pub note: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OrderExecutionResult {
    pub order: PaperOrder,
    pub risk: RiskDecision,
    pub trade: Option<PaperTrade>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum TickEvent {
    LimitOrderFilled {
        order_id: i64,
        symbol: String,
        price: f64,
        quantity: f64,
    },
    StopLossTriggered {
        symbol: String,
        side: PositionSide,
        price: f64,
        realized_pnl: f64,
    },
    TakeProfitTriggered {
        symbol: String,
        side: PositionSide,
        price: f64,
        realized_pnl: f64,
    },
    PositionLiquidated {
        symbol: String,
        side: PositionSide,
        price: f64,
        realized_pnl: f64,
    },
    CircuitBreakerTripped {
        reason: String,
    },
}

/// Aggregated paper trading performance and trade-review digest fed back into AI
/// technical analysis, Critic debate, strategy evolution, and the 24/7 AI sentinel.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PaperLearningDigest {
    pub focus_symbol: Option<String>,
    pub closed_trades: usize,
    pub win_rate_pct: f64,
    pub profit_factor: Option<f64>,
    pub net_realized_pnl: f64,
    pub avg_win_usd: f64,
    pub avg_loss_usd: f64,
    pub consecutive_losses: usize,
    pub drawdown_pct: f64,
    pub long_closed: usize,
    pub long_win_rate_pct: f64,
    pub long_pnl: f64,
    pub short_closed: usize,
    pub short_win_rate_pct: f64,
    pub short_pnl: f64,
    pub stop_loss_count: usize,
    pub take_profit_count: usize,
    pub liquidation_count: usize,
    pub manual_close_count: usize,
    pub symbol_closed: usize,
    pub symbol_win_rate_pct: f64,
    pub symbol_pnl: f64,
    pub open_position_lines: Vec<String>,
    pub recent_closed_lines: Vec<String>,
    pub recent_signal_total: usize,
    pub recent_signal_blocked: usize,
    pub lessons: Vec<String>,
}

impl PaperLearningDigest {
    pub fn has_data(&self) -> bool {
        self.closed_trades > 0
            || !self.open_position_lines.is_empty()
            || self.recent_signal_total > 0
    }

    /// Short single-line status badge for UI visibility.
    pub fn compact_badge(&self) -> String {
        if !self.has_data() {
            return "AI 复盘闭环已就绪（产生首笔模拟成交后自动反哺技术分析）".into();
        }
        let pf = self
            .profit_factor
            .map(|v| format!(" · 盈亏比 {v:.2}"))
            .unwrap_or_default();
        format!(
            "已同步给 AI：{} 笔闭环 · 胜率 {:.1}%{pf} · 净盈亏 {:+.2} USDT（行情分析 / 自养校准 / 机器人共享）",
            self.closed_trades, self.win_rate_pct, self.net_realized_pnl
        )
    }

    /// Structured fact lines appended directly into K-line AI analysis (`local_facts`).
    pub fn to_fact_lines(&self) -> Vec<String> {
        if !self.has_data() {
            return Vec::new();
        }
        let mut lines = Vec::new();
        if self.closed_trades > 0 {
            let pf_str = self
                .profit_factor
                .map(|v| format!("{v:.2}"))
                .unwrap_or_else(|| "∞".into());
            lines.push(format!(
                "模拟实战复盘(全账户 {} 笔已平仓): 胜率 {:.1}% · ProfitFactor {} · 净盈亏 {:+.2} USDT · 均盈 +{:.2} / 均亏 -{:.2} · 当前连亏 {} 笔 · 回撤 {:.2}%",
                self.closed_trades,
                self.win_rate_pct,
                pf_str,
                self.net_realized_pnl,
                self.avg_win_usd,
                self.avg_loss_usd,
                self.consecutive_losses,
                self.drawdown_pct
            ));
            lines.push(format!(
                "模拟多空方向归因: 做多 {} 笔(胜率 {:.1}%, 盈亏 {:+.2}) | 做空 {} 笔(胜率 {:.1}%, 盈亏 {:+.2}) | 出场分布 止损 {} / 止盈 {} / 强平 {} / 手动 {}",
                self.long_closed,
                self.long_win_rate_pct,
                self.long_pnl,
                self.short_closed,
                self.short_win_rate_pct,
                self.short_pnl,
                self.stop_loss_count,
                self.take_profit_count,
                self.liquidation_count,
                self.manual_close_count
            ));
        }
        if let Some(ref sym) = self.focus_symbol {
            if self.symbol_closed > 0 {
                lines.push(format!(
                    "当前标的 {sym} 模拟战绩: {} 笔已平仓 · 胜率 {:.1}% · 累计盈亏 {:+.2} USDT",
                    self.symbol_closed, self.symbol_win_rate_pct, self.symbol_pnl
                ));
            }
        }
        if !self.open_position_lines.is_empty() {
            lines.push(format!(
                "当前模拟活跃持仓: {}",
                self.open_position_lines.join("；")
            ));
        }
        if !self.lessons.is_empty() {
            lines.push(format!("模拟盘诊断警示: {}", self.lessons.join("；")));
        }
        if !self.recent_closed_lines.is_empty() {
            lines.push(format!(
                "最近模拟平仓样本: {}",
                self.recent_closed_lines.join(" | ")
            ));
        }
        lines
    }

    /// Multi-line prompt section for AI strategy evolution (`dossier`) and 24/7 AI Sentinel.
    pub fn to_prompt_block(&self) -> String {
        let lines = self.to_fact_lines();
        if lines.is_empty() {
            return String::new();
        }
        let mut out = String::from(
            "\n【本地模拟盘实战复盘数据（请吸收以下真实成交盈亏教训以提升技术分析与风控精度）】\n",
        );
        for l in lines {
            out.push_str("- ");
            out.push_str(&l);
            out.push('\n');
        }
        if self.recent_signal_total > 0 {
            out.push_str(&format!(
                "- 近期机器人信号审计: 共 {} 条，风控拦截 {} 条\n",
                self.recent_signal_total, self.recent_signal_blocked
            ));
        }
        out
    }
}

pub struct PaperEngine {
    conn: Connection,
}

fn utc_day_key(ts_ms: i64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ts_ms)
        .unwrap_or_else(Utc::now)
        .format("%Y-%m-%d")
        .to_string()
}

impl PaperEngine {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("创建模拟盘数据目录失败: {e}"))?;
        }
        let conn = Connection::open(path).map_err(|e| format!("打开 SQLite 数据库失败: {e}"))?;
        let engine = Self { conn };
        engine.init_schema(DEFAULT_INITIAL_CAPITAL)?;
        Ok(engine)
    }

    pub fn open_in_memory(initial_capital: f64) -> Result<Self, String> {
        let conn = Connection::open_in_memory()
            .map_err(|e| format!("创建内存 SQLite 数据库失败: {e}"))?;
        let engine = Self { conn };
        engine.init_schema(initial_capital.max(100.0))?;
        Ok(engine)
    }

    fn init_schema(&self, initial_capital: f64) -> Result<(), String> {
        self.conn
            .execute_batch(
                "
                PRAGMA journal_mode = WAL;
                PRAGMA foreign_keys = ON;
                PRAGMA busy_timeout = 5000;

                CREATE TABLE IF NOT EXISTS paper_account (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    initial_capital REAL NOT NULL,
                    cash_balance REAL NOT NULL,
                    peak_equity REAL NOT NULL,
                    day_start_equity REAL NOT NULL,
                    day_key TEXT NOT NULL,
                    maker_fee_bps REAL NOT NULL,
                    taker_fee_bps REAL NOT NULL,
                    slippage_bps REAL NOT NULL,
                    circuit_breaker_tripped INTEGER NOT NULL DEFAULT 0,
                    breaker_reason TEXT,
                    updated_ms INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS paper_positions (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    symbol TEXT NOT NULL,
                    side TEXT NOT NULL,
                    quantity REAL NOT NULL,
                    entry_price REAL NOT NULL,
                    leverage REAL NOT NULL,
                    margin_used REAL NOT NULL,
                    stop_loss REAL,
                    take_profit REAL,
                    liquidation_price REAL NOT NULL,
                    realized_pnl REAL NOT NULL DEFAULT 0.0,
                    opened_ms INTEGER NOT NULL,
                    updated_ms INTEGER NOT NULL,
                    UNIQUE(symbol, side)
                );

                CREATE TABLE IF NOT EXISTS paper_orders (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    client_order_id TEXT NOT NULL,
                    symbol TEXT NOT NULL,
                    exchange TEXT NOT NULL,
                    side TEXT NOT NULL,
                    position_side TEXT NOT NULL,
                    order_type TEXT NOT NULL,
                    quantity REAL NOT NULL,
                    limit_price REAL,
                    stop_loss REAL,
                    take_profit REAL,
                    leverage REAL NOT NULL,
                    status TEXT NOT NULL,
                    fill_price REAL,
                    fee_usd REAL NOT NULL DEFAULT 0.0,
                    slippage_bps REAL NOT NULL DEFAULT 0.0,
                    source TEXT NOT NULL,
                    note TEXT NOT NULL DEFAULT '',
                    created_ms INTEGER NOT NULL,
                    filled_ms INTEGER
                );

                CREATE TABLE IF NOT EXISTS paper_trades (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    order_id INTEGER,
                    symbol TEXT NOT NULL,
                    side TEXT NOT NULL,
                    position_side TEXT NOT NULL,
                    action TEXT NOT NULL,
                    quantity REAL NOT NULL,
                    price REAL NOT NULL,
                    fee_usd REAL NOT NULL,
                    realized_pnl REAL NOT NULL,
                    leverage REAL NOT NULL,
                    balance_after REAL NOT NULL,
                    executed_ms INTEGER NOT NULL,
                    note TEXT NOT NULL DEFAULT ''
                );

                CREATE TABLE IF NOT EXISTS paper_equity_curve (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    timestamp_ms INTEGER NOT NULL,
                    cash_balance REAL NOT NULL,
                    unrealized_pnl REAL NOT NULL,
                    equity REAL NOT NULL,
                    peak_equity REAL NOT NULL,
                    drawdown_pct REAL NOT NULL,
                    open_positions INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS sentinel_signals (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    timestamp_ms INTEGER NOT NULL,
                    symbol TEXT NOT NULL,
                    exchange TEXT NOT NULL,
                    timeframe TEXT NOT NULL,
                    action TEXT NOT NULL,
                    confidence REAL NOT NULL,
                    entry_price REAL NOT NULL,
                    stop_loss REAL,
                    take_profit REAL,
                    leverage REAL NOT NULL,
                    playbook TEXT NOT NULL,
                    ai_provider TEXT NOT NULL,
                    rationale TEXT NOT NULL,
                    risk_approved INTEGER NOT NULL,
                    risk_notes TEXT NOT NULL,
                    execution_status TEXT NOT NULL
                );

                CREATE TABLE IF NOT EXISTS paper_risk_config (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    config_json TEXT NOT NULL,
                    updated_ms INTEGER NOT NULL
                );

                CREATE TABLE IF NOT EXISTS paper_kv_meta (
                    key TEXT PRIMARY KEY,
                    value_json TEXT NOT NULL,
                    updated_ms INTEGER NOT NULL
                );

                CREATE INDEX IF NOT EXISTS idx_orders_status ON paper_orders(status, symbol);
                CREATE INDEX IF NOT EXISTS idx_trades_time ON paper_trades(executed_ms DESC);
                CREATE INDEX IF NOT EXISTS idx_curve_time ON paper_equity_curve(timestamp_ms DESC);
                CREATE INDEX IF NOT EXISTS idx_signals_time ON sentinel_signals(timestamp_ms DESC);
                ",
            )
            .map_err(|e| format!("初始化 SQLite 表结构失败: {e}"))?;

        let exists: Option<i64> = self
            .conn
            .query_row("SELECT id FROM paper_account WHERE id = 1", [], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        if exists.is_none() {
            let now = Utc::now().timestamp_millis();
            self.conn
                .execute(
                    "INSERT INTO paper_account (
                        id, initial_capital, cash_balance, peak_equity, day_start_equity, day_key,
                        maker_fee_bps, taker_fee_bps, slippage_bps, circuit_breaker_tripped, breaker_reason, updated_ms
                    ) VALUES (1, ?1, ?1, ?1, ?1, ?2, ?3, ?4, ?5, 0, NULL, ?6)",
                    params![
                        initial_capital,
                        utc_day_key(now),
                        DEFAULT_MAKER_FEE_BPS,
                        DEFAULT_TAKER_FEE_BPS,
                        DEFAULT_SLIPPAGE_BPS,
                        now
                    ],
                )
                .map_err(|e| format!("初始化模拟盘账户失败: {e}"))?;
            self.record_equity_point(now, initial_capital, 0.0, initial_capital, initial_capital, 0)?;
        }
        Ok(())
    }

    pub fn load_risk_config(&self) -> RiskConfig {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT config_json FROM paper_risk_config WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        json.and_then(|s| serde_json::from_str::<RiskConfig>(&s).ok())
            .map(|c| c.sanitized())
            .unwrap_or_default()
    }

    pub fn save_risk_config(&self, cfg: &RiskConfig) -> Result<(), String> {
        let clean = cfg.sanitized();
        let json = serde_json::to_string(&clean).map_err(|e| e.to_string())?;
        let now = Utc::now().timestamp_millis();
        self.conn
            .execute(
                "INSERT INTO paper_risk_config (id, config_json, updated_ms) VALUES (1, ?1, ?2)
                 ON CONFLICT(id) DO UPDATE SET config_json = excluded.config_json, updated_ms = excluded.updated_ms",
                params![json, now],
            )
            .map_err(|e| format!("保存风控配置失败: {e}"))?;
        Ok(())
    }

    pub fn load_kv<T: serde::de::DeserializeOwned>(&self, key: &str) -> Option<T> {
        let json: Option<String> = self
            .conn
            .query_row(
                "SELECT value_json FROM paper_kv_meta WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();
        json.and_then(|s| serde_json::from_str::<T>(&s).ok())
    }

    pub fn save_kv<T: Serialize>(&self, key: &str, value: &T) -> Result<(), String> {
        let json = serde_json::to_string(value).map_err(|e| e.to_string())?;
        let now = Utc::now().timestamp_millis();
        self.conn
            .execute(
                "INSERT INTO paper_kv_meta (key, value_json, updated_ms) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json, updated_ms = excluded.updated_ms",
                params![key, json, now],
            )
            .map_err(|e| format!("保存配置 {key} 失败: {e}"))?;
        Ok(())
    }

    pub fn account(&self) -> Result<PaperAccount, String> {
        self.conn
            .query_row(
                "SELECT initial_capital, cash_balance, peak_equity, day_start_equity, day_key,
                        maker_fee_bps, taker_fee_bps, slippage_bps, circuit_breaker_tripped, breaker_reason, updated_ms
                 FROM paper_account WHERE id = 1",
                [],
                |r| {
                    Ok(PaperAccount {
                        initial_capital: r.get(0)?,
                        cash_balance: r.get(1)?,
                        peak_equity: r.get(2)?,
                        day_start_equity: r.get(3)?,
                        day_key: r.get(4)?,
                        maker_fee_bps: r.get(5)?,
                        taker_fee_bps: r.get(6)?,
                        slippage_bps: r.get(7)?,
                        circuit_breaker_tripped: r.get::<_, i64>(8)? != 0,
                        breaker_reason: r.get(9)?,
                        updated_ms: r.get(10)?,
                    })
                },
            )
            .map_err(|e| format!("读取模拟盘账户失败: {e}"))
    }

    pub fn reset_account(&self, initial_capital: f64) -> Result<(), String> {
        let cap = initial_capital.clamp(100.0, 100_000_000.0);
        let now = Utc::now().timestamp_millis();
        self.conn
            .execute_batch(
                "DELETE FROM paper_positions;
                 DELETE FROM paper_orders;
                 DELETE FROM paper_trades;
                 DELETE FROM paper_equity_curve;",
            )
            .map_err(|e| format!("清空模拟盘数据失败: {e}"))?;
        self.conn
            .execute(
                "UPDATE paper_account SET
                    initial_capital = ?1, cash_balance = ?1, peak_equity = ?1, day_start_equity = ?1,
                    day_key = ?2, circuit_breaker_tripped = 0, breaker_reason = NULL, updated_ms = ?3
                 WHERE id = 1",
                params![cap, utc_day_key(now), now],
            )
            .map_err(|e| format!("重置模拟盘账户失败: {e}"))?;
        self.record_equity_point(now, cap, 0.0, cap, cap, 0)?;
        Ok(())
    }

    pub fn reset_circuit_breaker(&self) -> Result<(), String> {
        let now = Utc::now().timestamp_millis();
        let positions = self.open_positions()?;
        let acct = self.account()?;
        let margin: f64 = positions.iter().map(|p| p.margin_used).sum();
        let new_anchor = (acct.cash_balance + margin).max(1.0);
        self.conn
            .execute(
                "UPDATE paper_account SET
                    circuit_breaker_tripped = 0, breaker_reason = NULL,
                    peak_equity = ?1, day_start_equity = ?1, day_key = ?2, updated_ms = ?3
                 WHERE id = 1",
                params![new_anchor, utc_day_key(now), now],
            )
            .map_err(|e| format!("解除熔断失败: {e}"))?;
        Ok(())
    }

    pub fn open_positions(&self) -> Result<Vec<PaperPosition>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, symbol, side, quantity, entry_price, leverage, margin_used,
                        stop_loss, take_profit, liquidation_price, realized_pnl, opened_ms, updated_ms
                 FROM paper_positions WHERE quantity > 1e-12 ORDER BY updated_ms DESC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                let side_str: String = r.get(2)?;
                Ok(PaperPosition {
                    id: r.get(0)?,
                    symbol: r.get(1)?,
                    side: PositionSide::parse(&side_str).unwrap_or(PositionSide::Long),
                    quantity: r.get(3)?,
                    entry_price: r.get(4)?,
                    leverage: r.get(5)?,
                    margin_used: r.get(6)?,
                    stop_loss: r.get(7)?,
                    take_profit: r.get(8)?,
                    liquidation_price: r.get(9)?,
                    realized_pnl: r.get(10)?,
                    opened_ms: r.get(11)?,
                    updated_ms: r.get(12)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn position(&self, symbol: &str, side: PositionSide) -> Result<Option<PaperPosition>, String> {
        let base = normalize_pair(symbol).0;
        self.conn
            .query_row(
                "SELECT id, symbol, side, quantity, entry_price, leverage, margin_used,
                        stop_loss, take_profit, liquidation_price, realized_pnl, opened_ms, updated_ms
                 FROM paper_positions WHERE symbol = ?1 AND side = ?2",
                params![base, side.as_str()],
                |r| {
                    let side_str: String = r.get(2)?;
                    Ok(PaperPosition {
                        id: r.get(0)?,
                        symbol: r.get(1)?,
                        side: PositionSide::parse(&side_str).unwrap_or(PositionSide::Long),
                        quantity: r.get(3)?,
                        entry_price: r.get(4)?,
                        leverage: r.get(5)?,
                        margin_used: r.get(6)?,
                        stop_loss: r.get(7)?,
                        take_profit: r.get(8)?,
                        liquidation_price: r.get(9)?,
                        realized_pnl: r.get(10)?,
                        opened_ms: r.get(11)?,
                        updated_ms: r.get(12)?,
                    })
                },
            )
            .optional()
            .map_err(|e| e.to_string())
    }

    pub fn open_orders(&self) -> Result<Vec<PaperOrder>, String> {
        self.query_orders("WHERE status = 'OPEN' ORDER BY created_ms DESC", 200)
    }

    pub fn recent_orders(&self, limit: usize) -> Result<Vec<PaperOrder>, String> {
        self.query_orders("ORDER BY created_ms DESC", limit)
    }

    fn query_orders(&self, clause: &str, limit: usize) -> Result<Vec<PaperOrder>, String> {
        let sql = format!(
            "SELECT id, client_order_id, symbol, exchange, side, position_side, order_type,
                    quantity, limit_price, stop_loss, take_profit, leverage, status, fill_price,
                    fee_usd, slippage_bps, source, note, created_ms, filled_ms
             FROM paper_orders {clause} LIMIT ?1"
        );
        let mut stmt = self.conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit as i64], |r| {
                let ex_str: String = r.get(3)?;
                let side_str: String = r.get(4)?;
                let pside_str: String = r.get(5)?;
                let otype_str: String = r.get(6)?;
                Ok(PaperOrder {
                    id: r.get(0)?,
                    client_order_id: r.get(1)?,
                    symbol: r.get(2)?,
                    exchange: ExchangeKind::parse(&ex_str).unwrap_or(ExchangeKind::Binance),
                    side: if side_str.eq_ignore_ascii_case("SELL") {
                        OrderSide::Sell
                    } else {
                        OrderSide::Buy
                    },
                    position_side: PositionSide::parse(&pside_str).unwrap_or(PositionSide::Long),
                    order_type: if otype_str.eq_ignore_ascii_case("LIMIT") {
                        OrderType::Limit
                    } else {
                        OrderType::Market
                    },
                    quantity: r.get(7)?,
                    limit_price: r.get(8)?,
                    stop_loss: r.get(9)?,
                    take_profit: r.get(10)?,
                    leverage: r.get(11)?,
                    status: r.get(12)?,
                    fill_price: r.get(13)?,
                    fee_usd: r.get(14)?,
                    slippage_bps: r.get(15)?,
                    source: r.get(16)?,
                    note: r.get(17)?,
                    created_ms: r.get(18)?,
                    filled_ms: r.get(19)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn recent_trades(&self, limit: usize) -> Result<Vec<PaperTrade>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, order_id, symbol, side, position_side, action, quantity, price,
                        fee_usd, realized_pnl, leverage, balance_after, executed_ms, note
                 FROM paper_trades ORDER BY executed_ms DESC, id DESC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit as i64], |r| {
                let side_str: String = r.get(3)?;
                let pside_str: String = r.get(4)?;
                Ok(PaperTrade {
                    id: r.get(0)?,
                    order_id: r.get(1)?,
                    symbol: r.get(2)?,
                    side: if side_str.eq_ignore_ascii_case("SELL") {
                        OrderSide::Sell
                    } else {
                        OrderSide::Buy
                    },
                    position_side: PositionSide::parse(&pside_str).unwrap_or(PositionSide::Long),
                    action: r.get(5)?,
                    quantity: r.get(6)?,
                    price: r.get(7)?,
                    fee_usd: r.get(8)?,
                    realized_pnl: r.get(9)?,
                    leverage: r.get(10)?,
                    balance_after: r.get(11)?,
                    executed_ms: r.get(12)?,
                    note: r.get(13)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn equity_curve(&self, limit: usize) -> Result<Vec<EquityPoint>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, timestamp_ms, cash_balance, unrealized_pnl, equity, peak_equity, drawdown_pct, open_positions
                 FROM paper_equity_curve ORDER BY id DESC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit as i64], |r| {
                Ok(EquityPoint {
                    id: r.get(0)?,
                    timestamp_ms: r.get(1)?,
                    cash_balance: r.get(2)?,
                    unrealized_pnl: r.get(3)?,
                    equity: r.get(4)?,
                    peak_equity: r.get(5)?,
                    drawdown_pct: r.get(6)?,
                    open_positions: r.get::<_, i64>(7)? as usize,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|e| e.to_string())?);
        }
        out.reverse();
        Ok(out)
    }

    pub fn save_signal(&self, rec: &SignalRecord) -> Result<i64, String> {
        self.conn
            .execute(
                "INSERT INTO sentinel_signals (
                    timestamp_ms, symbol, exchange, timeframe, action, confidence,
                    entry_price, stop_loss, take_profit, leverage, playbook, ai_provider,
                    rationale, risk_approved, risk_notes, execution_status
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                params![
                    rec.timestamp_ms,
                    normalize_pair(&rec.symbol).0,
                    rec.exchange,
                    rec.timeframe,
                    rec.action,
                    rec.confidence,
                    rec.entry_price,
                    rec.stop_loss,
                    rec.take_profit,
                    rec.leverage,
                    rec.playbook,
                    rec.ai_provider,
                    rec.rationale,
                    if rec.risk_approved { 1 } else { 0 },
                    rec.risk_notes,
                    rec.execution_status,
                ],
            )
            .map_err(|e| format!("保存哨兵信号失败: {e}"))?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn recent_signals(&self, limit: usize) -> Result<Vec<SignalRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, timestamp_ms, symbol, exchange, timeframe, action, confidence,
                        entry_price, stop_loss, take_profit, leverage, playbook, ai_provider,
                        rationale, risk_approved, risk_notes, execution_status
                 FROM sentinel_signals ORDER BY timestamp_ms DESC, id DESC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit as i64], |r| {
                Ok(SignalRecord {
                    id: r.get(0)?,
                    timestamp_ms: r.get(1)?,
                    symbol: r.get(2)?,
                    exchange: r.get(3)?,
                    timeframe: r.get(4)?,
                    action: r.get(5)?,
                    confidence: r.get(6)?,
                    entry_price: r.get(7)?,
                    stop_loss: r.get(8)?,
                    take_profit: r.get(9)?,
                    leverage: r.get(10)?,
                    playbook: r.get(11)?,
                    ai_provider: r.get(12)?,
                    rationale: r.get(13)?,
                    risk_approved: r.get::<_, i64>(14)? != 0,
                    risk_notes: r.get(15)?,
                    execution_status: r.get(16)?,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }

    pub fn account_summary(&self, mark_prices: &HashMap<String, f64>) -> Result<AccountSummary, String> {
        let acct = self.account()?;
        let positions = self.open_positions()?;
        let open_orders = self.open_orders()?;
        let margin_in_use: f64 = positions.iter().map(|p| p.margin_used).sum();
        let unrealized_pnl: f64 = positions
            .iter()
            .map(|p| {
                let mark = mark_prices
                    .get(&p.symbol)
                    .copied()
                    .unwrap_or(p.entry_price);
                p.unrealized_pnl(mark)
            })
            .sum();
        let gross_exposure_notional: f64 = positions
            .iter()
            .map(|p| {
                let mark = mark_prices
                    .get(&p.symbol)
                    .copied()
                    .unwrap_or(p.entry_price);
                p.quantity * mark
            })
            .sum();
        let equity = acct.cash_balance + margin_in_use + unrealized_pnl;
        let peak = acct.peak_equity.max(equity);
        let drawdown_pct = if peak > 0.0 {
            (((peak - equity) / peak) * 100.0).max(0.0)
        } else {
            0.0
        };
        let daily_loss_pct = if acct.day_start_equity > 0.0 {
            (((acct.day_start_equity - equity) / acct.day_start_equity) * 100.0).max(0.0)
        } else {
            0.0
        };
        let total_return_pct = if acct.initial_capital > 0.0 {
            ((equity - acct.initial_capital) / acct.initial_capital) * 100.0
        } else {
            0.0
        };

        let (realized_pnl_total, total_trades, closed_count, win_count): (f64, i64, i64, i64) = self
            .conn
            .query_row(
                "SELECT
                    COALESCE(SUM(realized_pnl), 0.0),
                    COUNT(*),
                    COALESCE(SUM(CASE WHEN action != 'OPEN' THEN 1 ELSE 0 END), 0),
                    COALESCE(SUM(CASE WHEN action != 'OPEN' AND realized_pnl > 0 THEN 1 ELSE 0 END), 0)
                 FROM paper_trades",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .map_err(|e| e.to_string())?;
        let win_rate_pct = if closed_count > 0 {
            (win_count as f64 / closed_count as f64) * 100.0
        } else {
            0.0
        };

        let clean = |v: f64| if !v.is_finite() || v.abs() < 1e-9 { 0.0 } else { v };
        Ok(AccountSummary {
            account: acct,
            margin_in_use: clean(margin_in_use),
            unrealized_pnl: clean(unrealized_pnl),
            realized_pnl_total: clean(realized_pnl_total),
            equity: clean(equity),
            total_return_pct: clean(total_return_pct),
            drawdown_pct: clean(drawdown_pct),
            daily_loss_pct: clean(daily_loss_pct),
            gross_exposure_notional: clean(gross_exposure_notional),
            open_position_count: positions.len(),
            open_order_count: open_orders.len(),
            total_trades: total_trades as usize,
            win_rate_pct: clean(win_rate_pct),
        })
    }

    pub fn build_risk_state(&self, mark_prices: &HashMap<String, f64>) -> Result<AccountRiskState, String> {
        let sum = self.account_summary(mark_prices)?;
        Ok(AccountRiskState {
            equity: sum.equity,
            available_cash: sum.account.cash_balance,
            peak_equity: sum.account.peak_equity.max(sum.equity),
            day_start_equity: sum.account.day_start_equity,
            current_exposure_notional: sum.gross_exposure_notional,
            circuit_breaker_tripped: sum.account.circuit_breaker_tripped,
            breaker_reason: sum.account.breaker_reason,
        })
    }

    /// Cancels a resting OPEN limit order.
    pub fn cancel_order(&self, order_id: i64) -> Result<bool, String> {
        let changed = self
            .conn
            .execute(
                "UPDATE paper_orders SET status = 'CANCELED' WHERE id = ?1 AND status = 'OPEN'",
                params![order_id],
            )
            .map_err(|e| format!("撤单失败: {e}"))?;
        Ok(changed > 0)
    }

    /// Submits an opening paper order (Market or Limit), validating through `RiskEngine`.
    pub fn submit_open_order(
        &self,
        req: &PaperOrderRequest,
        mark_price: f64,
        book: Option<&OrderBook>,
        risk_cfg: &RiskConfig,
    ) -> Result<OrderExecutionResult, String> {
        let symbol = normalize_pair(&req.symbol).0;
        let mut prices = HashMap::new();
        prices.insert(symbol.clone(), mark_price);
        let risk_state = self.build_risk_state(&prices)?;

        let ref_price = match req.order_type {
            OrderType::Market => mark_price,
            OrderType::Limit => req.limit_price.unwrap_or(mark_price),
        };
        let check = RiskCheckInput {
            symbol: symbol.clone(),
            side: req.position_side,
            entry_price: ref_price,
            stop_loss: req.stop_loss,
            take_profit: req.take_profit,
            leverage: req.leverage,
            requested_qty: req.quantity,
            reduce_only: false,
        };
        let decision = evaluate_order(&check, &risk_state, risk_cfg);
        let order_side = match req.position_side {
            PositionSide::Long => OrderSide::Buy,
            PositionSide::Short => OrderSide::Sell,
        };
        let now = Utc::now().timestamp_millis();
        let cid = format!("paper-{}-{}", symbol.to_lowercase(), now);

        if !decision.approved {
            self.conn
                .execute(
                    "INSERT INTO paper_orders (
                        client_order_id, symbol, exchange, side, position_side, order_type,
                        quantity, limit_price, stop_loss, take_profit, leverage, status,
                        fill_price, fee_usd, slippage_bps, source, note, created_ms, filled_ms
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'REJECTED', NULL, 0.0, 0.0, ?12, ?13, ?14, NULL)",
                    params![
                        cid,
                        symbol,
                        req.exchange.as_str(),
                        order_side.as_upper(),
                        req.position_side.as_str(),
                        match req.order_type {
                            OrderType::Market => "MARKET",
                            OrderType::Limit => "LIMIT",
                        },
                        req.quantity.unwrap_or(0.0),
                        req.limit_price,
                        req.stop_loss,
                        req.take_profit,
                        req.leverage,
                        req.source,
                        decision.reasons.join("；"),
                        now
                    ],
                )
                .map_err(|e| e.to_string())?;
            let id = self.conn.last_insert_rowid();
            let order = self
                .recent_orders(20)?
                .into_iter()
                .find(|o| o.id == id)
                .ok_or_else(|| "无法读取被风控拒绝的订单".to_owned())?;
            return Ok(OrderExecutionResult {
                order,
                risk: decision,
                trade: None,
            });
        }

        let qty = decision.adjusted_qty;
        let acct = self.account()?;
        let fill_now = match req.order_type {
            OrderType::Market => true,
            OrderType::Limit => {
                let lim = req.limit_price.unwrap_or(mark_price);
                match order_side {
                    OrderSide::Buy => mark_price <= lim,
                    OrderSide::Sell => mark_price >= lim,
                }
            }
        };

        if !fill_now {
            self.conn
                .execute(
                    "INSERT INTO paper_orders (
                        client_order_id, symbol, exchange, side, position_side, order_type,
                        quantity, limit_price, stop_loss, take_profit, leverage, status,
                        fill_price, fee_usd, slippage_bps, source, note, created_ms, filled_ms
                    ) VALUES (?1, ?2, ?3, ?4, ?5, 'LIMIT', ?6, ?7, ?8, ?9, ?10, 'OPEN', NULL, 0.0, 0.0, ?11, ?12, ?13, NULL)",
                    params![
                        cid,
                        symbol,
                        req.exchange.as_str(),
                        order_side.as_upper(),
                        req.position_side.as_str(),
                        qty,
                        req.limit_price,
                        req.stop_loss,
                        req.take_profit,
                        req.leverage,
                        req.source,
                        req.note,
                        now
                    ],
                )
                .map_err(|e| format!("挂单写入失败: {e}"))?;
            let id = self.conn.last_insert_rowid();
            let order = self
                .recent_orders(20)?
                .into_iter()
                .find(|o| o.id == id)
                .ok_or_else(|| "无法读取挂单".to_owned())?;
            return Ok(OrderExecutionResult {
                order,
                risk: decision,
                trade: None,
            });
        }

        // Compute realistic execution price & slippage.
        let (fill_price, slip_bps, fee_bps) = match req.order_type {
            OrderType::Market => {
                if let Some((vwap, slip)) = book.and_then(|b| b.estimate_vwap_fill(order_side, qty))
                {
                    (vwap, slip, acct.taker_fee_bps)
                } else {
                    let mult = match order_side {
                        OrderSide::Buy => 1.0 + acct.slippage_bps / 10_000.0,
                        OrderSide::Sell => 1.0 - acct.slippage_bps / 10_000.0,
                    };
                    (mark_price * mult, acct.slippage_bps, acct.taker_fee_bps)
                }
            }
            OrderType::Limit => (req.limit_price.unwrap_or(mark_price), 0.0, acct.maker_fee_bps),
        };

        let (order_id, trade) = self.execute_open_fill(
            &cid,
            &symbol,
            req.exchange,
            order_side,
            req.position_side,
            req.order_type,
            qty,
            req.limit_price,
            fill_price,
            slip_bps,
            fee_bps,
            req.leverage,
            req.stop_loss,
            req.take_profit,
            &req.source,
            &req.note,
            risk_cfg,
            now,
        )?;
        let order = self
            .recent_orders(20)?
            .into_iter()
            .find(|o| o.id == order_id)
            .ok_or_else(|| "无法读取成交订单".to_owned())?;
        Ok(OrderExecutionResult {
            order,
            risk: decision,
            trade: Some(trade),
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn execute_open_fill(
        &self,
        cid: &str,
        symbol: &str,
        exchange: ExchangeKind,
        order_side: OrderSide,
        position_side: PositionSide,
        order_type: OrderType,
        qty: f64,
        limit_price: Option<f64>,
        fill_price: f64,
        slip_bps: f64,
        fee_bps: f64,
        leverage: f64,
        stop_loss: Option<f64>,
        take_profit: Option<f64>,
        source: &str,
        note: &str,
        risk_cfg: &RiskConfig,
        now: i64,
    ) -> Result<(i64, PaperTrade), String> {
        let acct = self.account()?;
        let notional = qty * fill_price;
        let margin_needed = notional / leverage.max(1.0);
        let fee_usd = notional * (fee_bps / 10_000.0);
        let total_deduct = margin_needed + fee_usd;
        if total_deduct > acct.cash_balance + 1e-6 {
            return Err(format!(
                "可用资金不足：需要保证金+手续费 ${total_deduct:.2}，当前可用 ${:.2}",
                acct.cash_balance
            ));
        }
        let new_cash = (acct.cash_balance - total_deduct).max(0.0);

        self.conn
            .execute(
                "UPDATE paper_account SET cash_balance = ?1, updated_ms = ?2 WHERE id = 1",
                params![new_cash, now],
            )
            .map_err(|e| e.to_string())?;

        // Insert or average into existing position on same (symbol, side).
        if let Some(existing) = self.position(symbol, position_side)? {
            let new_qty = existing.quantity + qty;
            let avg_entry = (existing.entry_price * existing.quantity + fill_price * qty) / new_qty;
            let new_margin = existing.margin_used + margin_needed;
            let eff_lev = (new_qty * avg_entry) / new_margin.max(1e-9);
            let new_liq = estimate_liquidation_price(
                position_side,
                avg_entry,
                eff_lev,
                risk_cfg.maintenance_margin_rate,
            );
            let sl = stop_loss.or(existing.stop_loss);
            let tp = take_profit.or(existing.take_profit);
            self.conn
                .execute(
                    "UPDATE paper_positions SET
                        quantity = ?1, entry_price = ?2, leverage = ?3, margin_used = ?4,
                        stop_loss = ?5, take_profit = ?6, liquidation_price = ?7, updated_ms = ?8
                     WHERE id = ?9",
                    params![new_qty, avg_entry, eff_lev, new_margin, sl, tp, new_liq, now, existing.id],
                )
                .map_err(|e| e.to_string())?;
        } else {
            let liq = estimate_liquidation_price(
                position_side,
                fill_price,
                leverage,
                risk_cfg.maintenance_margin_rate,
            );
            self.conn
                .execute(
                    "INSERT INTO paper_positions (
                        symbol, side, quantity, entry_price, leverage, margin_used,
                        stop_loss, take_profit, liquidation_price, realized_pnl, opened_ms, updated_ms
                    ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0.0, ?10, ?10)",
                    params![
                        symbol,
                        position_side.as_str(),
                        qty,
                        fill_price,
                        leverage,
                        margin_needed,
                        stop_loss,
                        take_profit,
                        liq,
                        now
                    ],
                )
                .map_err(|e| e.to_string())?;
        }

        self.conn
            .execute(
                "INSERT INTO paper_orders (
                    client_order_id, symbol, exchange, side, position_side, order_type,
                    quantity, limit_price, stop_loss, take_profit, leverage, status,
                    fill_price, fee_usd, slippage_bps, source, note, created_ms, filled_ms
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, 'FILLED', ?12, ?13, ?14, ?15, ?16, ?17, ?17)",
                params![
                    cid,
                    symbol,
                    exchange.as_str(),
                    order_side.as_upper(),
                    position_side.as_str(),
                    match order_type {
                        OrderType::Market => "MARKET",
                        OrderType::Limit => "LIMIT",
                    },
                    qty,
                    limit_price,
                    stop_loss,
                    take_profit,
                    leverage,
                    fill_price,
                    fee_usd,
                    slip_bps,
                    source,
                    note,
                    now
                ],
            )
            .map_err(|e| e.to_string())?;
        let order_id = self.conn.last_insert_rowid();

        self.conn
            .execute(
                "INSERT INTO paper_trades (
                    order_id, symbol, side, position_side, action, quantity, price,
                    fee_usd, realized_pnl, leverage, balance_after, executed_ms, note
                ) VALUES (?1, ?2, ?3, ?4, 'OPEN', ?5, ?6, ?7, 0.0, ?8, ?9, ?10, ?11)",
                params![
                    order_id,
                    symbol,
                    order_side.as_upper(),
                    position_side.as_str(),
                    qty,
                    fill_price,
                    fee_usd,
                    leverage,
                    new_cash,
                    now,
                    note
                ],
            )
            .map_err(|e| e.to_string())?;
        let trade_id = self.conn.last_insert_rowid();

        let mut prices = HashMap::new();
        prices.insert(symbol.to_owned(), fill_price);
        let _ = self.snapshot_equity(&prices, risk_cfg, now);

        Ok((
            order_id,
            PaperTrade {
                id: trade_id,
                order_id: Some(order_id),
                symbol: symbol.to_owned(),
                side: order_side,
                position_side,
                action: "OPEN".into(),
                quantity: qty,
                price: fill_price,
                fee_usd,
                realized_pnl: 0.0,
                leverage,
                balance_after: new_cash,
                executed_ms: now,
                note: note.to_owned(),
            },
        ))
    }

    /// Closes an open position (full or partial) at `exit_price`, returning margin + realized PnL - fee.
    #[allow(clippy::too_many_arguments)]
    pub fn close_position(
        &self,
        symbol: &str,
        side: PositionSide,
        close_qty: Option<f64>,
        exit_price: f64,
        action_label: &str,
        note: &str,
        risk_cfg: &RiskConfig,
    ) -> Result<PaperTrade, String> {
        let base = normalize_pair(symbol).0;
        let pos = self
            .position(&base, side)?
            .ok_or_else(|| format!("未找到 {base} {} 持仓", side.label()))?;
        if !exit_price.is_finite() || exit_price <= 0.0 {
            return Err("平仓价格无效".into());
        }
        let qty = close_qty
            .map(|q| q.clamp(0.0, pos.quantity))
            .unwrap_or(pos.quantity);
        if qty <= 1e-12 {
            return Err("平仓数量必须大于 0".into());
        }

        let acct = self.account()?;
        let now = Utc::now().timestamp_millis();
        let ratio = (qty / pos.quantity).clamp(0.0, 1.0);
        let margin_release = pos.margin_used * ratio;
        let gross_pnl = match side {
            PositionSide::Long => (exit_price - pos.entry_price) * qty,
            PositionSide::Short => (pos.entry_price - exit_price) * qty,
        };
        let fee_usd = qty * exit_price * (acct.taker_fee_bps / 10_000.0);
        let net_pnl = gross_pnl - fee_usd;
        // Isolated margin floor: cannot lose more than allocated margin.
        let payout = (margin_release + net_pnl).max(0.0);
        let effective_realized = payout - margin_release;
        let new_cash = acct.cash_balance + payout;

        let remaining_qty = pos.quantity - qty;
        if remaining_qty <= 1e-10 {
            self.conn
                .execute("DELETE FROM paper_positions WHERE id = ?1", params![pos.id])
                .map_err(|e| e.to_string())?;
        } else {
            let remaining_margin = (pos.margin_used - margin_release).max(0.0);
            self.conn
                .execute(
                    "UPDATE paper_positions SET quantity = ?1, margin_used = ?2, realized_pnl = realized_pnl + ?3, updated_ms = ?4 WHERE id = ?5",
                    params![remaining_qty, remaining_margin, effective_realized, now, pos.id],
                )
                .map_err(|e| e.to_string())?;
        }

        self.conn
            .execute(
                "UPDATE paper_account SET cash_balance = ?1, updated_ms = ?2 WHERE id = 1",
                params![new_cash, now],
            )
            .map_err(|e| e.to_string())?;

        let order_side = match side {
            PositionSide::Long => OrderSide::Sell,
            PositionSide::Short => OrderSide::Buy,
        };
        self.conn
            .execute(
                "INSERT INTO paper_trades (
                    order_id, symbol, side, position_side, action, quantity, price,
                    fee_usd, realized_pnl, leverage, balance_after, executed_ms, note
                ) VALUES (NULL, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    base,
                    order_side.as_upper(),
                    side.as_str(),
                    action_label,
                    qty,
                    exit_price,
                    fee_usd,
                    effective_realized,
                    pos.leverage,
                    new_cash,
                    now,
                    note
                ],
            )
            .map_err(|e| e.to_string())?;
        let trade_id = self.conn.last_insert_rowid();

        let mut prices = HashMap::new();
        prices.insert(base.clone(), exit_price);
        let _ = self.snapshot_equity(&prices, risk_cfg, now);

        Ok(PaperTrade {
            id: trade_id,
            order_id: None,
            symbol: base,
            side: order_side,
            position_side: side,
            action: action_label.to_owned(),
            quantity: qty,
            price: exit_price,
            fee_usd,
            realized_pnl: effective_realized,
            leverage: pos.leverage,
            balance_after: new_cash,
            executed_ms: now,
            note: note.to_owned(),
        })
    }

    /// Processes a new market price bar/tick for `symbol`:
    /// 1. Matches resting OPEN Limit orders touched by `[low, high]`.
    /// 2. Checks Liquidation, Stop-Loss, and Take-Profit on open positions.
    /// 3. Updates peak equity, evaluates drawdown/daily-loss circuit breakers, and appends equity curve.
    pub fn on_market_tick(
        &self,
        symbol: &str,
        mark_price: f64,
        high: f64,
        low: f64,
        risk_cfg: &RiskConfig,
    ) -> Result<Vec<TickEvent>, String> {
        let base = normalize_pair(symbol).0;
        let now = Utc::now().timestamp_millis();
        let mut events = Vec::new();
        let hi = high.max(mark_price);
        let lo = low.min(mark_price);

        // 1. Match resting limit orders for this symbol.
        let open_orders: Vec<PaperOrder> = self
            .open_orders()?
            .into_iter()
            .filter(|o| o.symbol == base)
            .collect();
        let acct = self.account()?;
        let tripped_before = acct.circuit_breaker_tripped;
        for ord in open_orders {
            let Some(lim) = ord.limit_price else { continue };
            let touched = match ord.side {
                OrderSide::Buy => lo <= lim,
                OrderSide::Sell => hi >= lim,
            };
            if !touched {
                continue;
            }
            // Re-verify cash and fill at limit price with maker fee.
            let notional = ord.quantity * lim;
            let margin_needed = notional / ord.leverage.max(1.0);
            let fee_usd = notional * (acct.maker_fee_bps / 10_000.0);
            let current_acct = self.account()?;
            if margin_needed + fee_usd > current_acct.cash_balance + 1e-6 {
                let _ = self.conn.execute(
                    "UPDATE paper_orders SET status = 'CANCELED', note = '触发时保证金不足自动撤单' WHERE id = ?1",
                    params![ord.id],
                );
                continue;
            }
            // Mark original order filled & update position/cash.
            self.conn
                .execute(
                    "UPDATE paper_orders SET status = 'FILLED', fill_price = ?1, fee_usd = ?2, filled_ms = ?3 WHERE id = ?4",
                    params![lim, fee_usd, now, ord.id],
                )
                .map_err(|e| e.to_string())?;
            let new_cash = (current_acct.cash_balance - margin_needed - fee_usd).max(0.0);
            self.conn
                .execute(
                    "UPDATE paper_account SET cash_balance = ?1, updated_ms = ?2 WHERE id = 1",
                    params![new_cash, now],
                )
                .map_err(|e| e.to_string())?;

            if let Some(existing) = self.position(&base, ord.position_side)? {
                let new_qty = existing.quantity + ord.quantity;
                let avg_entry =
                    (existing.entry_price * existing.quantity + lim * ord.quantity) / new_qty;
                let new_margin = existing.margin_used + margin_needed;
                let eff_lev = (new_qty * avg_entry) / new_margin.max(1e-9);
                let new_liq = estimate_liquidation_price(
                    ord.position_side,
                    avg_entry,
                    eff_lev,
                    risk_cfg.maintenance_margin_rate,
                );
                self.conn
                    .execute(
                        "UPDATE paper_positions SET quantity = ?1, entry_price = ?2, leverage = ?3, margin_used = ?4, stop_loss = ?5, take_profit = ?6, liquidation_price = ?7, updated_ms = ?8 WHERE id = ?9",
                        params![
                            new_qty,
                            avg_entry,
                            eff_lev,
                            new_margin,
                            ord.stop_loss.or(existing.stop_loss),
                            ord.take_profit.or(existing.take_profit),
                            new_liq,
                            now,
                            existing.id
                        ],
                    )
                    .map_err(|e| e.to_string())?;
            } else {
                let liq = estimate_liquidation_price(
                    ord.position_side,
                    lim,
                    ord.leverage,
                    risk_cfg.maintenance_margin_rate,
                );
                self.conn
                    .execute(
                        "INSERT INTO paper_positions (
                            symbol, side, quantity, entry_price, leverage, margin_used,
                            stop_loss, take_profit, liquidation_price, realized_pnl, opened_ms, updated_ms
                        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0.0, ?10, ?10)",
                        params![
                            base,
                            ord.position_side.as_str(),
                            ord.quantity,
                            lim,
                            ord.leverage,
                            margin_needed,
                            ord.stop_loss,
                            ord.take_profit,
                            liq,
                            now
                        ],
                    )
                    .map_err(|e| e.to_string())?;
            }
            self.conn
                .execute(
                    "INSERT INTO paper_trades (
                        order_id, symbol, side, position_side, action, quantity, price,
                        fee_usd, realized_pnl, leverage, balance_after, executed_ms, note
                    ) VALUES (?1, ?2, ?3, ?4, 'OPEN', ?5, ?6, ?7, 0.0, ?8, ?9, ?10, '限价挂单撮合成交')",
                    params![
                        ord.id,
                        base,
                        ord.side.as_upper(),
                        ord.position_side.as_str(),
                        ord.quantity,
                        lim,
                        fee_usd,
                        ord.leverage,
                        new_cash,
                        now
                    ],
                )
                .map_err(|e| e.to_string())?;
            events.push(TickEvent::LimitOrderFilled {
                order_id: ord.id,
                symbol: base.clone(),
                price: lim,
                quantity: ord.quantity,
            });
        }

        // 2. Evaluate open positions for Liquidation -> Stop-Loss -> Take-Profit.
        let positions: Vec<PaperPosition> = self
            .open_positions()?
            .into_iter()
            .filter(|p| p.symbol == base)
            .collect();
        for pos in positions {
            let liquidated = pos.liquidation_price > 0.0
                && match pos.side {
                    PositionSide::Long => lo <= pos.liquidation_price,
                    PositionSide::Short => hi >= pos.liquidation_price,
                };
            if liquidated {
                let trade = self.close_position(
                    &pos.symbol,
                    pos.side,
                    None,
                    pos.liquidation_price,
                    "LIQUIDATION",
                    "触及强平价强制平仓",
                    risk_cfg,
                )?;
                events.push(TickEvent::PositionLiquidated {
                    symbol: pos.symbol,
                    side: pos.side,
                    price: pos.liquidation_price,
                    realized_pnl: trade.realized_pnl,
                });
                continue;
            }

            if let Some(sl) = pos.stop_loss {
                let hit_sl = match pos.side {
                    PositionSide::Long => lo <= sl,
                    PositionSide::Short => hi >= sl,
                };
                if hit_sl {
                    let slip = acct.slippage_bps / 10_000.0;
                    let fill = match pos.side {
                        PositionSide::Long => sl * (1.0 - slip),
                        PositionSide::Short => sl * (1.0 + slip),
                    };
                    let trade = self.close_position(
                        &pos.symbol,
                        pos.side,
                        None,
                        fill,
                        "STOP_LOSS",
                        "触发止损保护平仓",
                        risk_cfg,
                    )?;
                    events.push(TickEvent::StopLossTriggered {
                        symbol: pos.symbol,
                        side: pos.side,
                        price: fill,
                        realized_pnl: trade.realized_pnl,
                    });
                    continue;
                }
            }

            if let Some(tp) = pos.take_profit {
                let hit_tp = match pos.side {
                    PositionSide::Long => hi >= tp,
                    PositionSide::Short => lo <= tp,
                };
                if hit_tp {
                    let trade = self.close_position(
                        &pos.symbol,
                        pos.side,
                        None,
                        tp,
                        "TAKE_PROFIT",
                        "触及目标止盈平仓",
                        risk_cfg,
                    )?;
                    events.push(TickEvent::TakeProfitTriggered {
                        symbol: pos.symbol,
                        side: pos.side,
                        price: tp,
                        realized_pnl: trade.realized_pnl,
                    });
                }
            }
        }

        // 3. Snapshot equity curve and evaluate circuit breakers.
        let mut prices = HashMap::new();
        prices.insert(base, mark_price);
        let newly_tripped = self.snapshot_equity(&prices, risk_cfg, now)?;
        let acct_after = self.account()?;
        if !tripped_before && acct_after.circuit_breaker_tripped {
            let reason = newly_tripped
                .or(acct_after.breaker_reason)
                .unwrap_or_else(|| "账户回撤触发风控熔断".into());
            events.push(TickEvent::CircuitBreakerTripped { reason });
        }

        Ok(events)
    }

    fn snapshot_equity(
        &self,
        mark_prices: &HashMap<String, f64>,
        risk_cfg: &RiskConfig,
        now: i64,
    ) -> Result<Option<String>, String> {
        let mut acct = self.account()?;
        let sum = self.account_summary(mark_prices)?;
        let today = utc_day_key(now);
        if acct.day_key != today {
            acct.day_key = today;
            acct.day_start_equity = sum.equity;
        }
        let new_peak = acct.peak_equity.max(sum.equity);

        let risk_state = AccountRiskState {
            equity: sum.equity,
            available_cash: acct.cash_balance,
            peak_equity: new_peak,
            day_start_equity: acct.day_start_equity,
            current_exposure_notional: sum.gross_exposure_notional,
            circuit_breaker_tripped: acct.circuit_breaker_tripped,
            breaker_reason: acct.breaker_reason.clone(),
        };
        let newly_tripped = if !acct.circuit_breaker_tripped {
            check_circuit_breaker(&risk_state, risk_cfg)
        } else {
            None
        };
        let tripped = acct.circuit_breaker_tripped || newly_tripped.is_some();
        let reason = newly_tripped.clone().or(acct.breaker_reason);

        self.conn
            .execute(
                "UPDATE paper_account SET
                    peak_equity = ?1, day_start_equity = ?2, day_key = ?3,
                    circuit_breaker_tripped = ?4, breaker_reason = ?5, updated_ms = ?6
                 WHERE id = 1",
                params![
                    new_peak,
                    acct.day_start_equity,
                    acct.day_key,
                    if tripped { 1 } else { 0 },
                    reason,
                    now
                ],
            )
            .map_err(|e| e.to_string())?;

        self.record_equity_point(
            now,
            acct.cash_balance,
            sum.unrealized_pnl,
            sum.equity,
            new_peak,
            sum.open_position_count,
        )?;
        Ok(newly_tripped)
    }

    fn record_equity_point(
        &self,
        timestamp_ms: i64,
        cash_balance: f64,
        unrealized_pnl: f64,
        equity: f64,
        peak_equity: f64,
        open_positions: usize,
    ) -> Result<(), String> {
        let dd = if peak_equity > 0.0 {
            (((peak_equity - equity) / peak_equity) * 100.0).max(0.0)
        } else {
            0.0
        };
        self.conn
            .execute(
                "INSERT INTO paper_equity_curve (
                    timestamp_ms, cash_balance, unrealized_pnl, equity, peak_equity, drawdown_pct, open_positions
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    timestamp_ms,
                    cash_balance,
                    unrealized_pnl,
                    equity,
                    peak_equity,
                    dd,
                    open_positions as i64
                ],
            )
            .map_err(|e| format!("记录资金曲线失败: {e}"))?;
        Ok(())
    }

    /// Computes a compact, statistically grounded digest of paper trading results so
    /// AI technical analysis, Critic debate, strategy evolution, and the 24/7 sentinel
    /// can learn from live simulated execution outcomes.
    pub fn ai_learning_digest(&self, focus_symbol: Option<&str>) -> Result<PaperLearningDigest, String> {
        let focus = focus_symbol
            .map(|s| normalize_pair(s).0)
            .filter(|s| !s.is_empty());
        let sum = self.account_summary(&HashMap::new())?;
        let positions = self.open_positions()?;
        let trades = self.recent_trades(200)?;
        let signals = self.recent_signals(20)?;

        let closed: Vec<&PaperTrade> = trades.iter().filter(|t| t.action != "OPEN").collect();
        let closed_trades = closed.len();
        let mut wins = 0usize;
        let mut gross_win = 0.0;
        let mut gross_loss = 0.0;
        let mut net_pnl = 0.0;

        let mut long_closed = 0usize;
        let mut long_wins = 0usize;
        let mut long_pnl = 0.0;
        let mut short_closed = 0usize;
        let mut short_wins = 0usize;
        let mut short_pnl = 0.0;

        let mut stop_loss_count = 0usize;
        let mut take_profit_count = 0usize;
        let mut liquidation_count = 0usize;
        let mut manual_close_count = 0usize;

        let mut symbol_closed = 0usize;
        let mut symbol_wins = 0usize;
        let mut symbol_pnl = 0.0;

        for t in &closed {
            let pnl = if t.realized_pnl.is_finite() {
                t.realized_pnl
            } else {
                0.0
            };
            net_pnl += pnl;
            if pnl > 0.0 {
                wins += 1;
                gross_win += pnl;
            } else if pnl < 0.0 {
                gross_loss += -pnl;
            }
            match t.position_side {
                PositionSide::Long => {
                    long_closed += 1;
                    long_pnl += pnl;
                    if pnl > 0.0 {
                        long_wins += 1;
                    }
                }
                PositionSide::Short => {
                    short_closed += 1;
                    short_pnl += pnl;
                    if pnl > 0.0 {
                        short_wins += 1;
                    }
                }
            }
            match t.action.as_str() {
                "STOP_LOSS" => stop_loss_count += 1,
                "TAKE_PROFIT" => take_profit_count += 1,
                "LIQUIDATION" => liquidation_count += 1,
                _ => manual_close_count += 1,
            }
            if focus.as_deref() == Some(t.symbol.as_str()) {
                symbol_closed += 1;
                symbol_pnl += pnl;
                if pnl > 0.0 {
                    symbol_wins += 1;
                }
            }
        }

        // `closed` is sorted newest-first (`recent_trades` orders by executed_ms DESC).
        let consecutive_losses = closed.iter().take_while(|t| t.realized_pnl < 0.0).count();
        let losses_count = closed_trades.saturating_sub(wins);
        let win_rate_pct = if closed_trades > 0 {
            (wins as f64 / closed_trades as f64) * 100.0
        } else {
            0.0
        };
        let avg_win_usd = if wins > 0 {
            gross_win / wins as f64
        } else {
            0.0
        };
        let avg_loss_usd = if losses_count > 0 {
            gross_loss / losses_count as f64
        } else {
            0.0
        };
        let profit_factor = if gross_loss > 1e-6 {
            Some(gross_win / gross_loss)
        } else if gross_win > 1e-6 {
            None
        } else {
            Some(0.0)
        };

        let long_win_rate_pct = if long_closed > 0 {
            (long_wins as f64 / long_closed as f64) * 100.0
        } else {
            0.0
        };
        let short_win_rate_pct = if short_closed > 0 {
            (short_wins as f64 / short_closed as f64) * 100.0
        } else {
            0.0
        };
        let symbol_win_rate_pct = if symbol_closed > 0 {
            (symbol_wins as f64 / symbol_closed as f64) * 100.0
        } else {
            0.0
        };

        let open_position_lines: Vec<String> = positions
            .iter()
            .take(6)
            .map(|p| {
                format!(
                    "{} {} {:.1}x 量 {:.4} 均价 {:.2} 强平 {:.2} SL {} TP {}",
                    p.symbol,
                    p.side.label(),
                    p.leverage,
                    p.quantity,
                    p.entry_price,
                    p.liquidation_price,
                    p.stop_loss
                        .map(|v| format!("{v:.2}"))
                        .unwrap_or_else(|| "无".into()),
                    p.take_profit
                        .map(|v| format!("{v:.2}"))
                        .unwrap_or_else(|| "无".into())
                )
            })
            .collect();

        let recent_closed_lines: Vec<String> = closed
            .iter()
            .take(6)
            .map(|t| {
                let ts = DateTime::<Utc>::from_timestamp_millis(t.executed_ms)
                    .map(|dt| dt.format("%m-%d %H:%M").to_string())
                    .unwrap_or_default();
                format!(
                    "[{ts}] {} {} {:.0}x {} @ {:.2} ({:+.2}U)",
                    t.symbol,
                    t.position_side.label(),
                    t.leverage,
                    t.action,
                    t.price,
                    t.realized_pnl
                )
            })
            .collect();

        let mut lessons = Vec::new();
        if consecutive_losses >= 3 {
            lessons.push(format!(
                "近期已连续亏损 {consecutive_losses} 笔，请提高入场确认门槛并降低仓位/杠杆"
            ));
        }
        if stop_loss_count >= 3 && stop_loss_count > take_profit_count.saturating_mul(2) {
            lessons.push(format!(
                "止损触发偏频({stop_loss_count}次 vs 止盈{take_profit_count}次)，请警惕插针假突破并结合ATR适当放宽止损缓冲"
            ));
        }
        if liquidation_count > 0 {
            lessons.push(format!(
                "历史发生过 {liquidation_count} 次强平，严禁高杠杆重仓且必须留足强平安全缓冲"
            ));
        }
        if long_closed >= 3 && long_win_rate_pct < 38.0 && long_pnl < 0.0 {
            lessons.push(format!(
                "做多方向近期表现偏弱(胜率 {:.0}%, 盈亏 {:+.1}U)，警惕盲目追多",
                long_win_rate_pct, long_pnl
            ));
        }
        if short_closed >= 3 && short_win_rate_pct < 38.0 && short_pnl < 0.0 {
            lessons.push(format!(
                "做空方向近期表现偏弱(胜率 {:.0}%, 盈亏 {:+.1}U)，警惕逆势摸顶",
                short_win_rate_pct, short_pnl
            ));
        }
        if let Some(ref sym) = focus {
            if symbol_closed >= 3 && symbol_win_rate_pct < 40.0 && symbol_pnl < 0.0 {
                lessons.push(format!(
                    "{sym} 近期模拟胜率偏低({:.0}%)，对该标的需等待更清晰的多周期结构共振",
                    symbol_win_rate_pct
                ));
            }
        }

        let recent_signal_total = signals.len();
        let recent_signal_blocked = signals.iter().filter(|s| !s.risk_approved).count();

        Ok(PaperLearningDigest {
            focus_symbol: focus,
            closed_trades,
            win_rate_pct,
            profit_factor,
            net_realized_pnl: net_pnl,
            avg_win_usd,
            avg_loss_usd,
            consecutive_losses,
            drawdown_pct: sum.drawdown_pct,
            long_closed,
            long_win_rate_pct,
            long_pnl,
            short_closed,
            short_win_rate_pct,
            short_pnl,
            stop_loss_count,
            take_profit_count,
            liquidation_count,
            manual_close_count,
            symbol_closed,
            symbol_win_rate_pct,
            symbol_pnl,
            open_position_lines,
            recent_closed_lines,
            recent_signal_total,
            recent_signal_blocked,
            lessons,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exchange::OrderBookLevel;

    #[test]
    fn opens_and_closes_market_order_with_orderbook_vwap_and_pnl() {
        let engine = PaperEngine::open_in_memory(10_000.0).unwrap();
        let cfg = RiskConfig::default();
        let book = OrderBook {
            exchange: ExchangeKind::Binance,
            symbol: "BTC".into(),
            timestamp_ms: 0,
            bids: vec![OrderBookLevel { price: 49_990.0, size: 5.0 }],
            asks: vec![OrderBookLevel { price: 50_010.0, size: 5.0 }],
        };
        let req = PaperOrderRequest {
            symbol: "BTC".into(),
            exchange: ExchangeKind::Binance,
            position_side: PositionSide::Long,
            order_type: OrderType::Market,
            quantity: Some(0.05),
            limit_price: None,
            stop_loss: Some(48_500.0),
            take_profit: Some(53_000.0),
            leverage: 2.0,
            source: "test".into(),
            note: "unit test".into(),
        };
        let exec = engine.submit_open_order(&req, 50_000.0, Some(&book), &cfg).unwrap();
        assert!(exec.risk.approved);
        assert_eq!(exec.order.status, "FILLED");
        assert!((exec.order.fill_price.unwrap() - 50_010.0).abs() < 1e-6);

        let positions = engine.open_positions().unwrap();
        assert_eq!(positions.len(), 1);
        assert_eq!(positions[0].symbol, "BTC");

        // Trigger Take-Profit via market tick.
        let events = engine.on_market_tick("BTC", 53_100.0, 53_200.0, 50_100.0, &cfg).unwrap();
        assert!(events
            .iter()
            .any(|e| matches!(e, TickEvent::TakeProfitTriggered { .. })));
        assert!(engine.open_positions().unwrap().is_empty());

        let summary = engine.account_summary(&HashMap::new()).unwrap();
        assert!(summary.equity > 10_100.0);
        assert!(summary.realized_pnl_total > 100.0);
        assert!(engine.equity_curve(100).unwrap().len() >= 3);
    }

    #[test]
    fn matches_resting_limit_order_and_triggers_stop_loss_and_breaker() {
        let engine = PaperEngine::open_in_memory(10_000.0).unwrap();
        let cfg = RiskConfig {
            max_risk_per_trade_pct: 5.0,
            max_drawdown_pct: 3.0, // low threshold to test breaker trip
            ..Default::default()
        };
        let req = PaperOrderRequest {
            symbol: "ETH".into(),
            exchange: ExchangeKind::Okx,
            position_side: PositionSide::Long,
            order_type: OrderType::Limit,
            quantity: Some(2.0),
            limit_price: Some(2900.0), // below mark 3000 -> stays OPEN
            stop_loss: Some(2700.0),   // ~$400 loss = 4% > 3% max drawdown
            take_profit: Some(3300.0),
            leverage: 2.0,
            source: "test".into(),
            note: "limit test".into(),
        };
        let exec = engine.submit_open_order(&req, 3000.0, None, &cfg).unwrap();
        assert_eq!(exec.order.status, "OPEN");
        assert!(engine.open_positions().unwrap().is_empty());

        // Price dips to 2890 -> fills limit at 2900.
        let ev1 = engine.on_market_tick("ETH", 2910.0, 2950.0, 2890.0, &cfg).unwrap();
        assert!(ev1.iter().any(|e| matches!(e, TickEvent::LimitOrderFilled { .. })));
        assert_eq!(engine.open_positions().unwrap().len(), 1);

        // Price dumps to 2680 -> triggers SL and trips 3% drawdown circuit breaker!
        let ev2 = engine.on_market_tick("ETH", 2680.0, 2850.0, 2680.0, &cfg).unwrap();
        assert!(ev2.iter().any(|e| matches!(e, TickEvent::StopLossTriggered { .. })));
        assert!(ev2.iter().any(|e| matches!(e, TickEvent::CircuitBreakerTripped { .. })));
        assert!(engine.account().unwrap().circuit_breaker_tripped);
    }

    #[test]
    fn persists_kv_meta_and_cleans_zero_summary() {
        let engine = PaperEngine::open_in_memory(10_000.0).unwrap();
        let saved = serde_json::json!({"symbols": "BTC,ETH,SOL", "poll_secs": 45});
        engine.save_kv("sentinel_prefs", &saved).unwrap();
        let loaded: serde_json::Value = engine.load_kv("sentinel_prefs").unwrap();
        assert_eq!(loaded, saved);

        let sum = engine.account_summary(&HashMap::new()).unwrap();
        assert!(!sum.margin_in_use.is_sign_negative());
        assert!(!sum.unrealized_pnl.is_sign_negative());
        assert!(!sum.total_return_pct.is_sign_negative());
    }

    #[test]
    fn builds_ai_learning_digest_from_closed_trades_and_positions() {
        let engine = PaperEngine::open_in_memory(10_000.0).unwrap();
        let cfg = RiskConfig {
            require_stop_loss: false,
            ..Default::default()
        };

        // Open and close a profitable BTC long, then a losing ETH short.
        let req1 = PaperOrderRequest {
            symbol: "BTC".into(),
            exchange: ExchangeKind::Binance,
            position_side: PositionSide::Long,
            order_type: OrderType::Market,
            quantity: Some(0.1),
            limit_price: None,
            stop_loss: Some(48_000.0),
            take_profit: Some(54_000.0),
            leverage: 2.0,
            source: "test".into(),
            note: "win long".into(),
        };
        engine.submit_open_order(&req1, 50_000.0, None, &cfg).unwrap();
        engine
            .close_position("BTC", PositionSide::Long, None, 52_000.0, "TAKE_PROFIT", "tp", &cfg)
            .unwrap();

        let req2 = PaperOrderRequest {
            symbol: "ETH".into(),
            exchange: ExchangeKind::Binance,
            position_side: PositionSide::Short,
            order_type: OrderType::Market,
            quantity: Some(1.0),
            limit_price: None,
            stop_loss: Some(3_100.0),
            take_profit: Some(2_800.0),
            leverage: 2.0,
            source: "test".into(),
            note: "loss short".into(),
        };
        engine.submit_open_order(&req2, 3_000.0, None, &cfg).unwrap();
        engine
            .close_position("ETH", PositionSide::Short, None, 3_100.0, "STOP_LOSS", "sl", &cfg)
            .unwrap();

        let digest = engine.ai_learning_digest(Some("BTC")).unwrap();
        assert!(digest.has_data());
        assert_eq!(digest.closed_trades, 2);
        assert_eq!(digest.long_closed, 1);
        assert_eq!(digest.short_closed, 1);
        assert_eq!(digest.take_profit_count, 1);
        assert_eq!(digest.stop_loss_count, 1);
        assert_eq!(digest.symbol_closed, 1);
        assert!((digest.win_rate_pct - 50.0).abs() < 1e-6);
        assert!(digest.profit_factor.unwrap_or(0.0) > 1.0);
        let prompt = digest.to_prompt_block();
        assert!(prompt.contains("本地模拟盘实战复盘数据"));
        assert!(prompt.contains("当前标的 BTC 模拟战绩"));
        assert!(prompt.contains("模拟多空方向归因"));
    }
}
