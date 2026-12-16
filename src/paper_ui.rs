use crate::market::Quote;
use chrono::{DateTime, FixedOffset};
use eframe::egui::{self, Color32, Frame, RichText, Stroke, Vec2};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::time::{Duration, Instant};
use virtual_diary::exchange::{
    build_signed_order_request, normalize_pair, ExchangeClient, ExchangeCredentials, ExchangeKind,
    KlineInterval, OrderBook, OrderRequest, OrderSide, OrderType, TimeInForce,
};
use virtual_diary::paper::{
    AccountSummary, EquityPoint, PaperEngine, PaperOrder, PaperOrderRequest, PaperPosition,
    PaperTrade, SignalRecord, TickEvent,
};
use virtual_diary::risk::{PositionSide, RiskConfig};
use virtual_diary::sentinel::{
    AiCredentials, AiProviderKind, CycleReport, PlaybookKind, SentinelConfig, SentinelRunner,
    TradeAction,
};

// Palette: Plum-Obsidian surfaces fused with classic Binance Long/Short accents.
const CARD: Color32 = Color32::from_rgba_premultiplied(18, 16, 28, 232);
const SUBCARD: Color32 = Color32::from_rgba_premultiplied(24, 22, 36, 175);
const WELL: Color32 = Color32::from_rgba_premultiplied(12, 11, 20, 200);
const FIELD_BG: Color32 = Color32::from_rgba_premultiplied(30, 28, 44, 210);
const BORDER_SUBTLE: Color32 = Color32::from_rgba_premultiplied(67, 64, 76, 92);
const INK: Color32 = Color32::from_rgb(248, 247, 255);
const DIM: Color32 = Color32::from_rgb(176, 172, 202);
const MUTED: Color32 = Color32::from_rgb(126, 122, 154);
const ACCENT_VIOLET: Color32 = Color32::from_rgb(138, 118, 252);
const ACCENT_LAVENDER: Color32 = Color32::from_rgb(192, 174, 255);
const ACCENT_CYAN: Color32 = Color32::from_rgb(98, 200, 245);
const GOLD: Color32 = Color32::from_rgb(240, 185, 11);
const LONG_GREEN: Color32 = Color32::from_rgb(46, 189, 133);
const LONG_GREEN_BG: Color32 = Color32::from_rgba_premultiplied(7, 28, 20, 38);
const SHORT_RED: Color32 = Color32::from_rgb(246, 70, 93);
const SHORT_RED_BG: Color32 = Color32::from_rgba_premultiplied(37, 10, 14, 38);

const SENTINEL_PREFS_KEY: &str = "sentinel_prefs";
const QUICK_SYMBOLS: [&str; 6] = ["BTC", "ETH", "SOL", "BNB", "XRP", "DOGE"];
const LEVERAGE_PRESETS: [f64; 6] = [1.0, 2.0, 3.0, 5.0, 10.0, 20.0];

#[inline]
fn clean_zero(v: f64) -> f64 {
    if !v.is_finite() || v.abs() < 1e-6 {
        0.0
    } else {
        v
    }
}

#[derive(Clone, Debug)]
pub struct PaperNotification {
    pub title: String,
    pub subtitle: String,
    pub body: String,
    pub sound: bool,
}

#[derive(Clone, Debug)]
pub enum PaperUiAction {
    OpenChart(String),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct PaperSidebarStatus {
    pub sentinel_running: bool,
    pub sentinel_busy: bool,
    pub open_positions: usize,
    pub open_orders: usize,
    pub breaker_tripped: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SentinelPrefs {
    symbols: String,
    exchange: ExchangeKind,
    interval: KlineInterval,
    playbook: PlaybookKind,
    provider: AiProviderKind,
    poll_secs: u64,
    auto_paper: bool,
    dry_run_sign: bool,
}

impl Default for SentinelPrefs {
    fn default() -> Self {
        Self {
            symbols: "BTC,ETH,SOL".into(),
            exchange: ExchangeKind::Binance,
            interval: KlineInterval::H1,
            playbook: PlaybookKind::TrendBreakout,
            provider: AiProviderKind::Auto,
            poll_secs: 60,
            auto_paper: true,
            dry_run_sign: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TradeMode {
    Open,
    Close,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AmountUnit {
    Usdt,
    Coin,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BottomSubTab {
    Positions,
    Orders,
    Bot,
    Trades,
}

enum SentinelMsg {
    CycleDone {
        reports: Vec<CycleReport>,
        once_finished: bool,
    },
    Error(String),
}

enum OrderExecMsg {
    Done {
        ok: bool,
        message: String,
        switch_tab: Option<BottomSubTab>,
        notification: Option<PaperNotification>,
    },
}

enum BookMsg {
    Updated {
        symbol: String,
        exchange: ExchangeKind,
        book: OrderBook,
    },
    Failed,
}

pub struct PaperSentinelPanel {
    db_path: PathBuf,
    summary: Option<AccountSummary>,
    positions: Vec<PaperPosition>,
    open_orders: Vec<PaperOrder>,
    trades: Vec<PaperTrade>,
    curve: Vec<EquityPoint>,
    signals: Vec<SignalRecord>,
    risk_cfg: RiskConfig,
    dirty: bool,
    symbols_dirty: bool,
    last_refresh: Instant,
    last_tick_sync: Instant,

    // Simplified Futures-style order ticket
    trade_mode: TradeMode,
    order_exchange: ExchangeKind,
    order_symbol: String,
    custom_symbol_input: String,
    order_type: OrderType,
    amount_unit: AmountUnit,
    amount_input: String,
    slider_pct: f32,
    order_limit_price: String,
    order_leverage: f64,
    enable_tpsl: bool,
    order_tp: String,
    order_sl: String,
    order_busy: bool,
    order_rx: Option<mpsc::Receiver<OrderExecMsg>>,
    feedback: Option<(bool, String)>,

    // Live orderbook pane
    orderbook: Option<OrderBook>,
    orderbook_symbol: String,
    orderbook_exchange: ExchangeKind,
    orderbook_busy: bool,
    orderbook_rx: Option<mpsc::Receiver<BookMsg>>,
    last_book_fetch: Instant,

    // Collapsible advanced drawer (equity curve, risk config, Dry-Run signing)
    show_more_drawer: bool,
    dry_run_preview: Option<String>,
    hide_other_symbols: bool,

    // 24/7 AI Sentinel ("交易机器人" tab)
    sentinel_symbols: String,
    sentinel_exchange: ExchangeKind,
    sentinel_interval: KlineInterval,
    sentinel_playbook: PlaybookKind,
    sentinel_provider: AiProviderKind,
    sentinel_poll_secs: u64,
    sentinel_auto_paper: bool,
    sentinel_dry_run_sign: bool,
    sentinel_running: bool,
    sentinel_once_busy: bool,
    sentinel_stop: Arc<AtomicBool>,
    sentinel_rx: Option<mpsc::Receiver<SentinelMsg>>,
    last_cycle_summary: String,

    bottom_tab: BottomSubTab,
}

impl Default for PaperSentinelPanel {
    fn default() -> Self {
        let db_path = virtual_diary::default_paper_db_path();
        let (risk_cfg, prefs, positions, open_orders, summary) = match PaperEngine::open(&db_path) {
            Ok(e) => {
                let risk = e.load_risk_config();
                let prefs = e
                    .load_kv::<SentinelPrefs>(SENTINEL_PREFS_KEY)
                    .unwrap_or_default();
                let pos = e.open_positions().unwrap_or_default();
                let ords = e.open_orders().unwrap_or_default();
                let sum = e.account_summary(&HashMap::new()).ok();
                (risk, prefs, pos, ords, sum)
            }
            Err(_) => (
                RiskConfig::default(),
                SentinelPrefs::default(),
                Vec::new(),
                Vec::new(),
                None,
            ),
        };
        Self {
            db_path,
            summary,
            positions,
            open_orders,
            trades: Vec::new(),
            curve: Vec::new(),
            signals: Vec::new(),
            risk_cfg,
            dirty: true,
            symbols_dirty: true,
            last_refresh: Instant::now() - Duration::from_secs(60),
            last_tick_sync: Instant::now() - Duration::from_secs(60),
            trade_mode: TradeMode::Open,
            order_exchange: prefs.exchange,
            order_symbol: "BTC".into(),
            custom_symbol_input: String::new(),
            order_type: OrderType::Market,
            amount_unit: AmountUnit::Usdt,
            amount_input: String::new(),
            slider_pct: 0.25,
            order_limit_price: String::new(),
            order_leverage: 5.0,
            enable_tpsl: false,
            order_tp: String::new(),
            order_sl: String::new(),
            order_busy: false,
            order_rx: None,
            feedback: None,
            orderbook: None,
            orderbook_symbol: String::new(),
            orderbook_exchange: prefs.exchange,
            orderbook_busy: false,
            orderbook_rx: None,
            last_book_fetch: Instant::now() - Duration::from_secs(60),
            show_more_drawer: false,
            dry_run_preview: None,
            hide_other_symbols: false,
            sentinel_symbols: prefs.symbols,
            sentinel_exchange: prefs.exchange,
            sentinel_interval: prefs.interval,
            sentinel_playbook: prefs.playbook,
            sentinel_provider: prefs.provider,
            sentinel_poll_secs: prefs.poll_secs.clamp(15, 3600),
            sentinel_auto_paper: prefs.auto_paper,
            sentinel_dry_run_sign: prefs.dry_run_sign,
            sentinel_running: false,
            sentinel_once_busy: false,
            sentinel_stop: Arc::new(AtomicBool::new(false)),
            sentinel_rx: None,
            last_cycle_summary: "尚未执行巡检".into(),
            bottom_tab: BottomSubTab::Positions,
        }
    }
}

impl PaperSentinelPanel {
    pub fn stop_background(&mut self) {
        self.sentinel_stop.store(true, Ordering::Relaxed);
        self.sentinel_running = false;
        self.sentinel_once_busy = false;
    }

    pub fn sidebar_status(&self) -> PaperSidebarStatus {
        PaperSidebarStatus {
            sentinel_running: self.sentinel_running,
            sentinel_busy: self.sentinel_once_busy || self.order_busy,
            open_positions: self.positions.len(),
            open_orders: self.open_orders.len(),
            breaker_tripped: self
                .summary
                .as_ref()
                .is_some_and(|s| s.account.circuit_breaker_tripped),
        }
    }

    pub fn tracked_symbols(&self) -> Vec<String> {
        let mut set = BTreeSet::new();
        for s in QUICK_SYMBOLS {
            set.insert(s.to_owned());
        }
        let form_base = normalize_pair(&self.order_symbol).0;
        if is_valid_base_symbol(&form_base) {
            set.insert(form_base);
        }
        for sym in self.sentinel_symbols.split(',') {
            let base = normalize_pair(sym).0;
            if is_valid_base_symbol(&base) {
                set.insert(base);
            }
        }
        for p in &self.positions {
            if is_valid_base_symbol(&p.symbol) {
                set.insert(p.symbol.clone());
            }
        }
        for o in &self.open_orders {
            if is_valid_base_symbol(&o.symbol) {
                set.insert(o.symbol.clone());
            }
        }
        set.into_iter().collect()
    }

    pub fn take_tracked_symbols_dirty(&mut self) -> bool {
        let dirty = self.symbols_dirty;
        self.symbols_dirty = false;
        dirty
    }

    pub fn prefill_from_plan(
        &mut self,
        symbol: &str,
        is_short: bool,
        entry_price: Option<f64>,
        stop_loss: f64,
        take_profit: f64,
        note: &str,
    ) {
        let base = normalize_pair(symbol).0;
        if is_valid_base_symbol(&base) {
            self.set_symbol(&base);
        }
        self.trade_mode = TradeMode::Open;
        if let Some(ep) = entry_price.filter(|v| v.is_finite() && *v > 0.0) {
            self.order_type = OrderType::Limit;
            self.order_limit_price = format_price(ep);
        } else {
            self.order_type = OrderType::Market;
        }
        self.enable_tpsl = stop_loss > 0.0 || take_profit > 0.0;
        if stop_loss.is_finite() && stop_loss > 0.0 {
            self.order_sl = format_price(stop_loss);
        }
        if take_profit.is_finite() && take_profit > 0.0 {
            self.order_tp = format_price(take_profit);
        }
        let dir_hint = if is_short {
            "建议点红色「开空」"
        } else {
            "建议点绿色「开多」"
        };
        self.feedback = Some((
            true,
            format!("已带入 {base} K 线计划（{note}），{dir_hint}"),
        ));
        self.dirty = true;
    }

    fn set_symbol(&mut self, raw: &str) {
        let base = normalize_pair(raw).0;
        if is_valid_base_symbol(&base) && base != self.order_symbol {
            self.order_symbol = base;
            self.order_limit_price.clear();
            self.order_tp.clear();
            self.order_sl.clear();
            self.orderbook = None;
            self.orderbook_symbol.clear();
            self.last_book_fetch = Instant::now() - Duration::from_secs(60);
            self.symbols_dirty = true;
        }
    }

    fn save_sentinel_prefs(&self) {
        let prefs = SentinelPrefs {
            symbols: self.sentinel_symbols.clone(),
            exchange: self.sentinel_exchange,
            interval: self.sentinel_interval,
            playbook: self.sentinel_playbook,
            provider: self.sentinel_provider,
            poll_secs: self.sentinel_poll_secs.clamp(15, 3600),
            auto_paper: self.sentinel_auto_paper,
            dry_run_sign: self.sentinel_dry_run_sign,
        };
        if let Ok(eng) = PaperEngine::open(&self.db_path) {
            let _ = eng.save_kv(SENTINEL_PREFS_KEY, &prefs);
        }
    }

    pub fn poll_background(&mut self, quotes: &HashMap<String, Quote>) -> Vec<PaperNotification> {
        let mut notifications = Vec::new();

        // 1. Drain live orderbook fetcher.
        let mut book_disconnect = false;
        if let Some(rx) = &self.orderbook_rx {
            loop {
                match rx.try_recv() {
                    Ok(BookMsg::Updated {
                        symbol,
                        exchange,
                        book,
                    }) => {
                        self.orderbook_busy = false;
                        if symbol == self.order_symbol && exchange == self.order_exchange {
                            self.orderbook = Some(book);
                            self.orderbook_symbol = symbol;
                            self.orderbook_exchange = exchange;
                        }
                    }
                    Ok(BookMsg::Failed) => {
                        self.orderbook_busy = false;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        book_disconnect = true;
                        break;
                    }
                }
            }
        }
        if book_disconnect {
            self.orderbook_rx = None;
            self.orderbook_busy = false;
        }

        // 2. Drain manual order execution worker.
        let mut order_disconnect = false;
        if let Some(rx) = &self.order_rx {
            loop {
                match rx.try_recv() {
                    Ok(OrderExecMsg::Done {
                        ok,
                        message,
                        switch_tab,
                        notification,
                    }) => {
                        self.order_busy = false;
                        self.feedback = Some((ok, message));
                        self.dirty = true;
                        self.symbols_dirty = true;
                        if let Some(tab) = switch_tab {
                            self.bottom_tab = tab;
                        }
                        if let Some(n) = notification {
                            notifications.push(n);
                        }
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        order_disconnect = true;
                        break;
                    }
                }
            }
        }
        if order_disconnect {
            self.order_rx = None;
            self.order_busy = false;
        }

        // 3. Drain 24/7 sentinel worker.
        let mut disconnect = false;
        if let Some(rx) = &self.sentinel_rx {
            loop {
                match rx.try_recv() {
                    Ok(SentinelMsg::CycleDone {
                        reports,
                        once_finished,
                    }) => {
                        let ts = beijing_hms(chrono::Utc::now().timestamp_millis());
                        let lines: Vec<String> = reports
                            .iter()
                            .map(|r| {
                                format!(
                                    "{}: {} ({:.0}% {}) -> {}",
                                    r.symbol,
                                    r.signal.action.as_str(),
                                    r.signal.confidence * 100.0,
                                    r.signal.provider_used,
                                    r.execution_status
                                )
                            })
                            .collect();
                        self.last_cycle_summary = format!("[{ts}] {}", lines.join(" | "));
                        for r in &reports {
                            if r.signal.action != TradeAction::Hold
                                && (r.execution_status.starts_with("FILLED")
                                    || r.execution_status.starts_with("OPEN")
                                    || r.execution_status.starts_with("CLOSED")
                                    || r.execution_status.starts_with("RISK_BLOCKED"))
                            {
                                notifications.push(PaperNotification {
                                    title: format!("虚拟日记 · 交易机器人 {}", r.symbol),
                                    subtitle: format!(
                                        "{} ({:.0}% · {})",
                                        r.signal.action.as_str(),
                                        r.signal.confidence * 100.0,
                                        r.signal.provider_used
                                    ),
                                    body: format!(
                                        "{} · {}",
                                        r.execution_status, r.signal.rationale
                                    ),
                                    sound: true,
                                });
                            }
                        }
                        self.dirty = true;
                        self.symbols_dirty = true;
                        if once_finished {
                            self.sentinel_once_busy = false;
                            self.bottom_tab = BottomSubTab::Bot;
                        }
                    }
                    Ok(SentinelMsg::Error(err)) => {
                        self.feedback = Some((false, format!("机器人线程异常: {err}")));
                        self.sentinel_running = false;
                        self.sentinel_once_busy = false;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnect = true;
                        break;
                    }
                }
            }
        }
        if disconnect {
            self.sentinel_rx = None;
            self.sentinel_running = false;
            self.sentinel_once_busy = false;
        }

        // 4. Live SL/TP/limit/liquidation matching even when on other tabs.
        if (!self.positions.is_empty() || !self.open_orders.is_empty())
            && self.last_tick_sync.elapsed() >= Duration::from_secs(3)
        {
            let prices = Self::price_map(quotes);
            if !prices.is_empty() {
                let events = self.run_live_tick_sync(&prices);
                for ev in events {
                    let (ok, msg, notif) = describe_tick_event(&ev);
                    self.feedback = Some((ok, msg));
                    notifications.push(notif);
                    self.dirty = true;
                    self.symbols_dirty = true;
                }
            }
        }

        notifications
    }

    fn maybe_fetch_orderbook(&mut self, manual_proxy: Option<String>) {
        let sym = normalize_pair(&self.order_symbol).0;
        if !is_valid_base_symbol(&sym) || self.orderbook_busy {
            return;
        }
        let stale = self.orderbook_symbol != sym
            || self.orderbook_exchange != self.order_exchange
            || self.last_book_fetch.elapsed() >= Duration::from_secs(3);
        if !stale {
            return;
        }
        self.orderbook_busy = true;
        self.last_book_fetch = Instant::now();
        let ex = self.order_exchange;
        let (tx, rx) = mpsc::channel();
        self.orderbook_rx = Some(rx);
        std::thread::spawn(move || {
            let client = ExchangeClient::new(manual_proxy.as_deref());
            match client.fetch_order_book_with_fallback(ex, &sym, 12) {
                Ok(book) => {
                    let _ = tx.send(BookMsg::Updated {
                        symbol: sym,
                        exchange: ex,
                        book,
                    });
                }
                Err(_) => {
                    let _ = tx.send(BookMsg::Failed);
                }
            }
        });
    }

    fn price_map(quotes: &HashMap<String, Quote>) -> HashMap<String, f64> {
        quotes
            .iter()
            .filter(|(_, q)| q.price.is_finite() && q.price > 0.0)
            .map(|(k, q)| (k.to_ascii_uppercase(), q.price))
            .collect()
    }

    fn run_live_tick_sync(&mut self, prices: &HashMap<String, f64>) -> Vec<TickEvent> {
        self.last_tick_sync = Instant::now();
        let Ok(engine) = PaperEngine::open(&self.db_path) else {
            return Vec::new();
        };
        let mut symbols = BTreeSet::new();
        if let Ok(positions) = engine.open_positions() {
            for p in positions {
                symbols.insert(p.symbol);
            }
        }
        if let Ok(orders) = engine.open_orders() {
            for o in orders {
                symbols.insert(o.symbol);
            }
        }
        let mut all_events = Vec::new();
        for sym in symbols {
            if let Some(&px) = prices.get(&sym) {
                if let Ok(evs) = engine.on_market_tick(&sym, px, px, px, &self.risk_cfg) {
                    all_events.extend(evs);
                }
            }
        }
        if !all_events.is_empty() {
            self.positions = engine.open_positions().unwrap_or_default();
            self.open_orders = engine.open_orders().unwrap_or_default();
            self.summary = engine.account_summary(prices).ok();
        }
        all_events
    }

    fn refresh_snapshot(&mut self, prices: &HashMap<String, f64>) {
        let Ok(engine) = PaperEngine::open(&self.db_path) else {
            return;
        };
        if self.last_tick_sync.elapsed() >= Duration::from_secs(3) && !prices.is_empty() {
            let events = self.run_live_tick_sync(prices);
            if let Some(last_ev) = events.last() {
                let (ok, msg, _) = describe_tick_event(last_ev);
                self.feedback = Some((ok, msg));
            }
        }
        let prev_pos = self.positions.len();
        let prev_ord = self.open_orders.len();
        self.summary = engine.account_summary(prices).ok();
        self.positions = engine.open_positions().unwrap_or_default();
        self.open_orders = engine.open_orders().unwrap_or_default();
        self.trades = engine.recent_trades(40).unwrap_or_default();
        self.curve = engine.equity_curve(120).unwrap_or_default();
        self.signals = engine.recent_signals(30).unwrap_or_default();
        if self.positions.len() != prev_pos || self.open_orders.len() != prev_ord {
            self.symbols_dirty = true;
        }
        self.dirty = false;
        self.last_refresh = Instant::now();
    }

    fn effective_manual_risk_cfg(&self) -> RiskConfig {
        let mut cfg = self.risk_cfg.clone();
        // In simple mode, only require Stop-Loss when the user ticks the TP/SL box.
        if !self.enable_tpsl {
            cfg.require_stop_loss = false;
            cfg.min_risk_reward = 0.0;
        }
        // Allow up to 95% cash margin usage when user drags slider toward 100% manually.
        cfg.max_position_margin_pct = cfg.max_position_margin_pct.max(95.0);
        cfg.max_total_exposure_pct = cfg
            .max_total_exposure_pct
            .max(self.order_leverage.max(1.0) * 100.0);
        cfg.max_leverage = cfg.max_leverage.max(self.order_leverage);
        cfg
    }

    fn submit_open_side(
        &mut self,
        side: PositionSide,
        live_price: f64,
        available_cash: f64,
        manual_proxy: Option<String>,
    ) {
        if self.order_busy {
            return;
        }
        let base_sym = normalize_pair(&self.order_symbol).0;
        let parsed_lim = self.order_limit_price.trim().parse::<f64>().ok();
        let entry_ref = match self.order_type {
            OrderType::Market => live_price,
            OrderType::Limit => parsed_lim.unwrap_or(live_price),
        };
        if entry_ref <= 0.0 {
            self.feedback = Some((false, "行情尚未就绪，请稍候 1 秒或填写限价".into()));
            return;
        }

        let max_notional = (available_cash * 0.95 * self.order_leverage).max(0.0);
        let parsed_input = self
            .amount_input
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0);

        let qty = match parsed_input {
            Some(val) => match self.amount_unit {
                AmountUnit::Usdt => val / entry_ref,
                AmountUnit::Coin => val,
            },
            None if self.slider_pct > 0.005 => (max_notional * self.slider_pct as f64) / entry_ref,
            None => {
                self.feedback = Some((false, "请拖动下方仓位滑块，或输入下单金额 (USDT)".into()));
                return;
            }
        };

        if !qty.is_finite() || qty <= 0.0 {
            self.feedback = Some((false, "下单数量无效，请检查可用余额".into()));
            return;
        }

        let (sl, tp) = if self.enable_tpsl {
            (
                self.order_sl.trim().parse::<f64>().ok(),
                self.order_tp.trim().parse::<f64>().ok(),
            )
        } else {
            (None, None)
        };

        let req = PaperOrderRequest {
            symbol: base_sym,
            exchange: self.order_exchange,
            position_side: side,
            order_type: self.order_type,
            quantity: Some(qty),
            limit_price: if self.order_type == OrderType::Limit {
                Some(entry_ref)
            } else {
                None
            },
            stop_loss: sl,
            take_profit: tp,
            leverage: self.order_leverage,
            source: "desktop".into(),
            note: "极简模拟交易下单".into(),
        };

        let eff_risk = self.effective_manual_risk_cfg();

        // Limit orders rest immediately on SQLite.
        if req.order_type == OrderType::Limit {
            if let Ok(eng) = PaperEngine::open(&self.db_path) {
                match eng.submit_open_order(&req, entry_ref, None, &eff_risk) {
                    Ok(res) if res.risk.approved => {
                        self.feedback = Some((
                            true,
                            format!(
                                "限价委托 #{} 已挂出：{} {} {:.4} @ ${}",
                                res.order.id,
                                res.order.symbol,
                                res.order.position_side.label(),
                                res.order.quantity,
                                format_price(res.order.limit_price.unwrap_or(entry_ref))
                            ),
                        ));
                        self.bottom_tab = BottomSubTab::Orders;
                        self.dirty = true;
                        self.symbols_dirty = true;
                    }
                    Ok(res) => {
                        self.feedback = Some((false, res.risk.reasons.join("；")));
                    }
                    Err(e) => self.feedback = Some((false, e)),
                }
            }
            return;
        }

        // Market order: use cached live L2 orderbook immediately if fresh, else fetch on worker.
        let cached_book = self.orderbook.clone().filter(|b| {
            b.symbol == req.symbol
                && self.last_book_fetch.elapsed() <= Duration::from_secs(8)
                && !b.bids.is_empty()
                && !b.asks.is_empty()
        });

        self.order_busy = true;
        let (tx, rx) = mpsc::channel();
        self.order_rx = Some(rx);
        let db_path = self.db_path.clone();
        std::thread::spawn(move || {
            let book = cached_book.or_else(|| {
                ExchangeClient::new(manual_proxy.as_deref())
                    .fetch_order_book_with_fallback(req.exchange, &req.symbol, 15)
                    .ok()
            });
            let msg = match PaperEngine::open(&db_path) {
                Ok(eng) => match eng.submit_open_order(&req, entry_ref, book.as_ref(), &eff_risk) {
                    Ok(res) if res.risk.approved => {
                        let fill_px = res.order.fill_price.unwrap_or(entry_ref);
                        let notional = fill_px * res.order.quantity;
                        let summary = format!(
                            "已{} {} {:.4}（约 ${:.0} @ ${} · {:.0}x）",
                            if res.order.position_side == PositionSide::Long {
                                "开多"
                            } else {
                                "开空"
                            },
                            res.order.symbol,
                            res.order.quantity,
                            notional,
                            format_price(fill_px),
                            res.order.leverage
                        );
                        OrderExecMsg::Done {
                            ok: true,
                            message: summary.clone(),
                            switch_tab: Some(BottomSubTab::Positions),
                            notification: Some(PaperNotification {
                                title: format!("虚拟日记 · 模拟成交通知 {}", res.order.symbol),
                                subtitle: format!(
                                    "{} {:.0}x @ ${}",
                                    res.order.position_side.label(),
                                    res.order.leverage,
                                    format_price(fill_px)
                                ),
                                body: summary,
                                sound: false,
                            }),
                        }
                    }
                    Ok(res) => OrderExecMsg::Done {
                        ok: false,
                        message: res.risk.reasons.join("；"),
                        switch_tab: None,
                        notification: None,
                    },
                    Err(e) => OrderExecMsg::Done {
                        ok: false,
                        message: e,
                        switch_tab: None,
                        notification: None,
                    },
                },
                Err(e) => OrderExecMsg::Done {
                    ok: false,
                    message: e,
                    switch_tab: None,
                    notification: None,
                },
            };
            let _ = tx.send(msg);
        });
    }

    fn submit_close_side(&mut self, side: PositionSide, live_price: f64) {
        let base_sym = normalize_pair(&self.order_symbol).0;
        let Some(pos) = self
            .positions
            .iter()
            .find(|p| p.symbol == base_sym && p.side == side)
            .cloned()
        else {
            self.feedback = Some((
                false,
                format!("当前没有 {base_sym} {} 持仓可平", side.label()),
            ));
            return;
        };
        let exit_px = if live_price > 0.0 {
            live_price
        } else {
            pos.entry_price
        };
        let parsed_input = self
            .amount_input
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0);
        let close_qty = match parsed_input {
            Some(val) => {
                let q = match self.amount_unit {
                    AmountUnit::Usdt => val / exit_px,
                    AmountUnit::Coin => val,
                };
                if q >= pos.quantity * 0.999 {
                    None
                } else {
                    Some(q)
                }
            }
            None if self.slider_pct >= 0.995 => None,
            None if self.slider_pct > 0.005 => Some(pos.quantity * self.slider_pct as f64),
            None => None, // Default full close if slider at 0
        };
        if let Ok(eng) = PaperEngine::open(&self.db_path) {
            match eng.close_position(
                &pos.symbol,
                pos.side,
                close_qty,
                exit_px,
                "MANUAL_CLOSE",
                "极简平仓",
                &self.risk_cfg,
            ) {
                Ok(t) => {
                    self.feedback = Some((
                        true,
                        format!(
                            "已平{} {} {:.4}，实现盈亏 {:+.2} USDT",
                            if side == PositionSide::Long { "多" } else { "空" },
                            t.symbol,
                            t.quantity,
                            clean_zero(t.realized_pnl)
                        ),
                    ));
                    self.dirty = true;
                    self.symbols_dirty = true;
                }
                Err(e) => self.feedback = Some((false, e)),
            }
        }
    }

    fn close_all_positions(&mut self, prices: &HashMap<String, f64>) {
        if self.positions.is_empty() {
            self.feedback = Some((false, "当前无可平持仓".into()));
            return;
        }
        let Ok(eng) = PaperEngine::open(&self.db_path) else {
            return;
        };
        let positions = self.positions.clone();
        let mut closed = 0usize;
        let mut total_pnl = 0.0;
        for pos in positions {
            let mark = prices.get(&pos.symbol).copied().unwrap_or(pos.entry_price);
            if let Ok(t) = eng.close_position(
                &pos.symbol,
                pos.side,
                None,
                mark,
                "CLOSE_ALL",
                "一键全平",
                &self.risk_cfg,
            ) {
                closed += 1;
                total_pnl += t.realized_pnl;
            }
        }
        self.feedback = Some((
            true,
            format!(
                "已一键平仓 {closed} 笔，合计实现盈亏 {:+.2} USDT",
                clean_zero(total_pnl)
            ),
        ));
        self.dirty = true;
        self.symbols_dirty = true;
    }

    fn spawn_sentinel(&mut self, once: bool, ai_creds: AiCredentials, manual_proxy: Option<String>) {
        if self.sentinel_running || self.sentinel_once_busy {
            return;
        }
        let symbols: Vec<String> = self
            .sentinel_symbols
            .split(',')
            .map(|s| s.trim().to_ascii_uppercase())
            .filter(|s| !s.is_empty())
            .collect();
        if symbols.is_empty() {
            self.feedback = Some((false, "请至少输入一个监控币种（如 BTC,ETH,SOL）".into()));
            return;
        }
        self.save_sentinel_prefs();
        self.symbols_dirty = true;
        let cfg = SentinelConfig {
            symbols,
            exchange: self.sentinel_exchange,
            interval: self.sentinel_interval,
            playbook: self.sentinel_playbook,
            provider: self.sentinel_provider,
            poll_interval_secs: self.sentinel_poll_secs.max(15),
            auto_execute_paper: self.sentinel_auto_paper,
            sign_exchange_dry_run: self.sentinel_dry_run_sign,
            live_exchange_enabled: false,
            manual_proxy,
        };
        let stop = Arc::new(AtomicBool::new(false));
        self.sentinel_stop = Arc::clone(&stop);
        let (tx, rx) = mpsc::channel();
        self.sentinel_rx = Some(rx);
        if once {
            self.sentinel_once_busy = true;
        } else {
            self.sentinel_running = true;
        }
        let db_path = self.db_path.clone();
        std::thread::spawn(move || {
            let paper = match PaperEngine::open(&db_path) {
                Ok(p) => p,
                Err(e) => {
                    let _ = tx.send(SentinelMsg::Error(e));
                    return;
                }
            };
            let mut runner = SentinelRunner::new(cfg, ai_creds);
            if once {
                let reports = runner.run_cycle(&paper);
                let _ = tx.send(SentinelMsg::CycleDone {
                    reports,
                    once_finished: true,
                });
            } else {
                runner.run_forever(&paper, stop, |reports| {
                    let _ = tx.send(SentinelMsg::CycleDone {
                        reports,
                        once_finished: false,
                    });
                });
            }
        });
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        quotes: &HashMap<String, Quote>,
        chart_asset: &str,
        ai_creds: AiCredentials,
        manual_proxy: Option<String>,
    ) -> Option<PaperUiAction> {
        let prices = Self::price_map(quotes);
        if self.dirty || self.last_refresh.elapsed() >= Duration::from_secs(2) {
            self.refresh_snapshot(&prices);
        }
        self.maybe_fetch_orderbook(manual_proxy.clone());
        if self.sentinel_running || self.sentinel_once_busy || self.order_busy || self.orderbook_busy
        {
            ctx.request_repaint_after(Duration::from_millis(350));
        }

        ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
        let mut action = None;

        let base_sym = normalize_pair(&self.order_symbol).0;
        let quote_opt = quotes.get(&base_sym);
        let live_price = quote_opt
            .map(|q| q.price)
            .filter(|p| p.is_finite() && *p > 0.0)
            .or_else(|| {
                self.orderbook
                    .as_ref()
                    .and_then(|b| b.best_bid().or_else(|| b.best_ask()))
            })
            .unwrap_or(0.0);
        let change_pct = quote_opt.map(|q| q.change).unwrap_or(0.0);

        // 1. Compact Header Bar (Symbol selector + 24h change + Account Equity + Chart/More)
        if let Some(a) = self.render_header_bar(
            ui,
            &base_sym,
            change_pct,
            chart_asset,
            &prices,
            live_price,
        ) {
            action = Some(a);
        }

        // Optional collapsible advanced drawer (Equity Curve, Risk Config, Dry-Run signing)
        if self.show_more_drawer {
            self.render_advanced_drawer(ui, &base_sym, live_price);
        }

        // 2. Main Split Trading Card (Left: Foolproof Order Ticket | Right: Live Orderbook)
        Self::show_full_width_card(ui, |ui| {
            let total_w = ui.available_width();
            let gap = 14.0;
            let left_w = ((total_w - gap) * 0.56).floor().max(260.0);
            let right_w = (total_w - gap - left_w).floor().max(200.0);

            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                ui.allocate_ui_with_layout(
                    Vec2::new(left_w, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_min_width(left_w);
                        ui.set_max_width(left_w);
                        ui.spacing_mut().item_spacing.y = 6.0;
                        self.render_order_ticket(ui, &base_sym, live_price, manual_proxy.clone());
                    },
                );
                ui.allocate_ui_with_layout(
                    Vec2::new(right_w, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_min_width(right_w);
                        ui.set_max_width(right_w);
                        ui.spacing_mut().item_spacing.y = 2.0;
                        self.render_orderbook_pane(ui, &base_sym, live_price, change_pct);
                    },
                );
            });
        });

        // 3. Bottom Positions / Open Orders / Bot / Trades Card (Binance-style underline tabs)
        if let Some(a) = self.render_bottom_tabs(ui, &base_sym, &prices, ai_creds, manual_proxy) {
            action = Some(a);
        }

        action
    }

    fn card_frame() -> Frame {
        Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(14.0)
            .inner_margin(egui::Margin::same(12))
    }

    fn subcard_frame() -> Frame {
        Frame::new()
            .fill(SUBCARD)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(10.0)
            .inner_margin(egui::Margin::same(8))
    }

    fn show_full_width_card(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
        Self::card_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
    }

    fn show_full_width_subcard(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui)) {
        Self::subcard_frame().show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
    }

    fn render_header_bar(
        &mut self,
        ui: &mut egui::Ui,
        base_sym: &str,
        change_pct: f64,
        chart_asset: &str,
        prices: &HashMap<String, f64>,
        live_price: f64,
    ) -> Option<PaperUiAction> {
        let mut action = None;
        Self::show_full_width_card(ui, |ui| {
            ui.horizontal(|ui| {
                // Big Pair Selector like "BTCUSDT 永续 ▾"
                egui::ComboBox::from_id_salt("simple_pair_selector")
                    .selected_text(
                        RichText::new(format!("{base_sym}USDT"))
                            .size(16.0)
                            .strong()
                            .color(INK),
                    )
                    .width(126.0)
                    .show_ui(ui, |ui| {
                        for sym in QUICK_SYMBOLS {
                            let px_txt = prices
                                .get(sym)
                                .map(|p| format!("  ${}", format_price(*p)))
                                .unwrap_or_default();
                            if ui
                                .selectable_label(
                                    base_sym == sym,
                                    format!("{sym}USDT{px_txt}"),
                                )
                                .clicked()
                            {
                                self.set_symbol(sym);
                            }
                        }
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.custom_symbol_input)
                                    .hint_text("其他币如 AVAX")
                                    .desired_width(92.0),
                            );
                            if ui.small_button("切换").clicked()
                                && !self.custom_symbol_input.trim().is_empty()
                            {
                                let next = self.custom_symbol_input.clone();
                                self.custom_symbol_input.clear();
                                self.set_symbol(&next);
                            }
                        });
                    });

                Frame::new()
                    .fill(FIELD_BG)
                    .corner_radius(4.0)
                    .inner_margin(egui::Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        ui.label(RichText::new("模拟永续").size(10.5).color(DIM));
                    });

                let chg_col = if change_pct >= 0.0 {
                    LONG_GREEN
                } else {
                    SHORT_RED
                };
                ui.label(
                    RichText::new(format!("{change_pct:+.2}%"))
                        .size(12.5)
                        .strong()
                        .color(chg_col),
                );

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let more_lbl = if self.show_more_drawer {
                        "收起工具"
                    } else {
                        "⋯ 工具"
                    };
                    if ui
                        .small_button(RichText::new(more_lbl).color(if self.show_more_drawer {
                            GOLD
                        } else {
                            DIM
                        }))
                        .on_hover_text("展开资金曲线、风控参数与交易所签名演练")
                        .clicked()
                    {
                        self.show_more_drawer = !self.show_more_drawer;
                    }

                    if ui
                        .small_button("看 K 线")
                        .on_hover_text(format!("跳转到 {base_sym} K 线图"))
                        .clicked()
                    {
                        action = Some(PaperUiAction::OpenChart(base_sym.to_owned()));
                    }

                    if !chart_asset.is_empty() {
                        let chart_base = normalize_pair(chart_asset).0;
                        if chart_base != base_sym
                            && ui
                                .small_button(format!("同步 {chart_base}"))
                                .on_hover_text("切换到当前 K 线正在查看的币种")
                                .clicked()
                        {
                            self.set_symbol(&chart_base);
                        }
                    }

                    if let Some(ref sum) = self.summary {
                        let eq = clean_zero(sum.equity);
                        let ret = clean_zero(sum.total_return_pct);
                        let ret_col = if ret >= 0.0 { LONG_GREEN } else { SHORT_RED };
                        if sum.account.circuit_breaker_tripped
                            && ui
                                .small_button(RichText::new("已熔断·点此解除").color(SHORT_RED))
                                .clicked()
                        {
                            if let Ok(eng) = PaperEngine::open(&self.db_path) {
                                if eng.reset_circuit_breaker().is_ok() {
                                    self.feedback = Some((true, "已解除风控熔断".into()));
                                    self.dirty = true;
                                }
                            }
                        }
                        ui.label(
                            RichText::new(format!("{ret:+.2}%"))
                                .size(11.5)
                                .color(ret_col),
                        );
                        ui.label(
                            RichText::new(format!("模拟总权益 ${eq:.2}"))
                                .size(12.0)
                                .strong()
                                .color(INK),
                        );
                    }
                    let _ = live_price;
                });
            });
        });
        action
    }

    fn render_order_ticket(
        &mut self,
        ui: &mut egui::Ui,
        base_sym: &str,
        live_price: f64,
        manual_proxy: Option<String>,
    ) {
        let cash = self
            .summary
            .as_ref()
            .map(|s| clean_zero(s.account.cash_balance))
            .unwrap_or(10_000.0);
        let long_pos = self
            .positions
            .iter()
            .find(|p| p.symbol == base_sym && p.side == PositionSide::Long)
            .cloned();
        let short_pos = self
            .positions
            .iter()
            .find(|p| p.symbol == base_sym && p.side == PositionSide::Short)
            .cloned();

        // 1. Segmented [开仓] | [平仓]
        Frame::new()
            .fill(WELL)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::same(2))
            .show(ui, |ui| {
                let w = ui.available_width();
                let half = (w - 4.0) * 0.5;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (mode, label) in [(TradeMode::Open, "开仓"), (TradeMode::Close, "平仓")] {
                        let selected = self.trade_mode == mode;
                        let btn = egui::Button::new(
                            RichText::new(label)
                                .size(13.0)
                                .strong()
                                .color(if selected { INK } else { MUTED }),
                        )
                        .fill(if selected {
                            Color32::from_rgb(56, 52, 76)
                        } else {
                            Color32::TRANSPARENT
                        })
                        .stroke(Stroke::NONE)
                        .corner_radius(6.0);
                        if ui.add_sized(Vec2::new(half, 26.0), btn).clicked() {
                            self.trade_mode = mode;
                            self.amount_input.clear();
                            self.slider_pct = if mode == TradeMode::Close { 1.0 } else { 0.25 };
                        }
                    }
                });
            });

        // 2. Pills row: [逐仓] [5x] [Binance]
        ui.horizontal(|ui| {
            let w = ui.available_width();
            let third = ((w - 12.0) / 3.0).floor().max(60.0);
            ui.spacing_mut().item_spacing.x = 6.0;

            let iso_btn = egui::Button::new(RichText::new("逐仓").size(12.0).color(INK))
                .fill(FIELD_BG)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(6.0)
                .sense(egui::Sense::hover());
            ui.add_sized(Vec2::new(third, 24.0), iso_btn)
                .on_hover_text("逐仓保证金模式：单笔风险独立核算");

            egui::ComboBox::from_id_salt("simple_lev_cb")
                .selected_text(
                    RichText::new(format!("{:.0}x", self.order_leverage))
                        .size(12.0)
                        .strong()
                        .color(INK),
                )
                .width(third)
                .show_ui(ui, |ui| {
                    for lev in LEVERAGE_PRESETS {
                        if ui
                            .selectable_label(
                                (self.order_leverage - lev).abs() < 0.01,
                                format!("{lev:.0}x 杠杆"),
                            )
                            .clicked()
                        {
                            self.order_leverage = lev;
                        }
                    }
                });

            egui::ComboBox::from_id_salt("simple_ex_cb")
                .selected_text(RichText::new(self.order_exchange.label()).size(12.0).color(INK))
                .width(third)
                .show_ui(ui, |ui| {
                    for ex in ExchangeKind::ALL {
                        if ui
                            .selectable_label(self.order_exchange == ex, ex.label())
                            .clicked()
                        {
                            self.order_exchange = ex;
                            self.last_book_fetch = Instant::now() - Duration::from_secs(60);
                        }
                    }
                });
        });

        // 3. Order Type Selector (市价单 / 限价单)
        if self.trade_mode == TradeMode::Open {
            egui::ComboBox::from_id_salt("simple_order_type_cb")
                .selected_text(
                    RichText::new(match self.order_type {
                        OrderType::Market => "市价单（即时按盘口成交）",
                        OrderType::Limit => "限价单（指定价格挂单）",
                    })
                    .size(12.5)
                    .color(INK),
                )
                .width(ui.available_width())
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(
                            self.order_type == OrderType::Market,
                            "市价单 — 最快最简单，直接按盘口成交",
                        )
                        .clicked()
                    {
                        self.order_type = OrderType::Market;
                    }
                    if ui
                        .selectable_label(
                            self.order_type == OrderType::Limit,
                            "限价单 — 设定心仪价格等待成交",
                        )
                        .clicked()
                    {
                        self.order_type = OrderType::Limit;
                        if self.order_limit_price.trim().is_empty() && live_price > 0.0 {
                            self.order_limit_price = format_price(live_price);
                        }
                    }
                });

            // 4. Limit Price Row + [最优价] button (only shown in Limit mode!)
            if self.order_type == OrderType::Limit {
                ui.horizontal(|ui| {
                    let bbo_w = 64.0;
                    let input_w = (ui.available_width() - bbo_w - 6.0).max(100.0);
                    ui.add_sized(
                        Vec2::new(input_w, 32.0),
                        egui::TextEdit::singleline(&mut self.order_limit_price)
                            .hint_text("委托价格 (USDT)")
                            .vertical_align(egui::Align::Center),
                    );
                    let best_btn = egui::Button::new(RichText::new("最优价").size(12.0).strong().color(INK))
                        .fill(FIELD_BG)
                        .stroke(Stroke::new(1.2_f32, INK))
                        .corner_radius(7.0);
                    if ui.add_sized(Vec2::new(bbo_w, 32.0), best_btn).clicked() {
                        let best = self
                            .orderbook
                            .as_ref()
                            .and_then(|b| b.best_bid().or_else(|| b.best_ask()))
                            .unwrap_or(live_price);
                        if best > 0.0 {
                            self.order_limit_price = format_price(best);
                        }
                    }
                });
            }
        }

        // 5. Quantity / Amount Input + Unit Toggle (USDT / Coin)
        let entry_ref = match (self.trade_mode, self.order_type) {
            (TradeMode::Open, OrderType::Limit) => self
                .order_limit_price
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| *v > 0.0)
                .unwrap_or(live_price),
            _ => live_price,
        };
        let max_open_usdt = (cash * 0.95 * self.order_leverage).max(0.0);

        ui.horizontal(|ui| {
            let unit_w = 66.0;
            let input_w = (ui.available_width() - unit_w - 6.0).max(100.0);
            let hint = match (self.trade_mode, self.amount_unit) {
                (TradeMode::Open, AmountUnit::Usdt) => {
                    if self.slider_pct > 0.005 {
                        format!("约 {:.0} USDT ({:.0}%)", max_open_usdt * self.slider_pct as f64, self.slider_pct * 100.0)
                    } else {
                        "下单金额 (USDT)".into()
                    }
                }
                (TradeMode::Open, AmountUnit::Coin) => {
                    if self.slider_pct > 0.005 && entry_ref > 0.0 {
                        format!(
                            "约 {:.4} {base_sym} ({:.0}%)",
                            (max_open_usdt * self.slider_pct as f64) / entry_ref,
                            self.slider_pct * 100.0
                        )
                    } else {
                        format!("下单数量 ({base_sym})")
                    }
                }
                (TradeMode::Close, _) => format!("平仓比例 {:.0}%（留空按滑块）", self.slider_pct * 100.0),
            };
            let edit = ui.add_sized(
                Vec2::new(input_w, 30.0),
                egui::TextEdit::singleline(&mut self.amount_input)
                    .hint_text(hint)
                    .vertical_align(egui::Align::Center),
            );
            if edit.changed() && !self.amount_input.trim().is_empty() {
                // Keep slider synced loosely if user types USDT amount
                if let Ok(v) = self.amount_input.trim().parse::<f64>() {
                    if self.trade_mode == TradeMode::Open && max_open_usdt > 0.0 {
                        let usdt_v = match self.amount_unit {
                            AmountUnit::Usdt => v,
                            AmountUnit::Coin => v * entry_ref,
                        };
                        self.slider_pct = (usdt_v / max_open_usdt).clamp(0.0, 1.0) as f32;
                    }
                }
            }
            let unit_lbl = match self.amount_unit {
                AmountUnit::Usdt => "USDT".to_owned(),
                AmountUnit::Coin => base_sym.to_owned(),
            };
            let unit_btn = egui::Button::new(RichText::new(unit_lbl).size(12.0).strong().color(INK))
                .fill(FIELD_BG)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(7.0);
            if ui
                .add_sized(Vec2::new(unit_w, 30.0), unit_btn)
                .on_hover_text("点击切换按 USDT 金额 或 按币种数量 输入")
                .clicked()
            {
                self.amount_unit = match self.amount_unit {
                    AmountUnit::Usdt => AmountUnit::Coin,
                    AmountUnit::Coin => AmountUnit::Usdt,
                };
                self.amount_input.clear();
            }
        });

        // 6. Binance-style 5-diamond percentage slider (0% · 25% · 50% · 75% · 100%)
        if diamond_pct_slider(ui, &mut self.slider_pct) {
            self.amount_input.clear();
        }

        // 7. Available Balance + Gold [+] Reset/Top-up button
        ui.horizontal(|ui| {
            ui.label(RichText::new("可用").size(12.0).color(MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let plus_btn = egui::Button::new(
                    RichText::new("+")
                        .size(12.5)
                        .strong()
                        .color(Color32::from_rgb(20, 18, 28)),
                )
                .fill(GOLD)
                .stroke(Stroke::NONE)
                .corner_radius(9.0);
                if ui
                    .add_sized(Vec2::new(18.0, 18.0), plus_btn)
                    .on_hover_text("一键重置模拟账户资金为 $10,000 USDT")
                    .clicked()
                {
                    if let Ok(eng) = PaperEngine::open(&self.db_path) {
                        match eng.reset_account(10_000.0) {
                            Ok(()) => {
                                self.feedback = Some((true, "已重置模拟账户资金为 $10,000 USDT".into()));
                                self.dirty = true;
                                self.symbols_dirty = true;
                            }
                            Err(e) => self.feedback = Some((false, e)),
                        }
                    }
                }
                ui.label(
                    RichText::new(format!("{cash:.2} USDT"))
                        .size(12.5)
                        .strong()
                        .color(INK),
                );
            });
        });

        // 8. Optional TP/SL checkbox (hidden by default for zero-friction UX!)
        if self.trade_mode == TradeMode::Open {
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.enable_tpsl, RichText::new("止盈/止损").size(12.0).color(DIM));
                if self.enable_tpsl && entry_ref > 0.0 {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button("做空 2R")
                            .on_hover_text("按当前价自动填 +2% 止损 / -4% 止盈")
                            .clicked()
                        {
                            self.order_sl = format_price(entry_ref * 1.02);
                            self.order_tp = format_price(entry_ref * 0.96);
                        }
                        if ui
                            .small_button("做多 2R")
                            .on_hover_text("按当前价自动填 -2% 止损 / +4% 止盈")
                            .clicked()
                        {
                            self.order_sl = format_price(entry_ref * 0.98);
                            self.order_tp = format_price(entry_ref * 1.04);
                        }
                    });
                }
            });
            if self.enable_tpsl {
                ui.columns(2, |cols| {
                    cols[0].add_sized(
                        Vec2::new(cols[0].available_width(), 28.0),
                        egui::TextEdit::singleline(&mut self.order_tp)
                            .hint_text("止盈价 TP")
                            .vertical_align(egui::Align::Center),
                    );
                    cols[1].add_sized(
                        Vec2::new(cols[1].available_width(), 28.0),
                        egui::TextEdit::singleline(&mut self.order_sl)
                            .hint_text("止损价 SL")
                            .vertical_align(egui::Align::Center),
                    );
                });
            }
        }

        // Compute preview notional & required margin
        let order_notional = match self
            .amount_input
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0)
        {
            Some(v) => match self.amount_unit {
                AmountUnit::Usdt => v,
                AmountUnit::Coin => v * entry_ref,
            },
            None => max_open_usdt * self.slider_pct as f64,
        };
        let req_margin = order_notional / self.order_leverage.max(1.0);

        ui.add_space(2.0);

        // 9. Big Green [开多 看涨] & Big Red [开空 看跌] Buttons (or Close buttons in Close mode)
        match self.trade_mode {
            TradeMode::Open => {
                kv_line(ui, "可开", &format!("{max_open_usdt:.2} USDT"), INK);
                kv_line(ui, "预计保证金", &format!("{req_margin:.2} USDT"), DIM);
                if big_action_button(
                    ui,
                    if self.order_busy { "下单中…" } else { "开多" },
                    "看涨",
                    LONG_GREEN,
                    !self.order_busy,
                ) {
                    self.submit_open_side(PositionSide::Long, live_price, cash, manual_proxy.clone());
                }

                ui.add_space(4.0);
                kv_line(ui, "可开", &format!("{max_open_usdt:.2} USDT"), INK);
                kv_line(ui, "预计保证金", &format!("{req_margin:.2} USDT"), DIM);
                if big_action_button(
                    ui,
                    if self.order_busy { "下单中…" } else { "开空" },
                    "看跌",
                    SHORT_RED,
                    !self.order_busy,
                ) {
                    self.submit_open_side(PositionSide::Short, live_price, cash, manual_proxy);
                }
            }
            TradeMode::Close => {
                let long_qty = long_pos.as_ref().map(|p| p.quantity).unwrap_or(0.0);
                let short_qty = short_pos.as_ref().map(|p| p.quantity).unwrap_or(0.0);
                kv_line(ui, "可平多仓", &format!("{long_qty:.5} {base_sym}"), LONG_GREEN);
                if big_action_button(
                    ui,
                    "平多",
                    &format!("平 {:.0}%", (self.slider_pct * 100.0).max(1.0)),
                    LONG_GREEN,
                    long_qty > 0.0,
                ) {
                    self.submit_close_side(PositionSide::Long, live_price);
                }

                ui.add_space(6.0);
                kv_line(ui, "可平空仓", &format!("{short_qty:.5} {base_sym}"), SHORT_RED);
                if big_action_button(
                    ui,
                    "平空",
                    &format!("平 {:.0}%", (self.slider_pct * 100.0).max(1.0)),
                    SHORT_RED,
                    short_qty > 0.0,
                ) {
                    self.submit_close_side(PositionSide::Short, live_price);
                }
            }
        }

        if let Some((ok, ref msg)) = self.feedback {
            ui.add_space(2.0);
            ui.label(
                RichText::new(msg)
                    .size(11.5)
                    .color(if ok { LONG_GREEN } else { SHORT_RED }),
            );
        }
    }

    fn render_orderbook_pane(
        &mut self,
        ui: &mut egui::Ui,
        base_sym: &str,
        live_price: f64,
        change_pct: f64,
    ) {
        let ex_label = self
            .orderbook
            .as_ref()
            .map(|b| b.exchange.label())
            .unwrap_or_else(|| self.order_exchange.label());

        ui.horizontal(|ui| {
            ui.label(RichText::new("实时盘口").size(11.5).strong().color(DIM));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(ex_label).size(11.0).color(MUTED));
            });
        });

        ui.horizontal(|ui| {
            ui.label(RichText::new("价格 (USDT)").size(10.5).color(MUTED));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new("数量 (USDT)").size(10.5).color(MUTED));
            });
        });

        let levels = 7usize;
        let book_opt = self.orderbook.clone();
        let (asks, bids) = match book_opt {
            Some(b) if b.symbol == base_sym && !b.asks.is_empty() && !b.bids.is_empty() => {
                let mut a: Vec<(f64, f64)> = b
                    .asks
                    .iter()
                    .take(levels)
                    .map(|l| (l.price, l.price * l.size))
                    .collect();
                a.reverse(); // highest ask at top, best ask nearest mid price
                let bd: Vec<(f64, f64)> = b
                    .bids
                    .iter()
                    .take(levels)
                    .map(|l| (l.price, l.price * l.size))
                    .collect();
                (a, bd)
            }
            _ => (Vec::new(), Vec::new()),
        };

        let max_vol = asks
            .iter()
            .chain(bids.iter())
            .map(|(_, v)| *v)
            .fold(1.0_f64, f64::max);

        let mut clicked_price: Option<f64> = None;

        // Asks (Red)
        if asks.is_empty() {
            for _ in 0..levels {
                orderbook_placeholder_row(ui, SHORT_RED);
            }
        } else {
            for &(px, vol_usdt) in &asks {
                if orderbook_row(ui, px, vol_usdt, (vol_usdt / max_vol) as f32, SHORT_RED, SHORT_RED_BG) {
                    clicked_price = Some(px);
                }
            }
        }

        // Center Last Price Banner
        ui.add_space(4.0);
        let mid_col = if change_pct >= 0.0 {
            LONG_GREEN
        } else {
            SHORT_RED
        };
        let display_px = if live_price > 0.0 {
            format_price(live_price)
        } else {
            "—".into()
        };
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(&display_px).size(19.0).strong().color(mid_col));
            if let Some(ref b) = self.orderbook {
                if let (Some(bid), Some(ask)) = (b.best_bid(), b.best_ask()) {
                    ui.label(
                        RichText::new(format!("标记 {}", format_price((bid + ask) * 0.5)))
                            .size(10.5)
                            .color(MUTED),
                    );
                }
            }
        });
        ui.add_space(4.0);

        // Bids (Green)
        if bids.is_empty() {
            for _ in 0..levels {
                orderbook_placeholder_row(ui, LONG_GREEN);
            }
        } else {
            for &(px, vol_usdt) in &bids {
                if orderbook_row(ui, px, vol_usdt, (vol_usdt / max_vol) as f32, LONG_GREEN, LONG_GREEN_BG) {
                    clicked_price = Some(px);
                }
            }
        }

        if let Some(px) = clicked_price {
            self.order_type = OrderType::Limit;
            self.order_limit_price = format_price(px);
        }

        // Bid/Ask Imbalance Bar at bottom of orderbook
        ui.add_space(6.0);
        let bid_sum: f64 = bids.iter().map(|(_, v)| *v).sum();
        let ask_sum: f64 = asks.iter().map(|(_, v)| *v).sum();
        let total = bid_sum + ask_sum;
        let bid_ratio = if total > 0.0 {
            (bid_sum / total).clamp(0.05, 0.95) as f32
        } else {
            0.5
        };
        let ask_ratio = 1.0 - bid_ratio;

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{:.1}%", bid_ratio * 100.0))
                    .size(10.5)
                    .color(LONG_GREEN),
            );
            let bar_w = (ui.available_width() - 42.0).max(40.0);
            let (rect, _) = ui.allocate_exact_size(Vec2::new(bar_w, 6.0), egui::Sense::hover());
            let painter = ui.painter();
            let split_x = rect.left() + rect.width() * bid_ratio;
            painter.rect_filled(
                egui::Rect::from_min_max(rect.min, egui::pos2(split_x - 1.0, rect.bottom())),
                2.0,
                LONG_GREEN,
            );
            painter.rect_filled(
                egui::Rect::from_min_max(egui::pos2(split_x + 1.0, rect.top()), rect.max),
                2.0,
                SHORT_RED,
            );
            ui.label(
                RichText::new(format!("{:.1}%", ask_ratio * 100.0))
                    .size(10.5)
                    .color(SHORT_RED),
            );
        });
    }

    fn render_bottom_tabs(
        &mut self,
        ui: &mut egui::Ui,
        base_sym: &str,
        prices: &HashMap<String, f64>,
        ai_creds: AiCredentials,
        manual_proxy: Option<String>,
    ) -> Option<PaperUiAction> {
        let mut action = None;
        Self::show_full_width_card(ui, |ui| {
            // Binance-style underline tabs
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                for (tab, label) in [
                    (
                        BottomSubTab::Positions,
                        format!("持有仓位 ({})", self.positions.len()),
                    ),
                    (
                        BottomSubTab::Orders,
                        format!("当前委托 ({})", self.open_orders.len()),
                    ),
                    (
                        BottomSubTab::Bot,
                        if self.sentinel_running {
                            "交易机器人 ●".to_owned()
                        } else {
                            "交易机器人".to_owned()
                        },
                    ),
                    (
                        BottomSubTab::Trades,
                        format!("历史成交 ({})", self.trades.len()),
                    ),
                ] {
                    let active = self.bottom_tab == tab;
                    let resp = ui.add(
                        egui::Button::new(
                            RichText::new(label)
                                .size(13.0)
                                .strong()
                                .color(if active { INK } else { MUTED }),
                        )
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::NONE),
                    );
                    if active {
                        let r = resp.rect;
                        ui.painter().rect_filled(
                            egui::Rect::from_min_max(
                                egui::pos2(r.left() + 4.0, r.bottom() + 1.0),
                                egui::pos2(r.right() - 4.0, r.bottom() + 3.5),
                            ),
                            1.5,
                            GOLD,
                        );
                    }
                    if resp.clicked() {
                        self.bottom_tab = tab;
                    }
                }
            });
            ui.separator();

            match self.bottom_tab {
                BottomSubTab::Positions => {
                    ui.horizontal(|ui| {
                        ui.checkbox(
                            &mut self.hide_other_symbols,
                            RichText::new("隐藏其他合约").size(11.5).color(DIM),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    !self.positions.is_empty(),
                                    egui::Button::new(RichText::new("一键平仓").size(11.5).color(INK))
                                        .fill(FIELD_BG)
                                        .corner_radius(6.0),
                                )
                                .clicked()
                            {
                                self.close_all_positions(prices);
                            }
                        });
                    });

                    let visible: Vec<PaperPosition> = self
                        .positions
                        .iter()
                        .filter(|p| !self.hide_other_symbols || p.symbol == base_sym)
                        .cloned()
                        .collect();

                    if visible.is_empty() {
                        ui.vertical_centered(|ui| {
                            ui.add_space(10.0);
                            ui.label(
                                RichText::new("暂无持仓 — 拖动上方滑块，点「开多」或「开空」即可 1 秒开仓")
                                    .size(12.0)
                                    .color(MUTED),
                            );
                            ui.add_space(10.0);
                        });
                    } else {
                        for pos in visible {
                            let mark = prices.get(&pos.symbol).copied().unwrap_or(pos.entry_price);
                            let upnl = clean_zero(pos.unrealized_pnl(mark));
                            let roe = clean_zero(pos.roe_pct(mark));
                            let pnl_col = if upnl >= 0.0 { LONG_GREEN } else { SHORT_RED };
                            let side_col = if pos.side == PositionSide::Long {
                                LONG_GREEN
                            } else {
                                SHORT_RED
                            };
                            let side_badge = if pos.side == PositionSide::Long {
                                "多"
                            } else {
                                "空"
                            };

                            Self::show_full_width_subcard(ui, |ui| {
                                ui.horizontal(|ui| {
                                    Frame::new()
                                        .fill(side_col)
                                        .corner_radius(4.0)
                                        .inner_margin(egui::Margin::symmetric(5, 1))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(side_badge)
                                                    .size(11.0)
                                                    .strong()
                                                    .color(Color32::WHITE),
                                            );
                                        });
                                    ui.label(
                                        RichText::new(format!("{}USDT 永续", pos.symbol))
                                            .size(13.5)
                                            .strong()
                                            .color(INK),
                                    );
                                    Frame::new()
                                        .fill(FIELD_BG)
                                        .corner_radius(4.0)
                                        .inner_margin(egui::Margin::symmetric(5, 1))
                                        .show(ui, |ui| {
                                            ui.label(
                                                RichText::new(format!("逐仓 {:.0}x", pos.leverage))
                                                    .size(10.5)
                                                    .color(DIM),
                                            );
                                        });

                                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(format!("{upnl:+.2} USDT ({roe:+.2}%)"))
                                                .size(13.5)
                                                .strong()
                                                .color(pnl_col),
                                        );
                                    });
                                });

                                ui.columns(3, |cols| {
                                    cols[0].label(
                                        RichText::new(format!(
                                            "持仓 {:.4} {} · 均价 ${}",
                                            pos.quantity,
                                            pos.symbol,
                                            format_price(pos.entry_price)
                                        ))
                                        .size(11.0)
                                        .color(DIM),
                                    );
                                    cols[1].label(
                                        RichText::new(format!(
                                            "现价 ${} · 强平 ${}",
                                            format_price(mark),
                                            format_price(pos.liquidation_price)
                                        ))
                                        .size(11.0)
                                        .color(DIM),
                                    );
                                    cols[2].label(
                                        RichText::new(format!(
                                            "保证金 ${:.2} · SL {} / TP {}",
                                            pos.margin_used,
                                            pos.stop_loss
                                                .map(format_price)
                                                .unwrap_or_else(|| "—".into()),
                                            pos.take_profit
                                                .map(format_price)
                                                .unwrap_or_else(|| "—".into())
                                        ))
                                        .size(11.0)
                                        .color(MUTED),
                                    );
                                });

                                ui.horizontal(|ui| {
                                    if ui.small_button("看 K 线").clicked() {
                                        action = Some(PaperUiAction::OpenChart(pos.symbol.clone()));
                                    }
                                    if ui.small_button("平仓 50%").clicked() {
                                        if let Ok(eng) = PaperEngine::open(&self.db_path) {
                                            match eng.close_position(
                                                &pos.symbol,
                                                pos.side,
                                                Some(pos.quantity * 0.5),
                                                mark,
                                                "PARTIAL_CLOSE",
                                                "快捷平仓 50%",
                                                &self.risk_cfg,
                                            ) {
                                                Ok(t) => {
                                                    self.feedback = Some((
                                                        true,
                                                        format!(
                                                            "已平仓 50% {}，实现盈亏 {:+.2} USDT",
                                                            t.symbol,
                                                            clean_zero(t.realized_pnl)
                                                        ),
                                                    ));
                                                    self.dirty = true;
                                                }
                                                Err(e) => self.feedback = Some((false, e)),
                                            }
                                        }
                                    }
                                    if ui
                                        .small_button(RichText::new("市价全平").color(SHORT_RED))
                                        .clicked()
                                    {
                                        if let Ok(eng) = PaperEngine::open(&self.db_path) {
                                            match eng.close_position(
                                                &pos.symbol,
                                                pos.side,
                                                None,
                                                mark,
                                                "MANUAL_CLOSE",
                                                "一键市价全平",
                                                &self.risk_cfg,
                                            ) {
                                                Ok(t) => {
                                                    self.feedback = Some((
                                                        true,
                                                        format!(
                                                            "已全平 {}，实现盈亏 {:+.2} USDT",
                                                            t.symbol,
                                                            clean_zero(t.realized_pnl)
                                                        ),
                                                    ));
                                                    self.dirty = true;
                                                    self.symbols_dirty = true;
                                                }
                                                Err(e) => self.feedback = Some((false, e)),
                                            }
                                        }
                                    }
                                });
                            });
                        }
                    }
                }
                BottomSubTab::Orders => {
                    let visible: Vec<PaperOrder> = self
                        .open_orders
                        .iter()
                        .filter(|o| !self.hide_other_symbols || o.symbol == base_sym)
                        .cloned()
                        .collect();
                    if visible.is_empty() {
                        ui.label(RichText::new("当前无限价委托").size(12.0).color(MUTED));
                    } else {
                        for ord in visible {
                            Self::show_full_width_subcard(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    let col = if ord.position_side == PositionSide::Long {
                                        LONG_GREEN
                                    } else {
                                        SHORT_RED
                                    };
                                    ui.label(
                                        RichText::new(format!(
                                            "{}USDT {} {:.0}x",
                                            ord.symbol,
                                            ord.position_side.label(),
                                            ord.leverage
                                        ))
                                        .strong()
                                        .color(col),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "委托价 ${} · 数量 {:.4}",
                                            format_price(ord.limit_price.unwrap_or(0.0)),
                                            ord.quantity
                                        ))
                                        .size(11.5)
                                        .color(DIM),
                                    );
                                    if ui.small_button("看 K 线").clicked() {
                                        action = Some(PaperUiAction::OpenChart(ord.symbol.clone()));
                                    }
                                    if ui
                                        .small_button(RichText::new("撤单").color(SHORT_RED))
                                        .clicked()
                                    {
                                        if let Ok(eng) = PaperEngine::open(&self.db_path) {
                                            if eng.cancel_order(ord.id).unwrap_or(false) {
                                                self.feedback =
                                                    Some((true, format!("已撤单 #{}", ord.id)));
                                                self.dirty = true;
                                                self.symbols_dirty = true;
                                            }
                                        }
                                    }
                                });
                            });
                        }
                    }
                }
                BottomSubTab::Bot => {
                    if let Some(a) = self.render_bot_tab(ui, ai_creds, manual_proxy) {
                        action = Some(a);
                    }
                }
                BottomSubTab::Trades => {
                    if self.trades.is_empty() {
                        ui.label(RichText::new("暂无成交记录").size(12.0).color(MUTED));
                    } else {
                        for t in self.trades.iter().take(15) {
                            let rpnl = clean_zero(t.realized_pnl);
                            let pnl_col = if rpnl > 0.0 {
                                LONG_GREEN
                            } else if rpnl < 0.0 {
                                SHORT_RED
                            } else {
                                MUTED
                            };
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(beijing_hms(t.executed_ms))
                                        .size(11.0)
                                        .color(MUTED),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "{}USDT {} [{}]",
                                        t.symbol,
                                        t.position_side.label(),
                                        t.action
                                    ))
                                    .size(11.5)
                                    .color(INK),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "量 {:.4} @ ${} · 费 ${:.2}",
                                        t.quantity,
                                        format_price(t.price),
                                        t.fee_usd
                                    ))
                                    .size(11.5)
                                    .color(DIM),
                                );
                                if t.action != "OPEN" {
                                    ui.label(
                                        RichText::new(format!("{rpnl:+.2} USDT"))
                                            .size(11.5)
                                            .strong()
                                            .color(pnl_col),
                                    );
                                }
                            });
                        }
                    }
                }
            }
        });
        action
    }

    fn render_bot_tab(
        &mut self,
        ui: &mut egui::Ui,
        ai_creds: AiCredentials,
        manual_proxy: Option<String>,
    ) -> Option<PaperUiAction> {
        let mut action = None;
        let mut prefs_changed = false;

        ui.horizontal_wrapped(|ui| {
            let (st_text, st_col) = if self.sentinel_running {
                ("● 24/7 自动盯盘中", LONG_GREEN)
            } else if self.sentinel_once_busy {
                ("● 巡检中…", ACCENT_CYAN)
            } else {
                ("○ 待机", MUTED)
            };
            ui.label(RichText::new(st_text).size(12.5).strong().color(st_col));

            let can_once = !self.sentinel_running && !self.sentinel_once_busy;
            if ui
                .add_enabled(can_once, egui::Button::new("立即巡检一次"))
                .clicked()
            {
                self.spawn_sentinel(true, ai_creds.clone(), manual_proxy.clone());
            }
            if self.sentinel_running {
                if ui
                    .button(RichText::new("停止机器人").color(SHORT_RED).strong())
                    .clicked()
                {
                    self.stop_background();
                }
            } else if ui
                .add_enabled(
                    !self.sentinel_once_busy,
                    egui::Button::new(RichText::new("启动 24/7 机器人").color(LONG_GREEN).strong()),
                )
                .clicked()
            {
                self.spawn_sentinel(false, ai_creds, manual_proxy);
            }
            if ui
                .checkbox(&mut self.sentinel_auto_paper, "信号自动模拟下单")
                .changed()
            {
                prefs_changed = true;
            }
        });

        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("监控").size(11.5).color(DIM));
            if ui
                .add(egui::TextEdit::singleline(&mut self.sentinel_symbols).desired_width(120.0))
                .changed()
            {
                self.symbols_dirty = true;
                prefs_changed = true;
            }
            ui.label(RichText::new("周期").size(11.5).color(DIM));
            for tf in [KlineInterval::M15, KlineInterval::H1, KlineInterval::H4] {
                if ui
                    .selectable_label(self.sentinel_interval == tf, tf.label())
                    .clicked()
                {
                    self.sentinel_interval = tf;
                    prefs_changed = true;
                }
            }
            ui.label(RichText::new("策略").size(11.5).color(DIM));
            for pb in PlaybookKind::ALL {
                if ui
                    .selectable_label(self.sentinel_playbook == pb, pb.label())
                    .clicked()
                {
                    self.sentinel_playbook = pb;
                    prefs_changed = true;
                }
            }
            let prev_provider = self.sentinel_provider;
            egui::ComboBox::from_id_salt("bot_provider_cb")
                .selected_text(self.sentinel_provider.label())
                .show_ui(ui, |ui| {
                    for p in AiProviderKind::ALL {
                        ui.selectable_value(&mut self.sentinel_provider, p, p.label());
                    }
                });
            if self.sentinel_provider != prev_provider {
                prefs_changed = true;
            }
        });

        if prefs_changed {
            self.save_sentinel_prefs();
        }

        ui.label(
            RichText::new(format!("最新巡检：{}", self.last_cycle_summary))
                .size(11.0)
                .color(DIM),
        );

        if !self.signals.is_empty() {
            ui.add_space(4.0);
            let signals = self.signals.clone();
            for s in signals.iter().take(8) {
                let act_col = match s.action.as_str() {
                    "OPEN_LONG" => LONG_GREEN,
                    "OPEN_SHORT" => SHORT_RED,
                    "CLOSE_LONG" | "CLOSE_SHORT" => GOLD,
                    _ => MUTED,
                };
                Self::show_full_width_subcard(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(
                            RichText::new(beijing_hms(s.timestamp_ms))
                                .size(10.5)
                                .color(MUTED),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{} {} ({:.0}%)",
                                s.symbol,
                                s.action,
                                s.confidence * 100.0
                            ))
                            .strong()
                            .size(11.5)
                            .color(act_col),
                        );
                        ui.label(
                            RichText::new(format!("{} -> {}", s.ai_provider, s.execution_status))
                                .size(10.5)
                                .color(ACCENT_VIOLET),
                        );
                        if ui.small_button("看 K 线").clicked() {
                            action = Some(PaperUiAction::OpenChart(s.symbol.clone()));
                        }
                    });
                    if !s.rationale.is_empty() {
                        ui.label(RichText::new(&s.rationale).size(11.0).color(DIM));
                    }
                });
            }
        }
        action
    }

    fn render_advanced_drawer(&mut self, ui: &mut egui::Ui, base_sym: &str, live_price: f64) {
        Self::show_full_width_card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("进阶工具：资金曲线 · 风控参数 · 交易所签名演练")
                        .size(13.0)
                        .strong()
                        .color(ACCENT_LAVENDER),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("重置 $10k").clicked() {
                        if let Ok(eng) = PaperEngine::open(&self.db_path) {
                            if eng.reset_account(10_000.0).is_ok() {
                                self.feedback = Some((true, "模拟账户已重置为 $10,000".into()));
                                self.dirty = true;
                                self.symbols_dirty = true;
                            }
                        }
                    }
                    if ui.small_button("Dry-Run 签名演练").clicked() {
                        let creds = ExchangeCredentials::from_env(self.order_exchange)
                            .unwrap_or_else(|| {
                                ExchangeCredentials::new(
                                    "DEMO_KEY_ENV_UNSET",
                                    "DEMO_SECRET_ENV_UNSET",
                                    (self.order_exchange == ExchangeKind::Okx)
                                        .then(|| "DEMO_PASS".into()),
                                )
                            });
                        let req = OrderRequest {
                            exchange: self.order_exchange,
                            symbol: base_sym.to_owned(),
                            side: OrderSide::Buy,
                            order_type: OrderType::Limit,
                            quantity: 0.01,
                            price: Some(live_price.max(1.0)),
                            time_in_force: TimeInForce::Gtc,
                            reduce_only: false,
                            client_order_id: Some(format!(
                                "vd-dry-{}",
                                chrono::Utc::now().timestamp()
                            )),
                        };
                        if let Ok(signed) = build_signed_order_request(
                            &req,
                            &creds,
                            chrono::Utc::now().timestamp_millis(),
                            true,
                        ) {
                            self.dry_run_preview =
                                serde_json::to_string_pretty(&signed.redacted()).ok();
                        }
                    }
                });
            });

            if let Some(ref sum) = self.summary {
                self.render_equity_curve(ui, sum.account.initial_capital);
            }

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("机器人风控:").size(11.5).color(DIM));
                ui.label("单笔风险%");
                ui.add(
                    egui::DragValue::new(&mut self.risk_cfg.max_risk_per_trade_pct)
                        .speed(0.1)
                        .range(0.1..=10.0)
                        .suffix("%"),
                );
                ui.label("最大回撤%");
                ui.add(
                    egui::DragValue::new(&mut self.risk_cfg.max_drawdown_pct)
                        .speed(0.5)
                        .range(1.0..=50.0)
                        .suffix("%"),
                );
                ui.label("日亏熔断%");
                ui.add(
                    egui::DragValue::new(&mut self.risk_cfg.daily_loss_limit_pct)
                        .speed(0.5)
                        .range(0.5..=30.0)
                        .suffix("%"),
                );
                ui.checkbox(&mut self.risk_cfg.require_stop_loss, "机器人强制止损");
                if ui.small_button("保存风控").clicked() {
                    if let Ok(eng) = PaperEngine::open(&self.db_path) {
                        if eng.save_risk_config(&self.risk_cfg).is_ok() {
                            self.risk_cfg = self.risk_cfg.sanitized();
                            self.feedback = Some((true, "风控参数已保存（与 CLI 哨兵共享）".into()));
                        }
                    }
                }
            });

            if let Some(ref preview) = self.dry_run_preview.clone() {
                Self::show_full_width_subcard(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("签名演练报文（仅 Dry-Run，不发实盘）")
                                .size(11.0)
                                .color(ACCENT_LAVENDER),
                        );
                        if ui.small_button("关闭").clicked() {
                            self.dry_run_preview = None;
                        }
                    });
                    ui.add(
                        egui::TextEdit::multiline(&mut preview.clone())
                            .font(egui::TextStyle::Monospace)
                            .desired_rows(4)
                            .desired_width(f32::INFINITY)
                            .interactive(false),
                    );
                });
            }
        });
    }

    fn render_equity_curve(&self, ui: &mut egui::Ui, initial_capital: f64) {
        let desired = Vec2::new(ui.available_width(), 82.0);
        let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect(
            rect,
            8.0,
            WELL,
            Stroke::new(1.0_f32, BORDER_SUBTLE),
            egui::StrokeKind::Inside,
        );

        let points = &self.curve;
        if points.len() < 2 {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "模拟资金曲线（首次成交后自动绘制）",
                egui::FontId::proportional(11.0),
                MUTED,
            );
            return;
        }

        let inner = rect.shrink2(Vec2::new(10.0, 14.0));
        let mut min_eq = initial_capital;
        let mut max_eq = initial_capital;
        for pt in points {
            min_eq = min_eq.min(pt.equity);
            max_eq = max_eq.max(pt.equity);
        }
        let span = (max_eq - min_eq).max(initial_capital * 0.01).max(1.0);
        let pad = span * 0.12;
        let lo = min_eq - pad;
        let hi = max_eq + pad;
        let y_of = |eq: f64| -> f32 {
            let norm = ((eq - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
            inner.bottom() - norm * inner.height()
        };

        let n = (points.len() - 1).max(1) as f32;
        let coords: Vec<egui::Pos2> = points
            .iter()
            .enumerate()
            .map(|(i, pt)| {
                let x = inner.left() + (i as f32 / n) * inner.width();
                egui::pos2(x, y_of(pt.equity))
            })
            .collect();
        let last_eq = points.last().map(|p| p.equity).unwrap_or(initial_capital);
        let line_color = if last_eq >= initial_capital {
            LONG_GREEN
        } else {
            SHORT_RED
        };
        painter.add(egui::Shape::line(
            coords.clone(),
            Stroke::new(2.0_f32, line_color),
        ));
        if let Some(last_pt) = coords.last() {
            painter.circle_filled(*last_pt, 3.0, line_color);
        }
        painter.text(
            egui::pos2(inner.left() + 2.0, rect.top() + 3.0),
            egui::Align2::LEFT_TOP,
            format!("峰值 ${max_eq:.2} · 谷值 ${min_eq:.2}"),
            egui::FontId::proportional(10.0),
            DIM,
        );
    }
}

/// Renders the Binance-style 5-diamond slider (`0%`, `25%`, `50%`, `75%`, `100%`).
/// Returns `true` when the user drags or clicks a node.
fn diamond_pct_slider(ui: &mut egui::Ui, pct: &mut f32) -> bool {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 26.0), egui::Sense::click_and_drag());
    let pad = 9.0;
    let left = rect.left() + pad;
    let right = (rect.right() - pad).max(left + 10.0);
    let cy = rect.center().y - 2.0;

    let mut changed = false;
    if (resp.clicked() || resp.dragged()) && resp.interact_pointer_pos().is_some() {
        let px = resp.interact_pointer_pos().unwrap().x;
        let mut next = ((px - left) / (right - left)).clamp(0.0, 1.0);
        // Gentle magnetic snap to 0%, 25%, 50%, 75%, 100%
        for snap in [0.0_f32, 0.25, 0.50, 0.75, 1.0] {
            if (next - snap).abs() < 0.045 {
                next = snap;
                break;
            }
        }
        if (*pct - next).abs() > 1e-4 {
            *pct = next;
            changed = true;
        }
    }

    let painter = ui.painter();
    let knob_x = left + (right - left) * pct.clamp(0.0, 1.0);
    // Track background
    painter.line_segment(
        [egui::pos2(left, cy), egui::pos2(right, cy)],
        Stroke::new(2.0_f32, Color32::from_rgb(66, 62, 82)),
    );
    // Active filled track
    painter.line_segment(
        [egui::pos2(left, cy), egui::pos2(knob_x, cy)],
        Stroke::new(2.2_f32, INK),
    );

    // 5 diamond stop nodes
    for step in [0.0_f32, 0.25, 0.5, 0.75, 1.0] {
        let x = left + (right - left) * step;
        let passed = *pct + 0.001 >= step;
        let r = 4.2;
        let pts = vec![
            egui::pos2(x, cy - r),
            egui::pos2(x + r, cy),
            egui::pos2(x, cy + r),
            egui::pos2(x - r, cy),
        ];
        painter.add(egui::Shape::convex_polygon(
            pts,
            if passed { INK } else { CARD },
            Stroke::new(
                1.3_f32,
                if passed {
                    INK
                } else {
                    Color32::from_rgb(104, 100, 126)
                },
            ),
        ));
    }

    // Active larger diamond handle
    let hr = 6.2;
    let handle_pts = vec![
        egui::pos2(knob_x, cy - hr),
        egui::pos2(knob_x + hr, cy),
        egui::pos2(knob_x, cy + hr),
        egui::pos2(knob_x - hr, cy),
    ];
    painter.add(egui::Shape::convex_polygon(
        handle_pts,
        CARD,
        Stroke::new(2.0_f32, INK),
    ));

    // Tiny % labels at ends & active
    painter.text(
        egui::pos2(left, rect.bottom() - 1.0),
        egui::Align2::LEFT_BOTTOM,
        "0%",
        egui::FontId::proportional(9.5),
        MUTED,
    );
    painter.text(
        egui::pos2((left + right) * 0.5, rect.bottom() - 1.0),
        egui::Align2::CENTER_BOTTOM,
        format!("{:.0}%", *pct * 100.0),
        egui::FontId::proportional(10.0),
        DIM,
    );
    painter.text(
        egui::pos2(right, rect.bottom() - 1.0),
        egui::Align2::RIGHT_BOTTOM,
        "100%",
        egui::FontId::proportional(9.5),
        MUTED,
    );

    changed
}

fn kv_line(ui: &mut egui::Ui, key: &str, val: &str, val_color: Color32) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(key).size(11.0).color(MUTED));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(RichText::new(val).size(11.5).color(val_color));
        });
    });
}

fn big_action_button(
    ui: &mut egui::Ui,
    main_text: &str,
    sub_text: &str,
    bg_color: Color32,
    enabled: bool,
) -> bool {
    let desired = Vec2::new(ui.available_width(), 34.0);
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(desired, sense);
    let fill = if !enabled {
        Color32::from_rgba_unmultiplied(bg_color.r(), bg_color.g(), bg_color.b(), 85)
    } else if resp.hovered() {
        Color32::from_rgb(
            bg_color.r().saturating_add(14),
            bg_color.g().saturating_add(14),
            bg_color.b().saturating_add(14),
        )
    } else {
        bg_color
    };
    let painter = ui.painter();
    painter.rect_filled(rect, 8.0, fill);
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        main_text,
        egui::FontId::proportional(14.0),
        Color32::WHITE,
    );
    painter.text(
        egui::pos2(rect.right() - 12.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        sub_text,
        egui::FontId::proportional(11.5),
        Color32::from_rgba_unmultiplied(255, 255, 255, 210),
    );
    enabled && resp.clicked()
}

fn orderbook_row(
    ui: &mut egui::Ui,
    price: f64,
    vol_usdt: f64,
    depth_ratio: f32,
    price_color: Color32,
    bar_bg: Color32,
) -> bool {
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 17.5), egui::Sense::click());
    let painter = ui.painter();
    let bar_w = (w * depth_ratio.clamp(0.04, 1.0)).min(w);
    let bar_rect = egui::Rect::from_min_max(
        egui::pos2(rect.right() - bar_w, rect.top() + 0.5),
        egui::pos2(rect.right(), rect.bottom() - 0.5),
    );
    painter.rect_filled(bar_rect, 2.0, bar_bg);
    if resp.hovered() {
        painter.rect_filled(rect, 2.0, Color32::from_white_alpha(12));
    }
    painter.text(
        egui::pos2(rect.left() + 2.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        format_price(price),
        egui::FontId::monospace(11.5),
        price_color,
    );
    painter.text(
        egui::pos2(rect.right() - 2.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        format_compact_usdt(vol_usdt),
        egui::FontId::monospace(11.0),
        DIM,
    );
    resp.clicked()
}

fn orderbook_placeholder_row(ui: &mut egui::Ui, color: Color32) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 17.5), egui::Sense::hover());
    let painter = ui.painter();
    painter.text(
        egui::pos2(rect.left() + 2.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        "—",
        egui::FontId::monospace(11.5),
        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 110),
    );
    painter.text(
        egui::pos2(rect.right() - 2.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        "—",
        egui::FontId::monospace(11.0),
        MUTED,
    );
}

fn format_compact_usdt(v: f64) -> String {
    if v >= 1_000_000.0 {
        format!("{:.2}M", v / 1_000_000.0)
    } else if v >= 10_000.0 {
        format!("{:.1}K", v / 1_000.0)
    } else {
        format!("{v:.2}")
    }
}

fn is_valid_base_symbol(sym: &str) -> bool {
    !sym.is_empty() && sym.len() <= 20 && sym.chars().all(|c| c.is_ascii_alphanumeric())
}

fn format_price(px: f64) -> String {
    if px >= 100.0 {
        format!("{px:.2}")
    } else if px >= 1.0 {
        format!("{px:.4}")
    } else {
        format!("{px:.6}")
    }
}

fn describe_tick_event(ev: &TickEvent) -> (bool, String, PaperNotification) {
    match ev {
        TickEvent::LimitOrderFilled {
            order_id,
            symbol,
            price,
            quantity,
        } => {
            let msg = format!(
                "限价单 #{order_id} 已成交：{symbol} {quantity:.4} @ ${}",
                format_price(*price)
            );
            (
                true,
                msg.clone(),
                PaperNotification {
                    title: format!("虚拟日记 · 模拟委托成交 {symbol}"),
                    subtitle: format!("委托 #{order_id} @ ${}", format_price(*price)),
                    body: msg,
                    sound: true,
                },
            )
        }
        TickEvent::StopLossTriggered {
            symbol,
            side,
            price,
            realized_pnl,
        } => {
            let rpnl = clean_zero(*realized_pnl);
            let msg = format!(
                "{symbol} {} 触发止损 @ ${}，盈亏 {rpnl:+.2} USDT",
                side.label(),
                format_price(*price)
            );
            (
                false,
                msg.clone(),
                PaperNotification {
                    title: format!("虚拟日记 · 止损触发 {symbol}"),
                    subtitle: format!("{} @ ${}", side.label(), format_price(*price)),
                    body: msg,
                    sound: true,
                },
            )
        }
        TickEvent::TakeProfitTriggered {
            symbol,
            side,
            price,
            realized_pnl,
        } => {
            let rpnl = clean_zero(*realized_pnl);
            let msg = format!(
                "{symbol} {} 触发止盈 @ ${}，盈亏 {rpnl:+.2} USDT",
                side.label(),
                format_price(*price)
            );
            (
                true,
                msg.clone(),
                PaperNotification {
                    title: format!("虚拟日记 · 止盈落袋 {symbol}"),
                    subtitle: format!("{} @ ${}", side.label(), format_price(*price)),
                    body: msg,
                    sound: true,
                },
            )
        }
        TickEvent::PositionLiquidated {
            symbol,
            side,
            price,
            realized_pnl,
        } => {
            let rpnl = clean_zero(*realized_pnl);
            let msg = format!(
                "{symbol} {} 触发强平 @ ${}，盈亏 {rpnl:+.2} USDT",
                side.label(),
                format_price(*price)
            );
            (
                false,
                msg.clone(),
                PaperNotification {
                    title: format!("虚拟日记 · 模拟强平 {symbol}"),
                    subtitle: format!("{} @ ${}", side.label(), format_price(*price)),
                    body: msg,
                    sound: true,
                },
            )
        }
        TickEvent::CircuitBreakerTripped { reason } => {
            let msg = format!("风控熔断已触发：{reason}");
            (
                false,
                msg.clone(),
                PaperNotification {
                    title: "虚拟日记 · 模拟盘熔断".into(),
                    subtitle: "已暂停自动开仓".into(),
                    body: msg,
                    sound: true,
                },
            )
        }
    }
}

fn beijing_hms(stamp_ms: i64) -> String {
    DateTime::from_timestamp_millis(stamp_ms)
        .map(|t| {
            t.with_timezone(&FixedOffset::east_opt(28_800).unwrap())
                .format("%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_default()
}
