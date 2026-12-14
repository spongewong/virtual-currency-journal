use crate::{
    chart,
    market::{Candle, DerivativesSnapshot},
    patterns, wyckoff,
};
use wyckoff::Bias;

#[derive(Clone, Copy, Debug)]
pub struct PillarMeta {
    pub code: &'static str,
    pub short: &'static str,
    pub name: &'static str,
    pub role: &'static str,
}

pub const PILLARS: [PillarMeta; 4] = [
    PillarMeta {
        code: "01",
        short: "走势",
        name: "走势形态",
        role: "看大方向是上涨、下跌还是横盘，有没有真正突破或跌破区间边界",
    },
    PillarMeta {
        code: "02",
        short: "量能",
        name: "量价配合",
        role: "看涨跌时有没有真金白银放量跟进，识别虚涨（无量反弹）与健康回调（缩量洗盘）",
    },
    PillarMeta {
        code: "03",
        short: "买压",
        name: "买卖盘力",
        role: "基于 K 线量价估算买方与卖方谁更主动，以及上下方筹码密集区（非真实清算数据）",
    },
    PillarMeta {
        code: "04",
        short: "时机",
        name: "操作时机",
        role: "只看现在适不适合出手：等收盘确认防假破位、离边界太近不追单，并给出止损参考",
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strength {
    Strong,
    Medium,
    Weak,
}

impl Strength {
    pub fn label(self) -> &'static str {
        match self {
            Self::Strong => "强",
            Self::Medium => "中",
            Self::Weak => "弱",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Dimension {
    pub bias: Bias,
    pub caution: bool,
    pub tag: String,
    pub summary: String,
    pub detail: String,
}

#[derive(Clone, Copy, Debug)]
pub struct MacroChannel {
    pub upper: f64,
    pub mid: f64,
    pub lower: f64,
    pub descending: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TradeDirection {
    #[default]
    Long,
    Short,
}

impl TradeDirection {
    pub const ALL: [Self; 2] = [Self::Long, Self::Short];

    pub fn label(self) -> &'static str {
        match self {
            Self::Long => "做多",
            Self::Short => "做空",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Long => "long",
            Self::Short => "short",
        }
    }

    pub fn from_id(s: &str) -> Option<Self> {
        match s {
            "long" => Some(Self::Long),
            "short" => Some(Self::Short),
            _ => None,
        }
    }

    pub fn is_short(self) -> bool {
        self == Self::Short
    }

    pub fn expected_bias(self) -> Bias {
        match self {
            Self::Long => Bias::Up,
            Self::Short => Bias::Down,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct AnalysisContext<'a> {
    pub macro_bias: Option<Bias>,
    pub macro_channel: Option<MacroChannel>,
    pub macro_period: &'a str,
    pub derivatives: Option<&'a DerivativesSnapshot>,
    pub use_log: bool,
    pub calibration: Option<crate::calibration::CalibrationProfile>,
    pub direction: TradeDirection,
}

#[derive(Clone, Copy, Debug)]
pub struct PositionSizing {
    pub probe_pct: f64,
    pub add_pct: f64,
    pub max_pct: f64,
    pub add_trigger: Option<f64>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct OpportunityChecklist {
    pub pillars_aligned: bool,
    pub macro_aligned: bool,
    pub right_side_confirmed: bool,
    pub risk_gate_clear: bool,
    pub funding_healthy: bool,
    pub rr_qualified: bool,
}

impl OpportunityChecklist {
    pub fn passed_count(self) -> u8 {
        u8::from(self.pillars_aligned)
            + u8::from(self.macro_aligned)
            + u8::from(self.right_side_confirmed)
            + u8::from(self.risk_gate_clear)
            + u8::from(self.funding_healthy)
            + u8::from(self.rr_qualified)
    }

    pub fn all_passed(self) -> bool {
        self.passed_count() == 6
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpportunityTier {
    Prepare,
    Confirmed,
}

#[derive(Clone, Debug)]
pub struct EntryOpportunity {
    pub tier: OpportunityTier,
    pub bullish: bool,
    pub period: String,
    pub headline: String,
    pub action_summary: String,
    pub trigger_price: Option<f64>,
    pub target_1: f64,
    pub target_2: f64,
    pub invalidation: f64,
    pub rr_ratio: f64,
    pub trigger_reason: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StrategyHorizon {
    /// 1s–1H: 短线波段（持仓数小时～2天）
    ShortTerm,
    /// 4H: 现货中短波段（持仓3天～2周）
    Swing4H,
    /// 1D / 4D: 现货中长线（持仓2周～3月）
    MidLongDaily,
    /// 1W / 1M / 4M / 1Y: 现货长线大周期布局（持仓3月～1年+）
    LongTermMacro,
}

impl StrategyHorizon {
    pub fn from_period(period: crate::market::Period) -> Self {
        use crate::market::Period;
        match period {
            Period::Second
            | Period::Minute
            | Period::FiveMinutes
            | Period::HalfHour
            | Period::Hour => Self::ShortTerm,
            Period::FourHours => Self::Swing4H,
            Period::Day | Period::FourDays => Self::MidLongDaily,
            Period::Week | Period::Month | Period::FourMonths | Period::Year => {
                Self::LongTermMacro
            }
        }
    }

    pub fn from_label(label: &str) -> Self {
        match label {
            "1秒" | "1秒钟" | "1分" | "1分钟" | "5分" | "5分钟" | "30分" | "30分钟"
            | "1H" | "1小时" => Self::ShortTerm,
            "4H" | "4小时" => Self::Swing4H,
            "日K" | "1日" | "4日" => Self::MidLongDaily,
            "周K" | "1周" | "月K" | "1月" | "4月" | "1年" => Self::LongTermMacro,
            _ => Self::Swing4H,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::ShortTerm => "短线波段",
            Self::Swing4H => "4H现货波段",
            Self::MidLongDaily => "中长线现货",
            Self::LongTermMacro => "长线周期布局",
        }
    }

    pub fn holding_span(self) -> &'static str {
        match self {
            Self::ShortTerm => "持仓数小时–2天",
            Self::Swing4H => "持仓3天–2周",
            Self::MidLongDaily => "持仓2周–3月",
            Self::LongTermMacro => "持仓3月–1年+",
        }
    }

    pub fn spot_sizing(self) -> (f64, f64, f64) {
        match self {
            Self::ShortTerm => (5.0, 5.0, 15.0),
            Self::Swing4H => (10.0, 10.0, 30.0),
            Self::MidLongDaily => (15.0, 15.0, 40.0),
            Self::LongTermMacro => (20.0, 20.0, 60.0),
        }
    }

    pub fn is_long_term(self) -> bool {
        matches!(self, Self::MidLongDaily | Self::LongTermMacro)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpotMode {
    /// 趋势偏多：回调低吸建仓 + 防扫加仓 + 宽防守止损 + 顺势止盈
    TrendBuy,
    /// 宽幅震荡/箱体：箱底低吸 + 插针黄金坑补仓 + 破箱右侧追强 + 箱顶高抛
    RangeAccumulate,
    /// 趋势偏空（做多防守视角）：不追高，给出左侧分批接货、深跌黄金坑、反抽减仓与右侧转强买点
    BearDefense,
    /// 趋势偏空（做空视角）：反弹压力挂空 + 二档防扫加空 + 上方止损 + 顺势下看止盈
    ShortTrend,
    /// 宽幅震荡/箱体（做空视角）：箱顶遇阻挂空 + 上影插针加空 + 破顶止损 + 箱底止盈
    ShortRange,
    /// 趋势偏多（逆势做空警戒）：半仓轻试关键强压，严守上方止损，明确警示逆势风险
    ShortCounter,
}

impl SpotMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::TrendBuy => "顺势低吸",
            Self::RangeAccumulate => "箱体高抛低吸",
            Self::BearDefense => "偏空防守·左侧接货",
            Self::ShortTrend => "顺势反弹做空",
            Self::ShortRange => "箱顶遇阻做空",
            Self::ShortCounter => "逆势试空·严控止损",
        }
    }

    pub fn is_short(self) -> bool {
        matches!(self, Self::ShortTrend | Self::ShortRange | Self::ShortCounter)
    }
}

#[derive(Clone, Debug)]
pub struct TradePlan {
    pub period: String,
    pub horizon: StrategyHorizon,
    pub mode: SpotMode,
    pub probe_pct: f64,
    pub add_pct: f64,
    pub max_pct: f64,
    pub ambush_entry: f64,
    pub ambush_basis: String,
    pub confirm_entry: f64,
    pub confirm_basis: String,
    pub defense_add: f64,
    pub defense_basis: String,
    pub stop_loss: f64,
    pub take_profit_1: f64,
    pub take_profit_2: f64,
    pub ambush_rr: f64,
    pub confirm_rr: f64,
    pub strategy_note: String,
}

impl TradePlan {
    pub fn is_short(&self) -> bool {
        self.mode.is_short()
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct BacktestStats {
    pub total_signals: u16,
    pub wins_t1: u16,
    pub losses_sl: u16,
    pub open_or_scratch: u16,
    pub win_rate_pct: f64,
    pub avg_rr: f64,
    pub expectancy_r: f64,
}

impl BacktestStats {
    pub fn closed_trades(self) -> u16 {
        self.wins_t1 + self.losses_sl
    }
}

#[derive(Clone, Debug)]
pub struct ExecutionPlan {
    pub scenario_a_label: String,
    pub scenario_a_text: String,
    pub scenario_b_label: String,
    pub scenario_b_text: String,
    pub support: Option<f64>,
    pub resistance: Option<f64>,
    pub invalidation: Option<f64>,
    pub trigger: Option<f64>,
    pub target_1: Option<f64>,
    pub target_2: Option<f64>,
    pub range_position: Option<f64>,
    pub rr_ratio: Option<f64>,
    pub chase_warning: bool,
    pub live_break_pending: bool,
    pub resweep_warning: bool,
    pub sizing: PositionSizing,
    pub trade_plan: Option<TradePlan>,
}

#[derive(Clone, Debug)]
pub struct Report {
    pub bias: Bias,
    pub direction: TradeDirection,
    pub direction_aligned: bool,
    pub dir_support_count: u8,
    pub dir_oppose_count: u8,
    pub dir_verdict_badge: String,
    pub aligned: u8,
    pub total: u8,
    pub strength: Strength,
    pub macro_conflict: bool,
    pub verdict_badge: String,
    pub chain_note: String,
    pub dimensions: [Dimension; 4],
    pub plan: ExecutionPlan,
    pub macro_confluence: Option<String>,
    pub derivatives_tag: Option<(String, Bias, bool)>,
    pub derivatives_detail: Option<String>,
    pub prz_note: Option<String>,
    pub prz_in_zone: bool,
    pub checklist: OpportunityChecklist,
    pub opportunity: Option<EntryOpportunity>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pattern {
    BearFlag,
    BullFlag,
    RisingWedge,
    FallingWedge,
    BroadeningUp,
    BroadeningDown,
    Rising,
    Falling,
    Box,
}

impl Pattern {
    fn label(self) -> &'static str {
        match self {
            Self::BearFlag => "下跌中继",
            Self::BullFlag => "上涨中继",
            Self::RisingWedge => "上升楔形",
            Self::FallingWedge => "下降楔形",
            Self::BroadeningUp => "上升扩散楔形",
            Self::BroadeningDown => "下降扩散楔形",
            Self::Rising => "震荡上行",
            Self::Falling => "震荡下行",
            Self::Box => "横盘震荡",
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Bar {
    open: f64,
    high: f64,
    low: f64,
    close: f64,
    vol: f64,
    has_vol: bool,
    taker_buy: Option<f64>,
}

impl Bar {
    fn sanitize(c: &Candle) -> Option<Self> {
        let valid = c.open.is_finite()
            && c.high.is_finite()
            && c.low.is_finite()
            && c.close.is_finite()
            && c.open > 0.0
            && c.close > 0.0;
        if !valid {
            return None;
        }
        let vol = c.volume.filter(|v| v.is_finite() && *v >= 0.0);
        Some(Self {
            open: c.open,
            high: c.high.max(c.low).max(c.open).max(c.close),
            low: c.low.min(c.high).min(c.open).min(c.close).max(1e-12),
            close: c.close,
            vol: vol.unwrap_or(0.0),
            has_vol: vol.is_some(),
            taker_buy: c
                .taker_buy_volume
                .filter(|v| v.is_finite() && *v >= 0.0)
                .map(|b| vol.map_or(b, |v| b.min(v))),
        })
    }
}

struct PriceAction {
    dim: Dimension,
    pattern: Pattern,
    use_log: bool,
    chan_start: usize,
    up_b: f64,
    up_slope: f64,
    lo_b: f64,
    lo_slope: f64,
    upper: f64,
    lower: f64,
    sr_sup: f64,
    sr_res: f64,
    pole_span: f64,
    pole_avg_vol: f64,
    chan_avg_vol: f64,
    failed_upper: bool,
    failed_lower: bool,
    closed_break: Bias,
    live_break: Bias,
    atr: f64,
    wolfe: Option<patterns::WolfeSignal>,
}

impl PriceAction {
    #[inline]
    fn eval_upper(&self, rel_x: f64) -> f64 {
        eval_rail(self.up_b, self.up_slope, rel_x, self.use_log)
    }

    #[inline]
    fn eval_lower(&self, rel_x: f64) -> f64 {
        eval_rail(self.lo_b, self.lo_slope, rel_x, self.use_log)
    }
}

#[inline]
fn eval_rail(b: f64, slope: f64, x: f64, use_log: bool) -> f64 {
    let v = b + slope * x;
    if use_log {
        v.clamp(-30.0, 30.0).exp()
    } else {
        v
    }
}

/// Extract current upper/mid/lower rails from a higher-timeframe series (in log or linear scale)
/// for nested multi-timeframe channel confluence.
pub fn macro_channel_levels(raw: &[Candle], use_log: bool) -> Option<MacroChannel> {
    if raw.len() < 24 {
        return None;
    }
    let closed = &raw[..raw.len().saturating_sub(1)];
    if let Some(ch) = patterns::detect_parallel_channel(closed, use_log) {
        return Some(MacroChannel {
            upper: ch.upper_end,
            mid: ch.mid_end,
            lower: ch.lower_end,
            descending: ch.descending,
        });
    }
    let mut buf = [Bar::default(); 64];
    let mut n = 0;
    for c in &closed[closed.len().saturating_sub(64)..] {
        if let Some(b) = Bar::sanitize(c) {
            buf[n] = b;
            n += 1;
        }
    }
    if n < 24 {
        return None;
    }
    let (us, ls, ub, lb, _) = fit_dual_channel(&buf[..n], use_log);
    let end_x = (n - 1) as f64;
    let upper = eval_rail(ub, us, end_x, use_log);
    let lower = eval_rail(lb, ls, end_x, use_log);
    if !(upper > lower && lower > 0.0) {
        return None;
    }
    let mid = if use_log {
        (upper * lower).sqrt()
    } else {
        0.5 * (upper + lower)
    };
    Some(MacroChannel {
        upper,
        mid,
        lower,
        descending: us + ls < 0.0,
    })
}

fn compact_usd(v: f64) -> String {
    if v >= 1_000_000_000.0 {
        format!("${:.2}B", v / 1_000_000_000.0)
    } else if v >= 1_000_000.0 {
        format!("${:.1}M", v / 1_000_000.0)
    } else if v >= 1_000.0 {
        format!("${:.0}K", v / 1_000.0)
    } else {
        format!("${v:.0}")
    }
}

fn eval_derivatives(
    snap: &DerivativesSnapshot,
    near_upper: bool,
    near_lower: bool,
) -> ((String, Bias, bool), String) {
    let cur = snap.funding_rate;
    let cur_pct = cur * 100.0;
    let had_neg = snap.recent_rates.iter().skip(1).any(|&r| r <= -0.00002)
        || snap.recent_rates.iter().any(|&r| r <= -0.00004);
    let flipped_pos = cur >= 0.00001 && had_neg;
    let (tag, bias, caution, note) = if flipped_pos && near_upper {
        (
            "费率负转正·防追多",
            Bias::Down,
            true,
            "反弹高位费率由负转正，警惕散户追多成派发对手盘",
        )
    } else if cur <= -0.00008 {
        (
            if near_lower { "深负费率·防轧空吸筹" } else { "负费率拥挤·防轧空" },
            Bias::Up,
            true,
            "空头拥挤贴水，低位易触发主力平空吸筹或轧空反抽",
        )
    } else if cur >= 0.00018 {
        (
            "高正费率·多头拥挤",
            Bias::Down,
            true,
            "多头杠杆拥挤，谨防冲高插针清理多单止损",
        )
    } else if flipped_pos {
        (
            "费率转正·追多升温",
            Bias::Neutral,
            false,
            "资金费率由负翻正，注意上方压力区是否出现假突破",
        )
    } else {
        (
            "费率中性",
            Bias::Neutral,
            false,
            "合约情绪温和，以价格结构与量价承接为主",
        )
    };
    let oi_part = snap
        .open_interest_usd
        .map_or_else(String::new, |oi| format!(" · OI {}", compact_usd(oi)));
    let ob_part = snap.orderbook_imbalance.map_or_else(String::new, |imb| {
        let pct = imb * 100.0;
        let lbl = if pct >= 18.0 {
            "买盘占优"
        } else if pct <= -18.0 {
            "卖压偏重"
        } else {
            "盘口均衡"
        };
        format!(" · 盘口{lbl}({pct:+.0}%)")
    });
    let ls_part = match (snap.top_ls_ratio, snap.global_ls_ratio) {
        (Some(top), _) => {
            let mood = if top >= 2.2 {
                "偏多拥挤"
            } else if top <= 0.65 {
                "大户偏空"
            } else {
                "中性"
            };
            format!(" · 大户多空比 {top:.2}({mood})")
        }
        (None, Some(g)) => format!(" · 全网多空比 {g:.2}"),
        _ => String::new(),
    };
    let detail = format!(
        "{} 永续费率 {:+.4}%{oi_part}{ob_part}{ls_part} · {note}",
        snap.source, cur_pct
    );
    ((tag.into(), bias, caution), detail)
}

fn eval_macro_confluence(
    price: f64,
    macro_ch: Option<MacroChannel>,
    macro_period: &str,
) -> (Option<String>, Bias) {
    let Some(ch) = macro_ch else {
        return (None, Bias::Neutral);
    };
    let p_lbl = if macro_period.is_empty() { "大周期" } else { macro_period };
    let d_up = ((price - ch.upper) / ch.upper.max(1e-9)).abs();
    let d_lo = ((price - ch.lower) / ch.lower.max(1e-9)).abs();
    let d_mid = ((price - ch.mid) / ch.mid.max(1e-9)).abs();
    let kind = if ch.descending { "下降通道" } else { "上升通道" };
    if d_up <= 0.022 || (price > ch.upper && d_up <= 0.035) {
        (
            Some(format!(
                "撞击{p_lbl}对数{kind}上轨 {}（防1.13假突破）",
                chart::price(ch.upper)
            )),
            Bias::Down,
        )
    } else if d_lo <= 0.022 || (price < ch.lower && d_lo <= 0.035) {
        (
            Some(format!(
                "回踩{p_lbl}对数{kind}下轨 {}（关注扫损拉回）",
                chart::price(ch.lower)
            )),
            Bias::Up,
        )
    } else if d_mid <= 0.016 {
        (
            Some(format!(
                "贴近{p_lbl}对数{kind}中轴 {}",
                chart::price(ch.mid)
            )),
            Bias::Neutral,
        )
    } else {
        (None, Bias::Neutral)
    }
}

#[inline]
fn to_bias(vote: i32, threshold: i32) -> Bias {
    if vote <= -threshold {
        Bias::Down
    } else if vote >= threshold {
        Bias::Up
    } else {
        Bias::Neutral
    }
}

/// Zero-allocation-core Multi-Dimensional Resonance Verification.
/// Three independent directional pillars (Price Action, Wyckoff/VSA, Estimated Liquidity) vote on
/// consensus; the 4th pillar (Right-side Execution & Risk) acts strictly as a non-voting gate,
/// and `macro_bias` is applied once as a higher-timeframe alignment filter.
#[cfg(test)]
pub fn analyze(
    raw: &[Candle],
    wy: &wyckoff::Reading,
    macro_bias: Option<Bias>,
    period: &str,
) -> Option<Report> {
    let ctx = AnalysisContext {
        macro_bias,
        ..Default::default()
    };
    analyze_with_context(raw, wy, &ctx, period)
}

pub fn analyze_with_context(
    raw: &[Candle],
    wy: &wyckoff::Reading,
    ctx: &AnalysisContext<'_>,
    period: &str,
) -> Option<Report> {
    if raw.len() < 24 {
        return None;
    }
    let mut buf = [Bar::default(); 180];
    let mut n = 0;
    for c in &raw[raw.len().saturating_sub(180)..] {
        if let Some(b) = Bar::sanitize(c) {
            buf[n] = b;
            n += 1;
        }
    }
    if n < 24 {
        return None;
    }
    let (closed, live) = (&buf[..n - 1], buf[n - 1]);
    let (atr, avg_vol, has_vol) = base_stats(closed, live.close);

    let tail_180 = &raw[raw.len().saturating_sub(180)..];
    let wolfe = patterns::detect_wolfe(&raw[raw.len().saturating_sub(120)..]);
    let dual_prz = patterns::detect_dual_fib_prz(tail_180);
    let fvgs = patterns::detect_fvgs(&tail_180[..tail_180.len().saturating_sub(1)]);
    let pa = eval_price_action(closed, live, atr, avg_vol, wolfe, dual_prz.as_ref(), ctx.use_log);
    let vsa = eval_wyckoff_vsa(closed, wy, &pa, avg_vol, has_vol);
    let (liq_dim, up_pool, lo_pool, sweep_dir, sweep_113) =
        eval_liquidity(closed, live, &pa, avg_vol);

    let pos_chan = ((live.close - pa.lower) / (pa.upper - pa.lower).max(atr)).clamp(0.0, 1.0);
    let (macro_confluence, macro_rail_bias) =
        eval_macro_confluence(live.close, ctx.macro_channel, ctx.macro_period);
    let (derivatives_tag, derivatives_detail) = match ctx.derivatives {
        Some(snap) => {
            let (tag, detail) = eval_derivatives(
                snap,
                pos_chan >= 0.65 || macro_rail_bias == Bias::Down,
                pos_chan <= 0.35 || macro_rail_bias == Bias::Up,
            );
            (Some(tag), Some(detail))
        }
        None => (None, None),
    };

    let active_cal = ctx
        .calibration
        .filter(|c| c.active)
        .map(crate::calibration::CalibrationProfile::sanitize);
    let weights = active_cal.map_or([1.0, 1.0, 1.0], |c| c.pillar_weights);
    let votes = [pa.dim.bias, vsa.bias, liq_dim.bias];
    let up = votes.iter().filter(|&&b| b == Bias::Up).count() as u8;
    let dn = votes.iter().filter(|&&b| b == Bias::Down).count() as u8;
    let up_w: f64 = votes
        .iter()
        .enumerate()
        .filter(|(_, b)| **b == Bias::Up)
        .map(|(i, _)| weights[i])
        .sum();
    let dn_w: f64 = votes
        .iter()
        .enumerate()
        .filter(|(_, b)| **b == Bias::Down)
        .map(|(i, _)| weights[i])
        .sum();
    let consensus = if dn >= 2 && dn > up && dn_w >= up_w + 0.35 {
        Bias::Down
    } else if up >= 2 && up > dn && up_w >= dn_w + 0.35 {
        Bias::Up
    } else {
        Bias::Neutral
    };

    let aligned = match consensus {
        Bias::Up => up,
        Bias::Down => dn,
        Bias::Neutral => 0,
    };
    let macro_conflict = matches!(
        (consensus, ctx.macro_bias),
        (Bias::Up, Some(Bias::Down)) | (Bias::Down, Some(Bias::Up))
    );
    let macro_aligned = matches!(
        (consensus, ctx.macro_bias),
        (Bias::Up, Some(Bias::Up)) | (Bias::Down, Some(Bias::Down))
    );

    let (exec, mut plan) = eval_execution(
        closed,
        live,
        &pa,
        up_pool,
        lo_pool,
        consensus,
        period,
        sweep_dir,
        sweep_113,
        dual_prz.as_ref(),
        &fvgs,
        active_cal,
        ctx.direction,
    );
    let prz_gate_active = dual_prz.as_ref().is_some_and(|p| {
        p.state == patterns::State::Touched
            && matches!(
                (consensus, p.bullish),
                (Bias::Up, false) | (Bias::Down, true)
            )
    });
    let prz_confirmed_aligned = dual_prz.as_ref().is_some_and(|p| {
        p.state == patterns::State::Confirmed
            && matches!(
                (consensus, p.bullish),
                (Bias::Up, true) | (Bias::Down, false)
            )
    });
    let (prz_note, prz_in_zone) = match dual_prz {
        Some(ref prz) => {
            let active = matches!(prz.state, patterns::State::Touched | patterns::State::Confirmed);
            if active {
                if let Some(sec) = prz.secondary {
                    plan.sizing.add_trigger = Some(0.5 * (sec.low + sec.high));
                }
            }
            let ratio_s = format!(
                "{:.1}%×{:.1}%",
                prz.primary.blue_ratio * 100.0,
                prz.primary.white_ratio * 100.0
            );
            let zone_s = format!(
                "{}–{}",
                chart::price(prz.primary.low),
                chart::price(prz.primary.high)
            );
            let note = if active {
                let sec_s = prz.secondary.map_or_else(String::new, |s| {
                    format!(" · 防扫补仓 {}", chart::price(0.5 * (s.low + s.high)))
                });
                format!(
                    "触发双菲波PRZ红框({ratio_s}) {zone_s}{sec_s} · 目标 {}→{}",
                    chart::price(prz.target_t1),
                    chart::price(prz.target_t2)
                )
            } else {
                let side = if prz.bullish { "下方" } else { "上方" };
                format!("{side}双菲波PRZ红框({ratio_s}) {zone_s}")
            };
            (Some(note), active)
        }
        None => (None, false),
    };
    let confirmed = pa.closed_break == consensus && consensus != Bias::Neutral;
    let strength = match (consensus, aligned, macro_conflict, plan.chase_warning || plan.live_break_pending) {
        (Bias::Neutral, _, _, _) => Strength::Weak,
        (_, 3, false, false) => Strength::Strong,
        (_, 2, false, false) if prz_confirmed_aligned => Strength::Strong,
        (_, 3, _, _) | (_, 2, false, false) => Strength::Medium,
        _ => Strength::Weak,
    };

    let verdict_badge = if prz_gate_active {
        match consensus {
            Bias::Up => "偏多抵PRZ红框 · 别追高先减仓",
            Bias::Down => "偏空抵PRZ红框 · 别追空先减仓",
            Bias::Neutral => "抵PRZ红框 · 观察是否受阻",
        }
    } else if prz_confirmed_aligned && !plan.chase_warning && !plan.live_break_pending {
        match consensus {
            Bias::Down => "双菲波PRZ确认看空 · 回踩看蓝100%",
            Bias::Up => "双菲波PRZ确认看多 · 反抽看蓝100%",
            Bias::Neutral => "多空胶着 · 先观望别急着动",
        }
    } else {
        match (
            consensus,
            aligned,
            confirmed,
            plan.live_break_pending,
            plan.chase_warning,
            macro_conflict,
        ) {
            (Bias::Down, 3, true, _, _, false) => "强烈看空 · 已跌破注意防守",
            (Bias::Up, 3, true, _, _, false) => "强烈看多 · 已突破可顺势看涨",
            (Bias::Down, a, _, true, _, _) if a >= 2 => "偏空 · 刚跌破，等收盘确认",
            (Bias::Up, a, _, true, _, _) if a >= 2 => "偏多 · 刚突破，等收盘确认",
            (Bias::Down, _, _, _, true, _) => "偏空但位置低 · 别追空等反抽",
            (Bias::Up, _, _, _, true, _) => "偏多但位置高 · 别追高等回踩",
            (Bias::Down, 3, _, _, _, true) => "短线看空 · 逆大趋势需谨慎",
            (Bias::Up, 3, _, _, _, true) => "短线看多 · 逆大趋势别重仓",
            (Bias::Down, 3, false, _, _, false) => "三项看空 · 警惕跌破下方支撑",
            (Bias::Up, 3, false, _, _, false) => "三项看多 · 关注突破上方阻力",
            (Bias::Down, 2, _, _, _, true) => "短线偏空 · 大周期仍偏多",
            (Bias::Up, 2, _, _, _, true) => "短线偏多 · 大周期仍偏空",
            (Bias::Down, 2, true, _, _, false) => "偏空占优 · 已收破下方支撑",
            (Bias::Up, 2, true, _, _, false) => "偏多占优 · 已收破上方阻力",
            (Bias::Down, 2, false, _, _, false) => "偏空占优 · 等待跌破确认",
            (Bias::Up, 2, false, _, _, false) => "偏多占优 · 等待突破确认",
            _ => "多空胶着 · 先观望别急着动",
        }
    }
    .into();
    let macro_note = if macro_conflict {
        "（逆大周期）"
    } else if macro_aligned {
        "（顺大周期）"
    } else {
        ""
    };
    let log_note = if ctx.use_log { "·对数" } else { "" };
    let prz_chain = if prz_in_zone { "·PRZ红框" } else { "" };
    let cal_note = match active_cal.map(|c| c.confidence_tier) {
        Some(crate::calibration::ConfidenceTier::High) => "·★校准高置信",
        Some(crate::calibration::ConfidenceTier::LowCaution) => "·⚠历史降级观察",
        Some(crate::calibration::ConfidenceTier::Standard) => "·已校准",
        None => "",
    };
    let chain_note = format!(
        "{} → {} → {} → {}{macro_note}{log_note}{prz_chain}{cal_note}",
        pa.dim.tag, vsa.tag, liq_dim.tag, exec.tag
    );

    // Two-Tier Entry Opportunity Evaluation:
    //   Tier 2 (Confirmed, 6/6): all 6 factors pass -> high-conviction right-side entry / add.
    //   Tier 1 (Prepare, 5/6 safe pre-alert): all hard baselines pass (trend + macro + funding + RR>=1.5
    //     + no chase/PRZ-block/resweep trap), only awaiting candle close or breakout trigger -> 5% probe alert!
    let funding_opposes = derivatives_tag.as_ref().is_some_and(|(_, d_bias, caution)| {
        *caution
            && matches!(
                (consensus, *d_bias),
                (Bias::Up, Bias::Down) | (Bias::Down, Bias::Up)
            )
    });
    let min_rr = active_cal.map_or(1.5, |c| c.min_rr.max(1.5));
    let low_conf_guard = active_cal
        .is_some_and(|c| c.confidence_tier == crate::calibration::ConfidenceTier::LowCaution);
    let checklist = OpportunityChecklist {
        pillars_aligned: consensus != Bias::Neutral && aligned >= 2,
        macro_aligned: consensus != Bias::Neutral && !macro_conflict,
        right_side_confirmed: confirmed || prz_confirmed_aligned || (aligned == 3 && consensus != Bias::Neutral),
        risk_gate_clear: !plan.chase_warning && !plan.live_break_pending && !plan.resweep_warning && !prz_gate_active,
        funding_healthy: !funding_opposes,
        rr_qualified: plan.invalidation.is_some() && plan.rr_ratio.is_some_and(|rr| rr >= min_rr),
    };
    let hard_baselines_ok = checklist.pillars_aligned
        && checklist.macro_aligned
        && checklist.funding_healthy
        && checklist.rr_qualified
        && !plan.chase_warning
        && !prz_gate_active
        && !plan.resweep_warning;
    let opportunity = if checklist.all_passed() {
        let bullish = consensus == Bias::Up;
        let t1 = plan.target_1.unwrap_or(live.close);
        let t2 = plan.target_2.unwrap_or(t1);
        let inv = plan.invalidation.unwrap_or(live.close);
        let rr = plan.rr_ratio.unwrap_or(1.5);
        let trigger_reason = if prz_confirmed_aligned {
            "双菲波PRZ红框确认"
        } else if confirmed {
            "收盘破位确认"
        } else {
            "三柱全票共振"
        };
        let (p_pct, a_pct, m_pct) = (plan.sizing.probe_pct, plan.sizing.add_pct, plan.sizing.max_pct);
        let hz = StrategyHorizon::from_label(period);
        let dir_txt = if bullish {
            format!("{}现货建仓好机会", hz.label())
        } else {
            format!("{}现货防守/减仓预警", hz.label())
        };
        let headline = format!("{period} {dir_txt} · 全维 6/6 通过（{trigger_reason} · 盈亏比 {rr:.1}:1）");
        let action_summary = if bullish {
            format!(
                "现货分批建仓 {p_pct:.0}%→{:.0}%（上限 ≤{m_pct:.0}%）· 止盈 {} → {} · 防守 {}",
                p_pct + a_pct,
                chart::price(t1),
                chart::price(t2),
                chart::price(inv),
            )
        } else {
            format!(
                "偏空优先减仓防守 · 左侧接货看下方 {} → {} · 站回 {} 右侧转强",
                chart::price(t1),
                chart::price(t2),
                chart::price(inv),
            )
        };
        Some(EntryOpportunity {
            tier: OpportunityTier::Confirmed,
            bullish,
            period: period.to_owned(),
            headline,
            action_summary,
            trigger_price: plan.trigger,
            target_1: t1,
            target_2: t2,
            invalidation: inv,
            rr_ratio: rr,
            trigger_reason: trigger_reason.into(),
        })
    } else if !low_conf_guard
        && hard_baselines_ok
        && (!checklist.right_side_confirmed || plan.live_break_pending)
    {
        let bullish = consensus == Bias::Up;
        let t1 = plan.target_1.unwrap_or(live.close);
        let t2 = plan.target_2.unwrap_or(t1);
        let inv = plan.invalidation.unwrap_or(live.close);
        let rr = plan.rr_ratio.unwrap_or(1.5);
        let trigger_reason = if plan.live_break_pending {
            "盘中刚破轨·等本根收盘"
        } else {
            "箭在弦上·待破触发位"
        };
        let (p_pct, m_pct) = (plan.sizing.probe_pct, plan.sizing.max_pct);
        let hz = StrategyHorizon::from_label(period);
        let dir_txt = if bullish {
            format!("{}现货准备低吸", hz.label())
        } else {
            format!("{}现货准备减仓防守", hz.label())
        };
        let trig_s = plan
            .trigger
            .map_or_else(String::new, |lv| format!(" · 触发 {}", chart::price(lv)));
        let headline = format!("{period} {dir_txt} · {trigger_reason}（盈亏比 {rr:.1}:1）");
        let action_summary = if bullish {
            format!(
                "提前盯盘 / 挂单首档 {p_pct:.0}%{trig_s} · 止盈 {} → {} · 防守 {} · 上限 ≤{m_pct:.0}%",
                chart::price(t1),
                chart::price(t2),
                chart::price(inv),
            )
        } else {
            format!(
                "警惕破位{trig_s} · 持仓先控风险，空仓等左侧支撑 {} → {} 再接货",
                chart::price(t1),
                chart::price(t2),
            )
        };
        Some(EntryOpportunity {
            tier: OpportunityTier::Prepare,
            bullish,
            period: period.to_owned(),
            headline,
            action_summary,
            trigger_price: plan.trigger,
            target_1: t1,
            target_2: t2,
            invalidation: inv,
            rr_ratio: rr,
            trigger_reason: trigger_reason.into(),
        })
    } else {
        None
    };

    let expected_bias = ctx.direction.expected_bias();
    let (dir_support_count, dir_oppose_count) = match ctx.direction {
        TradeDirection::Long => (up, dn),
        TradeDirection::Short => (dn, up),
    };
    let direction_aligned = consensus == expected_bias;
    let dir_verdict_badge = match (ctx.direction, consensus) {
        (TradeDirection::Long, Bias::Up) => {
            if prz_gate_active {
                "做多抵PRZ红框 · 别追高先减仓".into()
            } else if confirmed || prz_confirmed_aligned {
                format!("✓ 符合做多 · {dir_support_count}/3共振确认")
            } else if plan.chase_warning {
                "做多顺势 · 位置偏高先等回踩".into()
            } else if macro_conflict {
                format!("做多短线共振({dir_support_count}/3) · 逆大周期控仓")
            } else {
                format!("✓ 符合做多 · {dir_support_count}/3支持(等确认/回踩)")
            }
        }
        (TradeDirection::Long, Bias::Neutral) => {
            format!("做多等待确认 · 支持{dir_support_count}/反对{dir_oppose_count}")
        }
        (TradeDirection::Long, Bias::Down) => {
            format!("⚠ 逆势做多 · 当前偏空({dir_oppose_count}/3反对)仅左侧防守")
        }
        (TradeDirection::Short, Bias::Down) => {
            if prz_gate_active {
                "做空抵PRZ红框 · 别追空先止盈".into()
            } else if confirmed || prz_confirmed_aligned {
                format!("✓ 符合做空 · {dir_support_count}/3共振确认")
            } else if plan.chase_warning {
                "做空顺势 · 位置偏低先等反抽".into()
            } else if macro_conflict {
                format!("做空短线共振({dir_support_count}/3) · 逆大周期控仓")
            } else {
                format!("✓ 符合做空 · {dir_support_count}/3支持(等反抽/跌破)")
            }
        }
        (TradeDirection::Short, Bias::Neutral) => {
            format!("做空等待确认 · 支持{dir_support_count}/反对{dir_oppose_count}")
        }
        (TradeDirection::Short, Bias::Up) => {
            format!("⚠ 逆势做空 · 当前偏多({dir_oppose_count}/3反对)谨防拉爆")
        }
    };

    Some(Report {
        bias: consensus,
        direction: ctx.direction,
        direction_aligned,
        dir_support_count,
        dir_oppose_count,
        dir_verdict_badge,
        aligned,
        total: 3,
        strength,
        macro_conflict,
        verdict_badge,
        chain_note,
        dimensions: [pa.dim, vsa, liq_dim, exec],
        plan,
        macro_confluence,
        derivatives_tag,
        derivatives_detail,
        prz_note,
        prz_in_zone,
        checklist,
        opportunity,
    })
}

/// Fast rolling self-check backtest over the recent ~180 closed bars to measure
/// how accurately this asset + timeframe responded to our Two-Tier opportunities.
pub fn backtest_recent(raw: &[Candle], use_log: bool, period: &str) -> BacktestStats {
    let n = raw.len();
    if n < 44 {
        return BacktestStats::default();
    }
    let start = n.saturating_sub(180).max(36);
    let end = n.saturating_sub(5);
    let mut stats = BacktestStats::default();
    let mut win_r_sum = 0.0_f64;
    let mut t = start;
    while t < end {
        let prefix = &raw[..=t];
        let wy = wyckoff::read(prefix);
        let ctx = AnalysisContext {
            macro_bias: Some(wyckoff::macro_trend_bias(prefix)).filter(|b| *b != Bias::Neutral),
            use_log,
            ..Default::default()
        };
        if let Some(rep) = analyze_with_context(prefix, &wy, &ctx, period) {
            if let Some(opp) = rep.opportunity {
                let entry = raw[t].close;
                let risk = if opp.bullish {
                    entry - opp.invalidation
                } else {
                    opp.invalidation - entry
                };
                let reward = if opp.bullish {
                    opp.target_1 - entry
                } else {
                    entry - opp.target_1
                };
                if risk > 1e-9 && reward > 1e-9 {
                    stats.total_signals += 1;
                    let mut settled = false;
                    let horizon = (t + 25).min(n);
                    for bar in &raw[t + 1..horizon] {
                        let sl_hit = if opp.bullish {
                            bar.low <= opp.invalidation
                        } else {
                            bar.high >= opp.invalidation
                        };
                        let tp_hit = if opp.bullish {
                            bar.high >= opp.target_1
                        } else {
                            bar.low <= opp.target_1
                        };
                        // Conservative tie-break: if both SL and TP occur in the same bar, count as SL.
                        if sl_hit {
                            stats.losses_sl += 1;
                            settled = true;
                            break;
                        }
                        if tp_hit {
                            stats.wins_t1 += 1;
                            win_r_sum += (reward / risk).clamp(0.5, 5.0);
                            settled = true;
                            break;
                        }
                    }
                    if !settled {
                        stats.open_or_scratch += 1;
                    }
                    t += 6;
                    continue;
                }
            }
        }
        t += 1;
    }
    let closed = stats.closed_trades();
    if closed > 0 {
        let p_win = f64::from(stats.wins_t1) / f64::from(closed);
        stats.win_rate_pct = p_win * 100.0;
        let avg_win_r = if stats.wins_t1 > 0 {
            win_r_sum / f64::from(stats.wins_t1)
        } else {
            0.0
        };
        stats.avg_rr = avg_win_r;
        stats.expectancy_r = p_win * avg_win_r - (1.0 - p_win);
    }
    stats
}

fn base_stats(closed: &[Bar], ref_price: f64) -> (f64, f64, bool) {
    let atr_start = closed.len().saturating_sub(15);
    let (mut tr_sum, mut tr_cnt, mut vol_sum, mut vol_cnt) = (0.0, 0usize, 0.0, 0usize);
    for (i, b) in closed.iter().enumerate() {
        if i > atr_start {
            let prev = closed[i - 1].close;
            tr_sum += b.high.max(prev) - b.low.min(prev);
            tr_cnt += 1;
        }
        if b.has_vol {
            vol_sum += b.vol;
            vol_cnt += 1;
        }
    }
    let atr = if tr_cnt > 0 {
        (tr_sum / tr_cnt as f64).max(ref_price * 0.0015)
    } else {
        (ref_price * 0.005).max(1e-9)
    };
    let has_vol = vol_cnt >= closed.len() / 2 && vol_sum > 0.0;
    (atr, if has_vol { vol_sum / vol_cnt as f64 } else { 0.0 }, has_vol)
}

/// Independent dual-slope outer envelope fit: distinguishes parallel channels,
/// converging wedges (Rising/Falling Wedge), and diverging megaphones (Broadening Wedge),
/// supporting both linear and logarithmic (`ln(price)`) coordinate spaces.
fn fit_dual_channel(slice: &[Bar], use_log: bool) -> (f64, f64, f64, f64, f64) {
    let to_y = |p: f64| if use_log { p.max(1e-12).ln() } else { p };
    let mid = (slice.len() - 1) as f64 * 0.5;
    let (mut cov_h, mut cov_l, mut var, mut spread_sum) = (0.0, 0.0, 0.0, 0.0);
    for (i, b) in slice.iter().enumerate() {
        let x = i as f64 - mid;
        let yh = to_y(b.high);
        let yl = to_y(b.low);
        cov_h += x * yh;
        cov_l += x * yl;
        var += x * x;
        spread_sum += (yh - yl).max(1e-12);
    }
    let up_slope = if var > 0.0 { cov_h / var } else { 0.0 };
    let lo_slope = if var > 0.0 { cov_l / var } else { 0.0 };
    let (mut up_b, mut lo_b) = (f64::NEG_INFINITY, f64::INFINITY);
    for (i, b) in slice.iter().enumerate() {
        let idx = i as f64;
        up_b = up_b.max(to_y(b.high) - up_slope * idx);
        lo_b = lo_b.min(to_y(b.low) - lo_slope * idx);
    }
    let last_x = (slice.len().saturating_sub(1)) as f64;
    let avg_width = 0.5 * ((up_b - lo_b) + ((up_b + up_slope * last_x) - (lo_b + lo_slope * last_x)));
    let compactness = avg_width.max(1e-12) / (spread_sum / slice.len() as f64);
    (up_slope, lo_slope, up_b, lo_b, compactness)
}

fn eval_price_action(
    closed: &[Bar],
    live: Bar,
    atr: f64,
    avg_vol: f64,
    wolfe: Option<patterns::WolfeSignal>,
    dual_prz: Option<&patterns::DualFibPrzSignal>,
    use_log: bool,
) -> PriceAction {
    let n = closed.len();
    let mut best = (16usize.min(n - 6), 0.0, 0.0, 0.0, 0.0, f64::INFINITY);
    for &len in &[12usize, 16, 20, 26, 34, 44] {
        if len + 8 > n {
            continue;
        }
        let (us, ls, ub, lb, comp) = fit_dual_channel(&closed[n - len..n - 1], use_log);
        let end_x = (len - 1) as f64;
        let width_end = eval_rail(ub, us, end_x, use_log) - eval_rail(lb, ls, end_x, use_log);
        if width_end < 0.8 * atr || width_end > 9.5 * atr {
            continue;
        }
        let score = comp / (len as f64).powf(0.22);
        if score < best.5 {
            best = (len, us, ls, ub, lb, score);
        }
    }
    let (chan_len, up_slope, lo_slope, up_b, lo_b) = if best.5.is_finite() {
        (best.0, best.1, best.2, best.3, best.4)
    } else {
        let len = 16usize.min(n - 6);
        let (us, ls, ub, lb, _) = fit_dual_channel(&closed[n - len..n - 1], use_log);
        (len, us, ls, ub, lb)
    };

    let chan_start = n - chan_len;
    let channel = &closed[chan_start..];
    let pole = &closed[chan_start.saturating_sub(chan_len.max(16))..chan_start];
    let (p_lo, p_hi) = pole.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(l, h), b| {
        (l.min(b.low), h.max(b.high))
    });
    let p_delta = pole.last().zip(pole.first()).map_or(0.0, |(a, b)| a.close - b.close);
    let p_span = (p_hi - p_lo).max(atr);
    let down_pole = p_delta < -2.0 * atr && (-p_delta / p_span) >= 0.40;
    let up_pole = p_delta > 2.0 * atr && (p_delta / p_span) >= 0.40;

    let pole_avg_vol = if pole.is_empty() {
        0.0
    } else {
        pole.iter().map(|b| b.vol).sum::<f64>() / pole.len() as f64
    };
    let chan_avg_vol = if channel.is_empty() {
        0.0
    } else {
        channel.iter().map(|b| b.vol).sum::<f64>() / channel.len() as f64
    };

    let upper_c = eval_rail(up_b, up_slope, (chan_len - 1) as f64, use_log);
    let lower_c = eval_rail(lo_b, lo_slope, (chan_len - 1) as f64, use_log);
    let upper = eval_rail(up_b, up_slope, chan_len as f64, use_log);
    let lower = eval_rail(lo_b, lo_slope, chan_len as f64, use_log);
    let start_w = (eval_rail(up_b, up_slope, 0.0, use_log) - eval_rail(lo_b, lo_slope, 0.0, use_log)).max(atr * 0.5);
    let width = (upper - lower).max(atr * 0.8);
    // Convert log slopes to local price-space slope per bar for dimensionally consistent thresholds.
    let eff_up_slope = if use_log { up_slope * live.close } else { up_slope };
    let eff_lo_slope = if use_log { lo_slope * live.close } else { lo_slope };
    let avg_slope = 0.5 * (eff_up_slope + eff_lo_slope);
    let (rising, falling) = (avg_slope / atr > 0.032, avg_slope / atr < -0.032);
    let rising_wedge = eff_up_slope / atr > 0.015
        && eff_lo_slope / atr > 0.025
        && eff_lo_slope > eff_up_slope * 1.28
        && width < start_w * 0.86;
    let falling_wedge = eff_up_slope / atr < -0.025
        && eff_lo_slope / atr < -0.015
        && eff_up_slope < eff_lo_slope * 1.28
        && width < start_w * 0.86;
    let broadening_up = eff_up_slope / atr > 0.025
        && eff_lo_slope / atr > 0.008
        && eff_up_slope > eff_lo_slope * 1.35
        && width > start_w * 1.25;
    let broadening_dn = eff_lo_slope / atr < -0.025
        && eff_up_slope / atr < -0.008
        && eff_lo_slope < eff_up_slope * 1.35
        && width > start_w * 1.25;

    let pattern = if down_pole && rising {
        if rising_wedge {
            Pattern::RisingWedge
        } else {
            Pattern::BearFlag
        }
    } else if up_pole && falling {
        if falling_wedge {
            Pattern::FallingWedge
        } else {
            Pattern::BullFlag
        }
    } else if rising_wedge {
        Pattern::RisingWedge
    } else if falling_wedge {
        Pattern::FallingWedge
    } else if broadening_up {
        Pattern::BroadeningUp
    } else if broadening_dn {
        Pattern::BroadeningDown
    } else if rising {
        Pattern::Rising
    } else if falling {
        Pattern::Falling
    } else {
        Pattern::Box
    };

    let tail_len = 7usize.min(channel.len());
    let tail = &channel[channel.len() - tail_len..];
    let (pk_i, pk) = tail.iter().enumerate().max_by(|a, b| a.1.high.total_cmp(&b.1.high)).unwrap();
    let (tr_i, tr) = tail.iter().enumerate().min_by(|a, b| a.1.low.total_cmp(&b.1.low)).unwrap();
    let failed_upper = (rising || matches!(pattern, Pattern::Box | Pattern::BroadeningUp | Pattern::RisingWedge))
        && pk_i + 1 < tail_len
        && (eval_rail(up_b, up_slope, (channel.len() - tail_len + pk_i) as f64, use_log) - pk.high) > 0.18 * width
        && live.close < pk.high - 0.32 * width;
    let failed_lower = (falling || matches!(pattern, Pattern::Box | Pattern::BroadeningDown | Pattern::FallingWedge))
        && tr_i + 1 < tail_len
        && (tr.low - eval_rail(lo_b, lo_slope, (channel.len() - tail_len + tr_i) as f64, use_log)) > 0.18 * width
        && live.close > tr.low + 0.32 * width;

    let last_c = closed[n - 1].close;
    let closed_break = if last_c < lower_c - 0.12 * atr {
        Bias::Down
    } else if last_c > upper_c + 0.12 * atr {
        Bias::Up
    } else {
        Bias::Neutral
    };
    let live_break = if closed_break != Bias::Neutral {
        Bias::Neutral
    } else if live.close < lower - 0.10 * atr {
        Bias::Down
    } else if live.close > upper + 0.10 * atr {
        Bias::Up
    } else {
        Bias::Neutral
    };

    let (mut sr_sup, mut sr_res) = (lower, upper);
    let (mut found_sup, mut found_res) = (false, false);
    if avg_vol > 0.0 {
        for b in channel.iter().rev().skip(1) {
            if b.vol >= avg_vol * 1.55 {
                let lo_shelf = b.open.min(b.close);
                let hi_shelf = b.open.max(b.close);
                if !found_sup && lo_shelf < live.close && lo_shelf > lower * 0.985 {
                    sr_sup = sr_sup.max(lo_shelf);
                    found_sup = true;
                }
                if !found_res && hi_shelf > live.close && hi_shelf < upper * 1.015 {
                    sr_res = sr_res.min(hi_shelf);
                    found_res = true;
                }
                if found_sup && found_res {
                    break;
                }
            }
        }
    }

    let pos_in_chan = ((live.close - lower) / width).clamp(0.0, 1.0);
    let wolfe_vote = wolfe.as_ref().map_or(0, |w| match w.state {
        patterns::State::Confirmed => if w.bullish { 24 } else { -24 },
        patterns::State::Touched => if w.bullish { 16 } else { -16 },
        _ => 0,
    });
    // Right-side only: PRZ contributes directional vote ONLY after Confirmed rejection out of the Red Box.
    // Waiting / Touched never pollute Pillar 1 trend direction (Touched is handled as a Pillar 4 chase gate).
    let prz_confirmed_sig = dual_prz.filter(|p| p.state == patterns::State::Confirmed);
    let prz_vote = prz_confirmed_sig.map_or(0, |p| if p.bullish { 22 } else { -22 });

    let vote = match pattern {
        Pattern::BearFlag => -32,
        Pattern::BullFlag => 32,
        Pattern::RisingWedge => -34,
        Pattern::FallingWedge => 34,
        Pattern::BroadeningUp => if pos_in_chan >= 0.72 { -20 } else if pos_in_chan <= 0.25 { 14 } else { -10 },
        Pattern::BroadeningDown => if pos_in_chan <= 0.28 { 20 } else if pos_in_chan >= 0.75 { -14 } else { 10 },
        Pattern::Falling => -18,
        Pattern::Rising => 18,
        Pattern::Box => 0,
    } + (i32::from(up_pole) - i32::from(down_pole)) * 14
        + (i32::from(failed_lower) - i32::from(failed_upper)) * 22
        + wolfe_vote
        + prz_vote
        + match closed_break {
            Bias::Up => 28,
            Bias::Down => -28,
            Bias::Neutral => 0,
        };

    let (pl, bg) = (
        pattern.label(),
        if down_pole { "大跌后" } else if up_pole { "大涨后" } else { "震荡中" },
    );
    let wolfe_note = wolfe.as_ref().filter(|w| matches!(w.state, patterns::State::Touched | patterns::State::Confirmed));
    let (tag, summary) = match (closed_break, live_break, wolfe_note, prz_confirmed_sig, failed_upper, failed_lower) {
        (Bias::Down, _, _, _, _, _) => (format!("{pl}·已跌破"), format!("{bg}已收盘跌破下沿 {}，下跌延续", chart::price(lower_c))),
        (Bias::Up, _, _, _, _, _) => (format!("{pl}·已突破"), format!("{bg}已收盘站上上沿 {}，上涨空间打开", chart::price(upper_c))),
        (_, Bias::Down, _, _, _, _) => ("刚破下沿·待收盘".into(), format!("{bg}盘中刚跌破 {}，等收盘确认防假跌", chart::price(lower))),
        (_, Bias::Up, _, _, _, _) => ("刚破上沿·待收盘".into(), format!("{bg}盘中刚冲破 {}，等收盘确认防假涨", chart::price(upper))),
        (_, _, Some(w), _, _, _) if !w.bullish => (
            "沃尔夫浪·看空".into(),
            format!("5点上升通道触顶回落，1-4 目标(EPA) {} · 破 {} 加速", chart::price(w.epa_target), chart::price(w.trigger)),
        ),
        (_, _, Some(w), _, _, _) if w.bullish => (
            "沃尔夫浪·看多".into(),
            format!("5点下降通道探底拉回，1-4 目标(EPA) {} · 站上 {} 加速", chart::price(w.epa_target), chart::price(w.trigger)),
        ),
        (_, _, _, Some(p), _, _) if !p.bullish => (
            "双菲波PRZ·受阻确认".into(),
            format!(
                "撞击红框({:.1}%×{:.1}%)后回落确认，回踩蓝100% {} → {}",
                p.primary.blue_ratio * 100.0,
                p.primary.white_ratio * 100.0,
                chart::price(p.target_t1),
                chart::price(p.target_t2)
            ),
        ),
        (_, _, _, Some(p), _, _) if p.bullish => (
            "双菲波PRZ·探底确认".into(),
            format!(
                "回踩红框({:.1}%×{:.1}%)后拉回确认，反抽蓝100% {} → {}",
                p.primary.blue_ratio * 100.0,
                p.primary.white_ratio * 100.0,
                chart::price(p.target_t1),
                chart::price(p.target_t2)
            ),
        ),
        (_, _, _, _, true, _) => ("冲高乏力".into(), format!("{bg}还没摸到上沿就拐头，可能回踩 {}", chart::price(lower))),
        (_, _, _, _, _, true) => ("跌不动了".into(), format!("{bg}还没摸到下沿就止跌，有望反抽 {}", chart::price(upper))),
        _ => (pl.into(), format!("{bg}处于{pl}，区间 {}–{}", chart::price(lower), chart::price(upper))),
    };

    PriceAction {
        dim: Dimension {
            bias: to_bias(vote, 18),
            caution: live_break != Bias::Neutral,
            tag,
            summary,
            detail: format!(
                "近 {chan_len} 根{pl} {}–{} · 支撑 {} / 阻力 {}",
                chart::price(lower),
                chart::price(upper),
                chart::price(sr_sup),
                chart::price(sr_res)
            ),
        },
        pattern,
        use_log,
        chan_start,
        up_b,
        up_slope,
        lo_b,
        lo_slope,
        upper,
        lower,
        sr_sup,
        sr_res,
        pole_span: p_span,
        pole_avg_vol,
        chan_avg_vol,
        failed_upper,
        failed_lower,
        closed_break,
        live_break,
        atr,
        wolfe,
    }
}

/// Zero-allocation Weis Wave volume divergence detector: compares cumulative volume
/// of consecutive same-direction swing waves (e.g. Wave 3 vs Wave 5) to detect exhaustion.
fn weis_wave_divergence(slice: &[Bar], atr: f64) -> (bool, bool) {
    if slice.len() < 12 || atr <= 0.0 {
        return (false, false);
    }
    let mut dir = 0i8;
    let mut wave_vol = 0.0;
    let mut wave_hi = f64::NEG_INFINITY;
    let mut wave_lo = f64::INFINITY;
    let mut prev_up: Option<(f64, f64)> = None;
    let mut last_up: Option<(f64, f64)> = None;
    let mut prev_dn: Option<(f64, f64)> = None;
    let mut last_dn: Option<(f64, f64)> = None;

    for b in slice {
        let step = if b.close > b.open {
            1i8
        } else if b.close < b.open {
            -1i8
        } else {
            dir
        };
        if step == 0 {
            continue;
        }
        if dir != 0 && step != dir {
            if dir > 0 {
                prev_up = last_up;
                last_up = Some((wave_hi, wave_vol));
            } else {
                prev_dn = last_dn;
                last_dn = Some((wave_lo, wave_vol));
            }
            wave_vol = 0.0;
            wave_hi = f64::NEG_INFINITY;
            wave_lo = f64::INFINITY;
        }
        dir = step;
        wave_vol += b.vol;
        wave_hi = wave_hi.max(b.high);
        wave_lo = wave_lo.min(b.low);
    }
    if dir > 0 && wave_vol > 0.0 {
        prev_up = last_up;
        last_up = Some((wave_hi, wave_vol));
    } else if dir < 0 && wave_vol > 0.0 {
        prev_dn = last_dn;
        last_dn = Some((wave_lo, wave_vol));
    }

    let bear_div = prev_up.zip(last_up).is_some_and(|((p1, v1), (p2, v2))| {
        p2 > p1 + 0.25 * atr && v1 > 0.0 && v2 < v1 * 0.72
    });
    let bull_div = prev_dn.zip(last_dn).is_some_and(|((p1, v1), (p2, v2))| {
        p2 < p1 - 0.25 * atr && v1 > 0.0 && v2 < v1 * 0.72
    });
    (bear_div, bull_div)
}

fn eval_wyckoff_vsa(
    closed: &[Bar],
    wy: &wyckoff::Reading,
    pa: &PriceAction,
    avg_vol: f64,
    has_vol: bool,
) -> Dimension {
    let (mut has_sc, mut has_bc) = (false, false);
    if has_vol {
        for b in &closed[closed.len().saturating_sub(45)..] {
            if b.vol >= avg_vol * 2.1 {
                let span = (b.high - b.low).max(1e-9);
                has_sc |= b.close < b.open && (b.open.min(b.close) - b.low) / span >= 0.32;
                has_bc |= b.close > b.open && (b.high - b.open.max(b.close)) / span >= 0.32;
            }
        }
    }
    let (mut up_v, mut up_c, mut dn_v, mut dn_c) = (0.0, 0usize, 0.0, 0usize);
    for b in &closed[closed.len().saturating_sub(12)..] {
        if b.close > b.open {
            up_v += b.vol;
            up_c += 1;
        } else if b.close < b.open {
            dn_v += b.vol;
            dn_c += 1;
        }
    }
    let up_avg = if up_c > 0 { up_v / up_c as f64 } else { 0.0 };
    let dn_avg = if dn_c > 0 { dn_v / dn_c as f64 } else { 0.0 };

    let (weis_bear, weis_bull) = if has_vol {
        weis_wave_divergence(&closed[closed.len().saturating_sub(36)..], pa.atr)
    } else {
        (false, false)
    };
    let pole_shrink = has_vol && pa.pole_avg_vol > 0.0 && pa.chan_avg_vol < pa.pole_avg_vol * 0.68;

    // Symmetric Wyckoff Effort-vs-Result + No Demand (weak bear-flag/rising-wedge rally) / No Supply.
    let bear_channel = matches!(pa.pattern, Pattern::BearFlag | Pattern::RisingWedge);
    let bull_channel = matches!(pa.pattern, Pattern::BullFlag | Pattern::FallingWedge);
    let no_demand = has_vol && bear_channel && ((up_c >= 3 && up_avg < avg_vol * 0.65) || pole_shrink);
    let no_supply = has_vol && bull_channel && ((dn_c >= 3 && dn_avg < avg_vol * 0.65) || pole_shrink);
    let bear_vsa = has_vol
        && ((dn_c >= 2
            && (((dn_avg > avg_vol * 1.05 || up_avg < avg_vol * 0.85) && dn_avg > up_avg * 1.20)
                || (pa.failed_upper && dn_avg >= up_avg)))
            || no_demand);
    let bull_vsa = has_vol
        && ((up_c >= 2
            && (((up_avg > avg_vol * 1.05 || dn_avg < avg_vol * 0.85) && up_avg > dn_avg * 1.20)
                || (pa.failed_lower && up_avg >= dn_avg)))
            || no_supply);

    let wy_sign = match wy.bias {
        Bias::Up => 1,
        Bias::Down => -1,
        Bias::Neutral => 0,
    };
    let mut vote = wy_sign * (26 + i32::from(wy.breakout) * 16)
        + (i32::from(bull_vsa) - i32::from(bear_vsa)) * 24
        + (i32::from(weis_bull) - i32::from(weis_bear)) * 16;
    if pa.failed_upper && matches!(pa.pattern, Pattern::BearFlag | Pattern::RisingWedge | Pattern::Rising) {
        vote -= 12;
    }
    if pa.failed_lower && matches!(pa.pattern, Pattern::BullFlag | Pattern::FallingWedge | Pattern::Falling) {
        vote += 12;
    }

    let tag = match (wy.event_tag, bear_vsa, bull_vsa, weis_bear, weis_bull) {
        (_, true, _, _, _) if no_demand => "反弹没量·偏弱".into(),
        (_, _, true, _, _) if no_supply => "回调缩量·健康".into(),
        (_, _, _, true, false) => "威斯波顶背离".into(),
        (_, _, _, false, true) => "威斯波底背离".into(),
        (_, true, _, _, _) => "涨缩跌放·抛压重".into(),
        (_, _, true, _, _) => "放量上涨·买盘强".into(),
        _ if has_sc => "恐慌放量·注意止跌".into(),
        _ if has_bc => "高位放量·警惕滞涨".into(),
        (t, _, _, _, _) if !t.is_empty() => format!("量价信号 {t}"),
        _ => wy.phase.into(),
    };
    let summary = if no_demand {
        format!("反弹成交量只有平时 {:.0}%，缺乏资金追买", 100.0 * up_avg.min(pa.chan_avg_vol) / avg_vol.max(1e-9))
    } else if no_supply {
        format!("回调成交量缩至平时 {:.0}%，筹码稳固抛压轻", 100.0 * dn_avg.min(pa.chan_avg_vol) / avg_vol.max(1e-9))
    } else if weis_bear && !weis_bull {
        "创波段新高但累计推升量能萎缩（威斯波顶背离），警惕上冲回落".into()
    } else if weis_bull && !weis_bear {
        "创波段新低但累计砸盘量能萎缩（威斯波底背离），抛压正在衰竭".into()
    } else if bear_vsa {
        format!("上涨没量、下跌放量（卖量是买量 {:.1} 倍），卖方占优", dn_avg / up_avg.max(1e-9))
    } else if bull_vsa {
        format!("上涨放量、回调缩量（买量是卖量 {:.1} 倍），资金承接强", up_avg / dn_avg.max(1e-9))
    } else if !has_vol {
        "缺少成交量数据，暂以价格结构为主观察".into()
    } else {
        format!("{} · {}", wy.phase, wy.evidence)
    };
    let vol_s = wy.volume_ratio.filter(|v| v.is_finite()).map_or_else(|| "量能 —".into(), |r| format!("当前量能 {r:.1} 倍均量"));
    let climax = if has_sc { " · 出现恐慌大成交" } else if has_bc { " · 出现高位大成交" } else { "" };

    Dimension {
        bias: to_bias(vote, 16),
        caution: false,
        tag,
        summary,
        detail: format!("{} · {vol_s}{climax}", wy.phase),
    }
}

fn eval_liquidity(
    closed: &[Bar],
    live: Bar,
    pa: &PriceAction,
    avg_vol: f64,
) -> (Dimension, Option<f64>, Option<f64>, Bias, bool) {
    const BINS: usize = 16;
    let slice = &closed[closed.len().saturating_sub(72)..];
    let (min_p, max_p) = slice.iter().fold((live.low, live.high), |(l, h), b| (l.min(b.low), h.max(b.high)));
    let width = (max_p - min_p) / BINS as f64;
    if !width.is_finite() || width <= 1e-12 {
        return (
            Dimension {
                bias: Bias::Neutral,
                caution: false,
                tag: "估算稀疏".into(),
                summary: "价格波幅过窄，暂未形成显著估算流动性池".into(),
                detail: "基于 K 线量价估算 · 等待波动放大".into(),
            },
            None,
            None,
            Bias::Neutral,
            false,
        );
    }

    let (mut weights, mut hi_hits, mut lo_hits) = ([0.0_f64; BINS], [0u8; BINS], [0u8; BINS]);
    let to_bin = |p: f64| (((p - min_p) / width).max(0.0) as usize).min(BINS - 1);
    for (i, b) in slice.iter().enumerate() {
        let vn = if avg_vol > 0.0 { (b.vol / avg_vol).clamp(0.2, 4.0) } else { 1.0 };
        let (b0, b1) = (to_bin(b.low), to_bin(b.high));
        let share = vn / (b1 - b0 + 1) as f64;
        for w in &mut weights[b0..=b1] {
            *w += share;
        }
        if i >= 2 && i + 2 < slice.len() {
            if slice[i - 2..i].iter().all(|x| x.high <= b.high) && slice[i + 1..=i + 2].iter().all(|x| x.high <= b.high) {
                let bin = to_bin(b.high);
                hi_hits[bin] = hi_hits[bin].saturating_add(1);
                weights[bin] += if hi_hits[bin] >= 2 { 2.6 } else { 1.4 } * vn.sqrt();
            }
            if slice[i - 2..i].iter().all(|x| x.low >= b.low) && slice[i + 1..=i + 2].iter().all(|x| x.low >= b.low) {
                let bin = to_bin(b.low);
                lo_hits[bin] = lo_hits[bin].saturating_add(1);
                weights[bin] += if lo_hits[bin] >= 2 { 2.6 } else { 1.4 } * vn.sqrt();
            }
        }
    }

    let price = live.close;
    let (mut up_best, mut lo_best) = ((0.0_f64, 0.0_f64), (0.0_f64, 0.0_f64));
    for (i, &w) in weights.iter().enumerate() {
        let (lo, hi) = (min_p + i as f64 * width, min_p + (i + 1) as f64 * width);
        if lo > price + 0.15 * pa.atr && w > up_best.0 {
            up_best = (w, 0.5 * (lo + hi));
        }
        if hi < price - 0.15 * pa.atr && w > lo_best.0 {
            lo_best = (w, 0.5 * (lo + hi));
        }
    }
    let (upper_pool, lower_pool) = ((up_best.0 > 0.0).then_some(up_best.1), (lo_best.0 > 0.0).then_some(lo_best.1));

    let (mut bear_sweep, mut bull_sweep) = (None, None);
    let mut sweep_113 = false;
    let split = slice.len().saturating_sub(7);
    if split >= 10 {
        let prior = &slice[split.saturating_sub(24)..split];
        let recent = &slice[split..];
        let shelf_hi = prior.iter().map(|b| b.high).fold(f64::NEG_INFINITY, f64::max);
        let shelf_lo = prior.iter().map(|b| b.low).fold(f64::INFINITY, f64::min);
        let shelf_span = (shelf_hi - shelf_lo).max(pa.atr);
        let rec_hi = recent.iter().map(|b| b.high).fold(live.high, f64::max);
        let rec_lo = recent.iter().map(|b| b.low).fold(live.low, f64::min);
        if rec_hi > shelf_hi + 0.15 * pa.atr && price < shelf_hi - 0.10 * pa.atr && (rec_hi - price) >= 0.65 * pa.atr {
            bear_sweep = Some(shelf_hi);
            let ext = (rec_hi - shelf_lo) / shelf_span;
            if (1.08..=1.28).contains(&ext) {
                sweep_113 = true;
            }
        }
        if rec_lo < shelf_lo - 0.15 * pa.atr && price > shelf_lo + 0.10 * pa.atr && (price - rec_lo) >= 0.65 * pa.atr {
            bull_sweep = Some(shelf_lo);
            let ext = (shelf_hi - rec_lo) / shelf_span;
            if (1.08..=1.28).contains(&ext) {
                sweep_113 = true;
            }
        }
    }
    // Dynamic sloped-rail sweep (e.g. Wolfe Wave Point 5 / UTAD above rising 1-3 rail, or Spring below falling rail).
    if bear_sweep.is_none() || bull_sweep.is_none() {
        let check_from = closed.len().saturating_sub(6).max(pa.chan_start);
        for (idx, b) in closed.iter().enumerate().skip(check_from) {
            let rel = (idx - pa.chan_start) as f64;
            let rail_hi = pa.eval_upper(rel);
            let rail_lo = pa.eval_lower(rel);
            if bear_sweep.is_none()
                && b.high > rail_hi + 0.08 * pa.atr
                && price < pa.upper - 0.15 * pa.atr
                && (b.high - price) >= 0.60 * pa.atr
            {
                bear_sweep = Some(rail_hi);
            }
            if bull_sweep.is_none()
                && b.low < rail_lo - 0.08 * pa.atr
                && price > pa.lower + 0.15 * pa.atr
                && (price - b.low) >= 0.60 * pa.atr
            {
                bull_sweep = Some(rail_lo);
            }
        }
    }

    let flow = &slice[slice.len().saturating_sub(8)..];
    let exact = flow.iter().all(|b| b.vol == 0.0 || b.taker_buy.is_some());
    let (mut buy_f, mut sell_f) = (0.0, 0.0);
    for b in flow {
        let v = if b.has_vol { b.vol } else { 1.0 };
        let buy = if exact {
            b.taker_buy.unwrap_or(0.0)
        } else {
            v * ((b.close - b.low) / (b.high - b.low).max(1e-9)).clamp(0.0, 1.0)
        };
        buy_f += buy;
        sell_f += (v - buy).max(0.0);
    }
    let buy_pct = 100.0 * buy_f / (buy_f + sell_f).max(1e-9);

    let mut vote = (i32::from(bull_sweep.is_some()) - i32::from(bear_sweep.is_some())) * 34
        + if buy_pct >= 56.0 { 16 } else if buy_pct <= 44.0 { -16 } else { 0 };
    if bear_sweep.is_none() && bull_sweep.is_none() {
        vote += if up_best.0 > lo_best.0 * 1.25 { 10 } else if lo_best.0 > up_best.0 * 1.25 { -10 } else { 0 };
    }
    let (up_s, lo_s) = (
        upper_pool.map_or_else(|| "—".into(), chart::price),
        lower_pool.map_or_else(|| "—".into(), chart::price),
    );
    let (tag, summary) = if let Some(s) = bear_sweep {
        if sweep_113 {
            ("1.13假突破·猎杀止损", format!("刺破 {} 至 1.13 延伸位后跌回，警惕真跌破", chart::price(s)))
        } else {
            ("冲高回落·买力竭", format!("冲过 {} 后迅速回落，上方套牢抛压重", chart::price(s)))
        }
    } else if let Some(s) = bull_sweep {
        if sweep_113 {
            ("1.13假跌破·扫损拉回", format!("击穿 {} 至 1.13 延伸位后收回，下方吸筹明显", chart::price(s)))
        } else {
            ("探底拉回·买盘强", format!("跌破 {} 后快速收回，下方抄底接盘明显", chart::price(s)))
        }
    } else {
        let t = if buy_pct <= 44.0 { "卖盘更主动" } else if buy_pct >= 56.0 { "买盘更主动" } else { "买卖力量均衡" };
        (t, format!("主动买盘约 {buy_pct:.0}% · 密集区 下 {lo_s} / 上 {up_s}"))
    };
    let sweep_dir = if bear_sweep.is_some() {
        Bias::Down
    } else if bull_sweep.is_some() {
        Bias::Up
    } else {
        Bias::Neutral
    };

    (
        Dimension {
            bias: to_bias(vote, 16),
            caution: false,
            tag: tag.into(),
            summary,
            detail: format!("{} {buy_pct:.0}% · 筹码密集 下 {lo_s} / 上 {up_s}", if exact { "主动买量" } else { "估算买盘" }),
        },
        upper_pool,
        lower_pool,
        sweep_dir,
        sweep_113,
    )
}

#[allow(clippy::too_many_arguments)]
fn eval_execution(
    closed: &[Bar],
    live: Bar,
    pa: &PriceAction,
    up_pool: Option<f64>,
    lo_pool: Option<f64>,
    consensus: Bias,
    period: &str,
    sweep_dir: Bias,
    sweep_113: bool,
    dual_prz: Option<&patterns::DualFibPrzSignal>,
    fvgs: &[patterns::FvgZone],
    cal: Option<crate::calibration::CalibrationProfile>,
    direction: TradeDirection,
) -> (Dimension, ExecutionPlan) {
    let sl_mult = cal.map_or(1.0, |c| c.sl_buffer_mult);
    let t1_mult = cal.map_or(1.0, |c| c.t1_mult);
    let (price, atr) = (live.close, pa.atr);
    let recent = &closed[closed.len().saturating_sub(14)..];
    let recent_hi = recent.iter().map(|b| b.high).fold(live.high, f64::max);
    let recent_lo = recent.iter().map(|b| b.low).fold(live.low, f64::min);
    let (chan_sup, chan_res) = (pa.lower.min(pa.sr_sup), pa.upper.max(pa.sr_res));
    let span = (chan_res - chan_sup).max(atr);
    let pos = ((price - chan_sup) / span).clamp(0.0, 1.0);
    let horizon = StrategyHorizon::from_label(period);
    let (probe_pct, add_pct, max_pct) = horizon.spot_sizing();
    let (swing_bars, base_sl_atr, t1_min_atr, t2_step_atr) = match horizon {
        StrategyHorizon::ShortTerm => (28usize, 0.28_f64, 1.2_f64, 1.4_f64),
        StrategyHorizon::Swing4H => (48usize, 0.40_f64, 1.6_f64, 1.8_f64),
        StrategyHorizon::MidLongDaily => (96usize, 0.60_f64, 2.2_f64, 2.4_f64),
        StrategyHorizon::LongTermMacro => (160usize, 0.80_f64, 2.8_f64, 3.2_f64),
    };
    let sl_atr = base_sl_atr * sl_mult;
    let use_log_fib = horizon.is_long_term() || pa.use_log;
    let log_ret_down = |lo: f64, hi: f64, r: f64| -> f64 {
        if use_log_fib && lo > 0.0 && hi > lo {
            (hi.ln() - r * (hi.ln() - lo.ln())).exp()
        } else {
            hi - r * (hi - lo)
        }
    };
    let log_ext_up = |lo: f64, hi: f64, e: f64| -> f64 {
        if use_log_fib && lo > 0.0 && hi > lo {
            (lo.ln() + e * (hi.ln() - lo.ln())).exp()
        } else {
            lo + e * (hi - lo)
        }
    };
    let macro_swing = &closed[closed.len().saturating_sub(swing_bars)..];
    let macro_hi = macro_swing.iter().map(|b| b.high).fold(live.high, f64::max);
    let macro_lo = macro_swing
        .iter()
        .map(|b| b.low)
        .fold(live.low, f64::min)
        .max(1e-9);
    let macro_span = (macro_hi - macro_lo).max(atr * 1.8);

    let default_sizing = PositionSizing {
        probe_pct,
        add_pct,
        max_pct,
        add_trigger: None,
    };

    if consensus == Bias::Neutral {
        // Even in consolidation/neutral ranges, spot investors need an exact box-accumulation plan!
        let (box_lo, box_hi) = if horizon.is_long_term() {
            let lo = chan_sup.min(macro_lo + 0.12 * macro_span).max(1e-9);
            let hi = chan_res.max(macro_hi - 0.12 * macro_span);
            (lo, hi.max(lo + atr * 1.8))
        } else {
            (chan_sup.max(1e-9), chan_res.max(chan_sup + atr * 1.4))
        };
        let box_span = (box_hi - box_lo).max(atr * 1.5);
        let bull_fvg_ce = fvgs
            .iter()
            .filter(|z| z.bullish)
            .map(|z| 0.5 * (z.bottom + z.top))
            .filter(|&ce| ce >= box_lo * 0.98 && ce < price - 0.15 * atr)
            .min_by(|a, b| (*a - price).abs().total_cmp(&(*b - price).abs()));
        let (raw_ambush, ambush_basis) = if let Some(ce) = bull_fvg_ce {
            (ce, "箱底FVG中轴低吸".to_owned())
        } else {
            let base = (box_lo + 0.08 * box_span).min(price * 0.995);
            (
                base.max(box_lo),
                if horizon.is_long_term() {
                    "大箱体下沿定投低吸".to_owned()
                } else {
                    "箱体下沿低吸".to_owned()
                },
            )
        };
        let floor_ratio = if horizon.is_long_term() { 0.80 } else { 0.90 };
        let stop_loss = (box_lo - (sl_atr + 0.30) * atr)
            .min(raw_ambush - 0.45 * atr)
            .max(raw_ambush * floor_ratio)
            .max(1e-9);
        let defense_add = (box_lo - 0.20 * atr).clamp(
            stop_loss + (raw_ambush - stop_loss) * 0.25,
            stop_loss + (raw_ambush - stop_loss) * 0.72,
        );
        let confirm_entry = (box_hi + 0.15 * atr).max(price * 1.005);
        let take_profit_1 = box_hi.max(raw_ambush + t1_min_atr * atr);
        let take_profit_2 = log_ext_up(box_lo, box_hi, if horizon == StrategyHorizon::LongTermMacro { 1.618 } else { 1.382 })
            .max(take_profit_1 + t2_step_atr * atr);
        let risk = (raw_ambush - stop_loss).max(atr * 0.4);
        let ambush_rr = ((take_profit_1 - raw_ambush).max(0.0) / risk).clamp(0.0, 9.9);
        let confirm_risk = (confirm_entry - box_lo).max(atr * 0.6);
        let confirm_rr = ((take_profit_2 - confirm_entry).max(0.0) / confirm_risk).clamp(0.0, 9.9);
        let strategy_note = format!(
            "{period} {}（{}）：箱体震荡适合低吸高抛，下沿分批买 {:.0}%+{:.0}%，箱顶先兑现，放量突破 {} 再右侧追强",
            horizon.label(),
            horizon.holding_span(),
            probe_pct,
            add_pct,
            chart::price(confirm_entry),
        );
        let neutral_plan = if direction.is_short() {
            // ShortRange: short near box ceiling / Bearish FVG CE, stop above ceiling, target box floor & breakdown.
            let bear_fvg_ce = fvgs
                .iter()
                .filter(|z| !z.bullish)
                .map(|z| 0.5 * (z.bottom + z.top))
                .filter(|&ce| ce <= box_hi * 1.02 && ce > price + 0.15 * atr)
                .min_by(|a, b| (*a - price).abs().total_cmp(&(*b - price).abs()));
            let (raw_ambush, ambush_basis) = if let Some(ce) = bear_fvg_ce {
                (ce, "箱顶FVG中轴挂空".to_owned())
            } else {
                let top_entry = (box_hi - 0.08 * box_span).max(price * 1.005);
                (
                    top_entry.min(box_hi),
                    if horizon.is_long_term() {
                        "大箱体上沿遇阻挂空".to_owned()
                    } else {
                        "箱体上沿遇阻挂空".to_owned()
                    },
                )
            };
            let cap_ratio = if horizon.is_long_term() { 1.25 } else { 1.12 };
            let stop_loss = (box_hi + (sl_atr + 0.30) * atr)
                .max(raw_ambush + 0.45 * atr)
                .min(raw_ambush * cap_ratio);
            let defense_add = (box_hi + 0.20 * atr).clamp(
                raw_ambush + (stop_loss - raw_ambush) * 0.28,
                raw_ambush + (stop_loss - raw_ambush) * 0.75,
            );
            let confirm_entry = (box_lo - 0.15 * atr).min(price * 0.995).max(1e-9);
            let take_profit_1 = box_lo
                .min(raw_ambush - t1_min_atr * atr)
                .max(raw_ambush * 0.45)
                .max(1e-9);
            let take_profit_2 = (take_profit_1 - t2_step_atr * atr)
                .min(box_lo - 0.50 * box_span)
                .max(take_profit_1 * 0.55)
                .max(1e-9);
            let risk = (stop_loss - raw_ambush).max(atr * 0.4);
            let ambush_rr = ((raw_ambush - take_profit_1).max(0.0) / risk).clamp(0.0, 9.9);
            let confirm_risk = (box_hi - confirm_entry).max(atr * 0.6);
            let confirm_rr = ((confirm_entry - take_profit_2).max(0.0) / confirm_risk).clamp(0.0, 9.9);
            let strategy_note = format!(
                "{period} {}（{}·做空）：箱体震荡适合上沿遇阻分批挂空 {:.0}%+{:.0}%，箱底先止盈，放量跌破 {} 右侧追空",
                horizon.label(),
                horizon.holding_span(),
                probe_pct,
                add_pct,
                chart::price(confirm_entry),
            );
            Some(TradePlan {
                period: period.to_owned(),
                horizon,
                mode: SpotMode::ShortRange,
                probe_pct,
                add_pct,
                max_pct,
                ambush_entry: raw_ambush,
                ambush_basis,
                confirm_entry,
                confirm_basis: "放量破箱右侧追空".to_owned(),
                defense_add,
                defense_basis: "箱顶插针扫损加空".to_owned(),
                stop_loss,
                take_profit_1,
                take_profit_2,
                ambush_rr,
                confirm_rr,
                strategy_note,
            })
        } else {
            Some(TradePlan {
                period: period.to_owned(),
                horizon,
                mode: SpotMode::RangeAccumulate,
                probe_pct,
                add_pct,
                max_pct,
                ambush_entry: raw_ambush,
                ambush_basis,
                confirm_entry,
                confirm_basis: "放量破箱右侧追强".to_owned(),
                defense_add,
                defense_basis: if horizon.is_long_term() {
                    "插针黄金坑加仓".to_owned()
                } else {
                    "下沿插针补仓".to_owned()
                },
                stop_loss,
                take_profit_1,
                take_profit_2,
                ambush_rr,
                confirm_rr,
                strategy_note,
            })
        };
        let (scen_a, scen_b, plan_inv, plan_trig, plan_t1, plan_t2, plan_rr, plan_add) =
            if let Some(ref np) = neutral_plan {
                if direction.is_short() {
                    (
                        format!(
                            "{period} 反抽 {} 遇阻分批挂空；收盘放量跌破 {} 右侧追空下看 {}",
                            chart::price(np.ambush_entry),
                            chart::price(box_lo),
                            chart::price(np.take_profit_2)
                        ),
                        format!(
                            "{period} 放量站上 {} 破顶止损，停止做空转为观望",
                            chart::price(np.stop_loss)
                        ),
                        np.stop_loss,
                        np.confirm_entry,
                        np.take_profit_1,
                        np.take_profit_2,
                        np.ambush_rr,
                        np.defense_add,
                    )
                } else {
                    (
                        format!(
                            "{period} 收盘放量站上 {} → 转强看涨，上看 {}",
                            chart::price(box_hi),
                            chart::price(take_profit_2)
                        ),
                        format!(
                            "{period} 回踩 {} 附近分批低吸；有效跌破 {} 则暂停加仓防守",
                            chart::price(raw_ambush),
                            chart::price(stop_loss)
                        ),
                        stop_loss,
                        confirm_entry,
                        take_profit_1,
                        take_profit_2,
                        ambush_rr,
                        defense_add,
                    )
                }
            } else {
                (
                    String::new(),
                    String::new(),
                    stop_loss,
                    confirm_entry,
                    take_profit_1,
                    take_profit_2,
                    ambush_rr,
                    defense_add,
                )
            };
        return (
            Dimension {
                bias: Bias::Neutral,
                caution: false,
                tag: if direction.is_short() {
                    "震荡箱体·箱顶做空".into()
                } else {
                    "震荡箱体·低吸高抛".into()
                },
                summary: if direction.is_short() {
                    format!(
                        "{period} 震荡区间 {}–{}，做空视角等上沿受阻分批挂空、箱底止盈或等破位",
                        chart::price(box_lo),
                        chart::price(box_hi)
                    )
                } else {
                    format!(
                        "{period} 震荡区间 {}–{}，做多视角在下沿附近分批低吸、上沿高抛或等突破",
                        chart::price(box_lo),
                        chart::price(box_hi)
                    )
                },
                detail: format!("当前在区间 {:.0}% 位置 · {}（{}）", pos * 100.0, horizon.label(), horizon.holding_span()),
            },
            ExecutionPlan {
                scenario_a_label: if direction.is_short() { "做空怎么做".into() } else { "向上怎么看".into() },
                scenario_a_text: scen_a,
                scenario_b_label: if direction.is_short() { "走反止损".into() } else { "向下怎么看".into() },
                scenario_b_text: scen_b,
                support: Some(box_lo),
                resistance: Some(box_hi.max(box_lo * 1.001)),
                invalidation: Some(plan_inv),
                trigger: Some(plan_trig),
                target_1: Some(plan_t1),
                target_2: Some(plan_t2),
                range_position: Some(pos),
                rr_ratio: Some(plan_rr),
                chase_warning: false,
                live_break_pending: false,
                resweep_warning: false,
                sizing: PositionSizing {
                    add_trigger: Some(plan_add),
                    ..default_sizing
                },
                trade_plan: neutral_plan,
            },
        );
    }

    let bear = consensus == Bias::Down;
    let sign = if bear { -1.0 } else { 1.0 };
    let boundary = if bear { pa.lower } else { pa.upper };
    let confirmed = pa.closed_break == consensus;
    let live_pending = !confirmed && pa.live_break == consensus;
    // Layer A (Non-voting Gate): price just entered an opposing PRZ Red Box (Touched) -> block chasing!
    let prz_gate = dual_prz.filter(|p| p.state == patterns::State::Touched && p.bullish == bear);
    // Layer B (Right-side Confirmed): price rejected out of PRZ in consensus direction -> calibrate targets & stop!
    let prz_confirmed = dual_prz.filter(|p| p.state == patterns::State::Confirmed && p.bullish != bear);
    let chase_warning = prz_gate.is_some()
        || ((if bear { pos <= 0.24 } else { pos >= 0.76 }) && !confirmed && !live_pending);

    // Swing Fibonacci 0.382 / 0.618 targets & secondary stop-hunt (1.272) reference
    let swing = &closed[closed.len().saturating_sub(28)..];
    let sw_hi = swing.iter().map(|b| b.high).fold(live.high, f64::max);
    let sw_lo = swing.iter().map(|b| b.low).fold(live.low, f64::min);
    let sw_span = (sw_hi - sw_lo).max(atr * 1.5);
    let fib_382 = if bear { sw_hi - sw_span * 0.382 } else { sw_lo + sw_span * 0.382 };
    let fib_618 = if bear { sw_hi - sw_span * 0.618 } else { sw_lo + sw_span * 0.618 };
    let chan_mid = 0.5 * (pa.upper + pa.lower);

    let trigger = (boundary + sign * 0.15 * atr).max(0.0);
    let prz_t1 = prz_confirmed
        .map(|p| p.target_t1)
        .filter(|&v| (v - price) * sign > 0.25 * atr);
    let prz_t2 = prz_confirmed
        .map(|p| p.target_t2)
        .filter(|&v| (v - price) * sign > 0.5 * atr);
    let wolfe_target = pa
        .wolfe
        .as_ref()
        .filter(|w| w.bullish != bear && matches!(w.state, patterns::State::Touched | patterns::State::Confirmed))
        .map(|w| w.epa_target)
        .filter(|&v| (v - trigger) * sign > 0.0);
    let measured_move = matches!(
        pa.pattern,
        Pattern::BearFlag | Pattern::BullFlag | Pattern::RisingWedge | Pattern::FallingWedge
    )
    .then(|| (boundary + sign * (pa.pole_span * 0.65).clamp(1.2 * atr, 6.0 * atr)).max(boundary * 0.45));
    let fib_t1 = ((fib_382 - trigger) * sign > 0.25 * atr && (fib_382 - price) * sign >= 0.85 * atr).then_some(fib_382);
    let fib_t2 = ((fib_618 - trigger) * sign > 0.60 * atr && (fib_618 - price) * sign >= 1.20 * atr).then_some(fib_618);
    let raw_target_1 = prz_t1
        .or(wolfe_target)
        .or(fib_t1)
        .or_else(|| {
            if bear { lo_pool } else { up_pool }
                .filter(|&v| (v - trigger) * sign > 0.0 && (v - price) * sign >= 1.0 * atr)
        })
        .or(measured_move)
        .unwrap_or((trigger + sign * 1.4 * atr).max(trigger * 0.8));
    let target_1 = if (t1_mult - 1.0).abs() > 1e-4 {
        let dist = ((raw_target_1 - price) * sign).max(0.4 * atr) * t1_mult;
        (price + sign * dist).max(price * 0.35)
    } else {
        raw_target_1
    };
    let target_2 = prz_t2
        .filter(|&t| (t - target_1) * sign > 0.25 * atr)
        .or_else(|| fib_t2.filter(|&f| (f - target_1) * sign > 0.35 * atr))
        .or_else(|| measured_move.filter(|&m| (m - target_1) * sign > 0.35 * atr))
        .unwrap_or((target_1 + sign * 1.5 * atr).max(target_1 * 0.75));
    let base_invalidation = if bear {
        recent_hi.max(pa.sr_res) + 0.25 * sl_mult * atr
    } else {
        (recent_lo.min(pa.sr_sup) - 0.25 * sl_mult * atr).max(0.0)
    };
    let invalidation = prz_confirmed
        .map(|p| p.invalidation)
        .filter(|&inv| (inv - price) * (-sign) > 0.2 * atr)
        .unwrap_or(base_invalidation);
    let reclaim = (boundary - sign * 0.35 * span).clamp(chan_sup, chan_res);
    let rr = (((target_1 - price) * sign).max(0.0) / ((invalidation - price) * (-sign)).max(atr * 0.5)).clamp(0.0, 9.9);

    // Scenario B: detect sideways stall near 0.382 after a sweep/1.13 fakeout (classic pre-resweep box).
    let stall_tail = &closed[closed.len().saturating_sub(6)..];
    let stall_hi = stall_tail.iter().map(|b| b.high).fold(f64::NEG_INFINITY, f64::max);
    let stall_lo = stall_tail.iter().map(|b| b.low).fold(f64::INFINITY, f64::min);
    let tight_sideways = stall_tail.len() >= 5 && (stall_hi - stall_lo) <= 2.4 * atr;
    let near_382 = (price - fib_382).abs() <= 0.85 * atr;
    let had_sweep = sweep_dir == consensus || (bear && pa.failed_upper) || (!bear && pa.failed_lower);
    let resweep_warning = !confirmed && (sweep_113 || had_sweep) && tight_sideways && near_382;
    let add_trigger = prz_confirmed
        .and_then(|p| p.secondary.map(|s| 0.5 * (s.low + s.high)))
        .or_else(|| {
            if bear {
                Some(sw_hi + sw_span * 0.14)
            } else {
                Some((sw_lo - sw_span * 0.14).max(price * 0.5))
            }
        });

    // S/R Flip invariant: broken boundaries flip roles and support strictly stays below resistance.
    let (mut sup, mut res) = match (bear, confirmed) {
        (true, true) => (target_1.min(recent_lo), pa.lower.max(price * 1.001)),
        (false, true) => (pa.upper.min(price * 0.999), target_1.max(recent_hi)),
        (true, false) => (pa.lower, recent_hi.max(chan_res)),
        (false, false) => (recent_lo.min(chan_sup), pa.upper),
    };
    if res <= sup {
        sup = recent_lo.min(price * 0.99);
        res = recent_hi.max(price * 1.01);
    }

    let (dir_w, brk_w, rail_w, chase_w) = if bear { ("偏空", "跌破", "下沿", "追空") } else { ("偏多", "突破", "上沿", "追高") };
    let (exec_bias, caution, tag, summary) = if let Some(p) = prz_gate {
        (
            Bias::Neutral,
            true,
            format!("抵PRZ红框·别{chase_w}"),
            format!(
                "已撞入双菲波PRZ红框（{}–{}），顺势先分批止盈防插针，切忌{chase_w}",
                chart::price(p.primary.low),
                chart::price(p.primary.high)
            ),
        )
    } else if confirmed {
        (consensus, false, format!("已{brk_w}·信号确认"), format!("{period} 已收盘{brk_w} {}，看 {} → {}（认错 {}）", chart::price(boundary), chart::price(target_1), chart::price(target_2), chart::price(invalidation)))
    } else if live_pending {
        (Bias::Neutral, true, format!("刚破{rail_w}·等收盘"), format!("盘中刚穿破 {}，先等这根 {period} 收盘防假动作", chart::price(boundary)))
    } else if let Some(p) = prz_confirmed {
        (
            consensus,
            false,
            "红框确认·右侧顺势".into(),
            format!(
                "双菲波红框（{}–{}）受阻确认，首仓5%看蓝100% {} → {}（认错 {}）",
                chart::price(p.primary.low),
                chart::price(p.primary.high),
                chart::price(target_1),
                chart::price(target_2),
                chart::price(invalidation)
            ),
        )
    } else if resweep_warning {
        (Bias::Neutral, true, if bear { "横盘防二次扫高".into() } else { "横盘防二次扫低".into() }, format!("0.382（{}）附近横盘止跌，警惕主力二次扫损后再加速", chart::price(fib_382)))
    } else if chase_warning {
        (Bias::Neutral, true, format!("离{rail_w}太近·别{chase_w}"), format!("虽然{dir_w}但现价离{rail_w} {} 太近，别{chase_w}，等回踩或确认", chart::price(boundary)))
    } else {
        (consensus, false, format!("等{brk_w}再出手"), format!("等 {period} 收盘{brk_w} {} 再首仓5%跟进，盈亏比约 {rr:.1}:1", chart::price(trigger)))
    };

    let scenario_a_text = if let Some(p) = prz_gate {
        format!(
            "顺势单在PRZ红框（{}–{}）先分批止盈；放量实体站稳 {} 则红框失效继续顺势",
            chart::price(p.primary.low),
            chart::price(p.primary.high),
            chart::price(p.invalidation)
        )
    } else if prz_confirmed.is_some() {
        format!(
            "双菲波PRZ确认 → 首仓5%顺势看蓝100% {} · 二目标 {}（外侧失效 {}）",
            chart::price(target_1),
            chart::price(target_2),
            chart::price(invalidation)
        )
    } else if confirmed {
        format!("已确认{brk_w}{rail_w} → 0.382/一目标 {} · 0.618/二目标 {}（认错 {}）", chart::price(target_1), chart::price(target_2), chart::price(invalidation))
    } else {
        format!("{period} 收盘{brk_w} {} 试仓5% → 看 {} / {}（中轴 {}）", chart::price(trigger), chart::price(target_1), chart::price(target_2), chart::price(chan_mid))
    };
    let (scenario_b_label, scenario_b_text) = if let Some(p) = prz_gate {
        let rev_verb = if bear { "探底拉回" } else { "插针跌回" };
        let zone_edge = if bear { p.primary.high } else { p.primary.low };
        (
            "红框防反转".into(),
            format!(
                "若在红框内{rev_verb}脱离 {} → 防反转回踩蓝100%（{}），不重仓硬扛",
                chart::price(zone_edge),
                chart::price(p.target_t1)
            ),
        )
    } else if resweep_warning {
        if bear {
            (
                "剧本B·防扫高".into(),
                format!(
                    "0.382（{}）横盘不破先减仓，防二次扫高至 {} 猎杀止损后再摔落",
                    chart::price(fib_382),
                    chart::price(add_trigger.unwrap_or(invalidation))
                ),
            )
        } else {
            (
                "剧本B·防扫低".into(),
                format!(
                    "0.382（{}）横盘不破先减仓，防二次下探 {} 扫损拉回后再拉升",
                    chart::price(fib_382),
                    chart::price(add_trigger.unwrap_or(invalidation))
                ),
            )
        }
    } else if bear {
        ("走反怎么办".into(), format!("若守住 {} 并站回 {} → 防二次扫高至 {}，先控仓不硬扛", chart::price(pa.lower), chart::price(reclaim), chart::price(recent_hi.max(chan_res))))
    } else {
        ("走反怎么办".into(), format!("若冲高回落跌破 {} → 防假突破，退守支撑 {}", chart::price(reclaim), chart::price(recent_lo.min(chan_sup))))
    };

    // Construct Spot-First, Horizon-Calibrated actionable TradePlan.
    // Every mode (TrendBuy / BearDefense) obeys the clean spot geometry:
    //   0 < stop_loss < defense_add < ambush_entry < take_profit_1 <= take_profit_2
    let bull_fvg_ce = fvgs
        .iter()
        .filter(|z| z.bullish)
        .map(|z| 0.5 * (z.bottom + z.top))
        .filter(|&ce| {
            let d = price - ce;
            d >= 0.10 * atr && d <= 4.0 * atr
        })
        .min_by(|a, b| (*a - price).abs().total_cmp(&(*b - price).abs()));
    let bear_fvg_ce = fvgs
        .iter()
        .filter(|z| !z.bullish)
        .map(|z| 0.5 * (z.bottom + z.top))
        .filter(|&ce| {
            let d = ce - price;
            d >= 0.10 * atr && d <= 4.0 * atr
        })
        .min_by(|a, b| (*a - price).abs().total_cmp(&(*b - price).abs()));

    let trade_plan = if direction.is_short() && bear {
        // ShortTrend: exact mirror of TrendBuy -> rebound short ambush ABOVE/near price,
        // stop loss ABOVE resistance, TP1 & TP2 BELOW entry (0 < tp2 <= tp1 < ambush < defense_add < stop_loss).
        let log_reb_up = |lo: f64, hi: f64, r: f64| -> f64 {
            if use_log_fib && lo > 0.0 && hi > lo {
                (lo.ln() + r * (hi.ln() - lo.ln())).exp()
            } else {
                lo + r * (hi - lo)
            }
        };
        let (mut ambush_entry, ambush_basis) = if let Some(p) = prz_confirmed {
            (0.5 * (p.primary.low + p.primary.high), "反抽PRZ红框挂空".to_owned())
        } else if let Some(ce) = bear_fvg_ce {
            (ce, "反抽FVG中轴挂空".to_owned())
        } else if confirmed && !horizon.is_long_term() {
            (boundary.max(price), "反抽破位S/R挂空".to_owned())
        } else if horizon.is_long_term() {
            let reb_382 = log_reb_up(macro_lo, macro_hi, 0.382);
            let candidate = if reb_382 > price + 0.25 * atr && reb_382 < macro_hi {
                reb_382.min(pa.upper.min(chan_res))
            } else {
                pa.upper.min(chan_res)
            };
            (
                candidate.max(price * 1.004).min(macro_hi),
                "反抽大周期压力/0.382挂空".to_owned(),
            )
        } else {
            (pa.upper.min(chan_res).max(price * 1.003), "反抽通道上沿挂空".to_owned())
        };
        let (confirm_entry, confirm_basis) = if confirmed || prz_confirmed.is_some() {
            (price, "右侧空头已确认".to_owned())
        } else {
            (trigger.min(price).max(1e-9), "收盘跌破下沿右侧追空".to_owned())
        };
        let wide_ceil = match horizon {
            StrategyHorizon::ShortTerm => invalidation,
            StrategyHorizon::Swing4H => invalidation.max(chan_res + sl_atr * atr),
            StrategyHorizon::MidLongDaily => {
                let reb_618 = log_reb_up(macro_lo, macro_hi, 0.618);
                invalidation
                    .max(chan_res + sl_atr * atr)
                    .max(reb_618.max(macro_hi - 0.15 * macro_span) + 0.35 * atr)
            }
            StrategyHorizon::LongTermMacro => (macro_hi.max(chan_res) + sl_atr * atr).max(invalidation),
        }
        .min(ambush_entry * if horizon.is_long_term() { 1.45 } else { 1.22 });
        let stop_loss = wide_ceil.max(ambush_entry + (sl_atr + 0.35) * atr);
        if ambush_entry >= stop_loss - 0.25 * atr {
            ambush_entry = (stop_loss - 0.50 * atr).max(1e-9);
        }
        let (raw_def, defense_basis) =
            if let Some(sec) = prz_confirmed.or(prz_gate).and_then(|p| p.secondary) {
                (0.5 * (sec.low + sec.high), "双菲波防扫二档加空".to_owned())
            } else if let Some(at) = add_trigger {
                (at, "1.13扫高插针加空".to_owned())
            } else {
                (ambush_entry + 0.5 * atr, "次级压力加空".to_owned())
            };
        let defense_add = if raw_def > ambush_entry + 0.05 * atr && raw_def < stop_loss - 0.15 * atr {
            raw_def
        } else {
            ambush_entry + (stop_loss - ambush_entry) * 0.50
        };
        let tp1_cap = confirm_entry.min(ambush_entry) - t1_min_atr * atr;
        let take_profit_1 = target_1
            .min(tp1_cap)
            .max(ambush_entry * if horizon.is_long_term() { 0.35 } else { 0.60 })
            .max(1e-9);
        let take_profit_2 = target_2
            .min(take_profit_1 - t2_step_atr * atr)
            .max(take_profit_1 * if horizon.is_long_term() { 0.45 } else { 0.65 })
            .max(1e-9);
        let calc_short_rr = |ent: f64, tp: f64| {
            let risk = (stop_loss - ent).max(atr * 0.4);
            let reward = (ent - tp).max(0.0);
            (reward / risk).clamp(0.0, 9.9)
        };
        let strategy_note = format!(
            "{period} {}（{}·顺势做空）：空头趋势逢反抽分批挂空 {:.0}%+{:.0}%（上限 {:.0}%），止损 {}，下看止盈 {} → {}",
            horizon.label(),
            horizon.holding_span(),
            probe_pct,
            add_pct,
            max_pct,
            chart::price(stop_loss),
            chart::price(take_profit_1),
            chart::price(take_profit_2),
        );
        Some(TradePlan {
            period: period.to_owned(),
            horizon,
            mode: SpotMode::ShortTrend,
            probe_pct,
            add_pct,
            max_pct,
            ambush_entry,
            ambush_basis,
            confirm_entry,
            confirm_basis,
            defense_add,
            defense_basis,
            stop_loss,
            take_profit_1,
            take_profit_2,
            ambush_rr: calc_short_rr(ambush_entry, take_profit_1),
            confirm_rr: calc_short_rr(confirm_entry, take_profit_1),
            strategy_note,
        })
    } else if direction.is_short() && !bear {
        // ShortCounter: market consensus is Up, user intentionally inspects Short -> strict counter-trend resistance
        // ambush with 50% reduced sizing & tight upper stop loss + clear warning.
        let s_probe = (probe_pct * 0.5).max(3.0);
        let s_add = (add_pct * 0.5).max(3.0);
        let s_max = (max_pct * 0.5).max(10.0);
        let (ambush_entry, ambush_basis) = if let Some(p) = prz_gate {
            (0.5 * (p.primary.low + p.primary.high), "上方PRZ红框遇阻试空".to_owned())
        } else if let Some(ce) = bear_fvg_ce {
            (ce, "上方FVG阻力轻仓试空".to_owned())
        } else {
            (
                chan_res.max(pa.upper).max(price + 0.45 * atr),
                "上方强压遇阻轻仓试空".to_owned(),
            )
        };
        let defense_add = (ambush_entry + 0.55 * atr).max(macro_hi.min(ambush_entry * 1.06));
        let stop_loss = (defense_add + (sl_atr + 0.35) * atr).max(defense_add * 1.01);
        let confirm_entry = chan_sup.min(pa.lower).min(price - 0.25 * atr).max(1e-9);
        let take_profit_1 = chan_mid
            .min(ambush_entry - t1_min_atr * atr)
            .max(ambush_entry * 0.65)
            .max(1e-9);
        let take_profit_2 = chan_sup
            .min(take_profit_1 - t2_step_atr * atr)
            .max(take_profit_1 * 0.70)
            .max(1e-9);
        let risk = (stop_loss - ambush_entry).max(atr * 0.4);
        let ambush_rr = ((ambush_entry - take_profit_1).max(0.0) / risk).clamp(0.0, 9.9);
        let confirm_risk = (ambush_entry - confirm_entry).max(atr * 0.6);
        let confirm_rr = ((confirm_entry - take_profit_2).max(0.0) / confirm_risk).clamp(0.0, 9.9);
        let strategy_note = format!(
            "{period} {}（逆势做空警戒）：当前趋势偏多，切忌盲目摸顶！仅可在强压 {} 出现受阻后轻仓 {:.0}% 试空，严守止损 {}，或等破位 {} 转空确认",
            horizon.label(),
            chart::price(ambush_entry),
            s_probe,
            chart::price(stop_loss),
            chart::price(confirm_entry),
        );
        Some(TradePlan {
            period: period.to_owned(),
            horizon,
            mode: SpotMode::ShortCounter,
            probe_pct: s_probe,
            add_pct: s_add,
            max_pct: s_max,
            ambush_entry,
            ambush_basis,
            confirm_entry,
            confirm_basis: "破位下沿·右侧转空确认".to_owned(),
            defense_add,
            defense_basis: "假突破扫高补空".to_owned(),
            stop_loss,
            take_profit_1,
            take_profit_2,
            ambush_rr,
            confirm_rr,
            strategy_note,
        })
    } else if !bear {
        // Spot TrendBuy: pullback accumulation + wide long-term defense + horizon-scaled targets.
        let (mut ambush_entry, ambush_basis) = if let Some(p) = prz_confirmed {
            (0.5 * (p.primary.low + p.primary.high), "回踩PRZ红框低吸".to_owned())
        } else if let Some(ce) = bull_fvg_ce {
            (ce, "回踩FVG中轴低吸".to_owned())
        } else if confirmed && !horizon.is_long_term() {
            (boundary, "回踩突破S/R低吸".to_owned())
        } else if horizon.is_long_term() {
            let log_382 = log_ret_down(macro_lo, macro_hi, 0.382);
            let candidate = if log_382 < price - 0.25 * atr && log_382 > macro_lo {
                log_382.max(pa.lower.max(chan_sup))
            } else {
                pa.lower.max(chan_sup)
            };
            (
                candidate.min(price * 0.995).max(macro_lo),
                if horizon == StrategyHorizon::LongTermMacro {
                    "回踩大周期对数支撑/0.382低吸".to_owned()
                } else {
                    "回踩日线结构支撑低吸".to_owned()
                },
            )
        } else {
            (pa.lower.max(chan_sup), "回踩通道下沿低吸".to_owned())
        };

        let (confirm_entry, confirm_basis) = if confirmed || prz_confirmed.is_some() {
            (price, "右侧多头已确认".to_owned())
        } else {
            (trigger, "收盘突破上沿右侧追强".to_owned())
        };

        // Long-term horizons widen stop_loss to structural/cycle support so normal noise never shakes out spot holders.
        let wide_floor = match horizon {
            StrategyHorizon::ShortTerm => invalidation,
            StrategyHorizon::Swing4H => invalidation.min(chan_sup - sl_atr * atr),
            StrategyHorizon::MidLongDaily => {
                let log_618 = log_ret_down(macro_lo, macro_hi, 0.618);
                invalidation
                    .min(chan_sup - sl_atr * atr)
                    .min(log_618.min(macro_lo + 0.15 * macro_span) - 0.35 * atr)
            }
            StrategyHorizon::LongTermMacro => {
                (macro_lo.min(chan_sup) - sl_atr * atr).min(invalidation)
            }
        }
        .max(ambush_entry * if horizon.is_long_term() { 0.55 } else { 0.78 })
        .max(1e-9);

        let stop_loss = wide_floor.min(ambush_entry - (sl_atr + 0.35) * atr).max(1e-9);
        if ambush_entry <= stop_loss + 0.25 * atr {
            ambush_entry = stop_loss + 0.50 * atr;
        }

        let (raw_def, defense_basis) =
            if let Some(sec) = prz_confirmed.or(prz_gate).and_then(|p| p.secondary) {
                (0.5 * (sec.low + sec.high), "双菲波防扫二档".to_owned())
            } else if horizon.is_long_term() {
                let log_50 = log_ret_down(macro_lo, macro_hi, 0.50);
                (log_50, "对数0.50深回踩加仓".to_owned())
            } else if let Some(at) = add_trigger {
                (at, "1.13防扫接针位".to_owned())
            } else {
                (ambush_entry - 0.5 * atr, "次级补仓位".to_owned())
            };
        let defense_add = if raw_def > stop_loss + 0.15 * atr && raw_def < ambush_entry - 0.05 * atr
        {
            raw_def
        } else {
            stop_loss + (ambush_entry - stop_loss) * 0.45
        };

        let (take_profit_1, take_profit_2) = match horizon {
            StrategyHorizon::ShortTerm => {
                let tp1 = target_1.max(confirm_entry.max(ambush_entry) + 0.55 * atr);
                let tp2 = target_2.max(tp1 + t2_step_atr * atr);
                (tp1, tp2)
            }
            StrategyHorizon::Swing4H => {
                let tp1 = target_1
                    .max(confirm_entry.max(ambush_entry) + 0.60 * atr)
                    .max(ambush_entry + t1_min_atr * atr);
                let tp2 = target_2
                    .max(macro_hi)
                    .max(tp1 + t2_step_atr * atr);
                (tp1, tp2)
            }
            StrategyHorizon::MidLongDaily => {
                let tp1 = target_1
                    .max(macro_hi)
                    .max(confirm_entry.max(ambush_entry) + t1_min_atr * atr);
                let tp2 = log_ext_up(macro_lo, macro_hi, 1.272)
                    .max(target_2)
                    .max(tp1 + t2_step_atr * atr);
                (tp1, tp2)
            }
            StrategyHorizon::LongTermMacro => {
                let tp1 = target_1
                    .max(macro_hi)
                    .max(confirm_entry.max(ambush_entry) + t1_min_atr * atr);
                let tp2 = log_ext_up(macro_lo, macro_hi, 1.618)
                    .max(target_2)
                    .max(tp1 + t2_step_atr * atr);
                (tp1, tp2)
            }
        };

        let calc_rr = |ent: f64, tp: f64| {
            let risk = (ent - stop_loss).max(atr * 0.4);
            let reward = (tp - ent).max(0.0);
            (reward / risk).clamp(0.0, 9.9)
        };
        let strategy_note = format!(
            "{period} {}（{}）：多头趋势顺势回踩低吸 {:.0}%+{:.0}%（单币上限 {:.0}%），防守 {}，分批止盈 {} → {}",
            horizon.label(),
            horizon.holding_span(),
            probe_pct,
            add_pct,
            max_pct,
            chart::price(stop_loss),
            chart::price(take_profit_1),
            chart::price(take_profit_2),
        );
        Some(TradePlan {
            period: period.to_owned(),
            horizon,
            mode: SpotMode::TrendBuy,
            probe_pct,
            add_pct,
            max_pct,
            ambush_entry,
            ambush_basis,
            confirm_entry,
            confirm_basis,
            defense_add,
            defense_basis,
            stop_loss,
            take_profit_1,
            take_profit_2,
            ambush_rr: calc_rr(ambush_entry, take_profit_1),
            confirm_rr: calc_rr(confirm_entry, take_profit_1),
            strategy_note,
        })
    } else {
        // Spot BearDefense: NEVER suggest opening a short!
        // Provide exact left-side dip accumulation tiers BELOW price, rally trim T1 ABOVE price,
        // right-side bullish reversal confirmation ABOVE price, and deep stop-buying floor.
        let log_50 = log_ret_down(macro_lo, macro_hi, 0.50);
        let log_618 = log_ret_down(macro_lo, macro_hi, 0.618);
        let (ambush_entry, ambush_basis) = if horizon.is_long_term() {
            let dip1 = target_1
                .min(log_50.max(macro_lo))
                .min(price - 0.50 * atr)
                .max(macro_lo * 0.85)
                .max(1e-9);
            (
                dip1,
                if horizon == StrategyHorizon::LongTermMacro {
                    "大周期左侧价值区接货".to_owned()
                } else {
                    "日线回调0.50/支撑左侧接货".to_owned()
                },
            )
        } else {
            let dip1 = target_1
                .min(price - 0.35 * atr)
                .max(price * 0.65)
                .max(1e-9);
            (dip1, "左侧强支撑/0.382接货".to_owned())
        };

        let raw_dip2 = if horizon.is_long_term() {
            target_2
                .min(log_618)
                .min(ambush_entry - 0.60 * atr)
                .max(ambush_entry * 0.62)
        } else {
            target_2
                .min(ambush_entry - 0.45 * atr)
                .max(ambush_entry * 0.78)
        }
        .max(1e-9);
        let defense_add = raw_dip2.min(ambush_entry - 0.35 * atr).max(1e-9);
        let defense_basis = if horizon.is_long_term() {
            "深跌0.618/大下轨黄金坑".to_owned()
        } else {
            "深跌二档接针补仓".to_owned()
        };

        let stop_loss = (defense_add - (sl_atr + 0.45) * atr)
            .min(defense_add * 0.94)
            .max(defense_add * if horizon.is_long_term() { 0.72 } else { 0.86 })
            .max(1e-9);

        let rebound_res = if let Some(p) = prz_confirmed {
            0.5 * (p.primary.low + p.primary.high)
        } else if let Some(ce) = bear_fvg_ce {
            ce
        } else if confirmed {
            boundary.max(chan_mid)
        } else {
            pa.upper.min(chan_res)
        };
        let take_profit_1 = rebound_res
            .max(price + 0.25 * atr)
            .max(ambush_entry + t1_min_atr * atr);
        let confirm_entry = invalidation
            .max(take_profit_1 * 1.005)
            .max(price + 0.60 * atr);
        let confirm_basis = "站回压力位·右侧转强买点".to_owned();
        let take_profit_2 = macro_hi
            .max(confirm_entry + t2_step_atr * atr)
            .max(take_profit_1 + t2_step_atr * atr);

        let risk = (ambush_entry - stop_loss).max(atr * 0.4);
        let ambush_rr = ((take_profit_1 - ambush_entry).max(0.0) / risk).clamp(0.0, 9.9);
        let confirm_risk = (confirm_entry - ambush_entry).max(atr * 0.6);
        let confirm_rr = ((take_profit_2 - confirm_entry).max(0.0) / confirm_risk).clamp(0.0, 9.9);
        let strategy_note = format!(
            "{period} {}（{}）：偏空阶段切忌追高，有货反抽 {} 减仓；空仓等跌至 {} / {} 分批左侧接货，或等站回 {} 右侧转强",
            horizon.label(),
            horizon.holding_span(),
            chart::price(take_profit_1),
            chart::price(ambush_entry),
            chart::price(defense_add),
            chart::price(confirm_entry),
        );
        Some(TradePlan {
            period: period.to_owned(),
            horizon,
            mode: SpotMode::BearDefense,
            probe_pct,
            add_pct,
            max_pct,
            ambush_entry,
            ambush_basis,
            confirm_entry,
            confirm_basis,
            defense_add,
            defense_basis,
            stop_loss,
            take_profit_1,
            take_profit_2,
            ambush_rr,
            confirm_rr,
            strategy_note,
        })
    };

    let plan_add_trigger = trade_plan.as_ref().map(|tp| tp.defense_add);

    (
        Dimension {
            bias: exec_bias,
            caution,
            tag,
            summary,
            detail: format!("区间 {:.0}% · 0.382 {} / 0.618 {} · 盈亏比 {rr:.1}:1", pos * 100.0, chart::price(fib_382), chart::price(fib_618)),
        },
        ExecutionPlan {
            scenario_a_label: format!("顺势怎么做({dir_w})"),
            scenario_a_text,
            scenario_b_label,
            scenario_b_text,
            support: Some(sup),
            resistance: Some(res),
            invalidation: Some(invalidation),
            trigger: Some(trigger),
            target_1: Some(target_1),
            target_2: Some(target_2),
            range_position: Some(pos),
            rr_ratio: Some(rr),
            chase_warning,
            live_break_pending: live_pending,
            resweep_warning,
            sizing: PositionSizing {
                probe_pct,
                add_pct,
                max_pct,
                add_trigger: plan_add_trigger,
            },
            trade_plan,
        },
    )
}

/// Computes an exact horizon-calibrated Spot TradePlan directly from any chart timeframe's candles
/// (`4小时` / `1日` / `4日` / `1周` / `1月` / `4月` / `1年` or intraday).
/// Even when long-term Monthly/4-Month/Yearly charts have fewer than 24 bars (e.g. newer coins),
/// falls back to a logarithmic cycle Spot strategy so long-term investors always get concrete levels.
pub fn chart_trade_plan(
    raw: &[Candle],
    period: crate::market::Period,
    ctx: &AnalysisContext<'_>,
) -> Option<TradePlan> {
    if raw.len() < 4 {
        return None;
    }
    let horizon = StrategyHorizon::from_period(period);
    let label = match period {
        crate::market::Period::Hour => "1H",
        crate::market::Period::FourHours => "4H",
        crate::market::Period::Day => "日K",
        crate::market::Period::Week => "周K",
        crate::market::Period::Month => "月K",
        other => other.label(),
    };
    if raw.len() >= 24 {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let reading = wyckoff::read_live(raw, period.duration_ms(), now_ms);
        let mut eff_ctx = ctx.clone();
        if horizon.is_long_term() {
            eff_ctx.use_log = true;
        }
        if let Some(rep) = analyze_with_context(raw, &reading, &eff_ctx, label) {
            if let Some(tp) = rep.plan.trade_plan {
                return Some(tp);
            }
        }
    }
    macro_spot_fallback_plan(raw, horizon, label, ctx.direction)
}

/// Logarithmic cycle-level TradePlan for long-term timeframes with limited history (4–23 bars,
/// such as Monthly / 4-Month / Yearly charts or recently listed tokens).
fn macro_spot_fallback_plan(
    raw: &[Candle],
    horizon: StrategyHorizon,
    period: &str,
    direction: TradeDirection,
) -> Option<TradePlan> {
    let mut bars = Vec::with_capacity(raw.len());
    for c in raw {
        if let Some(b) = Bar::sanitize(c) {
            bars.push(b);
        }
    }
    if bars.len() < 4 {
        return None;
    }
    let live = *bars.last()?;
    let price = live.close;
    let hi = bars.iter().map(|b| b.high).fold(price, f64::max);
    let lo = bars.iter().map(|b| b.low).fold(price, f64::min).max(1e-9);
    if hi <= lo * 1.01 || !hi.is_finite() {
        return None;
    }
    let (probe_pct, add_pct, max_pct) = horizon.spot_sizing();
    let log_span = (hi.ln() - lo.ln()).max(0.05);
    let log_pos = ((price.ln() - lo.ln()) / log_span).clamp(0.0, 1.0);
    let log_ret = |r: f64| (hi.ln() - r * log_span).exp();
    let log_ext = |e: f64| (lo.ln() + e * log_span).exp();
    let tail_start = bars.len().saturating_sub(4);
    let recent_up = price >= bars[tail_start].close * 1.03;
    let recent_dn = price <= bars[tail_start].close * 0.95;

    let mode = if direction.is_short() {
        if recent_dn && log_pos < 0.55 {
            SpotMode::ShortTrend
        } else if recent_up || log_pos >= 0.65 {
            SpotMode::ShortCounter
        } else {
            SpotMode::ShortRange
        }
    } else if recent_dn && log_pos < 0.55 {
        SpotMode::BearDefense
    } else if recent_up || log_pos >= 0.55 {
        SpotMode::TrendBuy
    } else {
        SpotMode::RangeAccumulate
    };

    let (ambush_entry, ambush_basis, defense_add, defense_basis, stop_loss, confirm_entry, confirm_basis, take_profit_1, take_profit_2) =
        match mode {
            SpotMode::ShortTrend | SpotMode::ShortRange | SpotMode::ShortCounter => {
                let amb = log_ret(0.236).max(price * 1.04).min(hi * 0.99);
                let def = hi.max(amb * 1.06);
                let sl = (def * 1.10).max(amb * 1.12);
                let cfm = lo.min(price * 0.96).max(1e-9);
                let tp1 = log_ret(0.618).min(price * 0.88).max(lo * 1.02);
                let tp2 = (lo * 0.85).min(tp1 * 0.82).max(1e-9);
                (
                    amb,
                    "大周期压力区挂空".to_owned(),
                    def,
                    "前高扫损二档加空".to_owned(),
                    sl,
                    cfm,
                    "跌破周期低点追空确认".to_owned(),
                    tp1,
                    tp2,
                )
            }
            SpotMode::TrendBuy => {
                let amb = log_ret(0.382).min(price * 0.96).max(lo * 1.02);
                let def = log_ret(0.618).min(amb * 0.90).max(lo * 1.01);
                let sl = (lo * 0.92).min(def * 0.88).max(1e-9);
                let cfm = hi.max(price * 1.02);
                let tp1 = hi.max(price * 1.18);
                let tp2 = log_ext(1.382).max(tp1 * 1.25);
                (
                    amb,
                    "对数0.382大周期回踩低吸".to_owned(),
                    def,
                    "对数0.618深回踩加仓".to_owned(),
                    sl,
                    cfm,
                    "突破前高主升确认".to_owned(),
                    tp1,
                    tp2,
                )
            }
            SpotMode::RangeAccumulate => {
                let amb = log_ret(0.618).min(price * 0.96).max(lo * 1.03);
                let def = log_ret(0.786).min(amb * 0.90).max(lo);
                let sl = (lo * 0.90).min(def * 0.88).max(1e-9);
                let cfm = hi * 1.02;
                let tp1 = log_ret(0.236).max(price * 1.15);
                let tp2 = log_ext(1.272).max(tp1 * 1.25);
                (
                    amb,
                    "大箱体下沿价值低吸".to_owned(),
                    def,
                    "周期底黄金坑补仓".to_owned(),
                    sl,
                    cfm,
                    "放量突破大箱体上沿".to_owned(),
                    tp1,
                    tp2,
                )
            }
            SpotMode::BearDefense => {
                let amb = log_ret(0.618).min(price * 0.92).max(lo * 1.02);
                let def = log_ret(0.786).min(amb * 0.88).max(lo * 0.96);
                let sl = (def * 0.86).max(1e-9);
                let tp1 = log_ret(0.382).max(price * 1.12);
                let cfm = log_ret(0.236).max(tp1 * 1.05);
                let tp2 = hi.max(cfm * 1.15);
                (
                    amb,
                    "左侧0.618价值区接货".to_owned(),
                    def,
                    "大周期底部黄金坑加仓".to_owned(),
                    sl,
                    cfm,
                    "收复大周期压力右侧转强".to_owned(),
                    tp1,
                    tp2,
                )
            }
        };

    let (ambush_rr, confirm_rr) = if mode.is_short() {
        let risk = (stop_loss - ambush_entry).max(ambush_entry * 0.05);
        let a_rr = ((ambush_entry - take_profit_1).max(0.0) / risk).clamp(0.0, 9.9);
        let c_risk = (stop_loss - confirm_entry).max(confirm_entry * 0.06);
        let c_rr = ((confirm_entry - take_profit_2).max(0.0) / c_risk).clamp(0.0, 9.9);
        (a_rr, c_rr)
    } else {
        let risk = (ambush_entry - stop_loss).max(ambush_entry * 0.05);
        let a_rr = ((take_profit_1 - ambush_entry).max(0.0) / risk).clamp(0.0, 9.9);
        let c_risk = (confirm_entry - ambush_entry).max(confirm_entry * 0.06);
        let c_rr = ((take_profit_2 - confirm_entry).max(0.0) / c_risk).clamp(0.0, 9.9);
        (a_rr, c_rr)
    };
    let strategy_note = format!(
        "{period} {}（{}）：对数周期低点 {} – 高点 {}，现货按 {:.0}%+{:.0}% 分批布局（上限 {:.0}%）",
        horizon.label(),
        horizon.holding_span(),
        chart::price(lo),
        chart::price(hi),
        probe_pct,
        add_pct,
        max_pct,
    );
    Some(TradePlan {
        period: period.to_owned(),
        horizon,
        mode,
        probe_pct,
        add_pct,
        max_pct,
        ambush_entry,
        ambush_basis,
        confirm_entry,
        confirm_basis,
        defense_add,
        defense_basis,
        stop_loss,
        take_profit_1,
        take_profit_2,
        ambush_rr,
        confirm_rr,
        strategy_note,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn mk_bar(i: usize, open: f64, high: f64, low: f64, close: f64, volume: f64) -> Candle {
        Candle {
            stamp: 1_700_000_000_000 + i as i64 * 3_600_000,
            open,
            high,
            low,
            close,
            volume: Some(volume),
            taker_buy_volume: None,
        }
    }

    #[test]
    fn handles_insufficient_nan_zero_vol_and_flat_edge_cases() {
        let short = vec![mk_bar(0, 100.0, 102.0, 99.0, 101.0, 1000.0); 12];
        assert!(analyze(&short, &wyckoff::read(&short), None, "1H").is_none());

        let mut noisy: Vec<Candle> = (0..40).map(|i| mk_bar(i, 100.0, 100.0, 100.0, 100.0, 0.0)).collect();
        noisy[5].close = f64::NAN;
        noisy[6].high = 95.0;
        noisy[6].low = 105.0;
        noisy[7].volume = Some(f64::INFINITY);
        let rep = analyze(&noisy, &wyckoff::read(&noisy), None, "1H").expect("sanitized");
        assert!(rep.plan.support.zip(rep.plan.resistance).is_some_and(|(s, r)| s.is_finite() && r.is_finite() && s < r));
    }

    #[test]
    fn bear_flag_sweep_near_lower_rail_detects_resonance_and_levels() {
        let mut bars = Vec::new();
        let mut p: f64 = 56_500.0;
        for i in 0..24 {
            let next = (p - if i >= 18 { 950.0 } else { 520.0 }).max(41_000.0);
            bars.push(mk_bar(i, p, p + 180.0, next - 220.0, next, if i >= 20 { 110_000.0 } else { 45_000.0 }));
            p = next;
        }
        let path: &[(f64, f64, f64, f64, f64)] = &[
            (41_000.0, 42_600.0, 40_800.0, 42_300.0, 62_000.0),
            (42_300.0, 44_900.0, 42_100.0, 44_400.0, 52_000.0),
            (44_400.0, 44_600.0, 43_100.0, 43_400.0, 34_000.0),
            (43_400.0, 43_900.0, 43_000.0, 43_600.0, 18_000.0),
            (43_600.0, 44_300.0, 43_300.0, 44_100.0, 17_000.0),
            (44_100.0, 44_700.0, 43_900.0, 44_500.0, 19_000.0),
            (44_500.0, 46_900.0, 44_400.0, 46_700.0, 68_000.0),
            (46_700.0, 47_200.0, 46_400.0, 46_800.0, 24_000.0),
            (46_800.0, 47_350.0, 46_600.0, 47_100.0, 16_000.0),
            (47_100.0, 47_400.0, 46_500.0, 46_700.0, 19_000.0),
            (46_700.0, 47_380.0, 46_550.0, 47_150.0, 15_000.0),
            (47_150.0, 47_420.0, 46_700.0, 47_200.0, 14_000.0),
            (47_200.0, 47_900.0, 47_100.0, 47_750.0, 15_000.0),
            (47_750.0, 48_350.0, 47_650.0, 48_100.0, 16_000.0),
            (48_100.0, 48_200.0, 47_400.0, 47_500.0, 28_000.0),
            (47_500.0, 47_600.0, 46_900.0, 47_000.0, 31_000.0),
            (47_000.0, 47_100.0, 46_500.0, 46_600.0, 33_000.0),
            (46_600.0, 46_720.0, 46_480.0, 46_607.9, 4_000.0),
        ];
        for (i, &(o, h, l, c, v)) in path.iter().enumerate() {
            bars.push(mk_bar(24 + i, o, h, l, c, v));
        }
        let rep = analyze(&bars, &wyckoff::read(&bars), Some(Bias::Down), "1H").expect("report");
        assert_eq!(rep.bias, Bias::Down);
        assert!(rep.aligned >= 2);
        assert_eq!(rep.dimensions[2].bias, Bias::Down);
        assert!(rep.plan.support.unwrap() < rep.plan.resistance.unwrap());
    }

    #[test]
    fn confirmed_breakdown_flips_support_to_resistance_and_live_break_flags_pending() {
        let mut bars = Vec::new();
        let mut p: f64 = 200.0;
        for i in 0..20 {
            let next = p - 2.0;
            bars.push(mk_bar(i, p, p + 0.5, next - 0.5, next, 48_000.0));
            p = next;
        }
        // 14-bar low-volume choppy rising bear flag (No Demand rally).
        for i in 0..14 {
            let delta = if i % 3 == 2 { -0.4 } else { 0.85 };
            let next = p + delta;
            let (hi, lo) = (p.max(next) + 0.7, p.min(next) - 0.7);
            bars.push(mk_bar(20 + i, p, hi, lo, next, if delta > 0.0 { 12_000.0 } else { 18_000.0 }));
            p = next;
        }
        let mut live_break = bars.clone();
        live_break.push(mk_bar(34, p, p + 0.2, p - 4.5, p - 4.0, 8_000.0));
        let rep_live = analyze(&live_break, &wyckoff::read(&live_break), Some(Bias::Down), "1H").unwrap();
        assert_eq!(rep_live.bias, Bias::Down);
        assert!(rep_live.plan.live_break_pending);

        bars.push(mk_bar(34, p, p + 0.2, p - 5.0, p - 4.6, 58_000.0));
        bars.push(mk_bar(35, p - 4.6, p - 4.0, p - 6.0, p - 5.5, 22_000.0));
        let rep_closed = analyze(&bars, &wyckoff::read(&bars), Some(Bias::Down), "1H").unwrap();
        assert_eq!(rep_closed.bias, Bias::Down);
        assert!(!rep_closed.plan.live_break_pending);
        assert!(rep_closed.plan.support.unwrap() < rep_closed.plan.resistance.unwrap());
    }

    #[test]
    fn bull_flag_breakout_and_sub_millisecond_performance() {
        let mut bars = Vec::new();
        let mut p: f64 = 100.0;
        for i in 0..22 {
            let next = p + 1.45;
            bars.push(mk_bar(i, p, next + 0.4, p - 0.3, next, 50_000.0));
            p = next;
        }
        for i in 0..16 {
            let next = p - 0.45;
            bars.push(mk_bar(22 + i, p, p + 0.35, next - 0.35, next, 16_000.0));
            p = next;
        }
        bars.push(mk_bar(38, p, p + 2.4, p - 1.5, p + 2.2, 62_000.0));
        bars.push(mk_bar(39, p + 2.2, p + 5.8, p + 2.0, p + 5.5, 78_000.0));
        bars.push(mk_bar(40, p + 5.5, p + 6.4, p + 5.1, p + 6.1, 40_000.0));

        let wy = wyckoff::read(&bars);
        let rep = analyze(&bars, &wy, Some(Bias::Up), "1H").expect("bull report");
        assert_eq!(rep.bias, Bias::Up);
        assert_eq!(rep.total, 3);
        assert!(rep.aligned >= 2);
        assert!(!rep.macro_conflict);

        // Macro conflict should downgrade strength without flipping local consensus.
        let rep_conflict = analyze(&bars, &wy, Some(Bias::Down), "1H").expect("conflict report");
        assert_eq!(rep_conflict.bias, Bias::Up);
        assert!(rep_conflict.macro_conflict);
        assert_ne!(rep_conflict.strength, Strength::Strong);

        let t0 = Instant::now();
        for _ in 0..500 {
            let _ = std::hint::black_box(analyze(&bars, &wy, Some(Bias::Up), "1H"));
        }
        assert!(t0.elapsed().as_millis() < 250, "resonance analyze too slow: {:?}", t0.elapsed());
    }

    #[test]
    fn two_way_mirror_symmetry_preserves_opposite_direction() {
        // Construct a clean bear flag and its exact vertical mirror (K - price) to verify
        // that the 3 local pillars treat bull and bear regimes symmetrically.
        let mut bear_bars = Vec::new();
        let mut p: f64 = 300.0;
        for i in 0..20 {
            let next = p - 2.0;
            bear_bars.push(mk_bar(i, p, p + 0.5, next - 0.5, next, 50_000.0));
            p = next;
        }
        for i in 0..14 {
            let delta = if i % 3 == 2 { -0.4 } else { 0.85 };
            let next = p + delta;
            bear_bars.push(mk_bar(
                20 + i,
                p,
                p.max(next) + 0.7,
                p.min(next) - 0.7,
                next,
                if delta > 0.0 { 12_000.0 } else { 19_000.0 },
            ));
            p = next;
        }
        bear_bars.push(mk_bar(34, p, p + 0.2, p - 5.0, p - 4.6, 58_000.0));
        bear_bars.push(mk_bar(35, p - 4.6, p - 4.0, p - 6.0, p - 5.5, 22_000.0));

        let k = 600.0;
        let bull_bars: Vec<Candle> = bear_bars
            .iter()
            .map(|c| Candle {
                stamp: c.stamp,
                open: k - c.open,
                high: k - c.low,
                low: k - c.high,
                close: k - c.close,
                volume: c.volume,
                taker_buy_volume: c.volume.zip(c.taker_buy_volume).map(|(v, t)| v - t),
            })
            .collect();

        let wy_neutral = wyckoff::Reading {
            bias: Bias::Neutral,
            phase: "震荡",
            event_tag: "",
            evidence: "",
            range: None,
            volume_ratio: Some(1.0),
            last_close: None,
            invalidation: None,
            confidence: 50,
            cause_factor: 1.0,
            atr: 2.0,
            range_bars: 20,
            structural: true,
            breakout: false,
            live: false,
        };
        let bear_rep = analyze(&bear_bars, &wy_neutral, None, "1H").expect("bear");
        let bull_rep = analyze(&bull_bars, &wy_neutral, None, "1H").expect("bull");
        assert_eq!(bear_rep.bias, Bias::Down);
        assert_eq!(bull_rep.bias, Bias::Up);
        assert_eq!(bear_rep.aligned, bull_rep.aligned);
        assert_eq!(bear_rep.strength, bull_rep.strength);
    }

    #[test]
    fn weis_wave_divergence_and_wolfe_wave_integrate_cleanly() {
        // Post-drop 5-point rising wedge / bearish Wolfe Wave with shrinking wave volumes (Weis Wave top divergence)
        let mut bars = Vec::new();
        let mut p = 135.0;
        for i in 0..10 {
            let next = p - 3.5;
            bars.push(mk_bar(i, p, p + 0.5, next - 0.5, next, 90_000.0));
            p = next;
        }
        let seq: &[(f64, f64)] = &[
            (102.0, 40_000.0), (105.0, 42_000.0), (108.0, 45_000.0), (110.0, 48_000.0), // P1
            (106.0, 28_000.0), (103.0, 26_000.0), (101.0, 25_000.0), (100.0, 24_000.0), // P2
            (104.0, 30_000.0), (108.0, 32_000.0), (111.0, 31_000.0), (114.0, 30_000.0), // P3
            (111.0, 22_000.0), (109.0, 21_000.0), (107.0, 20_000.0), (106.0, 19_000.0), // P4 (< P1)
            (109.0, 16_000.0), (112.0, 15_000.0), (115.0, 14_000.0), (118.5, 13_000.0), // P5 (sweeps 1-3 on tiny vol!)
            (114.0, 36_000.0), (111.0, 38_000.0), (110.5, 22_000.0),
        ];
        let mut prev = p;
        for (k, &(c, v)) in seq.iter().enumerate() {
            bars.push(mk_bar(10 + k, prev, prev.max(c) + 0.5, prev.min(c) - 0.5, c, v));
            prev = c;
        }
        let wy = wyckoff::read(&bars);
        let rep = analyze(&bars, &wy, Some(Bias::Down), "4H").expect("wolfe report");
        assert_eq!(rep.bias, Bias::Down);
        assert!(rep.aligned >= 2);
        assert!(rep.plan.support.unwrap() < rep.plan.resistance.unwrap());
    }

    #[test]
    fn context_detects_log_macro_confluence_and_funding_flip() {
        let mut bars = Vec::new();
        for i in 0..40 {
            let p = 70_000.0 + i as f64 * 180.0 + ((i % 4) as f64 - 1.5) * 200.0;
            bars.push(mk_bar(i, p - 150.0, p + 400.0, p - 350.0, p, 20_000.0));
        }
        let wy = wyckoff::read(&bars);
        let last_price = bars.last().unwrap().close;
        let deriv = DerivativesSnapshot {
            source: "Gate".into(),
            funding_rate: 0.000036,
            recent_rates: vec![0.000036, -0.000034, -0.000071],
            open_interest_usd: Some(1_600_000_000.0),
            updated_stamp: 0,
            ..Default::default()
        };
        let ctx = AnalysisContext {
            macro_bias: Some(Bias::Down),
            macro_channel: Some(MacroChannel {
                upper: last_price * 1.005,
                mid: last_price * 0.85,
                lower: last_price * 0.72,
                descending: true,
            }),
            macro_period: "日K",
            derivatives: Some(&deriv),
            use_log: true,
            calibration: None,
            direction: TradeDirection::Long,
        };
        let rep = analyze_with_context(&bars, &wy, &ctx, "4H").expect("ctx report");
        assert!(
            rep.macro_confluence.as_deref().is_some_and(|s| s.contains("日K对数下降通道上轨")),
            "expected macro log upper rail confluence, got {:?}",
            rep.macro_confluence
        );
        let (tag, bias, caution) = rep.derivatives_tag.expect("funding tag");
        assert!(tag.contains("费率负转正"), "unexpected funding tag: {tag}");
        assert_eq!(bias, Bias::Down);
        assert!(caution);
        assert_eq!(rep.plan.sizing.probe_pct, 10.0);
        assert_eq!(rep.plan.sizing.max_pct, 30.0);
    }

    #[test]
    fn dual_fib_prz_layered_gate_and_confirmed_resonance() {
        // Exact Dec 5-6 BTC X-A-B-C sequence producing Dual-127.2% Red Box ~$47,559–$47,808.
        let build_seq = |tail: &[(f64, f64, f64, f64)]| -> Vec<Candle> {
            let keyframes: [(usize, f64); 7] = [
                (0, 49_000.0),
                (4, 44_200.0),
                (8, 46_121.73),  // X (Blue 100%)
                (16, 40_838.57), // A (Blue 0% / White A)
                (22, 44_997.96), // B (~78.6% of XA)
                (28, 42_517.45), // C (~60% of AB)
                (36, 46_400.0),  // breakout rally toward Red Box
            ];
            let mut series = Vec::new();
            for w in keyframes.windows(2) {
                let (i0, p0) = w[0];
                let (i1, p1) = w[1];
                let steps = i1 - i0;
                for k in 0..steps {
                    series.push(p0 + (p1 - p0) * (k as f64 / steps as f64));
                }
            }
            series.push(46_400.0);
            let mut bars: Vec<Candle> = series
                .iter()
                .enumerate()
                .map(|(i, &p)| {
                    let prev = if i > 0 { series[i - 1] } else { p };
                    let o = prev + (p - prev) * 0.25;
                    mk_bar(i, o, p + 90.0, p - 90.0, p, 25_000.0)
                })
                .collect();
            let base = bars.len();
            for (k, &(o, h, l, c)) in tail.iter().enumerate() {
                bars.push(mk_bar(base + k, o, h, l, c, 45_000.0));
            }
            bars
        };

        // 1) Touched layer: strong rally enters bearish Red Box ($47,680) -> Pillar 1-3 stay Up (unpolluted!),
        //    while Pillar 4 blocks chasing with amber PRZ Red Box warning.
        let touched_bars = build_seq(&[
            (46_400.0, 47_200.0, 46_350.0, 47_150.0),
            (47_150.0, 47_740.0, 47_100.0, 47_680.0),
            (47_680.0, 47_790.0, 47_550.0, 47_690.0),
        ]);
        let mut wy_up = wyckoff::read(&touched_bars);
        wy_up.bias = Bias::Up;
        let rep_t = analyze(&touched_bars, &wy_up, None, "1H").expect("touched prz report");
        assert_eq!(rep_t.bias, Bias::Up, "Touched PRZ must NOT pollute 3-pillar bull consensus");
        assert!(rep_t.plan.chase_warning, "Touched PRZ must trigger Pillar 4 chase gate");
        assert!(rep_t.dimensions[3].caution);
        assert!(
            rep_t.dimensions[3].tag.contains("PRZ红框"),
            "expected PRZ gate tag, got {}",
            rep_t.dimensions[3].tag
        );
        assert!(
            rep_t.verdict_badge.contains("抵PRZ红框"),
            "expected PRZ gate verdict, got {}",
            rep_t.verdict_badge
        );

        // 2) Confirmed layer: after piercing Red Box ($47,780), heavy sell-off rejects back below $46,850
        //    -> right-side PRZ reversal joins consensus & aligns defense sizing to secondary Dual-138.2%.
        let confirmed_bars = build_seq(&[
            (46_400.0, 47_350.0, 46_350.0, 47_300.0),
            (47_300.0, 47_780.0, 47_100.0, 47_180.0),
            (47_180.0, 47_220.0, 46_720.0, 46_800.0),
            (46_800.0, 46_880.0, 46_650.0, 46_740.0),
        ]);
        let mut wy_dn = wyckoff::read(&confirmed_bars);
        wy_dn.bias = Bias::Down;
        let rep_c = analyze(&confirmed_bars, &wy_dn, None, "1H").expect("confirmed prz report");
        assert_eq!(rep_c.bias, Bias::Down);
        assert!(rep_c.prz_in_zone);
        assert!(
            rep_c.plan.sizing.add_trigger.is_some_and(|lv| lv > 47_900.0 && lv < 48_600.0),
            "expected +5% defense add near Dual-138.2% (48,140–48,266), got {:?}",
            rep_c.plan.sizing.add_trigger
        );
    }

    #[test]
    fn entry_opportunity_requires_all_six_checks_and_blocks_conflicts() {
        // Strong bull flag confirmed breakout with clean R:R >= 1.5
        let mut bars = Vec::new();
        for i in 0..14 {
            let p = 100.0 + i as f64 * 2.2;
            bars.push(mk_bar(i, p - 0.8, p + 1.0, p - 1.1, p, 40_000.0));
        }
        for i in 0..16 {
            let base = 130.0 - i as f64 * 0.25 + if i % 2 == 0 { 0.4 } else { -0.4 };
            bars.push(mk_bar(14 + i, base + 0.1, base + 0.8, base - 0.8, base - 0.1, 16_000.0));
        }
        // Clean textbook confirmed breakout just above flag upper rail (good R:R, not chased!)
        bars.push(mk_bar(30, 126.8, 129.2, 126.5, 128.9, 58_000.0));
        bars.push(mk_bar(31, 128.9, 129.5, 128.4, 129.1, 42_000.0));
        let mut wy = wyckoff::read(&bars);
        wy.bias = Bias::Up;

        let healthy_deriv = DerivativesSnapshot {
            source: "Gate".into(),
            funding_rate: 0.00002,
            recent_rates: vec![0.00002, 0.00001],
            open_interest_usd: Some(1_200_000_000.0),
            updated_stamp: 0,
            ..Default::default()
        };
        let ok_ctx = AnalysisContext {
            macro_bias: Some(Bias::Up),
            derivatives: Some(&healthy_deriv),
            ..Default::default()
        };
        let rep_ok = analyze_with_context(&bars, &wy, &ok_ctx, "4H").expect("all-pass rep");
        assert!(
            rep_ok.checklist.all_passed(),
            "expected 6/6 pass, got {:?} (rr={:?}, bias={:?}, aligned={})",
            rep_ok.checklist,
            rep_ok.plan.rr_ratio,
            rep_ok.bias,
            rep_ok.aligned
        );
        let opp = rep_ok.opportunity.expect("entry opportunity must fire on 6/6");
        assert_eq!(opp.tier, OpportunityTier::Confirmed);
        assert!(opp.bullish);
        assert!(opp.rr_ratio >= 1.5);

        // Tier 1 (Prepare): live intrabar breakout before close -> all hard baselines pass, only waiting candle close!
        let mut live_bars = bars[..30].to_vec();
        live_bars.push(mk_bar(30, 126.8, 129.1, 126.5, 128.9, 52_000.0));
        let mut wy_live = wyckoff::read(&live_bars);
        wy_live.bias = Bias::Up;
        let rep_prep = analyze_with_context(&live_bars, &wy_live, &ok_ctx, "4H").expect("prep rep");
        let prep_opp = rep_prep.opportunity.unwrap_or_else(|| {
            panic!(
                "Tier 1 Prepare failed: checklist={:?} bias={:?} aligned={} rr={:?} chase={} pending={} resweep={}",
                rep_prep.checklist,
                rep_prep.bias,
                rep_prep.aligned,
                rep_prep.plan.rr_ratio,
                rep_prep.plan.chase_warning,
                rep_prep.plan.live_break_pending,
                rep_prep.plan.resweep_warning
            )
        });
        assert_eq!(prep_opp.tier, OpportunityTier::Prepare);
        assert!(prep_opp.bullish);
        assert!(prep_opp.rr_ratio >= 1.5);

        // Macro conflict must block opportunity even when lower TF is bullish
        let conflict_ctx = AnalysisContext {
            macro_bias: Some(Bias::Down),
            derivatives: Some(&healthy_deriv),
            ..Default::default()
        };
        let rep_conflict = analyze_with_context(&bars, &wy, &conflict_ctx, "4H").expect("conflict rep");
        assert!(!rep_conflict.checklist.macro_aligned);
        assert!(rep_conflict.opportunity.is_none());

        // Overheated positive funding must block bullish entry opportunity
        let crowded_deriv = DerivativesSnapshot {
            source: "Gate".into(),
            funding_rate: 0.00025,
            recent_rates: vec![0.00025, 0.00020],
            open_interest_usd: Some(2_000_000_000.0),
            updated_stamp: 0,
            ..Default::default()
        };
        let crowded_ctx = AnalysisContext {
            macro_bias: Some(Bias::Up),
            derivatives: Some(&crowded_deriv),
            ..Default::default()
        };
        let rep_crowded = analyze_with_context(&bars, &wy, &crowded_ctx, "4H").expect("crowded rep");
        assert!(!rep_crowded.checklist.funding_healthy);
        assert!(rep_crowded.opportunity.is_none());

        // Verify TradePlan logical ordering invariant (SL < defense_add < ambush_entry < TP1 < TP2 for bull)
        let tp = rep_ok.plan.trade_plan.expect("trade plan present");
        assert_eq!(tp.mode, SpotMode::TrendBuy);
        assert!(tp.stop_loss < tp.defense_add && tp.defense_add < tp.ambush_entry);
        assert!(tp.take_profit_1 > tp.confirm_entry && tp.take_profit_2 >= tp.take_profit_1);

        // Verify rolling backtest executes cleanly on a 70-bar trend series
        let mut bt_bars = bars.clone();
        for k in 0..40 {
            let p = 129.0 + k as f64 * 0.6;
            bt_bars.push(mk_bar(32 + k, p - 0.3, p + 0.8, p - 0.5, p, 35_000.0));
        }
        let stats = backtest_recent(&bt_bars, false, "4H");
        assert!(stats.win_rate_pct >= 0.0 && stats.win_rate_pct <= 100.0);
    }

    #[test]
    fn spot_trade_plan_adapts_by_horizon_and_handles_long_term_weekly_monthly() {
        use crate::market::Period;
        // 1) Bullish multi-month trend series: compare ShortTerm (1H) vs MidLongDaily (日K) vs LongTermMacro (周K)
        let mut up_bars = Vec::new();
        for i in 0..70 {
            let base = 20_000.0 * (1.018_f64).powi(i as i32);
            let wave = if i % 6 == 0 { 0.96 } else { 1.0 };
            let c = base * wave;
            up_bars.push(mk_bar(i, c * 0.99, c * 1.025, c * 0.97, c, 50_000.0));
        }
        let ctx_lin = AnalysisContext::default();
        let tp_1h = chart_trade_plan(&up_bars, Period::Hour, &ctx_lin).expect("1H plan");
        let tp_4h = chart_trade_plan(&up_bars, Period::FourHours, &ctx_lin).expect("4H plan");
        let tp_1d = chart_trade_plan(&up_bars, Period::Day, &ctx_lin).expect("1D plan");
        let tp_1w = chart_trade_plan(&up_bars, Period::Week, &ctx_lin).expect("1W plan");

        assert_eq!(tp_1h.horizon, StrategyHorizon::ShortTerm);
        assert_eq!(tp_4h.horizon, StrategyHorizon::Swing4H);
        assert_eq!(tp_1d.horizon, StrategyHorizon::MidLongDaily);
        assert_eq!(tp_1w.horizon, StrategyHorizon::LongTermMacro);
        assert!(tp_1h.probe_pct < tp_4h.probe_pct && tp_4h.probe_pct < tp_1d.probe_pct && tp_1d.probe_pct < tp_1w.probe_pct);
        assert!(tp_1w.max_pct >= 60.0);
        // Weekly long-term stop must be wider (lower) and macro T2 target higher than 1H short-term
        assert!(tp_1w.stop_loss < tp_1h.stop_loss, "1W SL {} should be wider than 1H SL {}", tp_1w.stop_loss, tp_1h.stop_loss);
        assert!(tp_1w.take_profit_2 > tp_1h.take_profit_2, "1W T2 {} should exceed 1H T2 {}", tp_1w.take_profit_2, tp_1h.take_profit_2);
        for tp in [&tp_1h, &tp_4h, &tp_1d, &tp_1w] {
            assert!(tp.stop_loss > 0.0 && tp.stop_loss < tp.defense_add && tp.defense_add < tp.ambush_entry);
            assert!(tp.take_profit_1 > tp.ambush_entry && tp.take_profit_2 >= tp.take_profit_1);
        }

        // 2) Bearish trend produces Spot BearDefense (buy dips below price, trim/reversal above price)
        let mut dn_bars = Vec::new();
        for i in 0..45 {
            let c = 100_000.0 * (0.985_f64).powi(i as i32);
            dn_bars.push(mk_bar(i, c * 1.01, c * 1.02, c * 0.975, c, 45_000.0));
        }
        let last_px = dn_bars.last().unwrap().close;
        let tp_bear = chart_trade_plan(&dn_bars, Period::Day, &ctx_lin).expect("daily bear spot plan");
        assert!(tp_bear.stop_loss > 0.0 && tp_bear.stop_loss < tp_bear.defense_add && tp_bear.defense_add < tp_bear.ambush_entry);
        assert!(tp_bear.ambush_entry < last_px, "spot bear ambush {} must sit below price {}", tp_bear.ambush_entry, last_px);
        assert!(tp_bear.take_profit_1 > tp_bear.ambush_entry && tp_bear.take_profit_2 >= tp_bear.take_profit_1);

        // 3) Short-history Monthly/Yearly chart (only 8 bars < 24) still produces valid LongTermMacro Spot plan
        let short_monthly: Vec<Candle> = (0..8)
            .map(|i| {
                let c = 30_000.0 * (1.12_f64).powi(i as i32);
                mk_bar(i, c * 0.94, c * 1.08, c * 0.90, c, 90_000.0)
            })
            .collect();
        let tp_1m = chart_trade_plan(&short_monthly, Period::Month, &ctx_lin).expect("short-history 1M plan");
        assert_eq!(tp_1m.horizon, StrategyHorizon::LongTermMacro);
        assert!(tp_1m.stop_loss > 0.0 && tp_1m.stop_loss < tp_1m.defense_add && tp_1m.defense_add < tp_1m.ambush_entry);
        assert!(tp_1m.take_profit_1 > tp_1m.ambush_entry && tp_1m.take_profit_2 >= tp_1m.take_profit_1);

        // 4) Short direction builds exact inverted short geometry (tp2 <= tp1 < ambush < defense_add < stop_loss)
        //    and honestly distinguishes trend-aligned short vs counter-trend short!
        let ctx_short = AnalysisContext {
            direction: TradeDirection::Short,
            ..Default::default()
        };
        let short_dn = chart_trade_plan(&dn_bars, Period::Day, &ctx_short).expect("short on bear trend");
        assert!(short_dn.is_short());
        assert!(
            short_dn.take_profit_2 > 0.0
                && short_dn.take_profit_2 <= short_dn.take_profit_1
                && short_dn.take_profit_1 < short_dn.ambush_entry
                && short_dn.ambush_entry < short_dn.defense_add
                && short_dn.defense_add < short_dn.stop_loss,
            "invalid short geometry: tp2={} tp1={} amb={} def={} sl={}",
            short_dn.take_profit_2,
            short_dn.take_profit_1,
            short_dn.ambush_entry,
            short_dn.defense_add,
            short_dn.stop_loss,
        );
        let short_up = chart_trade_plan(&up_bars, Period::FourHours, &ctx_short).expect("counter short on bull trend");
        assert!(short_up.is_short());
        assert!(short_up.take_profit_1 < short_up.ambush_entry && short_up.ambush_entry < short_up.stop_loss);
        assert!(short_up.probe_pct < tp_4h.probe_pct, "counter-trend short must reduce position sizing");

        let wy_dn = wyckoff::read(&dn_bars);
        let rep_short = analyze_with_context(&dn_bars, &wy_dn, &ctx_short, "日K").expect("short report");
        assert_eq!(rep_short.direction, TradeDirection::Short);
        assert!(!rep_short.dir_verdict_badge.is_empty());
    }
}
