use crate::DarkScroll;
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
    build_signed_order_request, normalize_pair, validate_tpsl_prices, AltCapitalClass,
    AltGainerTicker, ContractSpec, ExchangeClient, ExchangeKeyStore,
    ExchangeKind, KlineInterval, LiveBalance, LiveOrderReceipt, LivePerpPosition, LiveTpSlRequest,
    FundingWatch, MarginMode, MarketCandle, MarketKind, OrderBook, OrderRequest, OrderSide, OrderType, ShortFunding,
    TimeInForce,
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

// Palette: Plum-Obsidian surfaces fused with classic exchange Long/Short accents.
const CARD: Color32 = Color32::from_rgba_premultiplied(18, 16, 28, 232);
const SUBCARD: Color32 = Color32::from_rgba_premultiplied(24, 22, 36, 175);
const WELL: Color32 = Color32::from_rgba_premultiplied(12, 11, 20, 200);
const FIELD_BG: Color32 = Color32::from_rgba_premultiplied(30, 28, 44, 210);
const BORDER_SUBTLE: Color32 = Color32::from_rgba_premultiplied(67, 64, 76, 92);
const INK: Color32 = Color32::from_rgb(248, 247, 255);
const DIM: Color32 = Color32::from_rgb(176, 172, 202);
const MUTED: Color32 = Color32::from_rgb(126, 122, 154);
const PRIMARY_FILL: Color32 = Color32::from_rgba_premultiplied(58, 45, 103, 224);
const PRIMARY_STROKE: Color32 = Color32::from_rgba_premultiplied(89, 76, 163, 165);
const ACCENT_VIOLET: Color32 = Color32::from_rgb(138, 118, 252);
const ACCENT_LAVENDER: Color32 = Color32::from_rgb(192, 174, 255);
const ACCENT_CYAN: Color32 = Color32::from_rgb(98, 200, 245);
const GOLD: Color32 = Color32::from_rgb(240, 185, 11);
const LIVE_ORANGE: Color32 = Color32::from_rgb(245, 138, 66);
const LONG_GREEN: Color32 = Color32::from_rgb(46, 189, 133);
const LONG_GREEN_BG: Color32 = Color32::from_rgba_premultiplied(7, 28, 20, 38);
const SHORT_RED: Color32 = Color32::from_rgb(246, 70, 93);
const SHORT_RED_BG: Color32 = Color32::from_rgba_premultiplied(37, 10, 14, 38);

const SENTINEL_PREFS_KEY: &str = "sentinel_prefs";
const WATCHLIST_KEY: &str = "paper_watchlist";
const ALT_OBSERVE_KEY: &str = "alt_observe_pool";
const DEFAULT_WATCHLIST: [&str; 6] = ["BTC", "ETH", "SOL", "BNB", "XRP", "DOGE"];
const LEVERAGE_PRESETS: [f64; 7] = [1.0, 2.0, 3.0, 5.0, 10.0, 20.0, 50.0];
const CHART_INTERVALS: [KlineInterval; 5] = [
    KlineInterval::M5,
    KlineInterval::M15,
    KlineInterval::H1,
    KlineInterval::H4,
    KlineInterval::D1,
];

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
    SyncLiveChart(String, (ExchangeKind, MarketKind)),
    OpenChangeLivePassword,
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
enum AccountMode {
    Paper,
    Live,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum LiveBottomTab {
    Positions,
    OpenOrders,
    Receipts,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AltCapitalFilter {
    Normal,
    Extreme,
    All,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FundingFilter {
    All,
    Restricted,
    Floor,
    Waiting,
    Recovering,
    Negative,
    Nonnegative,
    Eligible,
    Missing,
}

impl FundingFilter {
    const OPTIONS: [Self; 9] = [
        Self::All, Self::Restricted, Self::Floor, Self::Waiting, Self::Recovering,
        Self::Negative, Self::Nonnegative, Self::Eligible, Self::Missing,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::All => "全部费率",
            Self::Restricted => "全部禁空",
            Self::Floor => "触线禁空 ≤ -2%",
            Self::Waiting => "等待回升",
            Self::Recovering => "触线后回升",
            Self::Negative => "普通负费率",
            Self::Nonnegative => "零或正费率",
            Self::Eligible => "可评估做空",
            Self::Missing => "费率缺失",
        }
    }

    fn matches(self, item: &AltGainerTicker) -> bool {
        if self == Self::All {
            return true;
        }
        if item.market_kind != MarketKind::Perpetual {
            return false;
        }
        let state = item.short_funding;
        match self {
            Self::All => true,
            Self::Restricted => state.restriction().is_some(),
            Self::Floor => state == ShortFunding::Blocked,
            Self::Waiting => state == ShortFunding::Waiting,
            Self::Recovering => state == ShortFunding::Recovering,
            Self::Negative => state == ShortFunding::Normal && item.funding_rate.is_some_and(|r| r < 0.0),
            Self::Nonnegative => item.funding_rate.is_some_and(|r| r >= 0.0),
            Self::Eligible => state.restriction().is_none() && item.short_score > 0,
            Self::Missing => state == ShortFunding::Missing,
        }
    }
}

fn funding_caption(item: &AltGainerTicker) -> String {
    let Some(rate) = item.funding_rate else {
        return "费率缺失".into();
    };
    let status = match item.short_funding {
        ShortFunding::Recovering => "回升中",
        ShortFunding::Blocked => "触线禁空",
        ShortFunding::Waiting => "等待回升",
        ShortFunding::Missing => "费率缺失",
        ShortFunding::Normal if rate < 0.0 => "负费率",
        ShortFunding::Normal if rate > 0.0 => "正费率",
        ShortFunding::Normal => "零费率",
    };
    format!("{status} {:+.4}%", rate * 100.0)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AltSortMode {
    ShortGrade,
    Gain,
    Volume,
    Extreme,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AltBreakoutFilter {
    All,
    Break4h,
    Break1d,
    Break1w,
    BreakPrevHigh,
}

#[derive(Clone, Debug)]
struct PendingLiveOrder {
    req: OrderRequest,
    est_usdt: f64,
    ref_price: f64,
    unit_label: String,
    take_profit: Option<f64>,
    stop_loss: Option<f64>,
    dual_mode: bool,
}

#[derive(Clone, Debug)]
struct LivePosTpSlDraft {
    symbol: String,
    is_long: bool,
    tp_input: String,
    sl_input: String,
}

enum SentinelMsg {
    CycleDone {
        reports: Vec<CycleReport>,
        once_finished: bool,
    },
    Error(String),
}

#[allow(clippy::large_enum_variant)]
enum OrderExecMsg {
    Done {
        ok: bool,
        message: String,
        switch_tab: Option<BottomSubTab>,
        notification: Option<PaperNotification>,
        live_receipt: Option<LiveOrderReceipt>,
    },
    LiveTpSlDone {
        ok: bool,
        message: String,
        receipts: Vec<LiveOrderReceipt>,
    },
}

enum BookMsg {
    Updated {
        symbol: String,
        exchange: ExchangeKind,
        market_kind: MarketKind,
        book: OrderBook,
    },
    Failed {
        route: (ExchangeKind, MarketKind, String),
        missing: bool,
    },
}

enum ChartMsg {
    Updated {
        symbol: String,
        exchange: ExchangeKind,
        interval: KlineInterval,
        candles: Vec<MarketCandle>,
    },
    Failed,
}

enum BalanceMsg {
    Ok(LiveBalance),
    Err(String),
}

enum AltScanMsg {
    Ok {
        source: ExchangeKind,
        market_kind: MarketKind,
        items: Vec<AltGainerTicker>,
        rates: HashMap<String, f64>,
        ts_ms: i64,
    },
    Err(String),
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

    // Paper vs Live mode + Watchlist
    account_mode: AccountMode,
    watchlist: Vec<String>,
    show_add_coin: bool,
    new_coin_input: String,

    // Inline K-line chart state (used in Paper mode; Live mode uses full Chart tab panel)
    show_inline_chart: bool,
    chart_interval: KlineInterval,
    chart_candles: Vec<MarketCandle>,
    chart_symbol: String,
    chart_exchange: ExchangeKind,
    chart_loaded_interval: KlineInterval,
    chart_busy: bool,
    chart_rx: Option<mpsc::Receiver<ChartMsg>>,
    last_chart_fetch: Instant,

    // Simplified Futures/Spot order ticket
    trade_mode: TradeMode,
    order_exchange: ExchangeKind,
    order_symbol: String,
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

    // Live trading state (Spot & Perpetual Futures, API credentials, balances, 2-step confirmation, receipts)
    live_market_kind: MarketKind,
    live_margin_mode: MarginMode,
    live_leverage: f64,
    live_bottom_tab: LiveBottomTab,
    exchange_keys: ExchangeKeyStore,
    live_balance: Option<LiveBalance>,
    balance_busy: bool,
    balance_auto: bool,
    balance_error: Option<String>,
    inline_key_setup: Option<ExchangeKind>,
    next_balance: Instant,
    balance_route: Option<(ExchangeKind, MarketKind, String)>,
    balance_rx: Option<mpsc::Receiver<BalanceMsg>>,
    pending_live_confirm: Option<PendingLiveOrder>,
    live_receipts: Vec<LiveOrderReceipt>,
    live_enable_tpsl: bool,
    live_tp_input: String,
    live_sl_input: String,
    live_pos_tpsl_draft: Option<LivePosTpSlDraft>,
    live_refresh_needed: bool,

    // Live orderbook pane
    orderbook: Option<OrderBook>,
    orderbook_symbol: String,
    orderbook_exchange: ExchangeKind,
    orderbook_market_kind: MarketKind,
    missing_instrument: Option<(ExchangeKind, MarketKind, String)>,
    orderbook_busy: bool,
    orderbook_rx: Option<mpsc::Receiver<BookMsg>>,
    last_book_fetch: Instant,

    // Collapsible plain-language Settings & Guide drawer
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
    ai_digest_badge: String,

    // Real-time altcoin gainer scanner (separating extreme vs normal capital flows)
    alt_scanner_expanded: bool,
    alt_scanner_fullscreen: bool,
    alt_funding_filter: FundingFilter,
    alt_breakout_filter: AltBreakoutFilter,
    alt_scanner_exchange: Option<ExchangeKind>,
    alt_capital_filter: AltCapitalFilter,
    alt_min_gain_pct: f64,
    alt_min_vol_m: f64,
    alt_sort_mode: AltSortMode,
    funding_watch: FundingWatch,
    alt_items: Vec<AltGainerTicker>,
    alt_source: Option<(ExchangeKind, MarketKind)>,
    alt_last_ts_ms: i64,
    alt_error: Option<String>,
    alt_busy: bool,
    alt_rx: Option<mpsc::Receiver<AltScanMsg>>,
    last_alt_fetch: Instant,
    alt_observe_pool: Vec<String>,

    bottom_tab: BottomSubTab,
}

impl Default for PaperSentinelPanel {
    fn default() -> Self {
        let db_path = virtual_diary::default_paper_db_path();
        let (
            risk_cfg,
            prefs,
            watchlist,
            alt_observe_pool,
            positions,
            open_orders,
            summary,
            ai_digest_badge,
        ) = match PaperEngine::open(&db_path) {
            Ok(e) => {
                let risk = e.load_risk_config();
                let prefs = e
                    .load_kv::<SentinelPrefs>(SENTINEL_PREFS_KEY)
                    .unwrap_or_default();
                let saved_list = e
                    .load_kv::<Vec<String>>(WATCHLIST_KEY)
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| DEFAULT_WATCHLIST.iter().map(|s| (*s).to_owned()).collect());
                let saved_obs = e
                    .load_kv::<Vec<String>>(ALT_OBSERVE_KEY)
                    .unwrap_or_default();
                let pos = e.open_positions().unwrap_or_default();
                let ords = e.open_orders().unwrap_or_default();
                let sum = e.account_summary(&HashMap::new()).ok();
                let badge = e
                    .ai_learning_digest(None)
                    .map(|d| d.compact_badge())
                    .unwrap_or_else(|_| "AI 复盘闭环已就绪".into());
                (risk, prefs, saved_list, saved_obs, pos, ords, sum, badge)
            }
            Err(_) => (
                RiskConfig::default(),
                SentinelPrefs::default(),
                DEFAULT_WATCHLIST.iter().map(|s| (*s).to_owned()).collect(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                None,
                "AI 复盘闭环已就绪".into(),
            ),
        };
        let initial_sym = watchlist
            .first()
            .cloned()
            .unwrap_or_else(|| "BTC".to_owned());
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
            account_mode: AccountMode::Paper,
            watchlist,
            show_add_coin: false,
            new_coin_input: String::new(),
            show_inline_chart: true,
            chart_interval: KlineInterval::H1,
            chart_candles: Vec::new(),
            chart_symbol: String::new(),
            chart_exchange: prefs.exchange,
            chart_loaded_interval: KlineInterval::H1,
            chart_busy: false,
            chart_rx: None,
            last_chart_fetch: Instant::now() - Duration::from_secs(60),
            trade_mode: TradeMode::Open,
            order_exchange: prefs.exchange,
            order_symbol: initial_sym,
            order_type: OrderType::Market,
            amount_unit: AmountUnit::Usdt,
            amount_input: String::new(),
            slider_pct: 0.0,
            order_limit_price: String::new(),
            order_leverage: 5.0,
            enable_tpsl: false,
            order_tp: String::new(),
            order_sl: String::new(),
            order_busy: false,
            order_rx: None,
            feedback: None,
            live_market_kind: MarketKind::Perpetual,
            live_margin_mode: MarginMode::Isolated,
            live_leverage: 5.0,
            live_bottom_tab: LiveBottomTab::Positions,
            exchange_keys: ExchangeKeyStore::load_default(),
            live_balance: None,
            balance_busy: false,
            balance_auto: false,
            balance_error: None,
            inline_key_setup: None,
            next_balance: Instant::now(),
            balance_route: None,
            balance_rx: None,
            pending_live_confirm: None,
            live_receipts: Vec::new(),
            live_enable_tpsl: false,
            live_tp_input: String::new(),
            live_sl_input: String::new(),
            live_pos_tpsl_draft: None,
            live_refresh_needed: false,
            orderbook: None,
            orderbook_symbol: String::new(),
            orderbook_exchange: prefs.exchange,
            orderbook_market_kind: MarketKind::Spot,
            missing_instrument: None,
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
            ai_digest_badge,
            alt_scanner_expanded: true,
            alt_scanner_fullscreen: false,
            alt_funding_filter: FundingFilter::All,
            alt_breakout_filter: AltBreakoutFilter::All,
            alt_scanner_exchange: Some(ExchangeKind::Gate),
            alt_capital_filter: AltCapitalFilter::All,
            alt_min_gain_pct: 5.0,
            alt_min_vol_m: 0.0,
            alt_sort_mode: AltSortMode::Gain,
            funding_watch: FundingWatch::default(),
            alt_items: Vec::new(),
            alt_source: None,
            alt_last_ts_ms: 0,
            alt_error: None,
            alt_busy: false,
            alt_rx: None,
            last_alt_fetch: Instant::now() - Duration::from_secs(120),
            alt_observe_pool,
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

    pub fn has_live_api_configured(&self) -> bool {
        ExchangeKind::ALL
            .iter()
            .any(|ex| self.exchange_keys.is_configured(*ex))
    }

    pub fn live_chart_route(&self) -> (ExchangeKind, MarketKind) {
        (self.order_exchange, self.live_market_kind)
    }

    pub fn current_symbol(&self) -> String {
        normalize_pair(&self.order_symbol).0
    }

    pub fn show_chart_enabled(&self) -> bool {
        self.show_inline_chart
    }

    pub fn alt_scanner_fullscreen(&self) -> bool {
        self.alt_scanner_fullscreen
    }

    pub fn sync_symbol_from_chart(&mut self, sym: &str) {
        let base = normalize_pair(sym).0;
        if !is_valid_base_symbol(&base) || base == "USDT" || base == self.current_symbol() {
            return;
        }
        if !self.watchlist.iter().any(|s| s == &base) {
            self.watchlist.push(base.clone());
            self.save_watchlist();
        }
        self.set_symbol(&base);
    }

    pub fn prefill_live_from_plan(
        &mut self,
        symbol: &str,
        is_short: bool,
        entry_price: Option<f64>,
        stop_loss: Option<f64>,
        take_profit: Option<f64>,
        note: &str,
    ) {
        self.sync_symbol_from_chart(symbol);
        if is_short {
            self.live_market_kind = MarketKind::Perpetual;
            self.trade_mode = TradeMode::Open;
        }
        if let Some(ep) = entry_price.filter(|p| p.is_finite() && *p > 0.0) {
            self.order_type = OrderType::Limit;
            self.order_limit_price = format_price(ep);
        } else {
            self.order_type = OrderType::Market;
        }
        let tp = take_profit.filter(|p| p.is_finite() && *p > 0.0);
        let sl = stop_loss.filter(|p| p.is_finite() && *p > 0.0);
        if tp.is_some() || sl.is_some() {
            self.live_enable_tpsl = true;
            if let Some(t) = tp {
                self.live_tp_input = format_price(t);
            }
            if let Some(s) = sl {
                self.live_sl_input = format_price(s);
            }
        }
        let dir = if is_short { "做空(永续合约)" } else { "做多/买入" };
        self.feedback = Some((
            true,
            format!("已带入 {symbol} {dir} 计划价格与止盈止损（{note}），请核对金额后下单"),
        ));
    }

    pub fn set_live_mode(&mut self, live: bool, manual_proxy: Option<String>) {
        let target = if live {
            AccountMode::Live
        } else {
            AccountMode::Paper
        };
        if self.account_mode != target {
            self.account_mode = target;
            self.slider_pct = 0.0;
            self.pending_live_confirm = None;
            self.last_book_fetch = Instant::now() - Duration::from_secs(60);
            if live {
                self.trade_mode = TradeMode::Open;
                if self.exchange_keys.is_configured(self.order_exchange)
                    && self
                        .live_balance
                        .as_ref()
                        .is_none_or(|b| b.market_kind != self.live_market_kind)
                    && !self.balance_busy
                {
                    self.spawn_fetch_live_balance(manual_proxy);
                }
            }
        }
    }

    pub fn tracked_symbols(&self) -> Vec<String> {
        let mut set = BTreeSet::new();
        for s in &self.watchlist {
            let base = normalize_pair(s).0;
            if is_valid_base_symbol(&base) {
                set.insert(base);
            }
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
            self.add_coin_to_watchlist(&base);
            self.set_symbol(&base);
        }
        self.account_mode = AccountMode::Paper;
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

    fn save_watchlist(&self) {
        if let Ok(eng) = PaperEngine::open(&self.db_path) {
            let _ = eng.save_kv(WATCHLIST_KEY, &self.watchlist);
        }
    }

    fn save_observe_pool(&self) {
        if let Ok(eng) = PaperEngine::open(&self.db_path) {
            let _ = eng.save_kv(ALT_OBSERVE_KEY, &self.alt_observe_pool);
        }
    }

    fn toggle_observe_coin(&mut self, sym: &str) {
        let base = normalize_pair(sym).0;
        if !is_valid_base_symbol(&base) {
            return;
        }
        if let Some(pos) = self.alt_observe_pool.iter().position(|s| s == &base) {
            self.alt_observe_pool.remove(pos);
        } else {
            self.alt_observe_pool.insert(0, base.clone());
            self.alt_observe_pool.truncate(16);
            if !self.watchlist.iter().any(|s| s == &base) {
                self.watchlist.push(base);
                self.save_watchlist();
                self.symbols_dirty = true;
            }
        }
        self.save_observe_pool();
    }

    fn add_coin_to_watchlist(&mut self, raw: &str) -> bool {
        let base = normalize_pair(raw).0;
        if !is_valid_base_symbol(&base) {
            self.feedback = Some((false, "币种名称需为字母或数字（例如 PEPE、SUI、AVAX）".into()));
            return false;
        }
        if !self.watchlist.iter().any(|s| s == &base) {
            self.watchlist.push(base.clone());
            self.save_watchlist();
            self.symbols_dirty = true;
        }
        self.set_symbol(&base);
        self.feedback = Some((true, format!("已添加并切换到 {base}USDT")));
        true
    }

    fn remove_coin_from_watchlist(&mut self, sym: &str) {
        if self.watchlist.len() <= 1 {
            return;
        }
        self.watchlist.retain(|s| s != sym);
        self.save_watchlist();
        self.symbols_dirty = true;
        if self.order_symbol == sym {
            if let Some(first) = self.watchlist.first().cloned() {
                self.set_symbol(&first);
            }
        }
    }

    fn set_symbol(&mut self, raw: &str) {
        let base = normalize_pair(raw).0;
        if is_valid_base_symbol(&base) && base != self.order_symbol {
            self.order_symbol = base;
            self.order_limit_price.clear();
            self.order_tp.clear();
            self.order_sl.clear();
            self.pending_live_confirm = None;
            self.orderbook = None;
            self.orderbook_symbol.clear();
            self.last_book_fetch = Instant::now() - Duration::from_secs(60);
            self.chart_candles.clear();
            self.chart_symbol.clear();
            self.last_chart_fetch = Instant::now() - Duration::from_secs(60);
            self.live_balance = None;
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
                        market_kind,
                        book,
                    }) => {
                        self.orderbook_busy = false;
                        let expected_mkt = if self.account_mode == AccountMode::Live {
                            self.live_market_kind
                        } else {
                            MarketKind::Spot
                        };
                        if symbol == self.order_symbol
                            && exchange == self.order_exchange
                            && market_kind == expected_mkt
                            && (self.account_mode != AccountMode::Live || book.exchange == exchange)
                        {
                            if self.account_mode == AccountMode::Live {
                                self.missing_instrument = None;
                            }
                            self.orderbook = Some(book);
                        }
                    }
                    Ok(BookMsg::Failed { route, missing }) => {
                        if self.account_mode == AccountMode::Live && self.current_balance_route() == route {
                            self.orderbook = None;
                            if missing {
                                self.missing_instrument = Some(route);
                            }
                        }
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

        // 2. Drain inline K-line fetcher.
        let mut chart_disconnect = false;
        if let Some(rx) = &self.chart_rx {
            loop {
                match rx.try_recv() {
                    Ok(ChartMsg::Updated {
                        symbol,
                        exchange,
                        interval,
                        candles,
                    }) => {
                        self.chart_busy = false;
                        if symbol == self.order_symbol
                            && exchange == self.order_exchange
                            && interval == self.chart_interval
                        {
                            self.chart_candles = candles;
                            self.chart_symbol = symbol;
                            self.chart_exchange = exchange;
                            self.chart_loaded_interval = interval;
                        }
                    }
                    Ok(ChartMsg::Failed) => {
                        self.chart_busy = false;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        chart_disconnect = true;
                        break;
                    }
                }
            }
        }
        if chart_disconnect {
            self.chart_rx = None;
            self.chart_busy = false;
        }

        // One outstanding private snapshot at a time. Never let a delayed reply
        // repopulate a different market, contract or account.
        if let Some(rx) = &self.balance_rx {
            let result = match rx.try_recv() {
                Ok(msg) => Some(msg),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => Some(BalanceMsg::Err("同步中断".into())),
            };
            if let Some(msg) = result {
                self.balance_busy = false;
                self.balance_rx = None;
                if self.balance_route.as_ref() == Some(&self.current_balance_route()) {
                    match msg {
                        BalanceMsg::Ok(bal) => {
                            self.balance_error = None;
                            if !self.balance_auto {
                                self.feedback = None;
                            }
                            if bal.market_kind == MarketKind::Perpetual && bal.open_orders.is_none() {
                                self.next_balance = Instant::now() + Duration::from_secs(10);
                            }
                            self.live_balance = Some(bal);
                        }
                        BalanceMsg::Err(err) => {
                            self.balance_error = Some(err);
                            self.next_balance = Instant::now() + Duration::from_secs(10);
                            if !self.balance_auto {
                                self.feedback = None;
                            }
                        }
                    }
                }
            }
        }

        // 3b. Drain real-time altcoin gainer scanner.
        let mut alt_disconnect = false;
        if let Some(rx) = &self.alt_rx {
            loop {
                match rx.try_recv() {
                    Ok(AltScanMsg::Ok {
                        source,
                        market_kind,
                        mut items,
                        rates,
                        ts_ms,
                    }) => {
                        self.alt_busy = false;
                        if market_kind == MarketKind::Perpetual {
                            self.funding_watch.update(source, rates, &mut items);
                        }
                        self.alt_source = Some((source, market_kind));
                        self.alt_items = items;
                        self.alt_last_ts_ms = ts_ms;
                        self.alt_error = None;
                    }
                    Ok(AltScanMsg::Err(err)) => {
                        self.alt_busy = false;
                        self.alt_error = Some(err);
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        alt_disconnect = true;
                        break;
                    }
                }
            }
        }
        if alt_disconnect {
            self.alt_rx = None;
            self.alt_busy = false;
        }

        // 4. Drain order execution worker (paper VWAP or live exchange API).
        let mut order_disconnect = false;
        if let Some(rx) = &self.order_rx {
            loop {
                match rx.try_recv() {
                    Ok(OrderExecMsg::Done {
                        ok,
                        message,
                        switch_tab,
                        notification,
                        live_receipt,
                    }) => {
                        self.order_busy = false;
                        self.feedback = Some((ok, message));
                        self.dirty = true;
                        self.symbols_dirty = true;
                        if let Some(r) = live_receipt {
                            self.live_receipts.insert(0, r);
                            self.live_receipts.truncate(30);
                            self.live_refresh_needed = true;
                        }
                        if let Some(tab) = switch_tab {
                            self.bottom_tab = tab;
                        }
                        if let Some(n) = notification {
                            notifications.push(n);
                        }
                    }
                    Ok(OrderExecMsg::LiveTpSlDone {
                        ok,
                        message,
                        receipts,
                    }) => {
                        self.order_busy = false;
                        self.feedback = Some((ok, message));
                        if ok {
                            self.live_pos_tpsl_draft = None;
                            self.live_refresh_needed = true;
                        }
                        for r in receipts.into_iter().rev() {
                            self.live_receipts.insert(0, r);
                        }
                        self.live_receipts.truncate(30);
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

        // 5. Drain 24/7 sentinel worker.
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

        // 6. Live SL/TP/limit/liquidation matching for paper positions across all tabs.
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

    pub fn mark_missing_instrument(&mut self) {
        self.missing_instrument = Some(self.current_balance_route());
        self.orderbook = None;
    }

    fn instrument_missing(&self) -> bool {
        self.account_mode == AccountMode::Live
            && self.missing_instrument.as_ref().is_some_and(|r| *r == self.current_balance_route())
    }

    fn maybe_fetch_orderbook(&mut self, manual_proxy: Option<String>) {
        let sym = normalize_pair(&self.order_symbol).0;
        if !is_valid_base_symbol(&sym) || self.orderbook_busy {
            return;
        }
        let mkt = if self.account_mode == AccountMode::Live {
            self.live_market_kind
        } else {
            MarketKind::Spot
        };
        let changed = self.orderbook_symbol != sym
            || self.orderbook_exchange != self.order_exchange
            || self.orderbook_market_kind != mkt;
        if changed {
            self.orderbook = None;
            self.orderbook_symbol.clone_from(&sym);
            self.orderbook_exchange = self.order_exchange;
            self.orderbook_market_kind = mkt;
        } else if self.last_book_fetch.elapsed() < Duration::from_secs(if self.instrument_missing() { 60 } else { 3 }) {
            return;
        }
        self.orderbook_busy = true;
        self.last_book_fetch = Instant::now();
        let ex = self.order_exchange;
        let live = self.account_mode == AccountMode::Live;
        let (tx, rx) = mpsc::channel();
        self.orderbook_rx = Some(rx);
        std::thread::spawn(move || {
            let client = ExchangeClient::new(manual_proxy.as_deref());
            let result = if live {
                client.fetch_order_book_for_market(ex, mkt, &sym, 12)
            } else {
                client.fetch_order_book_for_market_with_fallback(ex, mkt, &sym, 12)
            };
            match result {
                Ok(book) => {
                    let _ = tx.send(BookMsg::Updated {
                        symbol: sym,
                        exchange: ex,
                        market_kind: mkt,
                        book,
                    });
                }
                Err(error) => {
                    let _ = tx.send(BookMsg::Failed {
                        route: (ex, mkt, sym),
                        missing: live && error == virtual_diary::exchange::MISSING_INSTRUMENT,
                    });
                }
            }
        });
    }

    fn maybe_fetch_inline_chart(&mut self, manual_proxy: Option<String>) {
        if !self.show_inline_chart || self.chart_busy {
            return;
        }
        let sym = normalize_pair(&self.order_symbol).0;
        if !is_valid_base_symbol(&sym) {
            return;
        }
        let stale = self.chart_symbol != sym
            || self.chart_exchange != self.order_exchange
            || self.chart_loaded_interval != self.chart_interval
            || self.last_chart_fetch.elapsed() >= Duration::from_secs(12);
        if !stale {
            return;
        }
        self.chart_busy = true;
        self.last_chart_fetch = Instant::now();
        let ex = self.order_exchange;
        let iv = self.chart_interval;
        let (tx, rx) = mpsc::channel();
        self.chart_rx = Some(rx);
        std::thread::spawn(move || {
            let client = ExchangeClient::new(manual_proxy.as_deref());
            match client.fetch_klines_with_fallback(ex, &sym, iv, 72) {
                Ok((_, candles)) if !candles.is_empty() => {
                    let _ = tx.send(ChartMsg::Updated {
                        symbol: sym,
                        exchange: ex,
                        interval: iv,
                        candles,
                    });
                }
                _ => {
                    let _ = tx.send(ChartMsg::Failed);
                }
            }
        });
    }

    fn maybe_fetch_alt_gainers(&mut self, manual_proxy: Option<String>, force: bool) {
        if self.alt_busy {
            return;
        }
        let target_ex = self.alt_scanner_exchange.unwrap_or(self.order_exchange);
        let stale = force
            || (self.alt_items.is_empty() && self.alt_error.is_none())
            || self.last_alt_fetch.elapsed() >= Duration::from_secs(30);
        if !stale {
            return;
        }
        self.alt_busy = true;
        self.last_alt_fetch = Instant::now();
        let (tx, rx) = mpsc::channel();
        self.alt_rx = Some(rx);
        std::thread::spawn(move || {
            let client = ExchangeClient::new(manual_proxy.as_deref());
            let mut rates = HashMap::new();
            match client.scan_with_rates(target_ex, &mut rates) {
                Ok((source, market_kind, items)) => {
                    let _ = tx.send(AltScanMsg::Ok {
                        source,
                        market_kind,
                        items,
                        rates,
                        ts_ms: chrono::Utc::now().timestamp_millis(),
                    });
                }
                Err(err) => {
                    let _ = tx.send(AltScanMsg::Err(err));
                }
            }
        });
    }

    fn current_balance_route(&self) -> (ExchangeKind, MarketKind, String) {
        (self.order_exchange, self.live_market_kind, self.current_symbol())
    }

    fn reset_balance(&mut self) {
        self.balance_rx = None;
        self.balance_route = None;
        self.live_balance = None;
        self.balance_busy = false;
        self.balance_error = None;
        self.next_balance = Instant::now();
    }

    fn spawn_fetch_live_balance(&mut self, manual_proxy: Option<String>) {
        self.fetch_balance(manual_proxy, false);
    }

    fn fetch_balance(&mut self, manual_proxy: Option<String>, automatic: bool) {
        let route = self.current_balance_route();
        if self.balance_route.as_ref() != Some(&route) {
            self.reset_balance();
        }
        if self.balance_busy {
            return;
        }
        let ex = self.order_exchange;
        let mkt = self.live_market_kind;
        let Some(creds) = self.exchange_keys.credentials(ex) else {
            self.feedback = Some((
                false,
                format!("请先填写 {} 的 API Key 与 Secret", ex.label()),
            ));
            return;
        };
        let sym = normalize_pair(&self.order_symbol).0;
        self.balance_busy = true;
        self.balance_route = Some(route);
        self.balance_auto = automatic;
        self.next_balance = Instant::now() + Duration::from_secs(3);
        if !automatic {
            self.feedback = Some((
                true,
                format!("正在连接 {} 查询{}余额…", ex.label(), mkt.label()),
            ));
        }
        let (tx, rx) = mpsc::channel();
        self.balance_rx = Some(rx);
        std::thread::spawn(move || {
            let client = ExchangeClient::new(manual_proxy.as_deref());
            match client.fetch_live_balance_for_market(ex, mkt, &sym, &creds) {
                Ok(bal) => {
                    let _ = tx.send(BalanceMsg::Ok(bal));
                }
                Err(e) => {
                    let _ = tx.send(BalanceMsg::Err(e));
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
        if let Ok(digest) = engine.ai_learning_digest(Some(&self.order_symbol)) {
            self.ai_digest_badge = digest.compact_badge();
        }
        if self.positions.len() != prev_pos || self.open_orders.len() != prev_ord {
            self.symbols_dirty = true;
        }
        self.dirty = false;
        self.last_refresh = Instant::now();
    }

    fn effective_manual_risk_cfg(&self) -> RiskConfig {
        let mut cfg = self.risk_cfg.clone();
        if !self.enable_tpsl {
            cfg.require_stop_loss = false;
            cfg.min_risk_reward = 0.0;
        }
        cfg.max_position_margin_pct = cfg.max_position_margin_pct.max(95.0);
        cfg.max_total_exposure_pct = cfg
            .max_total_exposure_pct
            .max(self.order_leverage.max(1.0) * 100.0);
        cfg.max_leverage = cfg.max_leverage.max(self.order_leverage);
        cfg
    }

    fn prepare_live_order(&mut self, side: OrderSide, live_price: f64, reduce_only: bool) {
        let ex = self.order_exchange;
        let mkt = self.live_market_kind;
        if self.instrument_missing() {
            return;
        }
        if !self.exchange_keys.is_configured(ex) {
            self.feedback = Some((
                false,
                format!("请先填写 {} 的 API Key / Secret 并测试连接", ex.label()),
            ));
            return;
        }
        let base_sym = normalize_pair(&self.order_symbol).0;
        let parsed_lim = self.order_limit_price.trim().parse::<f64>().ok();
        let entry_ref = match self.order_type {
            OrderType::Market => live_price,
            OrderType::Limit => parsed_lim.unwrap_or(live_price),
        };
        if entry_ref <= 0.0 {
            self.feedback = Some((false, "暂无有效行情价格，请稍候或填写限价".into()));
            return;
        }

        let matched_bal = self
            .live_balance
            .as_ref()
            .filter(|b| b.exchange == ex && b.market_kind == mkt);
        let (avail_usdt, avail_base, spec) = matched_bal
            .map(|b| {
                let base_av = if b.base_symbol == base_sym {
                    b.base_available
                } else {
                    0.0
                };
                (b.usdt_available, base_av, b.contract_spec)
            })
            .unwrap_or((0.0, 0.0, ContractSpec::default()));

        let parsed_input = self
            .amount_input
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0);

        let base_qty = if mkt == MarketKind::Perpetual && reduce_only {
            let matching_pos = matched_bal.and_then(|b| {
                b.positions.iter().find(|p| {
                    p.symbol == base_sym
                        && ((side == OrderSide::Sell && p.is_long)
                            || (side == OrderSide::Buy && !p.is_long))
                })
            });
            match parsed_input {
                Some(v) => match self.amount_unit {
                    AmountUnit::Usdt => v / entry_ref,
                    AmountUnit::Coin => v,
                },
                None if self.slider_pct > 0.005 => matching_pos
                    .map(|p| {
                        let pos_base = p.size * spec.ct_val.max(1e-9);
                        pos_base * self.slider_pct as f64
                    })
                    .unwrap_or(0.0),
                None => 0.0,
            }
        } else if mkt == MarketKind::Perpetual {
            let lev = self.live_leverage.max(1.0);
            match parsed_input {
                Some(v) => match self.amount_unit {
                    AmountUnit::Usdt => v / entry_ref,
                    AmountUnit::Coin => v,
                },
                None if self.slider_pct > 0.005 => {
                    (avail_usdt * lev * 0.95 * self.slider_pct as f64) / entry_ref
                }
                None => 0.0,
            }
        } else {
            match parsed_input {
                Some(v) => match self.amount_unit {
                    AmountUnit::Usdt => v / entry_ref,
                    AmountUnit::Coin => v,
                },
                None if self.slider_pct > 0.005 => match side {
                    OrderSide::Buy => (avail_usdt * 0.99 * self.slider_pct as f64) / entry_ref,
                    OrderSide::Sell => avail_base * 0.999 * self.slider_pct as f64,
                },
                None => 0.0,
            }
        };

        if !base_qty.is_finite() || base_qty <= 0.0 {
            self.feedback = Some((
                false,
                "请输入下单数量或金额，或选择大于 0% 的下单比例".into(),
            ));
            return;
        }

        let (order_qty, est_usdt, unit_label) = if mkt == MarketKind::Perpetual {
            match ex {
                ExchangeKind::Binance => (base_qty, base_qty * entry_ref, base_sym.clone()),
                ExchangeKind::Okx => {
                    let ct = spec.ct_val.max(1e-9);
                    let contracts = (base_qty / ct).max(spec.min_size).floor().max(1.0);
                    (
                        contracts,
                        contracts * ct * entry_ref,
                        format!("张(1张={ct} {base_sym})"),
                    )
                }
                ExchangeKind::Gate => {
                    let ct = spec.ct_val.max(1e-9);
                    let contracts = (base_qty / ct).round().max(spec.min_size).max(1.0);
                    (
                        contracts,
                        contracts * ct * entry_ref,
                        format!("张(1张={ct} {base_sym})"),
                    )
                }
            }
        } else {
            (base_qty, base_qty * entry_ref, base_sym.clone())
        };

        let (take_profit, stop_loss) = if mkt == MarketKind::Perpetual && !reduce_only && self.live_enable_tpsl {
            let tp = self
                .live_tp_input
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0.0);
            let sl = self
                .live_sl_input
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v > 0.0);
            if tp.is_some() || sl.is_some() {
                if let Err(err) = validate_tpsl_prices(side == OrderSide::Buy, entry_ref, tp, sl) {
                    self.feedback = Some((false, err));
                    return;
                }
            }
            (tp, sl)
        } else {
            (None, None)
        };
        let dual_mode = matched_bal.is_some_and(|b| b.dual_mode);

        let req = OrderRequest {
            exchange: ex,
            market_kind: mkt,
            symbol: base_sym,
            side,
            order_type: self.order_type,
            quantity: order_qty,
            price: if self.order_type == OrderType::Limit
                || (mkt == MarketKind::Spot && ex == ExchangeKind::Gate && side == OrderSide::Buy)
            {
                Some(entry_ref)
            } else {
                None
            },
            time_in_force: TimeInForce::Gtc,
            reduce_only: mkt == MarketKind::Perpetual && reduce_only,
            margin_mode: self.live_margin_mode,
            leverage: (mkt == MarketKind::Perpetual).then_some(self.live_leverage),
            client_order_id: Some(format!("vd-live-{}", chrono::Utc::now().timestamp())),
        };
        self.pending_live_confirm = Some(PendingLiveOrder {
            est_usdt,
            ref_price: entry_ref,
            unit_label,
            req,
            take_profit,
            stop_loss,
            dual_mode,
        });
    }

    fn prepare_live_close_position(&mut self, pos: &LivePerpPosition) {
        let close_side = if pos.is_long {
            OrderSide::Sell
        } else {
            OrderSide::Buy
        };
        let ct_val = self
            .live_balance
            .as_ref()
            .filter(|b| b.exchange == pos.exchange && b.market_kind == MarketKind::Perpetual)
            .map(|b| b.contract_spec.ct_val)
            .unwrap_or(1.0);
        let unit_label = match pos.exchange {
            ExchangeKind::Binance => pos.symbol.clone(),
            ExchangeKind::Okx | ExchangeKind::Gate => "张".to_owned(),
        };
        let ref_px = if pos.mark_price > 0.0 {
            pos.mark_price
        } else {
            pos.entry_price
        };
        let est_usdt = match pos.exchange {
            ExchangeKind::Binance => pos.size * ref_px,
            ExchangeKind::Okx | ExchangeKind::Gate => pos.size * ct_val * ref_px,
        };
        let req = OrderRequest {
            exchange: pos.exchange,
            market_kind: MarketKind::Perpetual,
            symbol: pos.symbol.clone(),
            side: close_side,
            order_type: OrderType::Market,
            quantity: pos.size,
            price: None,
            time_in_force: TimeInForce::Ioc,
            reduce_only: true,
            margin_mode: pos.margin_mode,
            leverage: Some(pos.leverage),
            client_order_id: Some(format!("vd-cls-{}", chrono::Utc::now().timestamp())),
        };
        self.pending_live_confirm = Some(PendingLiveOrder {
            req,
            est_usdt,
            ref_price: ref_px,
            unit_label,
            take_profit: None,
            stop_loss: None,
            dual_mode: pos.dual_mode,
        });
    }

    fn execute_confirmed_live_order(
        &mut self,
        pending: PendingLiveOrder,
        manual_proxy: Option<String>,
    ) {
        if self.order_busy {
            return;
        }
        let ex = pending.req.exchange;
        let symbol = normalize_pair(&pending.req.symbol).0;
        if ex != self.order_exchange || pending.req.market_kind != self.live_market_kind
            || self.missing_instrument.as_ref() == Some(&(ex, pending.req.market_kind, symbol.clone()))
            || (!pending.req.reduce_only && symbol != self.current_symbol())
        {
            self.pending_live_confirm = None;
            self.feedback = Some((false, "当前交易对不存在或已切换，请重新确认。".into()));
            return;
        }
        if pending.req.market_kind == MarketKind::Perpetual
            && pending.req.side == OrderSide::Sell
            && !pending.req.reduce_only
        {
            if let Some(reason) = self.funding_watch.state(ex, &symbol).restriction() {
                self.pending_live_confirm = None;
                self.feedback = Some((false, format!("{symbol} · {reason}")));
                return;
            }
        }
        let Some(creds) = self.exchange_keys.credentials(ex) else {
            self.feedback = Some((false, format!("{} API 密钥未配置完整", ex.label())));
            return;
        };
        self.order_busy = true;
        self.pending_live_confirm = None;
        self.feedback = Some((
            true,
            format!("正在向 {} 发送真实委托…", ex.label()),
        ));
        let (tx, rx) = mpsc::channel();
        self.order_rx = Some(rx);
        std::thread::spawn(move || {
            let client = ExchangeClient::new(manual_proxy.as_deref());
            match client.place_order_confirmed(&pending.req, &creds, true) {
                Ok(receipt) => {
                    let mut final_msg = receipt.summary.clone();
                    let mut tpsl_receipts = Vec::new();
                    if pending.req.market_kind == MarketKind::Perpetual
                        && !pending.req.reduce_only
                        && (pending.take_profit.is_some() || pending.stop_loss.is_some())
                    {
                        let tpsl_req = LiveTpSlRequest {
                            exchange: pending.req.exchange,
                            symbol: pending.req.symbol.clone(),
                            is_long: pending.req.side == OrderSide::Buy,
                            margin_mode: pending.req.margin_mode,
                            dual_mode: pending.dual_mode,
                            ref_price: pending.ref_price,
                            take_profit: pending.take_profit,
                            stop_loss: pending.stop_loss,
                        };
                        match client.place_futures_tpsl_confirmed(&tpsl_req, &creds) {
                            Ok(rs) => {
                                let note = rs
                                    .iter()
                                    .map(|r| r.summary.as_str())
                                    .collect::<Vec<_>>()
                                    .join("；");
                                final_msg = format!("{final_msg} | {note}");
                                tpsl_receipts = rs;
                            }
                            Err(err) => {
                                final_msg = format!(
                                    "{final_msg}（⚠ 止盈止损挂单未成功：{err}，可在下方持仓行重试「设止盈止损」）"
                                );
                            }
                        }
                    }
                    let _ = tx.send(OrderExecMsg::Done {
                        ok: true,
                        message: final_msg.clone(),
                        switch_tab: Some(BottomSubTab::Trades),
                        notification: Some(PaperNotification {
                            title: format!("虚拟日记 · 实盘委托已提交 {}", receipt.symbol),
                            subtitle: format!("{} #{}", receipt.exchange.label(), receipt.order_id),
                            body: final_msg,
                            sound: true,
                        }),
                        live_receipt: Some(receipt),
                    });
                    if !tpsl_receipts.is_empty() {
                        let _ = tx.send(OrderExecMsg::LiveTpSlDone {
                            ok: true,
                            message: tpsl_receipts
                                .iter()
                                .map(|r| r.summary.as_str())
                                .collect::<Vec<_>>()
                                .join(" | "),
                            receipts: tpsl_receipts,
                        });
                    }
                }
                Err(e) => {
                    let _ = tx.send(OrderExecMsg::Done {
                        ok: false,
                        message: format!("{symbol}/USDT · {e}"),
                        switch_tab: None,
                        notification: None,
                        live_receipt: None,
                    });
                }
            }
        });
    }

    fn spawn_submit_live_tpsl(
        &mut self,
        pos: &LivePerpPosition,
        tp_raw: &str,
        sl_raw: &str,
        manual_proxy: Option<String>,
    ) {
        if self.order_busy {
            return;
        }
        let ex = pos.exchange;
        let Some(creds) = self.exchange_keys.credentials(ex) else {
            self.feedback = Some((false, format!("{} API 密钥未配置完整", ex.label())));
            return;
        };
        let tp = tp_raw
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0);
        let sl = sl_raw
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v > 0.0);
        let ref_px = if pos.mark_price > 0.0 {
            pos.mark_price
        } else {
            pos.entry_price
        };
        if let Err(err) = validate_tpsl_prices(pos.is_long, ref_px, tp, sl) {
            self.feedback = Some((false, err));
            return;
        }
        let req = LiveTpSlRequest {
            exchange: ex,
            symbol: pos.symbol.clone(),
            is_long: pos.is_long,
            margin_mode: pos.margin_mode,
            dual_mode: pos.dual_mode
                || self
                    .live_balance
                    .as_ref()
                    .is_some_and(|b| b.exchange == ex && b.dual_mode),
            ref_price: ref_px,
            take_profit: tp,
            stop_loss: sl,
        };
        self.order_busy = true;
        self.feedback = Some((
            true,
            format!("正在向 {} 提交 {} 止盈止损挂单…", ex.label(), pos.symbol),
        ));
        let (tx, rx) = mpsc::channel();
        self.order_rx = Some(rx);
        std::thread::spawn(move || {
            let client = ExchangeClient::new(manual_proxy.as_deref());
            match client.place_futures_tpsl_confirmed(&req, &creds) {
                Ok(receipts) => {
                    let msg = receipts
                        .iter()
                        .map(|r| r.summary.as_str())
                        .collect::<Vec<_>>()
                        .join(" | ");
                    let _ = tx.send(OrderExecMsg::LiveTpSlDone {
                        ok: true,
                        message: msg,
                        receipts,
                    });
                }
                Err(err) => {
                    let _ = tx.send(OrderExecMsg::LiveTpSlDone {
                        ok: false,
                        message: err,
                        receipts: Vec::new(),
                    });
                }
            }
        });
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
                            live_receipt: None,
                        }
                    }
                    Ok(res) => OrderExecMsg::Done {
                        ok: false,
                        message: res.risk.reasons.join("；"),
                        switch_tab: None,
                        notification: None,
                        live_receipt: None,
                    },
                    Err(e) => OrderExecMsg::Done {
                        ok: false,
                        message: e,
                        switch_tab: None,
                        notification: None,
                        live_receipt: None,
                    },
                },
                Err(e) => OrderExecMsg::Done {
                    ok: false,
                    message: e,
                    switch_tab: None,
                    notification: None,
                    live_receipt: None,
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
            None => {
                self.feedback = Some((false, "请输入平仓数量或选择大于 0% 的比例".into()));
                return;
            }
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
        if self.account_mode == AccountMode::Live
            && (self.orderbook_market_kind != self.live_market_kind
                || self.orderbook.as_ref().is_some_and(|b| {
                    b.exchange != self.order_exchange || b.symbol != self.current_symbol()
                }))
        {
            self.orderbook = None;
        }
        self.maybe_fetch_orderbook(manual_proxy.clone());
        if self.account_mode == AccountMode::Paper {
            self.maybe_fetch_inline_chart(manual_proxy.clone());
        } else {
            self.maybe_fetch_alt_gainers(manual_proxy.clone(), false);
            let configured = self.exchange_keys.is_configured(self.order_exchange);
            if self.balance_route.as_ref().is_some_and(|r| !configured || *r != self.current_balance_route()) {
                self.reset_balance();
            }
            if configured && self.inline_key_setup != Some(self.order_exchange) {
                ctx.request_repaint_after(Duration::from_secs(1));
                if !self.balance_busy && (self.live_refresh_needed || Instant::now() >= self.next_balance) {
                    self.live_refresh_needed = false;
                    self.fetch_balance(manual_proxy.clone(), true);
                }
            }
        }
        if self.sentinel_running
            || self.sentinel_once_busy
            || self.order_busy
            || self.orderbook_busy
            || self.chart_busy
            || self.balance_busy
            || self.alt_busy
        {
            ctx.request_repaint_after(Duration::from_millis(350));
        }

        ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
        let mut action = None;

        let base_sym = normalize_pair(&self.order_symbol).0;
        let quote_opt = quotes.get(&base_sym).filter(|_| !self.instrument_missing());
        let live_price = quote_opt
            .map(|q| q.price)
            .filter(|p| p.is_finite() && *p > 0.0)
            .or_else(|| {
                self.orderbook
                    .as_ref()
                    .and_then(|b| b.best_bid().or_else(|| b.best_ask()))
            })
            .or_else(|| self.chart_candles.last().map(|c| c.close))
            .unwrap_or(0.0);
        let change_pct = quote_opt.map(|q| q.change).unwrap_or(0.0);

        let total_w = ui.available_width();
        if self.account_mode == AccountMode::Live && self.alt_scanner_fullscreen {
            if let Some(a) =
                self.render_alt_gainers_scanner_card(ui, &base_sym, manual_proxy, 580.0, None)
            {
                action = Some(a);
            }
            return action;
        }
        let wide_live_split = self.account_mode == AccountMode::Live && total_w >= 1180.0;

        if wide_live_split {
            let gap = 8.0;
            let left_col_w = 708.0_f32;
            let right_col_w = (total_w - left_col_w - gap).max(440.0);

            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                // Left column: keep exact minimum/normal width (图1)
                let left = ui.allocate_ui_with_layout(
                    Vec2::new(left_col_w, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_min_width(left_col_w);
                        ui.set_max_width(left_col_w);
                        ui.spacing_mut().item_spacing.y = 8.0;

                        if let Some(a) =
                            self.render_header_bar(ui, &base_sym, change_pct, chart_asset, &prices)
                        {
                            action = Some(a);
                        }
                        if self.show_add_coin {
                            self.render_watchlist_manager(ui, &base_sym);
                        }
                        if self.show_more_drawer {
                            self.render_guide_and_settings_drawer(
                                ui,
                                &base_sym,
                                live_price,
                                manual_proxy.clone(),
                            );
                        }
                        // Delay painting until we know the taller column's bottom.
                        let mut ticket = Self::card_frame().begin(ui);
                        {
                            let ui = &mut ticket.content_ui;
                            ui.set_width(ui.available_width());
                            let card_w = ui.available_width();
                            let split_gap = 8.0;
                            let left_w = ((card_w - split_gap) * 0.56).floor().max(260.0);
                            let right_w = (card_w - split_gap - left_w).floor().max(200.0);

                            ui.horizontal_top(|ui| {
                                ui.spacing_mut().item_spacing.x = split_gap;
                                ui.allocate_ui_with_layout(
                                    Vec2::new(left_w, 0.0),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        ui.set_min_width(left_w);
                                        ui.set_max_width(left_w);
                                        ui.spacing_mut().item_spacing.y = 6.0;
                                        self.render_order_ticket(
                                            ui,
                                            &base_sym,
                                            live_price,
                                            manual_proxy.clone(),
                                        );
                                    },
                                );
                                ui.allocate_ui_with_layout(
                                    Vec2::new(right_w, 0.0),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        ui.set_min_width(right_w);
                                        ui.set_max_width(right_w);
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        self.render_orderbook_pane(
                                            ui,
                                            &base_sym,
                                            live_price,
                                            change_pct,
                                        );
                                    },
                                );
                            });
                        }
                        let bottom = ticket.allocate_space(ui).rect.bottom();
                        (ticket, bottom)
                    },
                );
                let (mut ticket, bottom) = left.inner;
                let right = ui.allocate_ui_with_layout(
                    Vec2::new(right_col_w, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_min_width(right_col_w);
                        ui.set_max_width(right_col_w);
                        ui.spacing_mut().item_spacing.y = 8.0;
                        if let Some(a) = self.render_alt_gainers_scanner_card(
                            ui, &base_sym, manual_proxy.clone(), 430.0, Some(bottom),
                        ) {
                            action = Some(a);
                        }
                    },
                );
                let extra = (right.response.rect.bottom() - bottom).max(0.0);
                if extra > 0.0 {
                    let mut bounds = ticket.content_ui.min_rect();
                    bounds.max.y += extra;
                    ticket.content_ui.expand_to_include_rect(bounds);
                }
                ticket.paint(ui);
            });
            // Use the parent width below both columns, including the scanner.
            if let Some(a) = self.render_bottom_tabs(ui, &base_sym, &prices, ai_creds, manual_proxy) {
                action = Some(a);
            }
        } else {
            ui.spacing_mut().item_spacing.y = 8.0;
            // 1. Compact Header Bar (Pair Selector + Add Coin + Mode Badge + Chart toggle + Settings)
            if let Some(a) = self.render_header_bar(ui, &base_sym, change_pct, chart_asset, &prices)
            {
                action = Some(a);
            }

            // Optional add/manage coins bar
            if self.show_add_coin {
                self.render_watchlist_manager(ui, &base_sym);
            }

            // Optional plain-language Settings & Guide drawer
            if self.show_more_drawer {
                self.render_guide_and_settings_drawer(
                    ui,
                    &base_sym,
                    live_price,
                    manual_proxy.clone(),
                );
            }

            // 2. Embedded Live K-line Chart right above the order panel in Paper mode
            //    (Live mode embeds the full K-line & technical analysis chart_panel from main.rs above!)
            if self.account_mode == AccountMode::Paper && self.show_inline_chart {
                if let Some(a) = self.render_inline_kline_card(ui, &base_sym, live_price, change_pct)
                {
                    action = Some(a);
                }
            }

            // 3. Main Split Trading Card (Left: Paper/Live Order Ticket | Right: Live Orderbook)
            Self::show_full_width_card(ui, |ui| {
                let total_w = ui.available_width();
                let gap = 8.0;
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

            // 4. Bottom Positions / Open Orders / Bot / Trades Card
            if let Some(a) =
                self.render_bottom_tabs(ui, &base_sym, &prices, ai_creds, manual_proxy.clone())
            {
                action = Some(a);
            }

            // 5. Real-time Altcoin Gainers & Extreme/Normal Capital Flow Scanner (Live Trading bottom card)
            if self.account_mode == AccountMode::Live {
                if let Some(a) =
                    self.render_alt_gainers_scanner_card(ui, &base_sym, manual_proxy, 260.0, None)
                {
                    action = Some(a);
                }
            }
        }

        action
    }

    fn card_frame() -> Frame {
        Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::same(11))
    }

    fn subcard_frame() -> Frame {
        Frame::new()
            .fill(SUBCARD)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(8.0)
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
    ) -> Option<PaperUiAction> {
        let mut action = None;
        Self::show_full_width_card(ui, |ui| {
            ui.horizontal(|ui| {
                // Pair Selector backed by user's customizable watchlist
                let list_clone = self.watchlist.clone();
                egui::ComboBox::from_id_salt("simple_pair_selector")
                    .selected_text(
                        RichText::new(format!("{base_sym}USDT"))
                            .size(15.5)
                            .strong()
                            .color(INK),
                    )
                    .width(120.0)
                    .show_ui(ui, |ui| {
                        for sym in &list_clone {
                            let px_txt = prices
                                .get(sym)
                                .map(|p| format!("  ${}", format_price(*p)))
                                .unwrap_or_default();
                            if ui
                                .selectable_label(base_sym == sym, format!("{sym}USDT{px_txt}"))
                                .clicked()
                            {
                                self.set_symbol(sym);
                            }
                        }
                    });

                if ui
                    .small_button(RichText::new("+ 币种").color(if self.show_add_coin {
                        GOLD
                    } else {
                        ACCENT_LAVENDER
                    }))
                    .on_hover_text("添加或管理交易币种（支持任意币种如 PEPE、SUI、AVAX）")
                    .clicked()
                {
                    self.show_add_coin = !self.show_add_coin;
                }

                // Clear Mode Badge matching the active sidebar tab (模拟交易 vs 实盘交易)
                let (badge_txt, badge_bg, badge_stroke, badge_fg) =
                    match (self.account_mode, self.live_market_kind) {
                        (AccountMode::Paper, _) => {
                            ("模拟盘", ACCENT_VIOLET, Stroke::NONE, Color32::WHITE)
                        }
                        (AccountMode::Live, MarketKind::Spot) => (
                            "实盘现货 · 真实资金",
                            PRIMARY_FILL,
                            Stroke::new(1.0_f32, PRIMARY_STROKE),
                            INK,
                        ),
                        (AccountMode::Live, MarketKind::Perpetual) => (
                            "实盘永续合约 · 真实资金",
                            PRIMARY_FILL,
                            Stroke::new(1.0_f32, PRIMARY_STROKE),
                            INK,
                        ),
                    };
                Frame::new()
                    .fill(badge_bg)
                    .stroke(badge_stroke)
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(8, 3))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(badge_txt)
                                .size(11.0)
                                .strong()
                                .color(badge_fg),
                        );
                    });

                let chg_col = if change_pct >= 0.0 {
                    LONG_GREEN
                } else {
                    SHORT_RED
                };
                if !self.instrument_missing() {
                    ui.label(
                        RichText::new(format!("{change_pct:+.2}%"))
                            .size(12.0)
                            .strong()
                            .color(chg_col),
                    );
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let more_lbl = if self.show_more_drawer {
                        "收起设置"
                    } else {
                        "设置与说明"
                    };
                    if ui
                        .small_button(RichText::new(more_lbl).color(if self.show_more_drawer {
                            GOLD
                        } else {
                            DIM
                        }))
                        .on_hover_text("查看收益曲线、机器人保护伞或实盘 API 设置")
                        .clicked()
                    {
                        self.show_more_drawer = !self.show_more_drawer;
                    }

                    if self.account_mode == AccountMode::Live
                        && ui
                            .small_button(RichText::new("改实盘密码").color(ACCENT_LAVENDER))
                            .on_hover_text("修改进入实盘交易时的访问密码")
                            .clicked()
                    {
                        action = Some(PaperUiAction::OpenChangeLivePassword);
                    }

                    if ui
                        .small_button(if self.show_inline_chart {
                            "隐藏K线"
                        } else {
                            "显示K线"
                        })
                        .on_hover_text("展开或收起上方实时 K 线")
                        .clicked()
                    {
                        self.show_inline_chart = !self.show_inline_chart;
                    }

                    if !chart_asset.is_empty() && self.account_mode == AccountMode::Paper {
                        let chart_base = normalize_pair(chart_asset).0;
                        if chart_base != base_sym
                            && ui
                                .small_button(format!("同步 {chart_base}"))
                                .on_hover_text("切换到主 K 线分析页正在看的币种")
                                .clicked()
                        {
                            self.add_coin_to_watchlist(&chart_base);
                        }
                    }

                    match self.account_mode {
                        AccountMode::Paper => {
                            if let Some(ref sum) = self.summary {
                                let eq = clean_zero(sum.equity);
                                let ret = clean_zero(sum.total_return_pct);
                                let ret_col = if ret >= 0.0 { LONG_GREEN } else { SHORT_RED };
                                if sum.account.circuit_breaker_tripped
                                    && ui
                                        .small_button(
                                            RichText::new("已停手·点此恢复").color(SHORT_RED),
                                        )
                                        .clicked()
                                {
                                    if let Ok(eng) = PaperEngine::open(&self.db_path) {
                                        if eng.reset_circuit_breaker().is_ok() {
                                            self.feedback = Some((true, "已解除机器人保护锁".into()));
                                            self.dirty = true;
                                        }
                                    }
                                }
                                ui.label(
                                    RichText::new(format!("{ret:+.2}%"))
                                        .size(11.0)
                                        .color(ret_col),
                                );
                                ui.label(
                                    RichText::new(format!("权益 ${eq:.2}"))
                                        .size(11.5)
                                        .strong()
                                        .color(INK),
                                );
                            }
                        }
                        AccountMode::Live => {
                            if let Some(b) = self.live_balance.as_ref().filter(|b| {
                                self.balance_error.is_none() && b.exchange == self.order_exchange
                                    && b.market_kind == self.live_market_kind
                            }) {
                                ui.label(
                                    RichText::new(format!(
                                        "{}可用 ${:.2}",
                                        self.live_market_kind.label(),
                                        b.usdt_available
                                    ))
                                    .size(11.5)
                                    .strong()
                                    .color(LIVE_ORANGE),
                                );
                            } else {
                                ui.label(
                                    RichText::new("实盘未同步余额")
                                        .size(11.0)
                                        .color(LIVE_ORANGE),
                                );
                            }
                        }
                    }
                    let _ = &mut action;
                });
            });
        });
        action
    }

    fn render_watchlist_manager(&mut self, ui: &mut egui::Ui, base_sym: &str) {
        Self::show_full_width_card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("管理交易币种")
                        .size(12.5)
                        .strong()
                        .color(INK),
                );
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.new_coin_input)
                        .hint_text("输入币种代码，如 PEPE / SUI / AVAX / TON")
                        .desired_width(240.0),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (ui.button("添加并切换").clicked() || enter)
                    && !self.new_coin_input.trim().is_empty()
                {
                    let raw = self.new_coin_input.clone();
                    if self.add_coin_to_watchlist(&raw) {
                        self.new_coin_input.clear();
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.small_button("完成").clicked() {
                        self.show_add_coin = false;
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                let list = self.watchlist.clone();
                let can_remove = list.len() > 1;
                for sym in list {
                    let active = sym == base_sym;
                    Frame::new()
                        .fill(if active { ACCENT_VIOLET } else { FIELD_BG })
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(6, 3))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(&sym)
                                                .size(11.5)
                                                .strong()
                                                .color(if active { Color32::WHITE } else { INK }),
                                        )
                                        .fill(Color32::TRANSPARENT)
                                        .stroke(Stroke::NONE),
                                    )
                                    .clicked()
                                {
                                    self.set_symbol(&sym);
                                }
                                if can_remove
                                    && ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("×").size(11.0).color(DIM),
                                            )
                                            .fill(Color32::TRANSPARENT)
                                            .stroke(Stroke::NONE),
                                        )
                                        .on_hover_text(format!("从快捷列表移除 {sym}"))
                                        .clicked()
                                {
                                    self.remove_coin_from_watchlist(&sym);
                                }
                            });
                        });
                }
            });
        });
    }

    fn render_inline_kline_card(
        &mut self,
        ui: &mut egui::Ui,
        base_sym: &str,
        live_price: f64,
        change_pct: f64,
    ) -> Option<PaperUiAction> {
        let mut action = None;
        Self::show_full_width_card(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{base_sym}/USDT 实时 K 线"))
                        .size(12.5)
                        .strong()
                        .color(INK),
                );
                ui.separator();
                for iv in CHART_INTERVALS {
                    let selected = self.chart_interval == iv;
                    if ui
                        .selectable_label(selected, RichText::new(iv.label()).size(11.5))
                        .clicked()
                    {
                        self.chart_interval = iv;
                        self.last_chart_fetch = Instant::now() - Duration::from_secs(60);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .small_button("打开大图分析")
                        .on_hover_text("跳到完整 K 线页查看威科夫、形态识别与 AI 深度解读")
                        .clicked()
                    {
                        action = Some(PaperUiAction::OpenChart(base_sym.to_owned()));
                    }
                    ui.label(
                        RichText::new("EMA20")
                            .size(10.5)
                            .color(GOLD),
                    );
                });
            });

            let plot_w = ui.available_width();
            let plot_h = 134.0;
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(plot_w, plot_h), egui::Sense::hover());
            let painter = ui.painter_at(rect);
            painter.rect(
                rect,
                8.0,
                WELL,
                Stroke::new(1.0_f32, BORDER_SUBTLE),
                egui::StrokeKind::Inside,
            );

            // Overlay live tick price onto the newest candle for real-time movement
            let mut candles = self.chart_candles.clone();
            if let Some(last) = candles.last_mut() {
                if live_price > 0.0 && self.chart_symbol == base_sym {
                    last.close = live_price;
                    last.high = last.high.max(live_price);
                    last.low = last.low.min(live_price);
                }
            }

            if candles.len() < 2 {
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    if self.chart_busy {
                        format!("正在加载 {base_sym}/USDT K 线…")
                    } else {
                        "等待 K 线数据同步…".into()
                    },
                    egui::FontId::proportional(11.5),
                    MUTED,
                );
                return;
            }

            let right_axis_w = 64.0;
            let vol_h = 28.0;
            let price_rect = egui::Rect::from_min_max(
                egui::pos2(rect.left() + 6.0, rect.top() + 14.0),
                egui::pos2(rect.right() - right_axis_w, rect.bottom() - vol_h - 4.0),
            );
            let vol_rect = egui::Rect::from_min_max(
                egui::pos2(price_rect.left(), price_rect.bottom() + 2.0),
                egui::pos2(price_rect.right(), rect.bottom() - 4.0),
            );

            // Compute EMA20 across all fetched candles, then display the latest 56 bars
            let mut ema20 = Vec::with_capacity(candles.len());
            let k = 2.0 / 21.0;
            let mut prev = candles[0].close;
            for c in &candles {
                prev = c.close * k + prev * (1.0 - k);
                ema20.push(prev);
            }

            let show_n = candles.len().min(56);
            let start = candles.len() - show_n;
            let vis_candles = &candles[start..];
            let vis_ema = &ema20[start..];

            let mut lo = f64::INFINITY;
            let mut hi = f64::NEG_INFINITY;
            let mut max_vol = 0.0_f64;
            for (c, &e) in vis_candles.iter().zip(vis_ema.iter()) {
                lo = lo.min(c.low).min(e);
                hi = hi.max(c.high).max(e);
                max_vol = max_vol.max(c.volume);
            }
            if !lo.is_finite() || !hi.is_finite() || hi <= lo {
                return;
            }
            let pad = (hi - lo) * 0.08;
            lo -= pad;
            hi += pad;

            let y_of = |px: f64| -> f32 {
                let norm = ((px - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
                price_rect.bottom() - norm * price_rect.height()
            };

            // Horizontal price grid + right labels
            for i in 0..=3 {
                let frac = i as f32 / 3.0;
                let y = price_rect.top() + frac * price_rect.height();
                let val = hi - (hi - lo) * frac as f64;
                painter.line_segment(
                    [egui::pos2(price_rect.left(), y), egui::pos2(price_rect.right(), y)],
                    Stroke::new(0.6_f32, Color32::from_rgba_unmultiplied(126, 122, 154, 34)),
                );
                painter.text(
                    egui::pos2(price_rect.right() + 4.0, y),
                    egui::Align2::LEFT_CENTER,
                    format_price(val),
                    egui::FontId::monospace(9.5),
                    MUTED,
                );
            }

            let step = price_rect.width() / show_n as f32;
            let body_w = (step * 0.62).clamp(2.0, 9.0);
            let mut ema_pts = Vec::with_capacity(show_n);

            for (i, (c, &e)) in vis_candles.iter().zip(vis_ema.iter()).enumerate() {
                let cx = price_rect.left() + (i as f32 + 0.5) * step;
                let up = c.close >= c.open;
                let col = if up { LONG_GREEN } else { SHORT_RED };

                // Wick
                painter.line_segment(
                    [egui::pos2(cx, y_of(c.high)), egui::pos2(cx, y_of(c.low))],
                    Stroke::new(1.0_f32, col),
                );
                // Body
                let y_open = y_of(c.open);
                let y_close = y_of(c.close);
                let top = y_open.min(y_close);
                let bot = y_open.max(y_close).max(top + 1.0);
                painter.rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(cx - body_w * 0.5, top),
                        egui::pos2(cx + body_w * 0.5, bot),
                    ),
                    1.0,
                    col,
                );

                // Volume bar
                if max_vol > 0.0 {
                    let vh = ((c.volume / max_vol) as f32 * vol_rect.height()).max(1.0);
                    let vcol = if up {
                        Color32::from_rgba_unmultiplied(46, 189, 133, 95)
                    } else {
                        Color32::from_rgba_unmultiplied(246, 70, 93, 95)
                    };
                    painter.rect_filled(
                        egui::Rect::from_min_max(
                            egui::pos2(cx - body_w * 0.5, vol_rect.bottom() - vh),
                            egui::pos2(cx + body_w * 0.5, vol_rect.bottom()),
                        ),
                        0.5,
                        vcol,
                    );
                }

                ema_pts.push(egui::pos2(cx, y_of(e)));
            }

            if ema_pts.len() >= 2 {
                painter.add(egui::Shape::line(ema_pts, Stroke::new(1.3_f32, GOLD)));
            }

            // Live price horizontal indicator & tag
            let last_close = vis_candles.last().map(|c| c.close).unwrap_or(live_price);
            if last_close > 0.0 {
                let ly = y_of(last_close);
                let lcol = if change_pct >= 0.0 {
                    LONG_GREEN
                } else {
                    SHORT_RED
                };
                painter.line_segment(
                    [egui::pos2(price_rect.left(), ly), egui::pos2(price_rect.right(), ly)],
                    Stroke::new(0.9_f32, Color32::from_rgba_unmultiplied(lcol.r(), lcol.g(), lcol.b(), 145)),
                );
                let tag_rect = egui::Rect::from_min_size(
                    egui::pos2(price_rect.right() + 2.0, ly - 8.0),
                    Vec2::new(right_axis_w - 4.0, 16.0),
                );
                painter.rect_filled(tag_rect, 3.0, lcol);
                painter.text(
                    tag_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    format_price(last_close),
                    egui::FontId::monospace(9.5),
                    Color32::WHITE,
                );
            }

            // Interactive hover crosshair + OHLCV readout
            let mut header_info = format!(
                "最新 {} · 24h {:+.2}%",
                format_price(last_close),
                change_pct
            );
            if let Some(pos) = resp.hover_pos().filter(|p| price_rect.contains(*p)) {
                let idx = (((pos.x - price_rect.left()) / step).floor() as isize)
                    .clamp(0, (show_n - 1) as isize) as usize;
                let c = &vis_candles[idx];
                let cx = price_rect.left() + (idx as f32 + 0.5) * step;
                painter.line_segment(
                    [egui::pos2(cx, price_rect.top()), egui::pos2(cx, vol_rect.bottom())],
                    Stroke::new(0.8_f32, Color32::from_white_alpha(75)),
                );
                painter.line_segment(
                    [egui::pos2(price_rect.left(), pos.y), egui::pos2(price_rect.right(), pos.y)],
                    Stroke::new(0.8_f32, Color32::from_white_alpha(75)),
                );
                let bar_chg = if c.open > 0.0 {
                    ((c.close - c.open) / c.open) * 100.0
                } else {
                    0.0
                };
                header_info = format!(
                    "{}  开 {}  高 {}  低 {}  收 {} ({:+.2}%)",
                    beijing_hm(c.open_time_ms),
                    format_price(c.open),
                    format_price(c.high),
                    format_price(c.low),
                    format_price(c.close),
                    bar_chg
                );
            }
            painter.text(
                egui::pos2(price_rect.left() + 4.0, rect.top() + 3.0),
                egui::Align2::LEFT_TOP,
                header_info,
                egui::FontId::monospace(10.0),
                DIM,
            );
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
        if self.account_mode == AccountMode::Live {
            self.render_live_order_ticket(ui, base_sym, live_price, manual_proxy);
            return;
        }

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
                            self.slider_pct = 0.0;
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
                .on_hover_text("逐仓模式：每笔仓位保证金独立核算");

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
                            self.last_chart_fetch = Instant::now() - Duration::from_secs(60);
                        }
                    }
                });
        });

        // 3. Order Type Selector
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
                            "市价单 — 最简单，直接按当前盘口成交",
                        )
                        .clicked()
                    {
                        self.order_type = OrderType::Market;
                    }
                    if ui
                        .selectable_label(
                            self.order_type == OrderType::Limit,
                            "限价单 — 设定价格等待市场触达成交",
                        )
                        .clicked()
                    {
                        self.order_type = OrderType::Limit;
                        if self.order_limit_price.trim().is_empty() && live_price > 0.0 {
                            self.order_limit_price = format_price(live_price);
                        }
                    }
                });

            if self.order_type == OrderType::Limit {
                ui.horizontal(|ui| {
                    let bbo_w = 64.0;
                    let input_w = (ui.available_width() - bbo_w - 6.0).max(100.0);
                    ui.add_sized(
                        Vec2::new(input_w, 30.0),
                        egui::TextEdit::singleline(&mut self.order_limit_price)
                            .hint_text("委托价格 (USDT)")
                            .vertical_align(egui::Align::Center),
                    );
                    let best_btn = egui::Button::new(RichText::new("最优价").size(12.0).strong().color(INK))
                        .fill(FIELD_BG)
                        .stroke(Stroke::new(1.2_f32, INK))
                        .corner_radius(7.0);
                    if ui.add_sized(Vec2::new(bbo_w, 30.0), best_btn).clicked() {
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

        // 4. Quantity / Amount Input + Unit Toggle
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
            let unit_w = 62.0;
            let input_w = (ui.available_width() - unit_w - 6.0).max(100.0);
            let hint = match (self.trade_mode, self.amount_unit) {
                (TradeMode::Open, AmountUnit::Usdt) => {
                    if self.slider_pct > 0.005 {
                        format!(
                            "约 {:.0} USDT ({:.0}%)",
                            max_open_usdt * self.slider_pct as f64,
                            self.slider_pct * 100.0
                        )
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
                (TradeMode::Close, _) => {
                    format!("平仓比例 {:.0}%（留空按滑块）", self.slider_pct * 100.0)
                }
            };
            let edit = ui.add_sized(
                Vec2::new(input_w, 30.0),
                egui::TextEdit::singleline(&mut self.amount_input)
                    .hint_text(hint)
                    .vertical_align(egui::Align::Center),
            );
            if edit.changed() && !self.amount_input.trim().is_empty() {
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

        // 5. Binance-style 5-diamond slider
        if diamond_pct_slider(ui, &mut self.slider_pct) {
            self.amount_input.clear();
        }

        // 6. Available balance + Gold [+] reset button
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
                    .on_hover_text("一键重置模拟资金为 $10,000 USDT")
                    .clicked()
                {
                    if let Ok(eng) = PaperEngine::open(&self.db_path) {
                        match eng.reset_account(10_000.0) {
                            Ok(()) => {
                                self.feedback =
                                    Some((true, "已重新领取 $10,000 模拟资金".into()));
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

        // 7. Optional TP/SL
        if self.trade_mode == TradeMode::Open {
            ui.horizontal(|ui| {
                ui.checkbox(
                    &mut self.enable_tpsl,
                    RichText::new("止盈/止损").size(12.0).color(DIM),
                );
                if self.enable_tpsl && entry_ref > 0.0 {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("做空 2R").clicked() {
                            self.order_sl = format_price(entry_ref * 1.02);
                            self.order_tp = format_price(entry_ref * 0.96);
                        }
                        if ui.small_button("做多 2R").clicked() {
                            self.order_sl = format_price(entry_ref * 0.98);
                            self.order_tp = format_price(entry_ref * 1.04);
                        }
                    });
                }
            });
            if self.enable_tpsl {
                ui.columns(2, |cols| {
                    cols[0].add_sized(
                        Vec2::new(cols[0].available_width(), 26.0),
                        egui::TextEdit::singleline(&mut self.order_tp)
                            .hint_text("止盈价 TP")
                            .vertical_align(egui::Align::Center),
                    );
                    cols[1].add_sized(
                        Vec2::new(cols[1].available_width(), 26.0),
                        egui::TextEdit::singleline(&mut self.order_sl)
                            .hint_text("止损价 SL")
                            .vertical_align(egui::Align::Center),
                    );
                });
            }
        }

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
                    self.submit_open_side(
                        PositionSide::Long,
                        live_price,
                        cash,
                        manual_proxy.clone(),
                    );
                }

                ui.add_space(3.0);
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
                    &format!("平 {:.0}%", self.slider_pct * 100.0),
                    LONG_GREEN,
                    long_qty > 0.0,
                ) {
                    self.submit_close_side(PositionSide::Long, live_price);
                }

                ui.add_space(5.0);
                kv_line(ui, "可平空仓", &format!("{short_qty:.5} {base_sym}"), SHORT_RED);
                if big_action_button(
                    ui,
                    "平空",
                    &format!("平 {:.0}%", self.slider_pct * 100.0),
                    SHORT_RED,
                    short_qty > 0.0,
                ) {
                    self.submit_close_side(PositionSide::Short, live_price);
                }
            }
        }

        if let Some((ok, ref msg)) = self.feedback {
            ui.label(
                RichText::new(msg)
                    .size(11.5)
                    .color(if ok { LONG_GREEN } else { SHORT_RED }),
            );
        }
    }

    fn render_live_order_ticket(
        &mut self,
        ui: &mut egui::Ui,
        base_sym: &str,
        live_price: f64,
        manual_proxy: Option<String>,
    ) {
        let ex = self.order_exchange;
        let is_perp = self.live_market_kind == MarketKind::Perpetual;

        // Warning banner clearly distinguishing real money API mode
        Frame::new()
            .fill(Color32::from_rgba_premultiplied(36, 28, 66, 200))
            .stroke(Stroke::new(1.0_f32, PRIMARY_STROKE))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::symmetric(8, 5))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "实盘 API · {} {}真钱交易",
                            ex.label(),
                            self.live_market_kind.label()
                        ))
                        .size(11.5)
                        .strong()
                        .color(ACCENT_LAVENDER),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let btn_lbl = if self.balance_busy {
                            "查询中…"
                        } else if is_perp {
                            "刷新余额/持仓"
                        } else {
                            "刷新余额"
                        };
                        if ui.small_button(btn_lbl).clicked() {
                            self.spawn_fetch_live_balance(manual_proxy.clone());
                        }
                    });
                });
            });

        // Market Type Segmented Bar: [ 现货实盘 | 永续合约 ]
        Frame::new()
            .fill(WELL)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::same(2))
            .show(ui, |ui| {
                let w = ui.available_width();
                let half = ((w - 4.0) * 0.5).floor().max(80.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (mk, label) in [
                        (MarketKind::Spot, "现货实盘 (1x)"),
                        (MarketKind::Perpetual, "永续合约 (USDT本位)"),
                    ] {
                        let active = self.live_market_kind == mk;
                        let (fill, stroke) = if active {
                            (PRIMARY_FILL, Stroke::new(1.0_f32, PRIMARY_STROKE))
                        } else {
                            (Color32::TRANSPARENT, Stroke::NONE)
                        };
                        let btn = egui::Button::new(
                            RichText::new(label)
                                .size(12.0)
                                .strong()
                                .color(if active { INK } else { MUTED }),
                        )
                        .fill(fill)
                        .stroke(stroke)
                        .corner_radius(6.0);
                        if ui.add_sized(Vec2::new(half, 26.0), btn).clicked() && !active {
                            self.live_market_kind = mk;
                            self.slider_pct = 0.0;
                            self.trade_mode = TradeMode::Open;
                            self.pending_live_confirm = None;
                            self.last_book_fetch = Instant::now() - Duration::from_secs(60);
                            if self.exchange_keys.is_configured(ex) {
                                self.spawn_fetch_live_balance(manual_proxy.clone());
                            }
                        }
                    }
                });
            });

        // Perpetual Open / Close sub-tabs
        if is_perp {
            Frame::new()
                .fill(WELL)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::same(2))
                .show(ui, |ui| {
                    let w = ui.available_width();
                    let half = ((w - 4.0) * 0.5).floor().max(80.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for (mode, label) in [
                            (TradeMode::Open, "合约开仓"),
                            (TradeMode::Close, "合约平仓 (只减仓)"),
                        ] {
                            let active = self.trade_mode == mode;
                            let btn = egui::Button::new(
                                RichText::new(label)
                                    .size(12.0)
                                    .strong()
                                    .color(if active { INK } else { MUTED }),
                            )
                            .fill(if active {
                                Color32::from_rgba_premultiplied(54, 48, 76, 225)
                            } else {
                                Color32::TRANSPARENT
                            })
                            .stroke(Stroke::NONE)
                            .corner_radius(6.0);
                            if ui.add_sized(Vec2::new(half, 24.0), btn).clicked() {
                                if self.trade_mode != mode {
                                    self.slider_pct = 0.0;
                                }
                                self.trade_mode = mode;
                                self.pending_live_confirm = None;
                            }
                        }
                    });
                });
        }

        // Margin Mode + Leverage + Exchange row
        ui.horizontal(|ui| {
            let w = ui.available_width();
            ui.spacing_mut().item_spacing.x = 6.0;
            if is_perp {
                let col_w = ((w - 12.0) / 3.0).floor().max(60.0);
                let margin_btn = egui::Button::new(
                    RichText::new(self.live_margin_mode.label())
                        .size(12.0)
                        .strong()
                        .color(INK),
                )
                .fill(FIELD_BG)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(6.0);
                if ui
                    .add_sized(Vec2::new(col_w, 24.0), margin_btn)
                    .on_hover_text("点击切换逐仓 / 全仓保证金模式")
                    .clicked()
                {
                    self.live_margin_mode = match self.live_margin_mode {
                        MarginMode::Isolated => MarginMode::Cross,
                        MarginMode::Cross => MarginMode::Isolated,
                    };
                }

                egui::ComboBox::from_id_salt("live_lev_cb")
                    .selected_text(
                        RichText::new(format!("{:.0}x", self.live_leverage))
                            .size(12.0)
                            .strong()
                            .color(GOLD),
                    )
                    .width(col_w)
                    .show_ui(ui, |ui| {
                        for lev in LEVERAGE_PRESETS {
                            if ui
                                .selectable_label(
                                    (self.live_leverage - lev).abs() < 0.1,
                                    format!("{lev:.0}x"),
                                )
                                .clicked()
                            {
                                self.live_leverage = lev;
                            }
                        }
                    });

                egui::ComboBox::from_id_salt("live_ex_cb")
                    .selected_text(RichText::new(ex.label()).size(12.0).strong().color(INK))
                    .width(col_w)
                    .show_ui(ui, |ui| {
                        for item in ExchangeKind::ALL {
                            if ui
                                .selectable_label(self.order_exchange == item, item.label())
                                .clicked()
                            {
                                self.order_exchange = item;
                                self.live_balance = None;
                                self.pending_live_confirm = None;
                                self.last_book_fetch = Instant::now() - Duration::from_secs(60);
                                if self.exchange_keys.is_configured(item) {
                                    self.spawn_fetch_live_balance(manual_proxy.clone());
                                }
                            }
                        }
                    });
            } else {
                let half = ((w - 6.0) * 0.5).floor().max(80.0);
                let spot_btn =
                    egui::Button::new(RichText::new("现货账户 (1x)").size(12.0).color(INK))
                        .fill(FIELD_BG)
                        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                        .corner_radius(6.0)
                        .sense(egui::Sense::hover());
                ui.add_sized(Vec2::new(half, 24.0), spot_btn);

                egui::ComboBox::from_id_salt("live_ex_cb")
                    .selected_text(RichText::new(ex.label()).size(12.0).strong().color(INK))
                    .width(half)
                    .show_ui(ui, |ui| {
                        for item in ExchangeKind::ALL {
                            if ui
                                .selectable_label(self.order_exchange == item, item.label())
                                .clicked()
                            {
                                self.order_exchange = item;
                                self.live_balance = None;
                                self.pending_live_confirm = None;
                                self.last_book_fetch = Instant::now() - Duration::from_secs(60);
                                if self.exchange_keys.is_configured(item) {
                                    self.spawn_fetch_live_balance(manual_proxy.clone());
                                }
                            }
                        }
                    });
            }
        });

        let missing = self.instrument_missing();
        if missing {
            if self.pending_live_confirm.as_ref().is_some_and(|p| normalize_pair(&p.req.symbol).0 == base_sym) {
                self.pending_live_confirm = None;
            }
            ui.label(
                RichText::new(format!(
                    "{} 没有 {base_sym}/USDT {}，请切换币种或交易所。",
                    self.order_exchange.label(), self.live_market_kind.label()
                )).size(12.0).strong().color(LIVE_ORANGE),
            );
        }

        // Keep the final field mounted until Save, even when the first character makes
        // the credentials look complete. Otherwise lost_focus never saves that field.
        if !self.exchange_keys.is_configured(ex) {
            self.inline_key_setup = Some(ex);
        }
        if self.inline_key_setup == Some(ex) {
            Self::show_full_width_subcard(ui, |ui| {
                ui.label(
                    RichText::new(format!("第一步：配置 {} API 密钥（仅存本机）", ex.label()))
                        .size(12.5)
                        .strong()
                        .color(GOLD),
                );
                let perm_hint = if ex == ExchangeKind::Binance {
                    "使用 Binance 系统生成的 HMAC 密钥。保存并测试连接只查询账户，不会下单。"
                } else if is_perp {
                    "在交易所官网创建具备「现货 + 合约交易」权限的 API Key，填入下方保存并测试连接后即可实盘交易现货与永续合约。"
                } else {
                    "在交易所官网创建具备「现货交易」权限的 API Key，填入下方保存并测试连接后即可实盘下单。"
                };
                ui.label(RichText::new(perm_hint).size(11.0).color(DIM));
                self.render_exchange_key_fields(ui, ex);
                ui.horizontal(|ui| {
                    if ui.add_enabled(self.exchange_keys.is_configured(ex), egui::Button::new("保存并测试连接")).clicked() {
                        match self.exchange_keys.save_default() {
                            Ok(()) => {
                                self.inline_key_setup = None;
                                self.spawn_fetch_live_balance(manual_proxy.clone());
                            }
                            Err(e) => self.feedback = Some((false, e)),
                        }
                    }
                });
            });
            if let Some((ok, ref msg)) = self.feedback {
                ui.label(
                    RichText::new(msg)
                        .size(11.5)
                        .color(if ok { LONG_GREEN } else { SHORT_RED }),
                );
            }
            return;
        }

        // Order type selector (Market / Limit)
        egui::ComboBox::from_id_salt("live_order_type_cb")
            .selected_text(
                RichText::new(match self.order_type {
                    OrderType::Market => "市价单（按当前交易所盘口成交）",
                    OrderType::Limit => "限价单（挂单到交易所撮合）",
                })
                .size(12.0)
                .color(INK),
            )
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(self.order_type == OrderType::Market, "市价单")
                    .clicked()
                {
                    self.order_type = OrderType::Market;
                }
                if ui
                    .selectable_label(self.order_type == OrderType::Limit, "限价单")
                    .clicked()
                {
                    self.order_type = OrderType::Limit;
                    if self.order_limit_price.trim().is_empty() && live_price > 0.0 {
                        self.order_limit_price = format_price(live_price);
                    }
                }
            });

        if self.order_type == OrderType::Limit {
            ui.horizontal(|ui| {
                let bbo_w = 64.0;
                let input_w = (ui.available_width() - bbo_w - 6.0).max(100.0);
                ui.add_sized(
                    Vec2::new(input_w, 28.0),
                    egui::TextEdit::singleline(&mut self.order_limit_price)
                        .hint_text("委托价 (USDT)")
                        .vertical_align(egui::Align::Center),
                );
                let best_btn = egui::Button::new(RichText::new("最优价").size(12.0).color(INK))
                    .fill(FIELD_BG)
                    .stroke(Stroke::new(1.0_f32, INK))
                    .corner_radius(6.0);
                if ui.add_sized(Vec2::new(bbo_w, 28.0), best_btn).clicked() {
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

        // Amount input + unit toggle
        ui.horizontal(|ui| {
            let unit_w = 62.0;
            let input_w = (ui.available_width() - unit_w - 6.0).max(100.0);
            let hint = match self.amount_unit {
                AmountUnit::Usdt => {
                    if is_perp {
                        "合约名义价值 (USDT)".to_owned()
                    } else {
                        "实盘金额 (USDT)".to_owned()
                    }
                }
                AmountUnit::Coin => format!("实盘数量 ({base_sym})"),
            };
            ui.add_sized(
                Vec2::new(input_w, 30.0),
                egui::TextEdit::singleline(&mut self.amount_input)
                    .hint_text(hint)
                    .vertical_align(egui::Align::Center),
            );
            let unit_lbl = match self.amount_unit {
                AmountUnit::Usdt => "USDT".to_owned(),
                AmountUnit::Coin => base_sym.to_owned(),
            };
            let unit_btn = egui::Button::new(RichText::new(unit_lbl).size(12.0).strong().color(INK))
                .fill(FIELD_BG)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(7.0);
            if ui.add_sized(Vec2::new(unit_w, 30.0), unit_btn).clicked() {
                self.amount_unit = match self.amount_unit {
                    AmountUnit::Usdt => AmountUnit::Coin,
                    AmountUnit::Coin => AmountUnit::Usdt,
                };
                self.amount_input.clear();
            }
        });

        if diamond_pct_slider(ui, &mut self.slider_pct) {
            self.amount_input.clear();
        }

        let matched_bal = self
            .live_balance
            .as_ref()
            .filter(|b| b.exchange == ex && b.market_kind == self.live_market_kind);
        let current = matched_bal.filter(|_| self.balance_error.is_none());
        let avail_usdt = current.map(|b| format!("{:.2} USDT", b.usdt_available))
            .unwrap_or_else(|| "—".to_owned());
        if let Some(error) = &self.balance_error {
            ui.colored_label(SHORT_RED, error);
        }
        if is_perp {
            kv_line(ui, "合约可用保证金", &avail_usdt, INK);
            kv_line(
                ui,
                "最大可开名义",
                &current.map(|b| format!("{:.2} USDT ({:.0}x)", b.usdt_available * self.live_leverage, self.live_leverage))
                    .unwrap_or_else(|| "—".to_owned()),
                DIM,
            );
            if ex != ExchangeKind::Binance && !missing {
                let ct = matched_bal.map(|b| b.contract_spec.ct_val).unwrap_or(0.01);
                ui.label(
                    RichText::new(format!(
                        "{} 永续按张下单（1 张 ≈ {ct} {base_sym}），下单时自动折算张数并在二次确认中展示",
                        ex.label()
                    ))
                    .size(10.5)
                    .color(MUTED),
                );
            }
        } else {
            let avail_base = current
                .filter(|b| b.base_symbol == base_sym)
                .map(|b| format!("{:.5} {base_sym}", b.base_available))
                .unwrap_or_else(|| "—".to_owned());
            kv_line(ui, "实盘可用 USDT", &avail_usdt, INK);
            kv_line(
                ui,
                &format!("实盘可卖 {base_sym}"),
                &avail_base,
                DIM,
            );
        }

        // Action buttons (step 1: prepares confirmation strip to prevent accidental clicks!)
        let reduce_only = is_perp && self.trade_mode == TradeMode::Close;

        // Perpetual Take-Profit / Stop-Loss attached on open
        if is_perp && !reduce_only {
            let tpsl_on = self.live_enable_tpsl;
            ui.horizontal(|ui| {
                ui.checkbox(
                    &mut self.live_enable_tpsl,
                    RichText::new("止盈 / 止损（开仓后自动同步挂交易所条件单）")
                        .size(11.5)
                        .color(if tpsl_on { GOLD } else { DIM }),
                );
            });
            if self.live_enable_tpsl {
                let half_w = ((ui.available_width() - 6.0) * 0.5).floor().max(90.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.add_sized(
                        Vec2::new(half_w, 26.0),
                        egui::TextEdit::singleline(&mut self.live_tp_input)
                            .hint_text("止盈触发价 (USDT)")
                            .vertical_align(egui::Align::Center),
                    );
                    ui.add_sized(
                        Vec2::new(half_w, 26.0),
                        egui::TextEdit::singleline(&mut self.live_sl_input)
                            .hint_text("止损触发价 (USDT)")
                            .vertical_align(egui::Align::Center),
                    );
                });
                let ref_px = if self.order_type == OrderType::Limit {
                    self.order_limit_price
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|p| *p > 0.0)
                        .unwrap_or(live_price)
                } else {
                    live_price
                };
                if ref_px > 0.0 {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.label(RichText::new("快捷:").size(10.0).color(MUTED));
                        if ui
                            .small_button(RichText::new("多单 +6%/-3%").size(10.0).color(LONG_GREEN))
                            .clicked()
                        {
                            self.live_tp_input = format_price(ref_px * 1.06);
                            self.live_sl_input = format_price(ref_px * 0.97);
                        }
                        if ui
                            .small_button(RichText::new("空单 -6%/+3%").size(10.0).color(SHORT_RED))
                            .clicked()
                        {
                            self.live_tp_input = format_price(ref_px * 0.94);
                            self.live_sl_input = format_price(ref_px * 1.03);
                        }
                        if ui
                            .small_button(RichText::new("清空").size(10.0).color(MUTED))
                            .clicked()
                        {
                            self.live_tp_input.clear();
                            self.live_sl_input.clear();
                        }
                    });
                }
            }
        }

        let (green_title, green_sub, green_side, red_title, red_sub, red_side) = if is_perp {
            if reduce_only {
                (
                    "实盘平空",
                    "买入平仓",
                    OrderSide::Buy,
                    "实盘平多",
                    "卖出平仓",
                    OrderSide::Sell,
                )
            } else {
                (
                    "实盘开多",
                    "永续看涨",
                    OrderSide::Buy,
                    "实盘开空",
                    "永续看跌",
                    OrderSide::Sell,
                )
            }
        } else {
            (
                "实盘买入",
                base_sym,
                OrderSide::Buy,
                "实盘卖出",
                base_sym,
                OrderSide::Sell,
            )
        };

        if big_action_button(
            ui,
            if self.order_busy {
                "实盘发送中…"
            } else {
                green_title
            },
            green_sub,
            LONG_GREEN,
            !missing && !self.order_busy,
        ) {
            self.prepare_live_order(green_side, live_price, reduce_only);
        }
        ui.add_space(4.0);
        let restriction = if is_perp && !reduce_only {
            self.funding_watch.state(self.order_exchange, base_sym).restriction()
        } else {
            None
        };
        if big_action_button(
            ui,
            if self.order_busy {
                "实盘发送中…"
            } else if restriction.is_some() {
                "暂停开空"
            } else {
                red_title
            },
            restriction.unwrap_or(red_sub),
            SHORT_RED,
            !missing && !self.order_busy && restriction.is_none(),
        ) {
            self.prepare_live_order(red_side, live_price, reduce_only);
        }

        // Step 2: Explicit confirmation card before hitting real exchange REST endpoint
        if let Some(pending) = self.pending_live_confirm.clone() {
            Frame::new()
                .fill(Color32::from_rgba_premultiplied(58, 20, 26, 225))
                .stroke(Stroke::new(1.2_f32, SHORT_RED))
                .corner_radius(8.0)
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let side_zh = match (pending.req.market_kind, pending.req.reduce_only, pending.req.side) {
                        (MarketKind::Perpetual, false, OrderSide::Buy) => "开多",
                        (MarketKind::Perpetual, false, OrderSide::Sell) => "开空",
                        (MarketKind::Perpetual, true, OrderSide::Buy) => "平空(只减仓)",
                        (MarketKind::Perpetual, true, OrderSide::Sell) => "平多(只减仓)",
                        (MarketKind::Spot, _, OrderSide::Buy) => "买入",
                        (MarketKind::Spot, _, OrderSide::Sell) => "卖出",
                    };
                    let type_zh = if pending.req.order_type == OrderType::Market {
                        "市价"
                    } else {
                        "限价"
                    };
                    let perp_meta = if pending.req.market_kind == MarketKind::Perpetual {
                        format!(
                            " · {} {:.0}x",
                            pending.req.margin_mode.label(),
                            pending.req.leverage.unwrap_or(self.live_leverage)
                        )
                    } else {
                        String::new()
                    };
                    let tpsl_meta = match (pending.take_profit, pending.stop_loss) {
                        (Some(tp), Some(sl)) => {
                            format!(
                                "\n附带止盈触发 ${} · 止损触发 ${}",
                                format_price(tp),
                                format_price(sl)
                            )
                        }
                        (Some(tp), None) => format!("\n附带止盈触发 ${}", format_price(tp)),
                        (None, Some(sl)) => format!("\n附带止损触发 ${}", format_price(sl)),
                        (None, None) => String::new(),
                    };
                    ui.label(
                        RichText::new(format!(
                            "⚠ 二次确认：{} {}{} · {type_zh}{side_zh} {:.4} {}（约 ${:.2} @ ${}）{tpsl_meta}",
                            pending.req.exchange.label(),
                            pending.req.market_kind.label(),
                            perp_meta,
                            pending.req.quantity,
                            pending.unit_label,
                            pending.est_usdt,
                            format_price(pending.ref_price)
                        ))
                        .size(11.5)
                        .strong()
                        .color(INK),
                    );
                    ui.horizontal(|ui| {
                        if ui
                            .button(RichText::new("确认发出实盘委托").strong().color(GOLD))
                            .clicked()
                        {
                            self.execute_confirmed_live_order(pending, manual_proxy.clone());
                        }
                        if ui.button("取消").clicked() {
                            self.pending_live_confirm = None;
                        }
                    });
                });
        }

        if let Some((ok, ref msg)) = self.feedback {
            ui.label(
                RichText::new(msg)
                    .size(11.5)
                    .color(if ok { LONG_GREEN } else { SHORT_RED }),
            );
        }
    }

    fn render_exchange_key_fields(&mut self, ui: &mut egui::Ui, ex: ExchangeKind) {
        // 输入完成（失焦/回车）即自动保存到本机，所有页面共用同一份密钥，只需填写一次。
        let mut commit = false;
        let mut edited = false;
        let entry = self.exchange_keys.entry_mut(ex);
        ui.horizontal(|ui| {
            ui.label(RichText::new("API Key").size(11.0).color(DIM));
            let r = ui.add(
                egui::TextEdit::singleline(&mut entry.api_key)
                    .password(true)
                    .hint_text("粘贴交易所 API Key")
                    .desired_width(ui.available_width()),
            );
            edited |= r.changed();
            commit |= r.lost_focus();
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Secret  ").size(11.0).color(DIM));
            let r = ui.add(
                egui::TextEdit::singleline(&mut entry.api_secret)
                    .password(true)
                    .hint_text("粘贴交易所 Secret Key")
                    .desired_width(ui.available_width()),
            );
            edited |= r.changed();
            commit |= r.lost_focus();
        });
        if ex == ExchangeKind::Okx {
            ui.horizontal(|ui| {
                ui.label(RichText::new("口令    ").size(11.0).color(DIM));
                let r = ui.add(
                    egui::TextEdit::singleline(&mut entry.passphrase)
                        .password(true)
                        .hint_text("OKX API Passphrase")
                        .desired_width(ui.available_width()),
                );
                edited |= r.changed();
                commit |= r.lost_focus();
            });
        }
        if ex == ExchangeKind::Binance {
            if let Some(issue) = self.exchange_keys.binance_issue() {
                ui.colored_label(LIVE_ORANGE, issue);
            }
        }
        if edited && ex == self.order_exchange {
            self.pending_live_confirm = None;
            self.feedback = None;
            self.reset_balance();
            self.next_balance = Instant::now() + Duration::from_secs(2);
        }
        if commit {
            if let Err(e) = self.exchange_keys.save_default() {
                self.feedback = Some((false, e));
            }
        }
    }

    fn render_orderbook_pane(
        &mut self,
        ui: &mut egui::Ui,
        base_sym: &str,
        live_price: f64,
        change_pct: f64,
    ) {
        let book = self.orderbook.as_ref().filter(|b| {
            b.symbol == base_sym
                && (self.account_mode != AccountMode::Live
                    || (b.exchange == self.order_exchange
                        && self.orderbook_market_kind == self.live_market_kind))
        });
        let ex_label = book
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
        let (asks, bids) = match book {
            Some(b) if !b.asks.is_empty() && !b.bids.is_empty() => {
                let mut a: Vec<(f64, f64)> = b
                    .asks
                    .iter()
                    .take(levels)
                    .map(|l| (l.price, l.price * l.size))
                    .collect();
                a.reverse();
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

        if asks.is_empty() {
            for _ in 0..levels {
                orderbook_placeholder_row(ui, SHORT_RED);
            }
        } else {
            for &(px, vol_usdt) in &asks {
                if orderbook_row(
                    ui,
                    px,
                    vol_usdt,
                    (vol_usdt / max_vol) as f32,
                    SHORT_RED,
                    SHORT_RED_BG,
                ) {
                    clicked_price = Some(px);
                }
            }
        }

        ui.add_space(4.0);
        let mid_col = if change_pct >= 0.0 {
            LONG_GREEN
        } else {
            SHORT_RED
        };
        let live = self.account_mode == AccountMode::Live;
        let display_px = if live {
            book.and_then(|b| Some((b.best_bid()? + b.best_ask()?) * 0.5))
                .map(format_price)
                .unwrap_or_else(|| "—".into())
        } else if live_price > 0.0 {
            format_price(live_price)
        } else {
            "—".into()
        };
        ui.vertical_centered(|ui| {
            ui.label(RichText::new(&display_px).size(18.5).strong().color(if live { INK } else { mid_col }));
            if live {
                if self.instrument_missing() {
                    ui.label(RichText::new("当前市场无此交易对").size(11.0).color(LIVE_ORANGE));
                } else {
                    let label = if book.is_some() { "买卖中间价" } else { "等待本所盘口" };
                    ui.label(RichText::new(label).size(10.5).color(MUTED));
                }
            } else if let Some(b) = book {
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

        if bids.is_empty() {
            for _ in 0..levels {
                orderbook_placeholder_row(ui, LONG_GREEN);
            }
        } else {
            for &(px, vol_usdt) in &bids {
                if orderbook_row(
                    ui,
                    px,
                    vol_usdt,
                    (vol_usdt / max_vol) as f32,
                    LONG_GREEN,
                    LONG_GREEN_BG,
                ) {
                    clicked_price = Some(px);
                }
            }
        }

        if let Some(px) = clicked_price {
            self.order_type = OrderType::Limit;
            self.order_limit_price = format_price(px);
        }

        ui.add_space(5.0);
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

    fn format_cn_usdt(v: f64) -> String {
        if !v.is_finite() || v <= 0.0 {
            return "—".to_owned();
        }
        if v >= 100_000_000.0 {
            format!("${:.2}亿", v / 100_000_000.0)
        } else if v >= 10_000.0 {
            format!("${:.0}万", v / 10_000.0)
        } else {
            format!("${:.0}", v)
        }
    }

    fn render_alt_gainers_scanner_card(
        &mut self,
        ui: &mut egui::Ui,
        active_sym: &str,
        manual_proxy: Option<String>,
        list_h: f32,
        align_bottom: Option<f32>,
    ) -> Option<PaperUiAction> {
        let mut action: Option<PaperUiAction> = None;
        let mut trigger_scan = false;
        let mut observe_sym = None;
        let mut toggle_pool_sym: Option<String> = None;

        // Pre-compute counts at the active gain & volume thresholds so the user clearly
        // sees how many Normal vs Extreme altcoins exist before switching tabs.
        let min_vol_usdt = self.alt_min_vol_m * 1_000_000.0;
        let mut normal_count = 0usize;
        let mut extreme_count = 0usize;
        for item in &self.alt_items {
            if item.change_24h_pct >= self.alt_min_gain_pct
                && item.quote_volume_24h >= min_vol_usdt
            {
                match item.capital_class {
                    AltCapitalClass::Normal => normal_count += 1,
                    AltCapitalClass::Extreme => extreme_count += 1,
                }
            }
        }
        let total_count = normal_count + extreme_count;

        Self::show_full_width_card(ui, |ui| {
            let content_bottom = align_bottom.map(|y| y - Self::card_frame().total_margin().bottom);
            if let Some(bottom) = content_bottom {
                ui.set_min_height((bottom - ui.min_rect().top()).max(0.0));
            }
            // Keep the source on its own line when the venue buttons need the space.
            let compact_header = ui.available_width() < 710.0;
            let mut source_line = None;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.label(
                    RichText::new("山寨币涨幅实时监测")
                        .size(13.5)
                        .strong()
                        .color(ACCENT_CYAN),
                );
                let src_text = if let Some((ex, mkt)) = self.alt_source {
                    let ts = if self.alt_last_ts_ms > 0 {
                        format!(" · {}", beijing_hms(self.alt_last_ts_ms))
                    } else {
                        String::new()
                    };
                    format!("{} {}全市场{ts}", ex.label(), mkt.label())
                } else if self.alt_busy {
                    "正在扫描全市场山寨币…".to_owned()
                } else {
                    "30s 自动刷新 · 已排除主流币/稳定币".to_owned()
                };
                let source = RichText::new(src_text).size(10.5).color(MUTED);
                if compact_header {
                    source_line = Some(source);
                } else {
                    ui.label(source);
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    if !self.alt_scanner_fullscreen
                        && ui
                            .small_button(if self.alt_scanner_expanded {
                                "收起"
                            } else {
                                "展开"
                            })
                            .clicked()
                    {
                        self.alt_scanner_expanded = !self.alt_scanner_expanded;
                    }
                    let fs_lbl = if self.alt_scanner_fullscreen {
                        "退出全屏"
                    } else {
                        "全屏放大"
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(fs_lbl)
                                    .size(10.5)
                                    .strong()
                                    .color(if self.alt_scanner_fullscreen {
                                        INK
                                    } else {
                                        ACCENT_LAVENDER
                                    }),
                            )
                            .fill(if self.alt_scanner_fullscreen {
                                PRIMARY_FILL
                            } else {
                                FIELD_BG
                            })
                            .stroke(Stroke::new(1.0_f32, PRIMARY_STROKE))
                            .corner_radius(6.0),
                        )
                        .on_hover_text("将山寨币涨幅与 AI 做空榜全屏放大浏览")
                        .clicked()
                    {
                        self.alt_scanner_fullscreen = !self.alt_scanner_fullscreen;
                        if self.alt_scanner_fullscreen {
                            self.alt_scanner_expanded = true;
                        }
                    }
                    if ui
                        .add_enabled(
                            !self.alt_busy,
                            egui::Button::new(
                                RichText::new(if self.alt_busy {
                                    "扫描中…"
                                } else {
                                    "立即扫描"
                                })
                                .size(11.0)
                                .color(INK),
                            )
                            .fill(FIELD_BG)
                            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                            .corner_radius(6.0),
                        )
                        .clicked()
                    {
                        trigger_scan = true;
                    }
                    let active_ex = self.alt_scanner_exchange.unwrap_or(self.order_exchange);
                    for ex in [ExchangeKind::Okx, ExchangeKind::Binance, ExchangeKind::Gate] {
                        let sel = active_ex == ex;
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(ex.label())
                                        .size(10.5)
                                        .color(if sel { INK } else { MUTED }),
                                )
                                .fill(if sel {
                                    Color32::from_rgba_unmultiplied(98, 200, 245, 36)
                                } else {
                                    Color32::TRANSPARENT
                                })
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    if sel {
                                        Color32::from_rgba_unmultiplied(98, 200, 245, 160)
                                    } else {
                                        BORDER_SUBTLE
                                    },
                                ))
                                .corner_radius(5.5),
                            )
                            .clicked()
                        {
                            self.alt_scanner_exchange = Some(ex);
                            trigger_scan = true;
                        }
                    }
                });
            });

            if let Some(source) = source_line {
                ui.label(source);
            }
            if !self.alt_scanner_expanded {
                ui.add_space(2.0);
                ui.label(
                    RichText::new(format!(
                        "已折叠：当前 ≥{:.0}% 涨幅山寨币共 {total_count} 个（正常资金 {normal_count} · 极端资金 {extreme_count}）",
                        self.alt_min_gain_pct
                    ))
                    .size(11.0)
                    .color(MUTED),
                );
                return;
            }

            ui.separator();

            // Row 1: Capital-Flow Separation (Normal vs Extreme vs All) + Sort Mode
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(RichText::new("资金分离:").size(11.0).color(DIM));

                let cap_tabs = [
                    (
                        AltCapitalFilter::Normal,
                        format!("正常资金 ({normal_count})"),
                        LONG_GREEN,
                        "筛选流动性充足、资金费率温和、无大幅基差或低量控盘迹象的稳健领涨山寨币",
                    ),
                    (
                        AltCapitalFilter::Extreme,
                        format!("极端资金 ({extreme_count})"),
                        LIVE_ORANGE,
                        "单独分离极端资金费率/轧空、大幅期现基差、低量爆拉、极端拉升(≥35%)或剧烈振幅的高风险异动币",
                    ),
                    (
                        AltCapitalFilter::All,
                        format!("全部异动 ({total_count})"),
                        ACCENT_VIOLET,
                        "合并展示正常资金与极端资金山寨币，方便对比资金结构差异",
                    ),
                ];
                for (filter, label, accent, tip) in cap_tabs {
                    let active = self.alt_capital_filter == filter;
                    let fill = if active {
                        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 44)
                    } else {
                        WELL
                    };
                    let stroke_col = if active {
                        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 195)
                    } else {
                        BORDER_SUBTLE
                    };
                    let resp = ui
                        .add(
                            egui::Button::new(
                                RichText::new(label)
                                    .size(11.5)
                                    .strong()
                                    .color(if active { accent } else { DIM }),
                            )
                            .fill(fill)
                            .stroke(Stroke::new(1.0_f32, stroke_col))
                            .corner_radius(7.0),
                        )
                        .on_hover_text(tip);
                    if resp.clicked() {
                        self.alt_capital_filter = filter;
                    }
                }

                ui.add_space(6.0);
                ui.label(RichText::new("排序:").size(10.5).color(MUTED));
                for (mode, lbl) in [
                    (AltSortMode::ShortGrade, "做空等级↓"),
                    (AltSortMode::Gain, "涨幅↓"),
                    (AltSortMode::Volume, "成交额↓"),
                    (AltSortMode::Extreme, "极端度↓"),
                ] {
                    let active = self.alt_sort_mode == mode;
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(lbl)
                                    .size(10.5)
                                    .color(if active { INK } else { MUTED }),
                            )
                            .fill(if active { PRIMARY_FILL } else { Color32::TRANSPARENT })
                            .stroke(Stroke::new(
                                1.0_f32,
                                if active { PRIMARY_STROKE } else { BORDER_SUBTLE },
                            ))
                            .corner_radius(5.0),
                        )
                        .clicked()
                    {
                        self.alt_sort_mode = mode;
                    }
                }
            });

            // Row 2: Secondary Gain, Volume & Breakout Filters (破4H / 日线 / 周线 / 前高)
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.label(RichText::new("涨幅筛选:").size(11.0).color(DIM));
                for pct in [3.0_f64, 5.0, 8.0, 15.0, 25.0] {
                    let active = (self.alt_min_gain_pct - pct).abs() < 0.01;
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(format!("≥{pct:.0}%"))
                                    .size(10.5)
                                    .color(if active { GOLD } else { DIM }),
                            )
                            .fill(if active {
                                Color32::from_rgba_unmultiplied(240, 185, 11, 30)
                            } else {
                                WELL
                            })
                            .stroke(Stroke::new(
                                1.0_f32,
                                if active { GOLD } else { BORDER_SUBTLE },
                            ))
                            .corner_radius(5.0),
                        )
                        .clicked()
                    {
                        self.alt_min_gain_pct = pct;
                    }
                }

                ui.add_space(6.0);
                ui.label(RichText::new("前高筛查:").size(11.0).color(DIM));
                for (bf, lbl) in [
                    (AltBreakoutFilter::All, "全部"),
                    (AltBreakoutFilter::Break4h, "破4H"),
                    (AltBreakoutFilter::Break1d, "破日线"),
                    (AltBreakoutFilter::Break1w, "破周线"),
                    (AltBreakoutFilter::BreakPrevHigh, "破前高"),
                ] {
                    let active = self.alt_breakout_filter == bf;
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(lbl)
                                    .size(10.5)
                                    .color(if active { INK } else { DIM }),
                            )
                            .fill(if active { PRIMARY_FILL } else { WELL })
                            .stroke(Stroke::new(
                                1.0_f32,
                                if active { PRIMARY_STROKE } else { BORDER_SUBTLE },
                            ))
                            .corner_radius(5.0),
                        )
                        .clicked()
                    {
                        self.alt_breakout_filter = bf;
                    }
                }

                ui.add_space(6.0);
                ui.label(RichText::new("成交额:").size(11.0).color(DIM));
                for (vol_m, lbl) in [(0.0_f64, "不限"), (5.0, "≥500万U"), (20.0, "≥2000万U")] {
                    let active = (self.alt_min_vol_m - vol_m).abs() < 0.01;
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(lbl)
                                    .size(10.5)
                                    .color(if active { ACCENT_CYAN } else { DIM }),
                            )
                            .fill(if active {
                                Color32::from_rgba_unmultiplied(98, 200, 245, 28)
                            } else {
                                WELL
                            })
                            .stroke(Stroke::new(
                                1.0_f32,
                                if active { ACCENT_CYAN } else { BORDER_SUBTLE },
                            ))
                            .corner_radius(5.0),
                        )
                        .clicked()
                    {
                        self.alt_min_vol_m = vol_m;
                    }
                }
            });

            // Counts in the menu reflect every other active filter.
            let mut rows: Vec<&AltGainerTicker> = self
                .alt_items
                .iter()
                .filter(|item| {
                    item.change_24h_pct >= self.alt_min_gain_pct
                        && item.quote_volume_24h >= min_vol_usdt
                        && match self.alt_capital_filter {
                            AltCapitalFilter::Normal => {
                                item.capital_class == AltCapitalClass::Normal
                            }
                            AltCapitalFilter::Extreme => {
                                item.capital_class == AltCapitalClass::Extreme
                            }
                            AltCapitalFilter::All => true,
                        }
                        && match self.alt_breakout_filter {
                            AltBreakoutFilter::All => true,
                            AltBreakoutFilter::Break4h => item.broke_4h_high,
                            AltBreakoutFilter::Break1d => item.broke_1d_high,
                            AltBreakoutFilter::Break1w => item.broke_1w_high,
                            AltBreakoutFilter::BreakPrevHigh => item.broke_prev_high,
                        }
                })
                .collect();

            let perpetual = self.alt_source.is_some_and(|(_, market)| market == MarketKind::Perpetual);
            if perpetual {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(RichText::new("资金费率").size(11.0).color(DIM));
                    egui::ComboBox::from_id_salt("alt_funding_filter")
                        .width(155.0)
                        .selected_text(self.alt_funding_filter.label())
                        .show_ui(ui, |ui| {
                            for filter in FundingFilter::OPTIONS {
                                let count = rows.iter().filter(|item| filter.matches(item)).count();
                                ui.selectable_value(
                                    &mut self.alt_funding_filter,
                                    filter,
                                    format!("{}  ({count})", filter.label()),
                                );
                            }
                        });
                    rows.retain(|item| self.alt_funding_filter.matches(item));
                    ui.label(RichText::new(format!("匹配 {} 个", rows.len())).size(11.0).color(ACCENT_LAVENDER));
                    if self.alt_funding_filter != FundingFilter::All
                        && self.alt_capital_filter != AltCapitalFilter::All
                        && ui.small_button("查看全部资金分类").clicked()
                    {
                        self.alt_capital_filter = AltCapitalFilter::All;
                    }
                });
            }

            // AI Top-5 Most Short-Worthy Altcoins Highlight Strip
            if perpetual && !self.alt_items.is_empty() {
                let mut top_shorts: Vec<&AltGainerTicker> = self.alt_items.iter()
                    .filter(|item| self.alt_error.is_none() && FundingFilter::Eligible.matches(item))
                    .collect();
                top_shorts.sort_by(|a, b| {
                    b.short_score
                        .cmp(&a.short_score)
                        .then_with(|| b.change_24h_pct.total_cmp(&a.change_24h_pct))
                });
                top_shorts.truncate(5);
                Frame::new()
                    .fill(Color32::from_rgba_premultiplied(32, 22, 54, 195))
                    .stroke(Stroke::new(1.0_f32, PRIMARY_STROKE))
                    .corner_radius(8.0)
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.spacing_mut().item_spacing.y = 4.0;
                            ui.label(
                                RichText::new("全市场做空候选 Top 5")
                                    .size(11.0)
                                    .strong()
                                    .color(SHORT_RED),
                            );
                            if top_shorts.is_empty() {
                                ui.label(RichText::new("暂无符合费率条件的候选").size(11.0).color(MUTED));
                            }
                            for (rank, it) in top_shorts.iter().enumerate() {
                                let grade_col = match it.short_grade.as_str() {
                                    "S" => SHORT_RED,
                                    "A" => LIVE_ORANGE,
                                    "B" => GOLD,
                                    _ => ACCENT_LAVENDER,
                                };
                                let btn_txt = format!(
                                    "#{} {} [{}·{}分] {:+.1}%\n{}",
                                    rank + 1,
                                    it.symbol,
                                    it.short_grade,
                                    it.short_score,
                                    it.change_24h_pct,
                                    funding_caption(it),
                                );
                                let tip = format!(
                                    "{}USDT · AI做空等级 {} ({}分)\n理由：{}\n点击立即切图观测",
                                    it.symbol, it.short_grade, it.short_score, it.short_reason
                                );
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new(btn_txt)
                                                .size(10.5)
                                                .strong()
                                                .color(grade_col),
                                        )
                                        .fill(SUBCARD)
                                        .stroke(Stroke::new(1.0_f32, grade_col))
                                        .corner_radius(6.0),
                                    )
                                    .on_hover_text(tip)
                                    .clicked()
                                {
                                    observe_sym = Some((it.symbol.clone(), (it.exchange, it.market_kind)));
                                }
                            }
                        });
                    });
            }

            // Optional Observation Pool Strip (pinned high-gain altcoins)
            if !self.alt_observe_pool.is_empty() {
                let pool_snapshot = self.alt_observe_pool.clone();
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.label(RichText::new("观测池:").size(10.5).color(ACCENT_LAVENDER));
                    for sym in &pool_snapshot {
                        let live_row = self.alt_items.iter().find(|it| it.symbol == *sym);
                        let (lbl, col) = match live_row {
                            Some(it) => (
                                format!("{} {:+.1}%", sym, it.change_24h_pct),
                                if it.capital_class == AltCapitalClass::Extreme {
                                    LIVE_ORANGE
                                } else {
                                    LONG_GREEN
                                },
                            ),
                            None => (sym.clone(), ACCENT_LAVENDER),
                        };
                        let is_cur = sym == active_sym;
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(lbl).size(10.5).strong().color(col),
                                )
                                .fill(if is_cur {
                                    Color32::from_rgba_unmultiplied(138, 118, 252, 46)
                                } else {
                                    SUBCARD
                                })
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    if is_cur { ACCENT_VIOLET } else { BORDER_SUBTLE },
                                ))
                                .corner_radius(6.0),
                            )
                            .on_hover_text("点击查看该币种 K 线，跨市场时仅预览")
                            .clicked()
                        {
                            let route = live_row.map(|it| (it.exchange, it.market_kind))
                                .unwrap_or_else(|| self.live_chart_route());
                            observe_sym = Some((sym.clone(), route));
                        }
                        if ui
                            .add(
                                egui::Button::new(RichText::new("×").size(10.0).color(MUTED))
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::NONE),
                            )
                            .on_hover_text("移出观测池")
                            .clicked()
                        {
                            toggle_pool_sym = Some(sym.clone());
                        }
                    }
                });
            }

            if let Some(err) = &self.alt_error {
                ui.label(
                    RichText::new(format!("扫描异常：{err}（可点击「立即扫描」或切换交易所）"))
                        .size(11.0)
                        .color(SHORT_RED),
                );
            }

            match self.alt_sort_mode {
                AltSortMode::ShortGrade => {
                    rows.sort_by(|a, b| {
                        b.short_score
                            .cmp(&a.short_score)
                            .then_with(|| b.change_24h_pct.total_cmp(&a.change_24h_pct))
                    });
                }
                AltSortMode::Gain => {
                    rows.sort_by(|a, b| b.change_24h_pct.total_cmp(&a.change_24h_pct));
                }
                AltSortMode::Volume => {
                    rows.sort_by(|a, b| b.quote_volume_24h.total_cmp(&a.quote_volume_24h));
                }
                AltSortMode::Extreme => {
                    rows.sort_by(|a, b| {
                        b.extreme_score
                            .cmp(&a.extreme_score)
                            .then_with(|| b.change_24h_pct.total_cmp(&a.change_24h_pct))
                    });
                }
            }

            if rows.is_empty() {
                let empty_hint = if self.alt_busy && self.alt_items.is_empty() {
                    "正在拉取全市场山寨币行情与资金费率，请稍候…".to_owned()
                } else {
                    format!(
                        "当前「{} · 涨幅≥{:.0}% · {}」暂无匹配币种。可调整资金分类、费率或其他筛选条件。",
                        match self.alt_capital_filter {
                            AltCapitalFilter::Normal => "正常资金",
                            AltCapitalFilter::Extreme => "极端资金",
                            AltCapitalFilter::All => "全部异动",
                        },
                        self.alt_min_gain_pct,
                        if perpetual { self.alt_funding_filter.label() } else { "现货" }
                    )
                };
                ui.add_space(4.0);
                ui.label(RichText::new(empty_hint).size(11.5).color(MUTED));
                return;
            }

            // Column headers
            let avail_w = ui.available_width();
            let col_sym = 114.0_f32;
            let col_px = 76.0_f32;
            let col_chg = 68.0_f32;
            let col_vol = 68.0_f32;
            let col_fr = 70.0_f32;
            let col_act = 98.0_f32;
            let col_tags = (avail_w - col_sym - col_px - col_chg - col_vol - col_fr - col_act - 24.0)
                .max(96.0);

            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.add_sized([col_sym, 16.0], egui::Label::new(RichText::new("币种 / 做空级").size(10.5).color(MUTED)));
                ui.add_sized([col_px, 16.0], egui::Label::new(RichText::new("最新价").size(10.5).color(MUTED)));
                ui.add_sized([col_chg, 16.0], egui::Label::new(RichText::new("24h涨幅").size(10.5).color(MUTED)));
                ui.add_sized([col_vol, 16.0], egui::Label::new(RichText::new("24h成交额").size(10.5).color(MUTED)));
                ui.add_sized([col_fr, 16.0], egui::Label::new(RichText::new("资金费率").size(10.5).color(MUTED)))
                    .on_hover_text("永续费率 ≤ -2% 时禁止开空。触线后须升至 -2% 以上并持续回升，或达到 0% 及以上，才可重新评估。");
                ui.add_sized([col_tags, 16.0], egui::Label::new(RichText::new("破前高 / AI做空特征").size(10.5).color(MUTED)));
                ui.add_sized([col_act, 16.0], egui::Label::new(RichText::new("观测操作").size(10.5).color(MUTED)));
            });

            // Account for wrapped filters, watchlist and Top 5 before sizing the viewport.
            let (min_h, max_h) = match content_bottom {
                Some(bottom) => {
                    let height = (bottom - ui.cursor().top()).max(72.0);
                    (height, height)
                }
                None => (list_h, list_h + 30.0),
            };
            egui::ScrollArea::vertical()
                .id_salt("live_alt_gainers_rows")
                .min_scrolled_height(min_h)
                .max_height(max_h)
                .auto_shrink([false, true])
                .show_dark(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for item in rows {
                        let is_extreme = item.capital_class == AltCapitalClass::Extreme;
                        let is_cur = item.symbol == active_sym;
                        let in_pool = self.alt_observe_pool.iter().any(|s| s == &item.symbol);
                        let badge_col = if is_extreme { LIVE_ORANGE } else { LONG_GREEN };
                        let row_bg = if is_cur {
                            Color32::from_rgba_unmultiplied(138, 118, 252, 28)
                        } else if is_extreme {
                            Color32::from_rgba_unmultiplied(245, 138, 66, 12)
                        } else {
                            SUBCARD
                        };
                        let row_border = if is_cur {
                            Color32::from_rgba_unmultiplied(138, 118, 252, 160)
                        } else {
                            BORDER_SUBTLE
                        };

                        let tooltip = {
                            let fr_str = item
                                .funding_rate
                                .map(|f| format!("{:+.4}%", f * 100.0))
                                .unwrap_or_else(|| "暂无".to_owned());
                            let basis_str = item
                                .basis_pct
                                .map(|b| format!("{:+.2}%", b))
                                .unwrap_or_else(|| "—".to_owned());
                            let spread_str = item
                                .spread_bps
                                .map(|s| format!("{:.1} bps", s))
                                .unwrap_or_else(|| "—".to_owned());
                            let oi_str = item
                                .open_interest_usdt
                                .map(Self::format_cn_usdt)
                                .unwrap_or_else(|| "—".to_owned());
                            format!(
                                "{}USDT · {}（极端度 {}/100）\n24h 涨幅 {:+.2}% · 振幅 {:.1}% · 距24h高点 {:.1}%\n24h 成交额 {} · 持仓量(OI) {}\n资金费率 {} · 期现基差 {} · 盘口点差 {}\n判定依据：{}",
                                item.symbol,
                                item.capital_class.label(),
                                item.extreme_score,
                                item.change_24h_pct,
                                item.amplitude_24h_pct,
                                item.pullback_from_high_pct,
                                Self::format_cn_usdt(item.quote_volume_24h),
                                oi_str,
                                fr_str,
                                basis_str,
                                spread_str,
                                item.reason_tags.join(" · ")
                            ) + "\n" + &item.short_reason
                        };

                        Frame::new()
                            .fill(row_bg)
                            .stroke(Stroke::new(1.0_f32, row_border))
                            .corner_radius(7.0)
                            .inner_margin(egui::Margin::symmetric(6, 4))
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;

                                    // 1. Symbol + Capital badge
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(col_sym, 20.0),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.set_min_width(col_sym);
                                            ui.set_max_width(col_sym);
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            let sym_lbl = if is_cur {
                                                format!("● {}", item.symbol)
                                            } else {
                                                item.symbol.clone()
                                            };
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(sym_lbl)
                                                        .size(11.5)
                                                        .strong()
                                                        .color(if is_cur {
                                                            ACCENT_LAVENDER
                                                        } else {
                                                            INK
                                                        }),
                                                )
                                                .truncate(),
                                            )
                                            .on_hover_text(&tooltip);
                                            Frame::new()
                                                .fill(Color32::from_rgba_unmultiplied(
                                                    badge_col.r(),
                                                    badge_col.g(),
                                                    badge_col.b(),
                                                    34,
                                                ))
                                                .stroke(Stroke::new(
                                                    0.8_f32,
                                                    Color32::from_rgba_unmultiplied(
                                                        badge_col.r(),
                                                        badge_col.g(),
                                                        badge_col.b(),
                                                        155,
                                                    ),
                                                ))
                                                .corner_radius(4.0)
                                                .inner_margin(egui::Margin::symmetric(4, 1))
                                                .show(ui, |ui| {
                                                    ui.label(
                                                        RichText::new(
                                                            item.capital_class.short_label(),
                                                        )
                                                        .size(9.5)
                                                        .strong()
                                                        .color(badge_col),
                                                    );
                                                });
                                        },
                                    );

                                    // 2. Price
                                    ui.add_sized(
                                        [col_px, 20.0],
                                        egui::Label::new(
                                            RichText::new(format_price(item.last_price))
                                                .size(11.0)
                                                .monospace()
                                                .color(INK),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&tooltip);

                                    // 3. 24h Gain
                                    let chg_col = if item.change_24h_pct >= 30.0 {
                                        GOLD
                                    } else {
                                        LONG_GREEN
                                    };
                                    ui.add_sized(
                                        [col_chg, 20.0],
                                        egui::Label::new(
                                            RichText::new(format!("+{:.2}%", item.change_24h_pct))
                                                .size(11.5)
                                                .strong()
                                                .monospace()
                                                .color(chg_col),
                                        ),
                                    )
                                    .on_hover_text(&tooltip);

                                    // 4. 24h Quote Volume
                                    ui.add_sized(
                                        [col_vol, 20.0],
                                        egui::Label::new(
                                            RichText::new(Self::format_cn_usdt(
                                                item.quote_volume_24h,
                                            ))
                                            .size(10.5)
                                            .monospace()
                                            .color(DIM),
                                        ),
                                    )
                                    .on_hover_text(&tooltip);

                                    // 5. Funding Rate
                                    let (fr_txt, fr_col) = match item.funding_rate {
                                        Some(fr) => {
                                            let c = if fr <= -0.0005 {
                                                SHORT_RED
                                            } else if fr >= 0.0006 {
                                                LIVE_ORANGE
                                            } else if fr.abs() >= 0.0003 {
                                                GOLD
                                            } else {
                                                DIM
                                            };
                                            (format!("{:+.4}%", fr * 100.0), c)
                                        }
                                        None => ("—".to_owned(), MUTED),
                                    };
                                    ui.add_sized(
                                        [col_fr, 20.0],
                                        egui::Label::new(
                                            RichText::new(fr_txt)
                                                .size(10.5)
                                                .monospace()
                                                .color(fr_col),
                                        ),
                                    )
                                    .on_hover_text(&tooltip);

                                    // 6. Reason tags (top 2 concise)
                                    let restriction = item.short_funding.restriction();
                                    let tag_summary = if let Some(reason) = restriction {
                                        reason.to_owned()
                                    } else if item.short_funding == ShortFunding::Recovering {
                                        "费率回升 · 可重新评估".to_owned()
                                    } else {
                                        item.reason_tags
                                        .iter()
                                        .take(2)
                                        .cloned()
                                        .collect::<Vec<_>>()
                                        .join(" · ")
                                    };
                                    ui.add_sized(
                                        [col_tags, 20.0],
                                        egui::Label::new(
                                            RichText::new(tag_summary)
                                                .size(10.5)
                                                .color(if restriction.is_some() { SHORT_RED } else if is_extreme { LIVE_ORANGE } else { DIM }),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&tooltip);

                                    // 7. Actions: 观测 (sync chart + live ticket) & +池 / ✓池
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(col_act, 20.0),
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.set_min_width(col_act);
                                            ui.set_max_width(col_act);
                                            ui.spacing_mut().item_spacing.x = 4.0;
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new(if in_pool {
                                                            "✓池"
                                                        } else {
                                                            "+池"
                                                        })
                                                        .size(10.0)
                                                        .color(if in_pool {
                                                            ACCENT_LAVENDER
                                                        } else {
                                                            DIM
                                                        }),
                                                    )
                                                    .fill(if in_pool {
                                                        Color32::from_rgba_unmultiplied(
                                                            138, 118, 252, 42,
                                                        )
                                                    } else {
                                                        WELL
                                                    })
                                                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                                                    .corner_radius(5.0),
                                                )
                                                .on_hover_text(if in_pool {
                                                    "已加入观测池（点击移除）"
                                                } else {
                                                    "加入上方观测池并同步至交易自选"
                                                })
                                                .clicked()
                                            {
                                                toggle_pool_sym = Some(item.symbol.clone());
                                            }
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        RichText::new("看图观测")
                                                            .size(10.0)
                                                            .strong()
                                                            .color(INK),
                                                    )
                                                    .fill(Color32::from_rgba_unmultiplied(
                                                        98, 200, 245, 42,
                                                    ))
                                                    .stroke(Stroke::new(
                                                        1.0_f32,
                                                        Color32::from_rgba_unmultiplied(
                                                            98, 200, 245, 165,
                                                        ),
                                                    ))
                                                    .corner_radius(5.0),
                                                )
                                                .on_hover_text(
                                                    "直接调出全屏版「K 线与技术分析」页面观测该山寨币（按 Esc 或点「退出全屏」返回）",
                                                )
                                                .clicked()
                                            {
                                                observe_sym = Some((item.symbol.clone(), (item.exchange, item.market_kind)));
                                            }
                                        },
                                    );
                                });
                            });
                    }
                });
        });

        if trigger_scan {
            self.maybe_fetch_alt_gainers(manual_proxy, true);
        }
        if let Some(sym) = toggle_pool_sym {
            self.toggle_observe_coin(&sym);
        }
        if let Some((sym, route)) = observe_sym {
            if !self.watchlist.iter().any(|s| s == &sym) {
                self.watchlist.push(sym.clone());
                self.save_watchlist();
                self.symbols_dirty = true;
            }
            if route == self.live_chart_route() {
                self.set_symbol(&sym);
                self.feedback = Some((true, format!("已联动 {sym}USDT 盘口与 K 线")));
            } else {
                self.feedback = Some((true, format!("仅预览 {sym}USDT，下单市场保持不变")));
            }
            action = Some(PaperUiAction::SyncLiveChart(sym, route));
        }

        action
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
            if self.account_mode == AccountMode::Live {
                let is_perp = self.live_market_kind == MarketKind::Perpetual;
                let snapshot = self.live_balance.as_ref().filter(|b| {
                    b.exchange == self.order_exchange && b.market_kind == self.live_market_kind
                });
                let live_positions = snapshot.map(|b| b.positions.clone()).unwrap_or_default();
                let orders = snapshot.and_then(|b| b.open_orders.as_deref());
                let count = orders.map_or_else(|| "—".to_owned(), |rows| rows.len().to_string());
                let configured = self.exchange_keys.is_configured(self.order_exchange);
                let stamp = snapshot.map(|b| beijing_hms(b.updated_ms)).unwrap_or_default();
                let time = stamp.split_whitespace().last().unwrap_or("");
                let (status, color) = if !configured {
                    ("未配置 API".to_owned(), MUTED)
                } else if self.balance_error.is_some() && snapshot.is_none() {
                    ("同步失败 · 重试中".to_owned(), LIVE_ORANGE)
                } else if self.balance_error.is_some() {
                    (format!("同步失败 · 上次 {time} · 重试中"), LIVE_ORANGE)
                } else if snapshot.is_none() {
                    ("正在同步…".to_owned(), MUTED)
                } else if is_perp && orders.is_none() {
                    ("委托同步失败 · 重试中".to_owned(), LIVE_ORANGE)
                } else {
                    (format!("自动同步 · {time}"), ACCENT_CYAN)
                };
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    if is_perp {
                        for (tab, label) in [
                            (
                                LiveBottomTab::Positions,
                                format!("实盘合约持仓 ({})", snapshot.map_or_else(|| "—".to_owned(), |_| live_positions.len().to_string())),
                            ),
                            (LiveBottomTab::OpenOrders, format!("当前委托 ({count})")),
                            (
                                LiveBottomTab::Receipts,
                                format!("实盘委托记录 ({})", self.live_receipts.len()),
                            ),
                        ] {
                            let active = self.live_bottom_tab == tab;
                            let resp = ui.add(
                                egui::Button::new(
                                    RichText::new(label)
                                        .size(13.0)
                                        .strong()
                                        .color(if active { LIVE_ORANGE } else { MUTED }),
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
                                    LIVE_ORANGE,
                                );
                            }
                            if resp.clicked() {
                                self.live_bottom_tab = tab;
                            }
                        }
                    } else {
                        ui.label(
                            RichText::new(format!("实盘委托记录 ({})", self.live_receipts.len()))
                                .size(13.0)
                                .strong()
                                .color(LIVE_ORANGE),
                        );
                    }
                    ui.label(RichText::new(status).size(11.0).color(color))
                        .on_hover_text("实盘页每 3 秒自动查询，失败后 10 秒重试。时间为北京时间。");
                });
                ui.separator();

                if is_perp && self.live_bottom_tab != LiveBottomTab::Receipts && snapshot.is_none() {
                    let hint = if !configured {
                        "配置交易所 API 后将自动同步持仓和委托。"
                    } else if self.balance_error.is_some() {
                        "无法读取账户，请检查网络和 API 查询权限。"
                    } else {
                        "正在读取交易所持仓和委托…"
                    };
                    ui.label(RichText::new(hint).size(11.5).color(MUTED));
                } else if is_perp && self.live_bottom_tab == LiveBottomTab::OpenOrders {
                    match orders {
                        None => { ui.label("暂时无法读取委托，请检查交易所 API 查询权限。"); }
                        Some([]) => { ui.label(RichText::new("当前交易所暂无未成交委托。").size(11.5).color(MUTED)); }
                        Some(rows) => {
                            egui::ScrollArea::vertical()
                                .id_salt("live_open_orders")
                                .max_height(270.0)
                                .show_dark(ui, |ui| {
                                    for order in rows {
                                        render_live_open_order(ui, self.order_exchange, order);
                                    }
                                });
                        }
                    }
                } else if is_perp && self.live_bottom_tab == LiveBottomTab::Positions {
                    if live_positions.is_empty() {
                        ui.label(
                            RichText::new("当前交易所暂无活跃永续合约持仓。")
                                .size(11.5)
                                .color(MUTED),
                        );
                    } else {
                        let mut submit_tpsl: Option<(LivePerpPosition, String, String)> = None;
                        let mut cancel_tpsl_edit = false;
                        for pos in &live_positions {
                            let side_col = if pos.is_long { LONG_GREEN } else { SHORT_RED };
                            let side_zh = if pos.is_long { "做多" } else { "做空" };
                            let pnl_col = if pos.unrealized_pnl >= 0.0 {
                                LONG_GREEN
                            } else {
                                SHORT_RED
                            };
                            let unit_lbl = if pos.exchange == ExchangeKind::Binance {
                                pos.symbol.as_str()
                            } else {
                                "张"
                            };
                            let is_editing = self.live_pos_tpsl_draft.as_ref().is_some_and(|d| {
                                d.symbol == pos.symbol && d.is_long == pos.is_long
                            });
                            Self::show_full_width_subcard(ui, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "{}USDT · {side_zh} · {} {:.0}x",
                                            pos.symbol,
                                            pos.margin_mode.label(),
                                            pos.leverage
                                        ))
                                        .size(12.5)
                                        .strong()
                                        .color(side_col),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "仓位 {:.4} {unit_lbl} · 开仓 ${} · 标记 ${}",
                                            pos.size,
                                            format_price(pos.entry_price),
                                            format_price(pos.mark_price)
                                        ))
                                        .size(11.5)
                                        .color(DIM),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "浮盈亏 {:+.2} USDT",
                                            pos.unrealized_pnl
                                        ))
                                        .size(11.5)
                                        .strong()
                                        .color(pnl_col),
                                    );
                                    if let Some(liq) = pos.liquidation_price {
                                        ui.label(
                                            RichText::new(format!("强平 ${}", format_price(liq)))
                                                .size(11.0)
                                                .color(GOLD),
                                        );
                                    }
                                    if let Some(tp) = pos.tp_price {
                                        ui.label(
                                            RichText::new(format!("止盈 ${}", format_price(tp)))
                                                .size(11.0)
                                                .color(LONG_GREEN),
                                        );
                                    }
                                    if let Some(sl) = pos.sl_price {
                                        ui.label(
                                            RichText::new(format!("止损 ${}", format_price(sl)))
                                                .size(11.0)
                                                .color(SHORT_RED),
                                        );
                                    }
                                    if ui
                                        .small_button(
                                            RichText::new(if is_editing {
                                                "收起止盈止损"
                                            } else {
                                                "设止盈止损"
                                            })
                                            .strong()
                                            .color(GOLD),
                                        )
                                        .clicked()
                                    {
                                        if is_editing {
                                            cancel_tpsl_edit = true;
                                        } else {
                                            self.live_pos_tpsl_draft = Some(LivePosTpSlDraft {
                                                symbol: pos.symbol.clone(),
                                                is_long: pos.is_long,
                                                tp_input: pos
                                                    .tp_price
                                                    .map(format_price)
                                                    .unwrap_or_default(),
                                                sl_input: pos
                                                    .sl_price
                                                    .map(format_price)
                                                    .unwrap_or_default(),
                                            });
                                        }
                                    }
                                    if ui
                                        .small_button(
                                            RichText::new("市价平仓").strong().color(SHORT_RED),
                                        )
                                        .clicked()
                                    {
                                        self.prepare_live_close_position(pos);
                                    }
                                });

                                if is_editing {
                                    if let Some(draft) = self.live_pos_tpsl_draft.as_mut() {
                                        let ref_px = if pos.mark_price > 0.0 {
                                            pos.mark_price
                                        } else {
                                            pos.entry_price
                                        };
                                        ui.add_space(4.0);
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing.x = 6.0;
                                            ui.label(
                                                RichText::new("止盈触发:")
                                                    .size(11.0)
                                                    .color(LONG_GREEN),
                                            );
                                            ui.add_sized(
                                                Vec2::new(112.0, 24.0),
                                                egui::TextEdit::singleline(&mut draft.tp_input)
                                                    .hint_text("止盈价 (USDT)")
                                                    .vertical_align(egui::Align::Center),
                                            );
                                            ui.label(
                                                RichText::new("止损触发:")
                                                    .size(11.0)
                                                    .color(SHORT_RED),
                                            );
                                            ui.add_sized(
                                                Vec2::new(112.0, 24.0),
                                                egui::TextEdit::singleline(&mut draft.sl_input)
                                                    .hint_text("止损价 (USDT)")
                                                    .vertical_align(egui::Align::Center),
                                            );
                                            if ref_px > 0.0 {
                                                let tp_mult = |pct: f64| {
                                                    if pos.is_long {
                                                        ref_px * (1.0 + pct)
                                                    } else {
                                                        ref_px * (1.0 - pct)
                                                    }
                                                };
                                                let sl_mult = |pct: f64| {
                                                    if pos.is_long {
                                                        ref_px * (1.0 - pct)
                                                    } else {
                                                        ref_px * (1.0 + pct)
                                                    }
                                                };
                                                if ui
                                                    .small_button(
                                                        RichText::new("盈5%/损3%")
                                                            .size(10.0)
                                                            .color(DIM),
                                                    )
                                                    .clicked()
                                                {
                                                    draft.tp_input = format_price(tp_mult(0.05));
                                                    draft.sl_input = format_price(sl_mult(0.03));
                                                }
                                                if ui
                                                    .small_button(
                                                        RichText::new("盈10%/损5%")
                                                            .size(10.0)
                                                            .color(DIM),
                                                    )
                                                    .clicked()
                                                {
                                                    draft.tp_input = format_price(tp_mult(0.10));
                                                    draft.sl_input = format_price(sl_mult(0.05));
                                                }
                                            }
                                            if ui
                                                .add_enabled(
                                                    !self.order_busy,
                                                    egui::Button::new(
                                                        RichText::new(if self.order_busy {
                                                            "提交中…"
                                                        } else {
                                                            "提交止盈止损"
                                                        })
                                                        .size(11.0)
                                                        .strong()
                                                        .color(INK),
                                                    )
                                                    .fill(Color32::from_rgba_unmultiplied(
                                                        240, 185, 11, 52,
                                                    ))
                                                    .stroke(Stroke::new(1.0_f32, GOLD))
                                                    .corner_radius(5.0),
                                                )
                                                .clicked()
                                            {
                                                submit_tpsl = Some((
                                                    pos.clone(),
                                                    draft.tp_input.clone(),
                                                    draft.sl_input.clone(),
                                                ));
                                            }
                                            if ui.small_button("取消").clicked() {
                                                cancel_tpsl_edit = true;
                                            }
                                        });
                                    }
                                }
                            });
                        }
                        if cancel_tpsl_edit {
                            self.live_pos_tpsl_draft = None;
                        }
                        if let Some((pos, tp_s, sl_s)) = submit_tpsl {
                            self.spawn_submit_live_tpsl(&pos, &tp_s, &sl_s, manual_proxy.clone());
                        }
                    }
                } else if self.live_receipts.is_empty() {
                    ui.label(
                        RichText::new("暂无本次会话的实盘委托记录。上方填好 API Key 并确认下单后，这里会实时显示交易所返回的订单回执。")
                            .size(11.5)
                            .color(MUTED),
                    );
                } else {
                    for r in &self.live_receipts {
                        ui.label(
                            RichText::new(&r.summary)
                                .size(11.5)
                                .color(if r.side == OrderSide::Buy {
                                    LONG_GREEN
                                } else {
                                    SHORT_RED
                                }),
                        );
                    }
                }
                return;
            }
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 18.0;
                let total_hist = self.trades.len();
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
                    (BottomSubTab::Trades, format!("成交记录 ({total_hist})")),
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
                                    egui::Button::new(
                                        RichText::new("一键平仓").size(11.5).color(INK),
                                    )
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
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(
                                    "暂无模拟持仓 — 看上方 K 线，拖滑块点「开多」或「开空」即可 1 秒开单",
                                )
                                .size(12.0)
                                .color(MUTED),
                            );
                            ui.add_space(8.0);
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

                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.label(
                                                RichText::new(format!(
                                                    "{upnl:+.2} USDT ({roe:+.2}%)"
                                                ))
                                                .size(13.5)
                                                .strong()
                                                .color(pnl_col),
                                            );
                                        },
                                    );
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
                    if !self.live_receipts.is_empty() {
                        ui.label(
                            RichText::new("本次会话实盘 API 委托回执")
                                .size(11.5)
                                .strong()
                                .color(LIVE_ORANGE),
                        );
                        for r in &self.live_receipts {
                            ui.label(
                                RichText::new(&r.summary)
                                    .size(11.5)
                                    .color(if r.side == OrderSide::Buy {
                                        LONG_GREEN
                                    } else {
                                        SHORT_RED
                                    }),
                            );
                        }
                        ui.separator();
                    }
                    if self.trades.is_empty() {
                        ui.label(RichText::new("暂无模拟成交记录").size(12.0).color(MUTED));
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
                    egui::Button::new(
                        RichText::new("启动 24/7 机器人").color(LONG_GREEN).strong(),
                    ),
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
            RichText::new(format!("AI 学习闭环：{}", self.ai_digest_badge))
                .size(11.0)
                .color(ACCENT_CYAN),
        );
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

    /// Plain-language Settings & Guide drawer explaining WHAT each tool is, HOW to use it,
    /// and WHAT happens after using it.
    fn render_guide_and_settings_drawer(
        &mut self,
        ui: &mut egui::Ui,
        base_sym: &str,
        live_price: f64,
        manual_proxy: Option<String>,
    ) {
        Self::show_full_width_card(ui, |ui| {
            if self.account_mode == AccountMode::Paper {
                // Card 1: Plain-language Profit Curve
                Self::show_full_width_subcard(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("1. 模拟收益走势（自动记录盈亏）")
                                .size(13.0)
                                .strong()
                                .color(INK),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("重新领 $10,000 模拟金").clicked() {
                                if let Ok(eng) = PaperEngine::open(&self.db_path) {
                                    if eng.reset_account(10_000.0).is_ok() {
                                        self.feedback =
                                            Some((true, "已重新领取 $10,000 模拟资金".into()));
                                        self.dirty = true;
                                        self.symbols_dirty = true;
                                    }
                                }
                            }
                        });
                    });
                    ui.label(
                        RichText::new("是什么：记录你的模拟账户赚了还是亏了，并自动喂给 AI 用来提升技术分析准确率。怎么用：正常模拟下单即可自动画线，亏光了点右侧按钮随时免费重置。")
                            .size(11.0)
                            .color(DIM),
                    );
                    ui.label(
                        RichText::new(format!("AI 学习闭环：{}", self.ai_digest_badge))
                            .size(11.0)
                            .color(ACCENT_CYAN),
                    );
                    if let Some(ref sum) = self.summary {
                        self.render_equity_curve(ui, sum.account.initial_capital);
                    }
                });

                // Card 2: Plain-language Bot Safety Guardrails
                Self::show_full_width_subcard(ui, |ui| {
                    ui.label(
                        RichText::new("2. AI 机器人防亏保护伞（仅在开启「交易机器人」时生效）")
                            .size(13.0)
                            .strong()
                            .color(INK),
                    );
                    ui.label(
                        RichText::new("怎么用：设好下面 3 条红线并点「保存保护伞」。用了后会怎样：机器人每笔下单都会按单笔风险自动算仓，一旦账户回撤或当天亏损碰到红线，机器人会立刻自动停手不再开新单。")
                            .size(11.0)
                            .color(DIM),
                    );
                    ui.horizontal_wrapped(|ui| {
                        ui.label("单笔最多亏");
                        ui.add(
                            egui::DragValue::new(&mut self.risk_cfg.max_risk_per_trade_pct)
                                .speed(0.1)
                                .range(0.1..=10.0)
                                .suffix("%"),
                        );
                        ui.label("累计回撤停手线");
                        ui.add(
                            egui::DragValue::new(&mut self.risk_cfg.max_drawdown_pct)
                                .speed(0.5)
                                .range(1.0..=50.0)
                                .suffix("%"),
                        );
                        ui.label("今日亏损停手线");
                        ui.add(
                            egui::DragValue::new(&mut self.risk_cfg.daily_loss_limit_pct)
                                .speed(0.5)
                                .range(0.5..=30.0)
                                .suffix("%"),
                        );
                        ui.checkbox(&mut self.risk_cfg.require_stop_loss, "机器人必须带止损");
                        if ui.small_button("保存保护伞").clicked() {
                            if let Ok(eng) = PaperEngine::open(&self.db_path) {
                                if eng.save_risk_config(&self.risk_cfg).is_ok() {
                                    self.risk_cfg = self.risk_cfg.sanitized();
                                    self.feedback =
                                        Some((true, "机器人保护伞已保存，下次自动巡检立即生效".into()));
                                }
                            }
                        }
                    });
                });
                return;
            }

            // Live Mode Card: Plain-language Live Exchange API Setup & Dry-Run Check
            Self::show_full_width_subcard(ui, |ui| {
                ui.label(
                    RichText::new("实盘交易所 API 连接与免费安全测试")
                        .size(13.0)
                        .strong()
                        .color(LIVE_ORANGE),
                );
                ui.label(
                    RichText::new("是什么：用来对接你的 Binance / OKX / Gate.io 真实账户（密钥只保存在你这台电脑，不会上传）。怎么用：选交易所填入 API Key 与 Secret → 先点「保存并测试连接/查余额」确认账号联通 → 下方下单前会有二次确认。")
                        .size(11.0)
                        .color(DIM),
                );
                ui.horizontal(|ui| {
                    ui.label(RichText::new("配置交易所：").size(11.5).color(DIM));
                    for item in ExchangeKind::ALL {
                        let ok_mark = if self.exchange_keys.is_configured(item) {
                            " ✓"
                        } else {
                            ""
                        };
                        if ui
                            .selectable_label(
                                self.order_exchange == item,
                                format!("{}{ok_mark}", item.label()),
                            )
                            .clicked()
                        {
                            self.order_exchange = item;
                        }
                    }
                });
                let ex = self.order_exchange;
                self.render_exchange_key_fields(ui, ex);
                if self.balance_route.as_ref() == Some(&self.current_balance_route()) {
                    if let Some(error) = &self.balance_error {
                        ui.colored_label(SHORT_RED, error);
                    } else if let Some(bal) = &self.live_balance {
                        ui.colored_label(LONG_GREEN, format!(
                            "{} {}已同步 · 可用 {:.2} USDT · {}",
                            ex.label(), bal.market_kind.label(), bal.usdt_available, beijing_hms(bal.updated_ms)
                        ));
                    } else if self.balance_busy {
                        ui.label("正在查询账户…");
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.add_enabled(self.exchange_keys.is_configured(ex), egui::Button::new("保存并测试连接/查余额")).clicked() {
                        match self.exchange_keys.save_default() {
                            Ok(()) => {
                                self.inline_key_setup = None;
                                self.spawn_fetch_live_balance(manual_proxy.clone());
                            }
                            Err(e) => self.feedback = Some((false, e)),
                        }
                    }
                    if ui
                        .button("仅测下单签名（不花钱）")
                        .on_hover_text("在本地按交易所加密规则生成一次测试报文，确认格式正确且不会真的下单")
                        .clicked()
                    {
                        let Some(creds) = self.exchange_keys.credentials(ex) else {
                            self.feedback = Some((false, "请先完整填写有效的 API 凭证".into()));
                            return;
                        };
                        let req = OrderRequest {
                            exchange: ex,
                            market_kind: self.live_market_kind,
                            symbol: base_sym.to_owned(),
                            side: OrderSide::Buy,
                            order_type: OrderType::Limit,
                            quantity: if self.live_market_kind == MarketKind::Perpetual
                                && ex != ExchangeKind::Binance
                            {
                                1.0
                            } else {
                                0.01
                            },
                            price: Some(live_price.max(1.0)),
                            time_in_force: TimeInForce::Gtc,
                            reduce_only: false,
                            margin_mode: self.live_margin_mode,
                            leverage: (self.live_market_kind == MarketKind::Perpetual)
                                .then_some(self.live_leverage),
                            client_order_id: Some(format!(
                                "vd-check-{}",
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
                                self.dry_run_preview =
                                    serde_json::to_string_pretty(&signed.redacted()).ok();
                                self.feedback = Some((
                                    true,
                                    format!("{} 已在本地生成签名，尚未验证密钥。请点击保存并测试连接。", ex.label()),
                                ));
                            }
                            Err(e) => self.feedback = Some((false, e)),
                        }
                    }
                });

                if let Some(ref preview) = self.dry_run_preview.clone() {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("安全测试结果（密钥已打码，未发往交易所）")
                                .size(10.5)
                                .color(ACCENT_LAVENDER),
                        );
                        if ui.small_button("收起").clicked() {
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
                }
            });
        });
    }

    fn render_equity_curve(&self, ui: &mut egui::Ui, initial_capital: f64) {
        let desired = Vec2::new(ui.available_width(), 76.0);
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
                "完成首笔模拟成交后，这里会自动画出你的收益曲线",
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
            format!("最高 ${max_eq:.2} · 最低 ${min_eq:.2}"),
            egui::FontId::proportional(10.0),
            DIM,
        );
    }
}

/// Renders the Binance-style 5-diamond slider (`0%`, `25%`, `50%`, `75%`, `100%`).
fn diamond_pct_slider(ui: &mut egui::Ui, pct: &mut f32) -> bool {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 28.0), egui::Sense::click_and_drag());
    let pad = 14.0;
    let left = rect.left() + pad;
    let right = (rect.right() - pad).max(left + 10.0);
    let cy = rect.top() + 7.0;

    let steps = [0.0_f32, 0.25, 0.5, 0.75, 1.0];
    let mut changed = false;
    if (resp.clicked() || resp.dragged()) && resp.interact_pointer_pos().is_some() {
        let px = resp.interact_pointer_pos().unwrap().x;
        let mut next = ((px - left) / (right - left)).clamp(0.0, 1.0);
        for snap in steps {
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
    painter.line_segment(
        [egui::pos2(left, cy), egui::pos2(right, cy)],
        Stroke::new(2.0_f32, Color32::from_rgb(66, 62, 82)),
    );
    painter.line_segment(
        [egui::pos2(left, cy), egui::pos2(knob_x, cy)],
        Stroke::new(2.2_f32, INK),
    );

    for step in steps {
        let x = left + (right - left) * step;
        let passed = *pct + 0.001 >= step;
        let r = 4.0;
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

    let hr = 5.8;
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

    let snapped = steps.iter().any(|step| (*pct - step).abs() < 1e-4);
    for step in steps {
        let x = left + (right - left) * step;
        if !snapped && (x - knob_x).abs() < 30.0 {
            continue;
        }
        let selected = (*pct - step).abs() < 1e-4;
        painter.text(
            egui::pos2(x, rect.bottom()),
            egui::Align2::CENTER_BOTTOM,
            format!("{:.0}%", step * 100.0),
            egui::FontId::proportional(9.5),
            if selected { INK } else { MUTED },
        );
    }
    if !snapped {
        painter.text(
            egui::pos2(knob_x, rect.bottom()),
            egui::Align2::CENTER_BOTTOM,
            format!("{:.0}%", *pct * 100.0),
            egui::FontId::proportional(10.0),
            INK,
        );
    }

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
            let msg = format!("保护伞已触发停手：{reason}");
            (
                false,
                msg.clone(),
                PaperNotification {
                    title: "虚拟日记 · 机器人保护伞触发".into(),
                    subtitle: "已暂停自动开仓".into(),
                    body: msg,
                    sound: true,
                },
            )
        }
    }
}

fn render_live_open_order(
    ui: &mut egui::Ui,
    exchange: ExchangeKind,
    order: &virtual_diary::exchange::LiveOpenOrder,
) {
    use virtual_diary::exchange::fmt_decimal;
    let (side, color) = if order.buy { ("买入", LONG_GREEN) } else { ("卖出", SHORT_RED) };
    let unit = if exchange == ExchangeKind::Binance { "币" } else { "张" };
    let status = if order.filled > 0.0 { "部分成交" } else { "未成交" };
    let price = order.price.map(|p| p.to_string()).unwrap_or_else(|| "—".into());
    Frame::new().fill(SUBCARD).stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .inner_margin(egui::Margin::symmetric(9, 6)).corner_radius(8.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("{} · {side} · {}", order.instrument, order.kind))
                    .size(12.0).strong().color(color));
                if order.reduce_only {
                    ui.label(RichText::new("只减仓").size(11.0).color(LIVE_ORANGE));
                }
                ui.label(RichText::new(status).size(11.5).color(ACCENT_CYAN));
                ui.label(RichText::new(format!("委托价 {price}")).size(11.5).color(INK));
                ui.label(RichText::new(format!("已成交 {} / {} {unit} · 剩余 {} {unit}",
                    fmt_decimal(order.filled), fmt_decimal(order.total),
                    fmt_decimal(order.total - order.filled))).size(11.5).color(DIM));
            });
            let created = if order.created_ms > 0 { beijing_hms(order.created_ms) } else { "—".into() };
            ui.label(RichText::new(format!("{} · {created} · 订单号 {}", exchange.label(), order.id))
                .size(10.5).color(MUTED));
        });
    ui.add_space(4.0);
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

fn beijing_hm(stamp_ms: i64) -> String {
    DateTime::from_timestamp_millis(stamp_ms)
        .map(|t| {
            t.with_timezone(&FixedOffset::east_opt(28_800).unwrap())
                .format("%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod funding_filter_tests {
    use super::*;
    use virtual_diary::exchange::parse_gate_futures_alt_gainers;

    #[test]
    fn filter_and_top_five_follow_funding_updates() {
        use FundingFilter::*;
        let mut items = parse_gate_futures_alt_gainers(&serde_json::json!([{
            "contract":"MEMEX_USDT", "last":"10", "change_percentage":"78",
            "volume_24h_settle":"9000000", "funding_rate":"-0.02"
        }]))
        .unwrap();
        let mut watch = FundingWatch::default();
        for (rate, filter, eligible, caption) in [
            (Some(-0.02), Floor, false, "触线禁空 -2.0000%"),
            (Some(-0.018), Recovering, true, "回升中 -1.8000%"),
            (Some(-0.018), Waiting, false, "等待回升 -1.8000%"),
            (None, Missing, false, "费率缺失"),
            (Some(0.0), Nonnegative, true, "零费率 +0.0000%"),
            (Some(0.001), Nonnegative, true, "正费率 +0.1000%"),
            (Some(-0.001), Negative, true, "负费率 -0.1000%"),
        ] {
            items[0].funding_rate = rate;
            let rates = rate.map(|r| HashMap::from([("MEMEX".into(), r)])).unwrap_or_default();
            watch.update(ExchangeKind::Gate, rates, &mut items);
            let item = &items[0];
            assert!(All.matches(item) && filter.matches(item));
            assert_eq!(Eligible.matches(item), eligible);
            assert_eq!(Restricted.matches(item), !eligible);
            assert_eq!(funding_caption(item), caption);
        }
    }
}
