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
    KlineInterval, OrderRequest, OrderSide, OrderType, TimeInForce,
};
use virtual_diary::paper::{
    AccountSummary, EquityPoint, PaperEngine, PaperOrder, PaperOrderRequest, PaperPosition,
    PaperTrade, SignalRecord, TickEvent,
};
use virtual_diary::risk::{evaluate_order, PositionSide, RiskCheckInput, RiskConfig};
use virtual_diary::sentinel::{
    AiCredentials, AiProviderKind, CycleReport, PlaybookKind, TradeAction, SentinelConfig,
    SentinelRunner,
};

// Palette aligned with main.rs Plum-Obsidian Bento theme.
const CARD: Color32 = Color32::from_rgba_premultiplied(21, 18, 34, 224);
const SUBCARD: Color32 = Color32::from_rgba_premultiplied(16, 15, 28, 120);
const WELL: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 72);
const BORDER_SUBTLE: Color32 = Color32::from_rgba_premultiplied(67, 64, 76, 92);
const INK: Color32 = Color32::from_rgb(248, 247, 255);
const DIM: Color32 = Color32::from_rgb(176, 172, 202);
const MUTED: Color32 = Color32::from_rgb(126, 122, 154);
const ACCENT_VIOLET: Color32 = Color32::from_rgb(138, 118, 252);
const ACCENT_LAVENDER: Color32 = Color32::from_rgb(192, 174, 255);
const ACCENT_CYAN: Color32 = Color32::from_rgb(98, 200, 245);
const ACCENT_AMBER: Color32 = Color32::from_rgb(245, 186, 108);
const GAIN: Color32 = Color32::from_rgb(90, 229, 176);
const LOSS: Color32 = Color32::from_rgb(104, 196, 250);
const ALERT: Color32 = Color32::from_rgb(244, 116, 158);

const SENTINEL_PREFS_KEY: &str = "sentinel_prefs";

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
enum BottomSubTab {
    Positions,
    Orders,
    Trades,
    Signals,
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

    // Order form
    order_exchange: ExchangeKind,
    order_symbol: String,
    order_side: PositionSide,
    order_type: OrderType,
    order_qty: String,
    order_limit_price: String,
    order_sl: String,
    order_tp: String,
    order_leverage: f64,
    order_busy: bool,
    order_rx: Option<mpsc::Receiver<OrderExecMsg>>,
    dry_run_preview: Option<String>,
    feedback: Option<(bool, String)>,

    // Sentinel config & worker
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
    show_risk_editor: bool,
}

impl Default for PaperSentinelPanel {
    fn default() -> Self {
        let db_path = virtual_diary::default_paper_db_path();
        let (risk_cfg, prefs, positions, open_orders, summary) = match PaperEngine::open(&db_path) {
            Ok(e) => {
                let risk = e.load_risk_config();
                let prefs = e.load_kv::<SentinelPrefs>(SENTINEL_PREFS_KEY).unwrap_or_default();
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
            order_exchange: prefs.exchange,
            order_symbol: "BTC".into(),
            order_side: PositionSide::Long,
            order_type: OrderType::Market,
            order_qty: String::new(),
            order_limit_price: String::new(),
            order_sl: String::new(),
            order_tp: String::new(),
            order_leverage: 2.0,
            order_busy: false,
            order_rx: None,
            dry_run_preview: None,
            feedback: None,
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
            show_risk_editor: false,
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

    /// Returns all uppercase base symbols needed by the paper trading order form,
    /// active positions, resting limit orders, and sentinel watchlist so the main
    /// market fetcher subscribes to them automatically.
    pub fn tracked_symbols(&self) -> Vec<String> {
        let mut set = BTreeSet::new();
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

    /// Pre-fills the paper order ticket from a chart or strategy trade plan so the
    /// user can jump directly from K-line analysis to risk-checked paper execution.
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
            self.order_symbol = base.clone();
            self.symbols_dirty = true;
        }
        self.order_side = if is_short {
            PositionSide::Short
        } else {
            PositionSide::Long
        };
        if let Some(ep) = entry_price.filter(|v| v.is_finite() && *v > 0.0) {
            self.order_type = OrderType::Limit;
            self.order_limit_price = format_price(ep);
        } else {
            self.order_type = OrderType::Market;
        }
        if stop_loss.is_finite() && stop_loss > 0.0 {
            self.order_sl = format_price(stop_loss);
        }
        if take_profit.is_finite() && take_profit > 0.0 {
            self.order_tp = format_price(take_profit);
        }
        self.order_qty.clear();
        self.feedback = Some((
            true,
            format!("已从 K 线计划带入 {base}（{note}），可核对风控预检后下单"),
        ));
        self.dirty = true;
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

    /// Runs every frame from `Diary::update()` even when the Paper tab is not active:
    /// drains sentinel/order workers and drives live SL/TP/limit/liquidation matching.
    pub fn poll_background(&mut self, quotes: &HashMap<String, Quote>) -> Vec<PaperNotification> {
        let mut notifications = Vec::new();

        // 1. Drain async manual order execution worker (L2 orderbook VWAP matching).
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

        // 2. Drain sentinel worker messages.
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
                                    title: format!("虚拟日记 · AI 哨兵 {}", r.symbol),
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
                            self.bottom_tab = BottomSubTab::Signals;
                        }
                    }
                    Ok(SentinelMsg::Error(err)) => {
                        self.feedback = Some((false, format!("哨兵线程异常: {err}")));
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

        // 3. Background live mark-to-market matching across all tabs when positions/orders exist.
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

    fn spawn_manual_order(
        &mut self,
        req: PaperOrderRequest,
        entry_ref: f64,
        manual_proxy: Option<String>,
    ) {
        if self.order_busy {
            return;
        }
        // Limit orders rest immediately on SQLite without needing a network orderbook fetch.
        if req.order_type == OrderType::Limit {
            if let Ok(eng) = PaperEngine::open(&self.db_path) {
                match eng.submit_open_order(&req, entry_ref, None, &self.risk_cfg) {
                    Ok(res) if res.risk.approved => {
                        self.feedback = Some((
                            true,
                            format!(
                                "限价挂单 #{} 已挂出 ({} {} {:.5} @ ${:.4})",
                                res.order.id,
                                res.order.symbol,
                                res.order.position_side.label(),
                                res.order.quantity,
                                res.order.limit_price.unwrap_or(entry_ref)
                            ),
                        ));
                        self.bottom_tab = BottomSubTab::Orders;
                        self.dirty = true;
                        self.symbols_dirty = true;
                    }
                    Ok(res) => {
                        self.feedback = Some((
                            false,
                            format!("风控拦截: {}", res.risk.reasons.join("；")),
                        ));
                        self.dirty = true;
                    }
                    Err(e) => self.feedback = Some((false, e)),
                }
            }
            return;
        }

        // Market orders fetch live L2 orderbook on a worker thread for realistic VWAP slippage.
        self.order_busy = true;
        self.feedback = Some((
            true,
            format!(
                "正在拉取 {} {} L2 盘口并执行模拟 VWAP 撮合…",
                req.exchange.label(),
                req.symbol
            ),
        ));
        let (tx, rx) = mpsc::channel();
        self.order_rx = Some(rx);
        let db_path = self.db_path.clone();
        let risk_cfg = self.risk_cfg.clone();
        std::thread::spawn(move || {
            let client = ExchangeClient::new(manual_proxy.as_deref());
            let book = client
                .fetch_order_book_with_fallback(req.exchange, &req.symbol, 20)
                .ok();
            let book_source = book.as_ref().map(|b| b.exchange.label());
            let msg = match PaperEngine::open(&db_path) {
                Ok(eng) => match eng.submit_open_order(&req, entry_ref, book.as_ref(), &risk_cfg) {
                    Ok(res) if res.risk.approved => {
                        let fill_px = res.order.fill_price.unwrap_or(entry_ref);
                        let depth_tag = book_source
                            .map(|ex| format!("{ex} L2 盘口 VWAP"))
                            .unwrap_or_else(|| "参考价滑点兜底".into());
                        let summary = format!(
                            "订单 #{} 已成交 ({} {} {:.5} @ ${:.4} · {} · 滑点 {:.1} bps)",
                            res.order.id,
                            res.order.symbol,
                            res.order.position_side.label(),
                            res.order.quantity,
                            fill_px,
                            depth_tag,
                            res.order.slippage_bps
                        );
                        OrderExecMsg::Done {
                            ok: true,
                            message: summary.clone(),
                            switch_tab: Some(BottomSubTab::Positions),
                            notification: Some(PaperNotification {
                                title: format!("虚拟日记 · 模拟开仓 {}", res.order.symbol),
                                subtitle: format!(
                                    "{} {:.1}x @ ${:.4}",
                                    res.order.position_side.label(),
                                    res.order.leverage,
                                    fill_px
                                ),
                                body: summary,
                                sound: false,
                            }),
                        }
                    }
                    Ok(res) => OrderExecMsg::Done {
                        ok: false,
                        message: format!("风控拦截: {}", res.risk.reasons.join("；")),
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
            live_exchange_enabled: false, // UI strictly stays on paper + dry-run signing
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
        if self.sentinel_running || self.sentinel_once_busy || self.order_busy {
            ctx.request_repaint_after(Duration::from_millis(350));
        }

        ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
        let mut action = None;

        // 1. Account Overview + Circuit Breaker + Equity Curve Card
        self.render_overview_card(ui, &prices);

        // 2. Order Ticket + Live Risk Check + Exchange Dry-Run Signing Card
        self.render_order_and_risk_card(ui, &prices, chart_asset, manual_proxy.clone());

        // 3. Risk Config Editor (collapsible)
        if self.show_risk_editor {
            self.render_risk_editor_card(ui);
        }

        // 4. AI Decision & 24/7 Sentinel Controller Card
        self.render_sentinel_card(ui, ai_creds, manual_proxy);

        // 5. Positions / Orders / Trades / Signals Tabs Card
        if let Some(a) = self.render_tables_card(ui, &prices) {
            action = Some(a);
        }

        action
    }

    fn card_frame() -> Frame {
        Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(16.0)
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

    fn render_overview_card(&mut self, ui: &mut egui::Ui, prices: &HashMap<String, f64>) {
        Self::show_full_width_card(ui, |ui| {
            let Some(sum) = self.summary.clone() else {
                ui.label(RichText::new("正在初始化 SQLite 模拟盘数据库…").color(DIM));
                return;
            };
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("模拟盘账户与风控总览")
                        .size(15.0)
                        .strong()
                        .color(INK),
                );
                let (breaker_text, breaker_color) = if sum.account.circuit_breaker_tripped {
                    ("● 熔断保护已触发", ALERT)
                } else {
                    ("● 风控正常", GAIN)
                };
                ui.label(RichText::new(breaker_text).size(12.0).color(breaker_color));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("重置 $10k").clicked() {
                        if let Ok(eng) = PaperEngine::open(&self.db_path) {
                            match eng.reset_account(10_000.0) {
                                Ok(()) => {
                                    self.feedback = Some((true, "模拟盘已重置为 $10,000".into()));
                                    self.dirty = true;
                                    self.symbols_dirty = true;
                                }
                                Err(e) => self.feedback = Some((false, e)),
                            }
                        }
                    }
                    if sum.account.circuit_breaker_tripped && ui.small_button("解除熔断").clicked() {
                        if let Ok(eng) = PaperEngine::open(&self.db_path) {
                            if eng.reset_circuit_breaker().is_ok() {
                                self.feedback = Some((true, "已手动解除风控熔断并重置回撤锚点".into()));
                                self.dirty = true;
                            }
                        }
                    }
                    if ui
                        .small_button(if self.show_risk_editor {
                            "收起风控参数"
                        } else {
                            "风控参数"
                        })
                        .clicked()
                    {
                        self.show_risk_editor = !self.show_risk_editor;
                    }
                    if ui.small_button("刷新").clicked() {
                        self.refresh_snapshot(prices);
                    }
                });
            });

            if let Some(ref reason) = sum.account.breaker_reason {
                ui.label(RichText::new(format!("⚠ {reason}")).size(11.5).color(ALERT));
            }

            let equity = clean_zero(sum.equity);
            let total_ret = clean_zero(sum.total_return_pct);
            let cash = clean_zero(sum.account.cash_balance);
            let margin = clean_zero(sum.margin_in_use);
            let upnl = clean_zero(sum.unrealized_pnl);
            let rpnl = clean_zero(sum.realized_pnl_total);
            let dd = clean_zero(sum.drawdown_pct);
            let daily_loss = clean_zero(sum.daily_loss_pct);

            ui.columns(4, |cols| {
                Self::show_full_width_subcard(&mut cols[0], |ui| {
                    ui.label(RichText::new("模拟总权益 (USDT)").size(11.0).color(MUTED));
                    ui.label(
                        RichText::new(format!("${equity:.2}"))
                            .size(17.0)
                            .strong()
                            .color(INK),
                    );
                    let ret_col = if total_ret >= 0.0 { GAIN } else { ALERT };
                    ui.label(
                        RichText::new(format!(
                            "累计 {total_ret:+.2}% (初始 ${:.0})",
                            sum.account.initial_capital
                        ))
                        .size(11.0)
                        .color(ret_col),
                    );
                });
                Self::show_full_width_subcard(&mut cols[1], |ui| {
                    ui.label(RichText::new("可用现金 / 占用保证金").size(11.0).color(MUTED));
                    ui.label(
                        RichText::new(format!("${cash:.2}"))
                            .size(16.0)
                            .strong()
                            .color(ACCENT_CYAN),
                    );
                    ui.label(
                        RichText::new(format!("已占用 ${margin:.2}"))
                            .size(11.0)
                            .color(DIM),
                    );
                });
                Self::show_full_width_subcard(&mut cols[2], |ui| {
                    ui.label(RichText::new("浮动盈亏 / 已实现").size(11.0).color(MUTED));
                    let u_col = if upnl >= 0.0 { GAIN } else { ALERT };
                    ui.label(
                        RichText::new(format!("{upnl:+.2} USDT"))
                            .size(16.0)
                            .strong()
                            .color(u_col),
                    );
                    ui.label(
                        RichText::new(format!(
                            "已实现 {rpnl:+.2} · 胜率 {:.1}%",
                            sum.win_rate_pct
                        ))
                        .size(11.0)
                        .color(DIM),
                    );
                });
                Self::show_full_width_subcard(&mut cols[3], |ui| {
                    ui.label(RichText::new("回撤监控 / 熔断上限").size(11.0).color(MUTED));
                    let dd_col = if dd >= self.risk_cfg.max_drawdown_pct * 0.75 {
                        ALERT
                    } else {
                        ACCENT_LAVENDER
                    };
                    ui.label(
                        RichText::new(format!(
                            "{dd:.2}% / {:.0}%",
                            self.risk_cfg.max_drawdown_pct
                        ))
                        .size(16.0)
                        .strong()
                        .color(dd_col),
                    );
                    ui.label(
                        RichText::new(format!(
                            "日亏 {daily_loss:.2}% / {:.1}% · {} 笔成交",
                            self.risk_cfg.daily_loss_limit_pct, sum.total_trades
                        ))
                        .size(11.0)
                        .color(DIM),
                    );
                });
            });

            // Equity Curve Sparkline Chart
            self.render_equity_curve(ui, sum.account.initial_capital);
        });
    }

    fn render_equity_curve(&self, ui: &mut egui::Ui, initial_capital: f64) {
        let desired = Vec2::new(ui.available_width(), 96.0);
        let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect(
            rect,
            10.0,
            WELL,
            Stroke::new(1.0_f32, BORDER_SUBTLE),
            egui::StrokeKind::Inside,
        );

        let points = &self.curve;
        if points.len() < 2 {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "模拟资金曲线（首次成交或巡检后自动绘制）",
                egui::FontId::proportional(11.5),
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

        // Initial capital reference line
        let base_y = y_of(initial_capital);
        painter.line_segment(
            [
                egui::pos2(inner.left(), base_y),
                egui::pos2(inner.right(), base_y),
            ],
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(176, 172, 202, 55)),
        );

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
            GAIN
        } else {
            ALERT
        };
        painter.add(egui::Shape::line(
            coords.clone(),
            Stroke::new(2.0_f32, line_color),
        ));
        if let Some(last_pt) = coords.last() {
            painter.circle_filled(*last_pt, 3.5, line_color);
        }

        painter.text(
            egui::pos2(inner.left() + 2.0, rect.top() + 4.0),
            egui::Align2::LEFT_TOP,
            format!(
                "资金曲线 ({} 采样) · 峰值 ${max_eq:.2} · 谷值 ${min_eq:.2}",
                points.len()
            ),
            egui::FontId::proportional(10.5),
            DIM,
        );
    }

    fn render_order_and_risk_card(
        &mut self,
        ui: &mut egui::Ui,
        prices: &HashMap<String, f64>,
        chart_asset: &str,
        manual_proxy: Option<String>,
    ) {
        Self::show_full_width_card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("模拟盘下单 & 三大交易所签名演练")
                        .size(14.5)
                        .strong()
                        .color(INK),
                );
                ui.label(
                    RichText::new("市价直连 L2 盘口 VWAP 撮合 · 实盘接口仅 Dry-Run 签名校验")
                        .size(11.0)
                        .color(ACCENT_AMBER),
                );
                if !chart_asset.is_empty() {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let base_chart = normalize_pair(chart_asset).0;
                        if ui
                            .small_button(format!("同步当前 K 线 ({base_chart})"))
                            .clicked()
                        {
                            self.order_symbol = base_chart;
                            self.symbols_dirty = true;
                        }
                    });
                }
            });

            let base_sym = normalize_pair(&self.order_symbol).0;
            let live_price = prices.get(&base_sym).copied().unwrap_or(0.0);

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("交易所").size(12.0).color(DIM));
                for ex in ExchangeKind::ALL {
                    if ui
                        .selectable_label(self.order_exchange == ex, ex.label())
                        .clicked()
                    {
                        self.order_exchange = ex;
                    }
                }
                ui.separator();
                ui.label(RichText::new("币种").size(12.0).color(DIM));
                let sym_resp = ui.add(
                    egui::TextEdit::singleline(&mut self.order_symbol).desired_width(64.0),
                );
                if sym_resp.changed() {
                    self.symbols_dirty = true;
                }
                if live_price > 0.0 {
                    ui.label(
                        RichText::new(format!("现价 ${live_price:.4}"))
                            .size(12.0)
                            .color(ACCENT_CYAN),
                    );
                } else {
                    ui.label(
                        RichText::new("正在同步实时行情…")
                            .size(11.5)
                            .color(MUTED),
                    );
                }
                ui.separator();
                if ui
                    .selectable_label(self.order_side == PositionSide::Long, "做多 LONG")
                    .clicked()
                {
                    self.order_side = PositionSide::Long;
                }
                if ui
                    .selectable_label(self.order_side == PositionSide::Short, "做空 SHORT")
                    .clicked()
                {
                    self.order_side = PositionSide::Short;
                }
                ui.separator();
                if ui
                    .selectable_label(self.order_type == OrderType::Market, "市价")
                    .clicked()
                {
                    self.order_type = OrderType::Market;
                }
                if ui
                    .selectable_label(self.order_type == OrderType::Limit, "限价")
                    .clicked()
                {
                    self.order_type = OrderType::Limit;
                    if self.order_limit_price.trim().is_empty() && live_price > 0.0 {
                        self.order_limit_price = format_price(live_price);
                    }
                }
            });

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("数量(空=自动算仓)").size(11.5).color(DIM));
                ui.add(egui::TextEdit::singleline(&mut self.order_qty).desired_width(72.0));
                if self.order_type == OrderType::Limit {
                    ui.label(RichText::new("限价").size(11.5).color(DIM));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.order_limit_price).desired_width(76.0),
                    );
                }
                ui.label(RichText::new("杠杆").size(11.5).color(DIM));
                ui.add(
                    egui::DragValue::new(&mut self.order_leverage)
                        .speed(0.5)
                        .range(1.0..=20.0)
                        .suffix("x"),
                );
                ui.label(RichText::new("止损 SL").size(11.5).color(DIM));
                ui.add(egui::TextEdit::singleline(&mut self.order_sl).desired_width(78.0));
                ui.label(RichText::new("止盈 TP").size(11.5).color(DIM));
                ui.add(egui::TextEdit::singleline(&mut self.order_tp).desired_width(78.0));
                let ref_px = if self.order_type == OrderType::Limit {
                    self.order_limit_price
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|v| *v > 0.0)
                        .unwrap_or(live_price)
                } else {
                    live_price
                };
                if ref_px > 0.0 && ui.small_button("自动填 SL/TP (2R)").clicked() {
                    let (sl, tp) = match self.order_side {
                        PositionSide::Long => (ref_px * 0.98, ref_px * 1.04),
                        PositionSide::Short => (ref_px * 1.02, ref_px * 0.96),
                    };
                    self.order_sl = format_price(sl);
                    self.order_tp = format_price(tp);
                }
            });

            // Live risk pre-flight preview
            let parsed_qty = self.order_qty.trim().parse::<f64>().ok();
            let parsed_lim = self.order_limit_price.trim().parse::<f64>().ok();
            let parsed_sl = self.order_sl.trim().parse::<f64>().ok();
            let parsed_tp = self.order_tp.trim().parse::<f64>().ok();
            let entry_ref = match self.order_type {
                OrderType::Market => live_price,
                OrderType::Limit => parsed_lim.unwrap_or(live_price),
            };

            if entry_ref > 0.0 {
                if let Some(ref sum) = self.summary {
                    let risk_state = virtual_diary::risk::AccountRiskState {
                        equity: sum.equity,
                        available_cash: sum.account.cash_balance,
                        peak_equity: sum.account.peak_equity.max(sum.equity),
                        day_start_equity: sum.account.day_start_equity,
                        current_exposure_notional: sum.gross_exposure_notional,
                        circuit_breaker_tripped: sum.account.circuit_breaker_tripped,
                        breaker_reason: sum.account.breaker_reason.clone(),
                    };
                    let dec = evaluate_order(
                        &RiskCheckInput {
                            symbol: base_sym.clone(),
                            side: self.order_side,
                            entry_price: entry_ref,
                            stop_loss: parsed_sl,
                            take_profit: parsed_tp,
                            leverage: self.order_leverage,
                            requested_qty: parsed_qty,
                            reduce_only: false,
                        },
                        &risk_state,
                        &self.risk_cfg,
                    );
                    Self::show_full_width_subcard(ui, |ui| {
                        let (badge, col) = if dec.approved {
                            ("✓ 风控预检通过", GAIN)
                        } else {
                            ("× 风控预检拦截", ALERT)
                        };
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(badge).strong().size(12.0).color(col));
                            ui.label(
                                RichText::new(format!(
                                    "建议数量 {:.5} | 保证金 ${:.2} | 风险 ${:.2} ({:.2}%) | 预估强平 ${:.4} | 盈亏比 {}",
                                    dec.adjusted_qty,
                                    dec.margin_required_usd,
                                    dec.estimated_risk_usd,
                                    dec.risk_pct_of_equity,
                                    dec.liquidation_price,
                                    dec.risk_reward
                                        .map(|r| format!("{r:.2}R"))
                                        .unwrap_or_else(|| "—".into())
                                ))
                                .size(11.5)
                                .color(DIM),
                            );
                        });
                        if !dec.reasons.is_empty() {
                            ui.label(
                                RichText::new(dec.reasons.join("；"))
                                    .size(11.0)
                                    .color(if dec.approved { ACCENT_AMBER } else { ALERT }),
                            );
                        }
                    });
                }
            }

            ui.horizontal_wrapped(|ui| {
                let submit_label = if self.order_busy {
                    "正在 L2 盘口撮合…"
                } else {
                    "提交模拟盘订单"
                };
                if ui
                    .add_enabled(
                        !self.order_busy,
                        egui::Button::new(RichText::new(submit_label).strong().color(INK)),
                    )
                    .clicked()
                {
                    if entry_ref <= 0.0 {
                        self.feedback = Some((
                            false,
                            "暂无有效行情价格，请等待行情同步或切换限价并填写委托价".into(),
                        ));
                    } else {
                        let req = PaperOrderRequest {
                            symbol: base_sym.clone(),
                            exchange: self.order_exchange,
                            position_side: self.order_side,
                            order_type: self.order_type,
                            quantity: parsed_qty,
                            limit_price: parsed_lim,
                            stop_loss: parsed_sl,
                            take_profit: parsed_tp,
                            leverage: self.order_leverage,
                            source: "desktop".into(),
                            note: "桌面模拟盘手动下单".into(),
                        };
                        self.spawn_manual_order(req, entry_ref, manual_proxy);
                    }
                }

                if ui.button("交易所签名 Dry-Run 预览").clicked() {
                    let qty = parsed_qty.unwrap_or(0.01).max(0.0001);
                    let creds = ExchangeCredentials::from_env(self.order_exchange).unwrap_or_else(
                        || {
                            ExchangeCredentials::new(
                                "DEMO_KEY_ENV_UNSET",
                                "DEMO_SECRET_ENV_UNSET",
                                (self.order_exchange == ExchangeKind::Okx)
                                    .then(|| "DEMO_PASS".into()),
                            )
                        },
                    );
                    let req = OrderRequest {
                        exchange: self.order_exchange,
                        symbol: base_sym.clone(),
                        side: match self.order_side {
                            PositionSide::Long => OrderSide::Buy,
                            PositionSide::Short => OrderSide::Sell,
                        },
                        order_type: self.order_type,
                        quantity: qty,
                        price: if self.order_type == OrderType::Limit {
                            Some(parsed_lim.unwrap_or(entry_ref.max(1.0)))
                        } else {
                            None
                        },
                        time_in_force: TimeInForce::Gtc,
                        reduce_only: false,
                        client_order_id: Some(format!(
                            "vd-dry-{}",
                            chrono::Utc::now().timestamp()
                        )),
                    };
                    match build_signed_order_request(
                        &req,
                        &creds,
                        chrono::Utc::now().timestamp_millis(),
                        true,
                    ) {
                        Ok(signed) => {
                            let pretty = serde_json::to_string_pretty(&signed.redacted())
                                .unwrap_or_default();
                            self.dry_run_preview = Some(pretty);
                            self.feedback = Some((
                                true,
                                format!(
                                    "已生成 {} Dry-Run 签名报文（未发实盘）",
                                    self.order_exchange.label()
                                ),
                            ));
                        }
                        Err(e) => self.feedback = Some((false, e)),
                    }
                }
            });

            if let Some((ok, ref msg)) = self.feedback {
                ui.label(
                    RichText::new(msg)
                        .size(11.5)
                        .color(if ok { GAIN } else { ALERT }),
                );
            }

            if let Some(ref preview) = self.dry_run_preview.clone() {
                Self::show_full_width_subcard(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("签名演练报文（敏感 Key 已脱敏）")
                                .size(11.5)
                                .color(ACCENT_LAVENDER),
                        );
                        if ui.small_button("关闭").clicked() {
                            self.dry_run_preview = None;
                        }
                    });
                    ui.add(
                        egui::TextEdit::multiline(&mut preview.clone())
                            .font(egui::TextStyle::Monospace)
                            .desired_rows(5)
                            .desired_width(f32::INFINITY)
                            .interactive(false),
                    );
                });
            }
        });
    }

    fn render_risk_editor_card(&mut self, ui: &mut egui::Ui) {
        Self::show_full_width_card(ui, |ui| {
            ui.label(
                RichText::new("风控与仓位管理参数（同步持久化到 SQLite，CLI 哨兵共享）")
                    .size(13.5)
                    .strong()
                    .color(ACCENT_LAVENDER),
            );
            ui.horizontal_wrapped(|ui| {
                ui.label("单笔风险%");
                ui.add(
                    egui::DragValue::new(&mut self.risk_cfg.max_risk_per_trade_pct)
                        .speed(0.1)
                        .range(0.1..=10.0)
                        .suffix("%"),
                );
                ui.label("单仓保证金%");
                ui.add(
                    egui::DragValue::new(&mut self.risk_cfg.max_position_margin_pct)
                        .speed(1.0)
                        .range(5.0..=100.0)
                        .suffix("%"),
                );
                ui.label("最大回撤熔断%");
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
                ui.label("最大杠杆");
                ui.add(
                    egui::DragValue::new(&mut self.risk_cfg.max_leverage)
                        .speed(0.5)
                        .range(1.0..=20.0)
                        .suffix("x"),
                );
                ui.label("强平缓冲%");
                ui.add(
                    egui::DragValue::new(&mut self.risk_cfg.min_liq_buffer_pct)
                        .speed(1.0)
                        .range(5.0..=80.0)
                        .suffix("%"),
                );
                ui.label("最低盈亏比");
                ui.add(
                    egui::DragValue::new(&mut self.risk_cfg.min_risk_reward)
                        .speed(0.1)
                        .range(0.5..=10.0)
                        .suffix("R"),
                );
                ui.checkbox(&mut self.risk_cfg.require_stop_loss, "强制止损");
                if ui.button("保存风控配置").clicked() {
                    if let Ok(eng) = PaperEngine::open(&self.db_path) {
                        match eng.save_risk_config(&self.risk_cfg) {
                            Ok(()) => {
                                self.risk_cfg = self.risk_cfg.sanitized();
                                self.feedback =
                                    Some((true, "风控参数已保存至本地 SQLite".into()));
                            }
                            Err(e) => self.feedback = Some((false, e)),
                        }
                    }
                }
            });
        });
    }

    fn render_sentinel_card(
        &mut self,
        ui: &mut egui::Ui,
        ai_creds: AiCredentials,
        manual_proxy: Option<String>,
    ) {
        Self::show_full_width_card(ui, |ui| {
            let mut prefs_changed = false;
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("AI 决策 & 24/7 市场哨兵")
                        .size(14.5)
                        .strong()
                        .color(INK),
                );
                let (st_text, st_col) = if self.sentinel_running {
                    ("● 24/7 后台巡检运行中", GAIN)
                } else if self.sentinel_once_busy {
                    ("● 正在执行单次巡检…", ACCENT_CYAN)
                } else {
                    ("○ 待机", MUTED)
                };
                ui.label(RichText::new(st_text).size(12.0).color(st_col));
            });

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("监控币种").size(11.5).color(DIM));
                let syms_resp = ui.add(
                    egui::TextEdit::singleline(&mut self.sentinel_symbols).desired_width(135.0),
                );
                if syms_resp.changed() {
                    self.symbols_dirty = true;
                    prefs_changed = true;
                }
                ui.label(RichText::new("交易所").size(11.5).color(DIM));
                for ex in ExchangeKind::ALL {
                    if ui
                        .selectable_label(self.sentinel_exchange == ex, ex.label())
                        .clicked()
                    {
                        self.sentinel_exchange = ex;
                        prefs_changed = true;
                    }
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
                ui.label(RichText::new("间隔").size(11.5).color(DIM));
                if ui
                    .add(
                        egui::DragValue::new(&mut self.sentinel_poll_secs)
                            .speed(5)
                            .range(15..=3600)
                            .suffix("s"),
                    )
                    .changed()
                {
                    prefs_changed = true;
                }
            });

            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Playbook").size(11.5).color(DIM));
                for pb in PlaybookKind::ALL {
                    if ui
                        .selectable_label(self.sentinel_playbook == pb, pb.label())
                        .clicked()
                    {
                        self.sentinel_playbook = pb;
                        prefs_changed = true;
                    }
                }
                ui.separator();
                ui.label(RichText::new("决策引擎").size(11.5).color(DIM));
                let prev_provider = self.sentinel_provider;
                egui::ComboBox::from_id_salt("sentinel_provider_cb")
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

            ui.horizontal_wrapped(|ui| {
                if ui
                    .checkbox(&mut self.sentinel_auto_paper, "信号自动落单模拟盘")
                    .changed()
                {
                    prefs_changed = true;
                }
                if ui
                    .checkbox(&mut self.sentinel_dry_run_sign, "附带 Dry-Run 签名演练")
                    .changed()
                {
                    prefs_changed = true;
                }
                let can_once = !self.sentinel_running && !self.sentinel_once_busy;
                if ui
                    .add_enabled(can_once, egui::Button::new("立即巡检一次"))
                    .clicked()
                {
                    self.spawn_sentinel(true, ai_creds.clone(), manual_proxy.clone());
                }
                if self.sentinel_running {
                    if ui
                        .button(RichText::new("停止 24/7 哨兵").color(ALERT).strong())
                        .clicked()
                    {
                        self.stop_background();
                    }
                } else if ui
                    .add_enabled(
                        !self.sentinel_once_busy,
                        egui::Button::new(RichText::new("启动 24/7 哨兵").color(GAIN).strong()),
                    )
                    .clicked()
                {
                    self.spawn_sentinel(false, ai_creds, manual_proxy);
                }
            });

            if prefs_changed {
                self.save_sentinel_prefs();
            }

            ui.label(
                RichText::new(format!("最新巡检: {}", self.last_cycle_summary))
                    .size(11.0)
                    .color(DIM),
            );
        });
    }

    fn render_tables_card(
        &mut self,
        ui: &mut egui::Ui,
        prices: &HashMap<String, f64>,
    ) -> Option<PaperUiAction> {
        let mut action = None;
        Self::show_full_width_card(ui, |ui| {
            ui.horizontal(|ui| {
                for (tab, label) in [
                    (
                        BottomSubTab::Positions,
                        format!("当前持仓 ({})", self.positions.len()),
                    ),
                    (
                        BottomSubTab::Orders,
                        format!("挂单 ({})", self.open_orders.len()),
                    ),
                    (
                        BottomSubTab::Trades,
                        format!("成交记录 ({})", self.trades.len()),
                    ),
                    (
                        BottomSubTab::Signals,
                        format!("哨兵信号日志 ({})", self.signals.len()),
                    ),
                ] {
                    if ui
                        .selectable_label(self.bottom_tab == tab, RichText::new(label).size(12.5))
                        .clicked()
                    {
                        self.bottom_tab = tab;
                    }
                }
            });
            ui.separator();

            match self.bottom_tab {
                BottomSubTab::Positions => {
                    if self.positions.is_empty() {
                        ui.label(RichText::new("当前无模拟持仓").size(12.0).color(MUTED));
                    } else {
                        let positions = self.positions.clone();
                        for pos in positions {
                            let mark = prices.get(&pos.symbol).copied().unwrap_or(pos.entry_price);
                            let upnl = clean_zero(pos.unrealized_pnl(mark));
                            let roe = clean_zero(pos.roe_pct(mark));
                            let pnl_col = if upnl >= 0.0 { GAIN } else { ALERT };
                            Self::show_full_width_subcard(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "{} {} {:.1}x",
                                            pos.symbol,
                                            pos.side.label(),
                                            pos.leverage
                                        ))
                                        .strong()
                                        .color(if pos.side == PositionSide::Long {
                                            GAIN
                                        } else {
                                            LOSS
                                        }),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "数量 {:.5} | 均价 ${:.4} | 现价 ${:.4} | 强平 ${:.4}",
                                            pos.quantity, pos.entry_price, mark, pos.liquidation_price
                                        ))
                                        .size(11.5)
                                        .color(DIM),
                                    );
                                    ui.label(
                                        RichText::new(format!("{upnl:+.2} ({roe:+.1}%)"))
                                            .strong()
                                            .size(12.0)
                                            .color(pnl_col),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "SL {} / TP {}",
                                            pos.stop_loss
                                                .map(|v| format!("{v:.2}"))
                                                .unwrap_or_else(|| "—".into()),
                                            pos.take_profit
                                                .map(|v| format!("{v:.2}"))
                                                .unwrap_or_else(|| "—".into())
                                        ))
                                        .size(11.0)
                                        .color(MUTED),
                                    );
                                    if ui.small_button("看 K 线").clicked() {
                                        action = Some(PaperUiAction::OpenChart(pos.symbol.clone()));
                                    }
                                    if ui.small_button("市价平仓").clicked() {
                                        if let Ok(eng) = PaperEngine::open(&self.db_path) {
                                            match eng.close_position(
                                                &pos.symbol,
                                                pos.side,
                                                None,
                                                mark,
                                                "MANUAL_CLOSE",
                                                "桌面端一键平仓",
                                                &self.risk_cfg,
                                            ) {
                                                Ok(t) => {
                                                    self.feedback = Some((
                                                        true,
                                                        format!(
                                                            "已平仓 {} 实现盈亏 {:+.2} USDT",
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
                    if self.open_orders.is_empty() {
                        ui.label(RichText::new("当前无活跃限价挂单").size(12.0).color(MUTED));
                    } else {
                        let orders = self.open_orders.clone();
                        for ord in orders {
                            Self::show_full_width_subcard(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "#{} {} {} ({})",
                                            ord.id,
                                            ord.symbol,
                                            ord.position_side.label(),
                                            ord.exchange.label()
                                        ))
                                        .strong()
                                        .color(INK),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "数量 {:.5} | 限价 ${:.4} | {:.1}x | SL {} / TP {}",
                                            ord.quantity,
                                            ord.limit_price.unwrap_or(0.0),
                                            ord.leverage,
                                            ord.stop_loss
                                                .map(|v| format!("{v:.2}"))
                                                .unwrap_or_else(|| "—".into()),
                                            ord.take_profit
                                                .map(|v| format!("{v:.2}"))
                                                .unwrap_or_else(|| "—".into()),
                                        ))
                                        .size(11.5)
                                        .color(DIM),
                                    );
                                    if ui.small_button("看 K 线").clicked() {
                                        action = Some(PaperUiAction::OpenChart(ord.symbol.clone()));
                                    }
                                    if ui.small_button("撤单").clicked() {
                                        if let Ok(eng) = PaperEngine::open(&self.db_path) {
                                            if eng.cancel_order(ord.id).unwrap_or(false) {
                                                self.feedback = Some((
                                                    true,
                                                    format!("已撤销挂单 #{}", ord.id),
                                                ));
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
                BottomSubTab::Trades => {
                    if self.trades.is_empty() {
                        ui.label(RichText::new("暂无模拟成交记录").size(12.0).color(MUTED));
                    } else {
                        for t in self.trades.iter().take(15) {
                            let rpnl = clean_zero(t.realized_pnl);
                            let pnl_col = if rpnl > 0.0 {
                                GAIN
                            } else if rpnl < 0.0 {
                                ALERT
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
                                        "{} {} [{}]",
                                        t.symbol,
                                        t.position_side.label(),
                                        t.action
                                    ))
                                    .size(11.5)
                                    .color(INK),
                                );
                                ui.label(
                                    RichText::new(format!(
                                        "量 {:.5} @ ${:.4} · 手续费 ${:.2}",
                                        t.quantity, t.price, t.fee_usd
                                    ))
                                    .size(11.5)
                                    .color(DIM),
                                );
                                if t.action != "OPEN" {
                                    ui.label(
                                        RichText::new(format!("PnL {rpnl:+.2}"))
                                            .size(11.5)
                                            .strong()
                                            .color(pnl_col),
                                    );
                                }
                            });
                        }
                    }
                }
                BottomSubTab::Signals => {
                    if self.signals.is_empty() {
                        ui.label(
                            RichText::new("暂无哨兵信号记录，点击上方「立即巡检一次」开始")
                                .size(12.0)
                                .color(MUTED),
                        );
                    } else {
                        let signals = self.signals.clone();
                        for s in signals.iter().take(15) {
                            let act_col = match s.action.as_str() {
                                "OPEN_LONG" => GAIN,
                                "OPEN_SHORT" => LOSS,
                                "CLOSE_LONG" | "CLOSE_SHORT" => ACCENT_AMBER,
                                _ => MUTED,
                            };
                            Self::show_full_width_subcard(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(beijing_hms(s.timestamp_ms))
                                            .size(11.0)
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
                                        RichText::new(format!(
                                            "{} · {} · {} -> {}",
                                            s.exchange, s.ai_provider, s.playbook, s.execution_status
                                        ))
                                        .size(11.0)
                                        .color(ACCENT_VIOLET),
                                    );
                                    if ui.small_button("看 K 线").clicked() {
                                        action = Some(PaperUiAction::OpenChart(s.symbol.clone()));
                                    }
                                });
                                if !s.rationale.is_empty() {
                                    ui.label(RichText::new(&s.rationale).size(11.0).color(DIM));
                                }
                                if !s.risk_notes.is_empty() {
                                    ui.label(
                                        RichText::new(format!("风控: {}", s.risk_notes))
                                            .size(10.5)
                                            .color(if s.risk_approved {
                                                ACCENT_AMBER
                                            } else {
                                                ALERT
                                            }),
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
}

fn is_valid_base_symbol(sym: &str) -> bool {
    !sym.is_empty()
        && sym.len() <= 20
        && sym.chars().all(|c| c.is_ascii_alphanumeric())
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
            let msg = format!("限价挂单 #{order_id} 已成交：{symbol} {quantity:.5} @ ${price:.4}");
            (
                true,
                msg.clone(),
                PaperNotification {
                    title: format!("虚拟日记 · 模拟挂单成交 {symbol}"),
                    subtitle: format!("挂单 #{order_id} @ ${price:.4}"),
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
                "{symbol} {} 触发止损 @ ${price:.4}，实现盈亏 {rpnl:+.2} USDT",
                side.label()
            );
            (
                false,
                msg.clone(),
                PaperNotification {
                    title: format!("虚拟日记 · 模拟止损触发 {symbol}"),
                    subtitle: format!("{} @ ${price:.4}", side.label()),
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
                "{symbol} {} 触发止盈 @ ${price:.4}，实现盈亏 {rpnl:+.2} USDT",
                side.label()
            );
            (
                true,
                msg.clone(),
                PaperNotification {
                    title: format!("虚拟日记 · 模拟止盈落袋 {symbol}"),
                    subtitle: format!("{} @ ${price:.4}", side.label()),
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
                "{symbol} {} 触发逐仓强平 @ ${price:.4}，实现盈亏 {rpnl:+.2} USDT",
                side.label()
            );
            (
                false,
                msg.clone(),
                PaperNotification {
                    title: format!("虚拟日记 · 模拟强平警示 {symbol}"),
                    subtitle: format!("{} @ ${price:.4}", side.label()),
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
                    title: "虚拟日记 · 模拟盘风控熔断".into(),
                    subtitle: "已自动暂停新开仓".into(),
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
