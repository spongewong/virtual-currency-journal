use crate::{
    analysis, beijing,
    market::{Candle, Period},
    patterns, wyckoff, Board, DIM, GAIN, INK, LOSS,
};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Stroke};
use std::collections::HashMap;

pub const EMA_STYLES: [(usize, Color32, f32); 4] = [
    (144, Color32::from_rgb(245, 196, 108), 1.0),
    (166, Color32::from_rgb(236, 140, 198), 1.0),
    (200, Color32::from_rgb(138, 118, 252), 1.1),
    (360, Color32::from_rgb(245, 244, 252), 2.0),
];
const TV_FVG_BULL: Color32 = Color32::from_rgb(8, 153, 129);
const TV_FVG_BEAR: Color32 = Color32::from_rgb(242, 54, 69);
const SUPPORT: Color32 = Color32::from_rgb(90, 229, 176);
const RESISTANCE: Color32 = Color32::from_rgb(244, 116, 158);
const VOL_MA_COLOR: Color32 = Color32::from_rgb(192, 174, 255);
const WOLFE_WHITE: Color32 = Color32::from_rgb(255, 255, 255);
const EPA_PINK: Color32 = Color32::from_rgb(244, 114, 182);
const CHANNEL_GOLD: Color32 = Color32::from_rgb(245, 196, 108);
const PRZ_RED: Color32 = Color32::from_rgb(239, 68, 68);
const PRZ_BLUE: Color32 = Color32::from_rgb(88, 156, 255);
const MIN_BARS: usize = 12;
const MAX_BARS: usize = 480;
const DEFAULT_BARS: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EmaLayers {
    pub ema144: bool,
    pub ema166: bool,
    pub ema200: bool,
    pub ema360: bool,
}

impl Default for EmaLayers {
    fn default() -> Self {
        Self {
            ema144: true,
            ema166: true,
            ema200: true,
            ema360: true,
        }
    }
}

impl EmaLayers {
    pub const TOTAL: usize = 4;

    pub fn enabled(self, slot: usize) -> bool {
        match slot {
            0 => self.ema144,
            1 => self.ema166,
            2 => self.ema200,
            3 => self.ema360,
            _ => false,
        }
    }

    pub fn active_count(self) -> usize {
        usize::from(self.ema144)
            + usize::from(self.ema166)
            + usize::from(self.ema200)
            + usize::from(self.ema360)
    }

    pub fn set_all(&mut self, value: bool) {
        self.ema144 = value;
        self.ema166 = value;
        self.ema200 = value;
        self.ema360 = value;
    }

    pub fn to_array(self) -> [bool; 4] {
        [self.ema144, self.ema166, self.ema200, self.ema360]
    }

    pub fn from_array(flags: [bool; 4]) -> Self {
        Self {
            ema144: flags[0],
            ema166: flags[1],
            ema200: flags[2],
            ema360: flags[3],
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StructureLayers {
    pub wyckoff_box: bool,
    pub channel: bool,
    pub fvg: bool,
    pub dual_fib_prz: bool,
    pub trade_plan: bool,
    pub broadening: bool,
    pub wolfe_wave: bool,
    pub epa_target: bool,
}

impl StructureLayers {
    pub const TOTAL: usize = 8;

    pub fn active_count(self) -> usize {
        usize::from(self.wyckoff_box)
            + usize::from(self.channel)
            + usize::from(self.fvg)
            + usize::from(self.dual_fib_prz)
            + usize::from(self.trade_plan)
            + usize::from(self.broadening)
            + usize::from(self.wolfe_wave)
            + usize::from(self.epa_target)
    }

    pub fn any(self) -> bool {
        self.active_count() > 0
    }

    pub fn set_all(&mut self, value: bool) {
        self.wyckoff_box = value;
        self.channel = value;
        self.fvg = value;
        self.dual_fib_prz = value;
        self.trade_plan = value;
        self.broadening = value;
        self.wolfe_wave = value;
        self.epa_target = value;
    }
}

pub fn draw_fullscreen_cursor(ctx: &egui::Context) {
    let pointer = ctx.input(|input| input.focused.then(|| input.pointer.hover_pos()).flatten());
    let Some(pointer) = pointer.filter(|position| ctx.screen_rect().contains(*position)) else {
        return;
    };
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Tooltip,
        egui::Id::new("fullscreen chart cursor"),
    ));
    let [tip, right, notch, tail_right, tail_left, joint, left] = [
        (0.0, 0.0),
        (14.0, 12.0),
        (8.0, 14.14),
        (11.5, 19.5),
        (8.0, 21.0),
        (4.5, 15.39),
        (0.0, 17.0),
    ]
    .map(|(x, y)| pointer + vec2(x, y));
    painter.add(egui::Shape::convex_polygon(
        vec![tip, right, left],
        Color32::WHITE,
        Stroke::NONE,
    ));
    painter.add(egui::Shape::convex_polygon(
        vec![joint, notch, tail_right, tail_left],
        Color32::WHITE,
        Stroke::NONE,
    ));
    painter.add(egui::Shape::closed_line(
        vec![tip, right, notch, tail_right, tail_left, joint, left],
        Stroke::new(1.5_f32, Color32::BLACK),
    ));
    ctx.set_cursor_icon(egui::CursorIcon::None);
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ProjectionMode {
    #[default]
    Bullish,
    Range,
    Bearish,
}

impl ProjectionMode {
    pub const ALL: [Self; 3] = [Self::Bullish, Self::Range, Self::Bearish];

    pub fn label(self) -> &'static str {
        match self {
            Self::Bullish => "看涨",
            Self::Range => "震荡",
            Self::Bearish => "看跌",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProjectionConfig {
    pub enabled: bool,
    pub mode: ProjectionMode,
    pub overlay_all: bool,
    pub bars_ahead: usize,
}

impl Default for ProjectionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: ProjectionMode::Bullish,
            overlay_all: false,
            bars_ahead: 12,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ScenarioPath {
    pub mode: ProjectionMode,
    pub waypoints: [(f32, f64); 5],
    pub invalidation: f64,
    pub retest: f64,
    pub target1: f64,
    pub target2: f64,
}

/// Computes causal Bullish / Range / Bearish future trajectories anchored on the latest bar's close,
/// ATR(14) volatility, and recent swing support/resistance levels.
pub fn compute_projection_scenarios(
    candles: &[Candle],
    support: Option<f64>,
    resistance: Option<f64>,
) -> Option<[ScenarioPath; 3]> {
    let last = candles.last()?;
    let last_px = last.close;
    if !last_px.is_finite() || last_px <= 0.0 {
        return None;
    }

    // ATR(14) over recent bars
    let start = candles.len().saturating_sub(15);
    let mut tr_sum = 0.0;
    let mut tr_cnt = 0usize;
    for i in (start + 1)..candles.len() {
        let cur = &candles[i];
        let prev = &candles[i - 1];
        let tr = (cur.high - cur.low)
            .max((cur.high - prev.close).abs())
            .max((cur.low - prev.close).abs());
        if tr.is_finite() && tr > 0.0 {
            tr_sum += tr;
            tr_cnt += 1;
        }
    }
    let raw_atr = if tr_cnt > 0 {
        tr_sum / tr_cnt as f64
    } else {
        (last.high - last.low).abs().max(last_px * 0.008)
    };
    let atr = raw_atr.clamp(last_px * 0.002, last_px * 0.12);

    // Recent 30-bar swing context
    let lookback = &candles[candles.len().saturating_sub(30)..];
    let swing_hi = lookback.iter().map(|c| c.high).fold(last_px, f64::max);
    let swing_lo = lookback.iter().map(|c| c.low).fold(last_px, f64::min);

    let near_sup = support
        .filter(|&s| s > 0.0 && s < last_px && last_px - s <= atr * 4.0)
        .unwrap_or((last_px - 0.85 * atr).max(swing_lo * 0.995));
    let near_res = resistance
        .filter(|&r| r > last_px && r - last_px <= atr * 4.0)
        .unwrap_or((last_px + 0.85 * atr).min(swing_hi * 1.005));

    // 1. Bullish (看涨): pullback retest -> Target 1 -> continuation -> Target 2
    let bull_retest = (last_px - 0.55 * atr)
        .max(near_sup.min(last_px - 0.25 * atr))
        .max(last_px * 0.2);
    let bull_inval = (bull_retest - 0.95 * atr).max(last_px * 0.05);
    let bull_t1 = (last_px + 1.45 * atr).max(near_res);
    let bull_t2 = bull_t1 + 1.15 * atr;
    let bull_mid_pb = bull_t1 - 0.55 * atr;
    let bullish = ScenarioPath {
        mode: ProjectionMode::Bullish,
        waypoints: [
            (0.0, last_px),
            (0.24, bull_retest),
            (0.56, bull_t1),
            (0.76, bull_mid_pb.max(last_px + 0.2 * atr)),
            (1.0, bull_t2),
        ],
        invalidation: bull_inval,
        retest: bull_retest,
        target1: bull_t1,
        target2: bull_t2,
    };

    // 2. Range (震荡): oscillation between upper resistance and lower support
    let rng_hi = (last_px + 1.05 * atr).max(near_res);
    let rng_lo = (last_px - 1.05 * atr).min(near_sup).max(last_px * 0.1);
    let rng_mid = (rng_hi + rng_lo) * 0.5;
    let rng_inval = (rng_lo - 0.75 * atr).max(last_px * 0.05);
    let range = ScenarioPath {
        mode: ProjectionMode::Range,
        waypoints: [
            (0.0, last_px),
            (0.25, rng_hi),
            (0.55, rng_lo),
            (0.80, rng_mid + (rng_hi - rng_lo) * 0.28),
            (1.0, rng_mid),
        ],
        invalidation: rng_inval,
        retest: rng_mid,
        target1: rng_hi,
        target2: rng_lo,
    };

    // 3. Bearish (看跌): counter-rally retest (反抽) -> Target 1 -> bounce -> Target 2
    let bear_retest = (last_px + 0.55 * atr).min(near_res.max(last_px + 0.25 * atr));
    let bear_inval = bear_retest + 0.95 * atr;
    let bear_t1 = (last_px - 1.45 * atr).min(near_sup).max(last_px * 0.15);
    let bear_t2 = (bear_t1 - 1.15 * atr).max(last_px * 0.05);
    let bear_mid_bounce = (bear_t1 + 0.55 * atr).min(last_px - 0.2 * atr);
    let bearish = ScenarioPath {
        mode: ProjectionMode::Bearish,
        waypoints: [
            (0.0, last_px),
            (0.24, bear_retest),
            (0.56, bear_t1),
            (0.76, bear_mid_bounce),
            (1.0, bear_t2),
        ],
        invalidation: bear_inval,
        retest: bear_retest,
        target1: bear_t1,
        target2: bear_t2,
    };

    Some([bullish, range, bearish])
}

#[allow(clippy::too_many_arguments)]
fn draw_projection_overlay(
    painter: &egui::Painter,
    candle_rect: Rect,
    plot: Rect,
    now_x: f32,
    scenarios: &[ScenarioPath; 3],
    cfg: ProjectionConfig,
    y: &dyn Fn(f64) -> f32,
) {
    let future_right = (plot.right() - 6.0).max(now_x + 36.0);
    // Reserve right 108px for callout labels if wide enough, keeping trajectory crisp on the left portion.
    let label_zone_w = ((future_right - now_x) * 0.42).clamp(64.0, 108.0);
    let path_end_x = (future_right - label_zone_w).max(now_x + 28.0);

    // 1. Vertical dashed divider right at current bar ("now")
    painter.extend(egui::Shape::dashed_line(
        &[pos2(now_x, candle_rect.top()), pos2(now_x, plot.bottom())],
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(180, 190, 210, 120)),
        3.0,
        3.5,
    ));

    let active_idx = match cfg.mode {
        ProjectionMode::Bullish => 0,
        ProjectionMode::Range => 1,
        ProjectionMode::Bearish => 2,
    };
    let mode_color = |m: ProjectionMode| match m {
        ProjectionMode::Bullish => Color32::from_rgb(46, 204, 148),
        ProjectionMode::Range => Color32::from_rgb(98, 200, 245),
        ProjectionMode::Bearish => Color32::from_rgb(242, 92, 134),
    };

    let clamp_y = |v: f64| y(v).clamp(candle_rect.top() + 8.0, candle_rect.bottom() - 8.0);
    let to_pts = |s: &ScenarioPath| -> Vec<Pos2> {
        s.waypoints
            .iter()
            .map(|(t, p)| pos2(now_x + (path_end_x - now_x) * *t, clamp_y(*p)))
            .collect()
    };

    // 2. If overlay_all is enabled, draw the two non-active trajectories softly underneath
    if cfg.overlay_all {
        for (i, sc) in scenarios.iter().enumerate() {
            if i == active_idx {
                continue;
            }
            let c = mode_color(sc.mode);
            let soft = Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 95);
            let pts = to_pts(sc);
            painter.extend(egui::Shape::dashed_line(&pts, Stroke::new(1.1_f32, soft), 3.0, 3.0));
            if let Some(&last_pt) = pts.last() {
                painter.circle_filled(last_pt, 2.2, soft);
            }
        }
    }

    // 3. Draw active scenario zones, horizontal reference lines, trajectory, arrowhead, and callout tags
    let active = &scenarios[active_idx];
    let col = mode_color(active.mode);
    let inval_col = Color32::from_rgb(246, 70, 93);
    let retest_col = Color32::from_rgb(186, 138, 255);
    let t1_col = if active.mode == ProjectionMode::Bearish {
        Color32::from_rgb(104, 214, 198)
    } else {
        col
    };
    let t2_col = Color32::from_rgb(86, 224, 186);

    let y_now = clamp_y(active.waypoints[0].1);
    let y_inv = clamp_y(active.invalidation);
    let y_ret = clamp_y(active.retest);
    let y_t1 = clamp_y(active.target1);
    let y_t2 = clamp_y(active.target2);

    // Subtle shaded invalidation (risk) and target (reward) zones
    let inv_rect = Rect::from_min_max(
        pos2(now_x, y_now.min(y_inv)),
        pos2(path_end_x, y_now.max(y_inv)),
    );
    painter.rect_filled(
        inv_rect,
        2.0,
        Color32::from_rgba_unmultiplied(246, 70, 93, 24),
    );
    let tgt_y_top = y_now.min(y_t1).min(y_t2);
    let tgt_y_bot = y_now.max(y_t1).max(y_t2);
    let tgt_rect = Rect::from_min_max(pos2(now_x, tgt_y_top), pos2(path_end_x, tgt_y_bot));
    painter.rect_filled(
        tgt_rect,
        2.0,
        Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 20),
    );

    // Horizontal dashed levels across future projection zone
    let levels: [(&str, f64, f32, Color32); 4] = match active.mode {
        ProjectionMode::Bullish => [
            ("目标 2", active.target2, y_t2, t2_col),
            ("目标 1", active.target1, y_t1, t1_col),
            ("回踩", active.retest, y_ret, retest_col),
            ("失效", active.invalidation, y_inv, inval_col),
        ],
        ProjectionMode::Bearish => [
            ("失效", active.invalidation, y_inv, inval_col),
            ("反抽", active.retest, y_ret, retest_col),
            ("目标 1", active.target1, y_t1, t1_col),
            ("目标 2", active.target2, y_t2, t2_col),
        ],
        ProjectionMode::Range => [
            ("压力", active.target1, y_t1, inval_col),
            ("中轴", active.retest, y_ret, retest_col),
            ("支撑", active.target2, y_t2, t2_col),
            ("失效", active.invalidation, y_inv, Color32::from_rgb(240, 185, 11)),
        ],
    };

    for &(_, _, ly, lc) in &levels {
        painter.extend(egui::Shape::dashed_line(
            &[pos2(now_x, ly), pos2(future_right, ly)],
            Stroke::new(0.9_f32, Color32::from_rgba_unmultiplied(lc.r(), lc.g(), lc.b(), 145)),
            3.0,
            3.0,
        ));
    }

    // Active scenario dashed path + hollow waypoint circles + directional arrowhead
    let pts = to_pts(active);
    painter.extend(egui::Shape::dashed_line(
        &pts,
        Stroke::new(1.8_f32, col),
        4.0,
        3.0,
    ));
    // Anchor circle at "now"
    painter.circle(
        pts[0],
        3.2,
        Color32::from_rgb(16, 18, 28),
        Stroke::new(1.6_f32, Color32::WHITE),
    );
    // Intermediate pivot circles
    for &p in &pts[1..pts.len() - 1] {
        painter.circle(
            p,
            3.1,
            Color32::from_rgb(16, 18, 28),
            Stroke::new(1.5_f32, col),
        );
    }
    // Arrowhead at final waypoint
    if pts.len() >= 2 {
        let p_prev = pts[pts.len() - 2];
        let p_tip = pts[pts.len() - 1];
        let dir = (p_tip - p_prev).normalized();
        if dir.length_sq() > 0.01 {
            let perp = vec2(-dir.y, dir.x);
            let arrow_len = 8.0_f32;
            let arrow_w = 4.2_f32;
            let base = p_tip - dir * arrow_len;
            painter.add(egui::Shape::convex_polygon(
                vec![p_tip, base + perp * arrow_w, base - perp * arrow_w],
                col,
                Stroke::NONE,
            ));
        }
    }

    // Right-aligned callout tags with anti-overlap vertical layout
    let mut sorted: Vec<(&str, f64, f32, Color32)> = levels.to_vec();
    sorted.sort_by(|a, b| a.2.total_cmp(&b.2));
    let tag_h = 16.0_f32;
    let mut placed_y: Vec<f32> = Vec::with_capacity(sorted.len());
    for &(_, _, raw_y, _) in &sorted {
        let mut cy = raw_y.clamp(candle_rect.top() + tag_h * 0.5 + 2.0, candle_rect.bottom() - tag_h * 0.5 - 2.0);
        if let Some(&prev) = placed_y.last() {
            if cy < prev + tag_h + 2.0 {
                cy = prev + tag_h + 2.0;
            }
        }
        placed_y.push(cy);
    }
    // Pull back up from bottom if overflowed
    let max_cy = candle_rect.bottom() - tag_h * 0.5 - 2.0;
    for idx in (0..placed_y.len()).rev() {
        if placed_y[idx] > max_cy {
            placed_y[idx] = max_cy;
        }
        if idx > 0 && placed_y[idx - 1] > placed_y[idx] - tag_h - 2.0 {
            placed_y[idx - 1] = (placed_y[idx] - tag_h - 2.0).max(candle_rect.top() + tag_h * 0.5 + 2.0);
        }
    }

    for (idx, &(lbl, val, _, lc)) in sorted.iter().enumerate() {
        let cy = placed_y[idx];
        let txt = format!("{lbl} {}", price(val));
        let galley = painter.layout_no_wrap(txt, FontId::proportional(9.5), lc);
        let box_w = (galley.size().x + 10.0).min(future_right - now_x - 4.0);
        let box_rect = Rect::from_min_size(
            pos2(future_right - box_w, cy - tag_h * 0.5),
            vec2(box_w, tag_h),
        );
        painter.rect(
            box_rect,
            4.0,
            Color32::from_rgba_premultiplied(16, 15, 26, 224),
            Stroke::new(0.9_f32, Color32::from_rgba_unmultiplied(lc.r(), lc.g(), lc.b(), 185)),
            egui::StrokeKind::Inside,
        );
        painter.galley(
            pos2(box_rect.left() + 5.0, cy - galley.size().y * 0.5),
            galley,
            lc,
        );
    }
}

pub struct Chart {
    candles: Vec<Candle>,
    averages: [Vec<Option<f64>>; 4],
    live_levels: (Option<f64>, Option<f64>),
    closed_levels: (Option<f64>, Option<f64>),
    closed_key: Option<(usize, i64)>,
    cached_synthesis: Option<analysis::Synthesis>,
    cached_reports: HashMap<analysis::Method, Vec<String>>,
    cached_overlay: patterns::StructureOverlay,
    overlay_log_scale: bool,
    cached_wyckoff_box: Option<(usize, usize, f64, f64)>,
    // Strict cutoff-isolated historical replay cache (populated when `pan_offset > 0`).
    replay_key: Option<(usize, i64, bool)>,
    replay_levels: (Option<f64>, Option<f64>),
    replay_overlay: patterns::StructureOverlay,
    replay_wyckoff_box: Option<(usize, usize, f64, f64)>,
    source: String,
    bars: usize,
    pan_offset: usize,
    pan_accum_px: f32,
    failed: bool,
    instrument_missing: bool,
    updated_at: Option<std::time::Instant>,
}

impl Default for Chart {
    fn default() -> Self {
        Self {
            candles: Vec::new(),
            averages: Default::default(),
            live_levels: (None, None),
            closed_levels: (None, None),
            closed_key: None,
            cached_synthesis: None,
            cached_reports: HashMap::new(),
            cached_overlay: patterns::StructureOverlay::default(),
            overlay_log_scale: false,
            cached_wyckoff_box: None,
            replay_key: None,
            replay_levels: (None, None),
            replay_overlay: patterns::StructureOverlay::default(),
            replay_wyckoff_box: None,
            source: String::new(),
            bars: DEFAULT_BARS,
            pan_offset: 0,
            pan_accum_px: 0.0,
            failed: false,
            instrument_missing: false,
            updated_at: None,
        }
    }
}

pub type ReplaySnapshot = (
    (Option<f64>, Option<f64>),
    patterns::StructureOverlay,
    Option<(usize, usize, f64, f64)>,
);

impl Chart {
    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn candles(&self) -> &[Candle] {
        &self.candles
    }

    pub fn closed_key(&self) -> Option<(usize, i64)> {
        self.closed_key
    }

    pub fn layer_status(&self) -> (bool, bool, bool, bool, bool, bool) {
        let (overlay, wbox) = if self.pan_offset > 0 && self.replay_key.is_some() {
            (&self.replay_overlay, self.replay_wyckoff_box)
        } else {
            (&self.cached_overlay, self.cached_wyckoff_box)
        };
        (
            wbox.is_some(),
            overlay.channel.is_some(),
            !overlay.fvgs.is_empty(),
            overlay.dual_fib_prz.is_some(),
            overlay.broadening.is_some(),
            overlay.wolfe.is_some(),
        )
    }

    /// Computes strict cutoff-isolated support/resistance, patterns, and Wyckoff box using ONLY
    /// `candles[..cutoff]` so historical replay never peeks at future candles.
    pub fn replay_snapshot(
        candles: &[Candle],
        cutoff: usize,
        log_scale: bool,
    ) -> ReplaySnapshot {
        let cut = cutoff.min(candles.len());
        let slice = &candles[..cut];
        if slice.is_empty() {
            return ((None, None), patterns::StructureOverlay::default(), None);
        }
        let lv = levels(slice);
        let overlay = if slice.len() >= 20 {
            patterns::detect_overlay_scaled(slice, log_scale)
        } else {
            patterns::StructureOverlay::default()
        };
        let wbox = wyckoff::range_window(slice);
        (lv, overlay, wbox)
    }

    fn refresh_replay_cache(&mut self) {
        if self.pan_offset == 0 {
            self.replay_key = None;
            return;
        }
        let end = self.candles.len().saturating_sub(self.pan_offset);
        let stamp = end
            .checked_sub(1)
            .and_then(|i| self.candles.get(i))
            .map_or(0, |b| b.stamp);
        let key = (end, stamp, self.overlay_log_scale);
        if self.replay_key == Some(key) {
            return;
        }
        let (lv, ov, wb) = Self::replay_snapshot(&self.candles, end, self.overlay_log_scale);
        self.replay_levels = lv;
        self.replay_overlay = ov;
        self.replay_wyckoff_box = wb;
        self.replay_key = Some(key);
    }

    pub fn ensure_overlay_scale(&mut self, log_scale: bool) {
        if self.overlay_log_scale == log_scale {
            return;
        }
        self.overlay_log_scale = log_scale;
        let closed = &self.candles[..self.candles.len().saturating_sub(1)];
        if closed.len() >= 20 {
            self.cached_overlay = patterns::detect_overlay_scaled(closed, log_scale);
        }
        self.replay_key = None;
        self.refresh_replay_cache();
    }

    pub fn clear(&mut self) {
        self.candles.clear();
        self.averages.iter_mut().for_each(Vec::clear);
        self.live_levels = (None, None);
        self.closed_levels = (None, None);
        self.closed_key = None;
        self.cached_synthesis = None;
        self.cached_reports.clear();
        self.cached_overlay = patterns::StructureOverlay::default();
        self.cached_wyckoff_box = None;
        self.replay_key = None;
        self.replay_levels = (None, None);
        self.replay_overlay = patterns::StructureOverlay::default();
        self.replay_wyckoff_box = None;
        self.source.clear();
        self.pan_offset = 0;
        self.pan_accum_px = 0.0;
        self.failed = false;
        self.instrument_missing = false;
        self.updated_at = None;
    }

    pub fn mark_missing(&mut self) {
        self.clear();
        self.failed = true;
        self.instrument_missing = true;
    }

    pub fn update(&mut self, source: String, candles: Vec<Candle>) {
        self.instrument_missing = false;
        self.failed = candles.is_empty();
        if self.failed {
            return;
        }
        let can_incremental = !self.candles.is_empty()
            && self.source == source
            && candles.len() >= self.candles.len()
            && candles.len() - self.candles.len() <= 2
            && self.candles.len() >= 2
            && self.candles[0].stamp == candles[0].stamp
            && self.candles[self.candles.len() - 2].stamp
                == candles[self.candles.len() - 2].stamp
            && self.candles[self.candles.len() - 2].close
                == candles[self.candles.len() - 2].close;

        if can_incremental {
            let start = self.candles.len() - 1;
            for (slot, (period, _, _)) in EMA_STYLES.into_iter().enumerate() {
                update_ema_tail(&mut self.averages[slot], &candles, period, start);
            }
        } else {
            self.averages = EMA_STYLES.map(|(period, _, _)| ema(&candles, period));
        }

        self.candles = candles;
        self.source = source;
        self.updated_at = Some(std::time::Instant::now());
        self.live_levels = levels(&self.candles);
        let max_pan = self.candles.len().saturating_sub(self.bars);
        self.pan_offset = self.pan_offset.min(max_pan);

        let closed = &self.candles[..self.candles.len().saturating_sub(1)];
        let next_key = closed.last().map(|bar| (closed.len(), bar.stamp));
        if next_key != self.closed_key {
            self.closed_levels = levels(closed);
            self.closed_key = next_key;
            self.cached_synthesis = None;
            self.cached_reports.clear();
            self.cached_overlay = patterns::detect_overlay_scaled(closed, self.overlay_log_scale);
            self.cached_wyckoff_box = wyckoff::range_window(closed);
        }
        self.refresh_replay_cache();
    }

    pub fn closed_candles(&self) -> &[Candle] {
        &self.candles[..self.candles.len().saturating_sub(1)]
    }

    pub fn analysis_facts(&mut self, method: analysis::Method) -> Vec<String> {
        if let Some(cached) = self.cached_reports.get(&method) {
            return cached.clone();
        }
        let closed = self.closed_candles();
        let report = analysis::report(
            method,
            closed,
            self.closed_averages(closed.len()),
            self.closed_levels,
        );
        self.cached_reports.insert(method, report.clone());
        report
    }

    pub fn synthesis(&mut self) -> Option<analysis::Synthesis> {
        if let Some(cached) = &self.cached_synthesis {
            return Some(cached.clone());
        }
        let closed = self.closed_candles();
        let summary = analysis::synthesis(
            closed,
            self.closed_averages(closed.len()),
            self.closed_levels,
        )?;
        self.cached_synthesis = Some(summary.clone());
        Some(summary)
    }

    fn closed_averages(&self, count: usize) -> [Option<f64>; 4] {
        std::array::from_fn(|i| {
            self.averages[i]
                .get(count.checked_sub(1)?)
                .copied()
                .flatten()
        })
    }

    pub fn analysis_ready(&self) -> bool {
        !self.failed
            && self
                .updated_at
                .is_some_and(|stamp| stamp.elapsed().as_secs() <= 15)
    }

    pub fn latest_bar_stamp(&self) -> Option<i64> {
        self.candles.last().map(|c| c.stamp)
    }

    pub fn reset_zoom(&mut self) {
        self.bars = DEFAULT_BARS;
        self.pan_offset = 0;
        self.pan_accum_px = 0.0;
        self.replay_key = None;
    }

    pub fn zoom(&mut self, inward: bool) {
        self.bars = if inward {
            (self.bars * 4 / 5).max(MIN_BARS)
        } else {
            (self.bars * 5).div_ceil(4).min(MAX_BARS)
        };
        let max_pan = self.candles.len().saturating_sub(self.bars);
        self.pan_offset = self.pan_offset.min(max_pan);
        self.refresh_replay_cache();
    }

    /// Pan horizontally through historical candles (drag right = look earlier into history).
    pub fn pan(&mut self, delta_x: f32, plot_width: f32) {
        if self.candles.len() <= self.bars || plot_width <= 1.0 {
            return;
        }
        let bar_px = (plot_width / self.bars as f32).max(1.0);
        self.pan_accum_px += delta_x;
        let step = (self.pan_accum_px / bar_px).trunc() as isize;
        if step != 0 {
            self.pan_accum_px -= step as f32 * bar_px;
            let max_pan = self.candles.len().saturating_sub(self.bars) as isize;
            let next = (self.pan_offset as isize + step).clamp(0, max_pan);
            self.pan_offset = next as usize;
            self.refresh_replay_cache();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        canvas: &Board,
        plot: Rect,
        pointer: Option<Pos2>,
        empty: bool,
        period: Period,
        layers: StructureLayers,
        ema_layers: EmaLayers,
        log_scale: bool,
        trade_plan: Option<&crate::resonance::TradePlan>,
        projection: ProjectionConfig,
    ) {
        let time_format = period.time_format();
        let font = FontId::proportional(10.0);
        let pixels = canvas.painter.ctx().pixels_per_point();
        let is_replay = self.pan_offset > 0 && self.replay_key.is_some();
        let (support, resistance) = if is_replay {
            self.replay_levels
        } else {
            self.live_levels
        };
        let active_overlay = if is_replay {
            &self.replay_overlay
        } else {
            &self.cached_overlay
        };
        let active_wyckoff_box = if is_replay {
            self.replay_wyckoff_box
        } else {
            self.cached_wyckoff_box
        };

        let end = self.candles.len().saturating_sub(self.pan_offset);
        let first = end.saturating_sub(self.bars);
        let visible = if end > first {
            &self.candles[first..end]
        } else {
            &[][..]
        };

        let show_projection = projection.enabled && self.pan_offset == 0 && visible.len() >= 2;
        let future_slots = if show_projection {
            (visible.len() as f32 * 0.36).clamp(projection.bars_ahead as f32, 34.0)
        } else {
            0.0
        };

        // Determine hovered bar index early so the top EMA legend reflects live/hovered EMA values.
        let hover_idx = pointer.and_then(|pt| {
            if visible.is_empty() || !plot.contains(pt) {
                return None;
            }
            let width = plot.width() / (visible.len() as f32 + future_slots);
            let idx = ((pt.x - plot.left()).max(0.0) / width) as usize;
            (idx < visible.len()).then_some(idx)
        });
        let inspect_global = hover_idx
            .map(|i| first + i)
            .or_else(|| visible.len().checked_sub(1).map(|last| first + last));

        // Top indicator legend with live EMA numeric readouts (only enabled EMAs).
        let mut cursor_x = 17.0;
        for (i, (ema_period, color, width)) in EMA_STYLES.into_iter().enumerate() {
            if !ema_layers.enabled(i) {
                continue;
            }
            let val = inspect_global.and_then(|g| self.averages[i].get(g).copied().flatten());
            let active_color = if self.candles.is_empty() || val.is_some() {
                color
            } else {
                crate::MUTED
            };
            canvas.line(
                &[(cursor_x, 66.5), (cursor_x + 10.0, 66.5)],
                active_color,
                (width / pixels).max(1.2),
            );
            let text = match val {
                Some(v) => format!("EMA{ema_period} {}", price(v)),
                None => format!("EMA{ema_period}"),
            };
            canvas.text(cursor_x + 14.0, 60.0, text, 9.8, active_color);
            cursor_x += if val.is_some() { 112.0 } else { 64.0 };
        }
        if cursor_x < plot.right() - 90.0 {
            canvas.text(cursor_x + 4.0, 60.0, "支撑", 9.8, SUPPORT);
            canvas.text(cursor_x + 34.0, 60.0, "压力", 9.8, RESISTANCE);
            let mut lx = cursor_x + 68.0;
            for (enabled, has_data, label, color, step) in [
                (
                    layers.wyckoff_box,
                    active_wyckoff_box.is_some(),
                    "箱体",
                    crate::ACCENT_LAVENDER,
                    32.0,
                ),
                (
                    layers.channel,
                    active_overlay.channel.is_some(),
                    "通道中轴",
                    CHANNEL_GOLD,
                    50.0,
                ),
                (
                    layers.fvg,
                    !active_overlay.fvgs.is_empty(),
                    "FVG",
                    GAIN,
                    30.0,
                ),
                (
                    layers.dual_fib_prz,
                    active_overlay.dual_fib_prz.is_some(),
                    "PRZ红框",
                    PRZ_RED,
                    48.0,
                ),
                (
                    layers.trade_plan,
                    trade_plan.is_some(),
                    "挂单计划",
                    SUPPORT,
                    50.0,
                ),
                (
                    layers.broadening,
                    active_overlay.broadening.is_some(),
                    "扩散楔形",
                    crate::ACCENT_CYAN,
                    50.0,
                ),
                (
                    layers.wolfe_wave,
                    active_overlay.wolfe.is_some(),
                    "沃尔夫1-5",
                    WOLFE_WHITE,
                    56.0,
                ),
                (
                    layers.epa_target,
                    active_overlay.wolfe.is_some(),
                    "1-4 EPA",
                    EPA_PINK,
                    48.0,
                ),
            ] {
                if enabled && has_data && lx + step < plot.right() {
                    canvas.text(lx, 60.0, label, 9.8, color);
                    lx += step;
                }
            }
            if is_replay && lx + 115.0 < plot.right() {
                if let Some(last_vis) = visible.last() {
                    canvas.text(
                        lx + 4.0,
                        60.0,
                        format!("⏪ 历史回放(截止 {})", beijing(last_vis.stamp, "%m-%d %H:%M")),
                        9.5,
                        crate::ACCENT_AMBER,
                    );
                }
            }
        }

        if visible.is_empty() {
            canvas.painter.rect(
                plot,
                13.0,
                crate::WELL,
                Stroke::new(1.0_f32, crate::BORDER_SUBTLE),
                egui::StrokeKind::Inside,
            );
            canvas.text(
                28.0,
                125.0,
                if empty {
                    "请选择或输入币种"
                } else if self.instrument_missing {
                    "当前市场没有该交易对，请切换币种或交易所"
                } else if self.failed {
                    "暂无该币种 K 线，正在重试"
                } else {
                    "正在读取 K 线…"
                },
                13.0,
                DIM,
            );
            return;
        }

        // Split plot into main candlestick pane (78%) + bottom volume histogram pane (22%) when volume exists.
        let has_volume = visible.iter().any(|c| c.volume.is_some_and(|v| v > 0.0));
        let (candle_rect, vol_rect) = if has_volume && plot.height() >= 150.0 {
            let split_y = plot.bottom() - (plot.height() * 0.21).clamp(36.0, 74.0);
            (
                Rect::from_min_max(plot.min, pos2(plot.right(), split_y - 3.0)),
                Some(Rect::from_min_max(pos2(plot.left(), split_y + 2.0), plot.max)),
            )
        } else {
            (plot, None)
        };

        // Compute Y scale for visible candles + visible EMA points + support/resistance.
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        let (mut min_idx, mut max_idx) = (0_usize, 0_usize);
        for (i, candle) in visible.iter().enumerate() {
            if candle.low < low {
                low = candle.low;
                min_idx = i;
            }
            if candle.high > high {
                high = candle.high;
                max_idx = i;
            }
        }
        for level in self
            .averages
            .iter()
            .enumerate()
            .filter(|(i, _)| ema_layers.enabled(*i))
            .flat_map(|(_, line)| line[first..end].iter().flatten())
            .copied()
            .chain([support, resistance].into_iter().flatten())
        {
            low = low.min(level);
            high = high.max(level);
        }
        if layers.dual_fib_prz {
            if let Some(ref prz) = active_overlay.dual_fib_prz {
                let vis_span = (high - low).max(high * 0.02);
                if prz.primary.low >= low - vis_span * 0.35 && prz.primary.high <= high + vis_span * 0.35 {
                    low = low.min(prz.primary.low);
                    high = high.max(prz.primary.high);
                }
            }
        }
        if layers.trade_plan {
            if let Some(tp) = trade_plan {
                let vis_span = (high - low).max(high * 0.02);
                for lv in [tp.ambush_entry, tp.stop_loss, tp.take_profit_1] {
                    if lv > 0.0 && lv >= low - vis_span * 0.45 && lv <= high + vis_span * 0.45 {
                        low = low.min(lv);
                        high = high.max(lv);
                    }
                }
            }
        }
        let projection_scenarios = if show_projection {
            compute_projection_scenarios(visible, support, resistance)
        } else {
            None
        };
        if let Some(ref scenarios) = projection_scenarios {
            let active_idx = match projection.mode {
                ProjectionMode::Bullish => 0,
                ProjectionMode::Range => 1,
                ProjectionMode::Bearish => 2,
            };
            let sc = &scenarios[active_idx];
            let vis_span = (high - low).max(high * 0.02);
            for lv in [sc.invalidation, sc.retest, sc.target1, sc.target2] {
                if lv > 0.0 && lv >= low - vis_span * 0.45 && lv <= high + vis_span * 0.45 {
                    low = low.min(lv);
                    high = high.max(lv);
                }
            }
        }
        let padding = ((high - low) * 0.08).max(high * 0.00001).max(1e-12);
        let lin_low = low - padding;
        let lin_high = high + padding;
        let log_active = log_scale && low > 0.0 && high > low;
        let (ln_low, ln_high) = if log_active {
            let l0 = low.max(1e-12).ln();
            let l1 = high.max(low * 1.0001).ln();
            let lp = ((l1 - l0) * 0.08).max(1e-4);
            (l0 - lp, l1 + lp)
        } else {
            (0.0, 1.0)
        };
        let width = plot.width() / (visible.len() as f32 + future_slots);
        let x = |i: usize| plot.left() + (i as f32 + 0.5) * width;
        let y = |value: f64| {
            let ratio = if log_active {
                (value.max(1e-12).ln() - ln_low) / (ln_high - ln_low)
            } else {
                (value - lin_low) / (lin_high - lin_low)
            };
            candle_rect.bottom() - ratio as f32 * candle_rect.height()
        };
        let price_at_y = |py: f32| {
            let ratio = ((candle_rect.bottom() - py) / candle_rect.height()) as f64;
            if log_active {
                (ln_low + ratio * (ln_high - ln_low)).clamp(-30.0, 30.0).exp()
            } else {
                lin_low + ratio * (lin_high - lin_low)
            }
        };

        // Recessed frosted-glass chart container with smooth concentric corners.
        canvas.painter.rect(
            plot,
            13.0,
            crate::WELL,
            Stroke::new(1.0_f32, crate::BORDER_SUBTLE),
            egui::StrokeKind::Inside,
        );
        let painter = canvas.painter.with_clip_rect(plot.shrink(3.0));

        // 4 horizontal price gridlines + right price axis.
        for i in 0..=4 {
            let t = f64::from(i) / 4.0;
            let value = if log_active {
                (ln_low + (ln_high - ln_low) * t).exp()
            } else {
                lin_low + (lin_high - lin_low) * t
            };
            let level_y = y(value);
            painter.hline(
                plot.x_range(),
                level_y,
                Stroke::new(0.6_f32, crate::GRID_LINE),
            );
            canvas.painter.text(
                pos2(plot.right() + 6.0, level_y),
                Align2::LEFT_CENTER,
                price(value),
                font.clone(),
                crate::MUTED,
            );
        }

        // Subtle vertical time gridlines + evenly spaced bottom time ticks.
        let tick_count = 4_usize.min(visible.len().saturating_sub(1)).max(1);
        for t in 0..=tick_count {
            let idx = (t * (visible.len() - 1)) / tick_count;
            let tx = x(idx);
            if t > 0 && t < tick_count {
                painter.vline(
                    tx,
                    plot.y_range(),
                    Stroke::new(0.5_f32, Color32::from_rgb(29, 26, 44)),
                );
            }
            let align = if t == 0 {
                Align2::LEFT_TOP
            } else if t == tick_count {
                Align2::RIGHT_TOP
            } else {
                Align2::CENTER_TOP
            };
            let label = if t == tick_count && self.failed {
                "旧行情 · 重试中".into()
            } else {
                beijing(visible[idx].stamp, time_format)
            };
            canvas.painter.text(
                pos2(
                    if t == 0 {
                        plot.left()
                    } else if t == tick_count {
                        plot.right()
                    } else {
                        tx
                    },
                    plot.bottom() + 5.0,
                ),
                align,
                label,
                font.clone(),
                crate::MUTED,
            );
        }

        // Subtle translucent violet-rose gradient area sheen under closing price (echoes reference area charts).
        if visible.len() > 1 {
            let mut mesh = egui::epaint::Mesh::default();
            let bottom_y = candle_rect.bottom();
            let top_a = Color32::from_rgba_unmultiplied(138, 118, 252, 26);
            let top_b = Color32::from_rgba_unmultiplied(236, 140, 198, 24);
            let bot_c = Color32::from_rgba_unmultiplied(138, 118, 252, 0);
            let denom = (visible.len() - 1).max(1) as f32;
            for (i, bar) in visible.iter().enumerate() {
                let cx = x(i);
                let cy = y(bar.close).clamp(candle_rect.top(), bottom_y);
                let t = i as f32 / denom;
                let top_c = crate::lerp_color(top_a, top_b, t);
                let base = mesh.vertices.len() as u32;
                mesh.colored_vertex(pos2(cx, cy), top_c);
                mesh.colored_vertex(pos2(cx, bottom_y), bot_c);
                if i > 0 {
                    mesh.add_triangle(base - 2, base - 1, base);
                    mesh.add_triangle(base - 1, base + 1, base);
                }
            }
            painter.add(egui::Shape::mesh(mesh));
        }

        // TradingView-style FVG (Fair Value Gap) boxes drawn underneath candlesticks:
        // solid translucent fill + thin 1px solid border + 50% CE dashed midline, anchored
        // flush at the displacement candle (Candle 2) and extending to the live candle.
        let x_global = |g: usize| plot.left() + (g as f32 - first as f32 + 0.5) * width;
        if layers.fvg {
            let live_bar = (!is_replay).then(|| self.candles.last()).flatten();
            let right_edge = (x_global(end.saturating_sub(1)) + width * 0.5).min(plot.right());
            for zone in &active_overlay.fvgs {
                if zone.start_idx >= end {
                    continue;
                }
                let mut top = zone.top;
                let mut bottom = zone.bottom;
                if let Some(live) = live_bar {
                    if zone.bullish {
                        top = top.min(live.low);
                    } else {
                        bottom = bottom.max(live.high);
                    }
                }
                if top <= bottom {
                    continue;
                }
                let x0 = (x_global(zone.start_idx) - width * 0.5).max(plot.left());
                let x1 = right_edge.max(x0 + 2.0);
                let y_top = y(top);
                let y_bot = y(bottom);
                let base_c = if zone.bullish { TV_FVG_BULL } else { TV_FVG_BEAR };
                let rect = Rect::from_min_max(pos2(x0, y_top), pos2(x1, y_bot));
                painter.rect(
                    rect,
                    0.0,
                    Color32::from_rgba_unmultiplied(base_c.r(), base_c.g(), base_c.b(), 38),
                    Stroke::new(
                        1.0_f32,
                        Color32::from_rgba_unmultiplied(base_c.r(), base_c.g(), base_c.b(), 115),
                    ),
                    egui::StrokeKind::Inside,
                );
                // 50% Consequent Encroachment (CE) dashed midline
                let ce_price = if log_active {
                    (top * bottom).sqrt()
                } else {
                    0.5 * (top + bottom)
                };
                let y_mid = y(ce_price);
                painter.extend(egui::Shape::dashed_line(
                    &[pos2(x0, y_mid), pos2(x1, y_mid)],
                    Stroke::new(
                        0.9_f32,
                        Color32::from_rgba_unmultiplied(base_c.r(), base_c.g(), base_c.b(), 165),
                    ),
                    4.0,
                    3.0,
                ));
                let box_h = (y_bot - y_top).abs();
                if box_h >= 10.0 {
                    let partial = zone.top < zone.orig_top - zone.formed_atr * 0.05
                        || zone.bottom > zone.orig_bottom + zone.formed_atr * 0.05;
                    let tag = if zone.touched_mid {
                        "FVG(触50%)"
                    } else if partial {
                        "FVG(部分回补)"
                    } else {
                        "FVG"
                    };
                    let label = if box_h >= 18.0 {
                        format!("{tag} {}–{} · CE {}", price(bottom), price(top), price(ce_price))
                    } else {
                        format!("{tag} {}–{}", price(bottom), price(top))
                    };
                    painter.text(
                        pos2(x1 - 5.0, y_mid),
                        Align2::RIGHT_CENTER,
                        label,
                        FontId::proportional(8.6),
                        Color32::from_rgba_unmultiplied(base_c.r(), base_c.g(), base_c.b(), 230),
                    );
                }
            }
        }

        // Candlesticks.
        let body_width = (width * 0.68).clamp(1.0, 15.0);
        for (i, bar) in visible.iter().enumerate() {
            let color = if bar.close >= bar.open { GAIN } else { LOSS };
            let cx = x(i);
            painter.vline(
                cx,
                y(bar.high)..=y(bar.low),
                Stroke::new((1.0 / pixels).max(0.8), color),
            );
            let top = y(bar.open.max(bar.close));
            let bottom = y(bar.open.min(bar.close)).max(top + (1.0 / pixels).max(1.0));
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(cx - body_width / 2.0, top),
                    pos2(cx + body_width / 2.0, bottom),
                ),
                1.2,
                color,
            );
        }

        // Visible high/low extreme markers (TradingView style).
        let draw_extreme = |idx: usize, val: f64, is_high: bool| {
            let cx = x(idx);
            let cy = y(val);
            let right_side = idx < visible.len() / 2;
            let text = format!("{} {}", if is_high { "高" } else { "低" }, price(val));
            let color = if is_high {
                Color32::from_rgb(206, 210, 228)
            } else {
                DIM
            };
            let dir = if right_side { 1.0 } else { -1.0 };
            painter.line_segment(
                [pos2(cx, cy), pos2(cx + dir * 10.0, cy)],
                Stroke::new(0.8_f32, crate::MUTED),
            );
            painter.text(
                pos2(cx + dir * 12.0, cy),
                if right_side {
                    Align2::LEFT_CENTER
                } else {
                    Align2::RIGHT_CENTER
                },
                text,
                FontId::proportional(9.5),
                color,
            );
        };
        draw_extreme(max_idx, visible[max_idx].high, true);
        if min_idx != max_idx {
            draw_extreme(min_idx, visible[min_idx].low, false);
        }

        // EMA curves (only enabled lines).
        for (slot, (line, (_, color, weight))) in self.averages.iter().zip(EMA_STYLES).enumerate() {
            if !ema_layers.enabled(slot) {
                continue;
            }
            let points: Vec<_> = line[first..end]
                .iter()
                .enumerate()
                .filter_map(|(i, value)| Some(pos2(x(i), y((*value)?))))
                .collect();
            if points.len() > 1 {
                painter.add(egui::Shape::line(
                    points,
                    Stroke::new((weight / pixels).max(1.0), color),
                ));
            }
        }

        // Optional structural overlays (each layer can be toggled independently or combined).
        if layers.any() {
            // 1) Wyckoff Box (Creek / Ice) — inclusive `[b0..=b1]` candle coverage, never spilling onto unclosed bar
            if layers.wyckoff_box {
                if let Some((b0, b1, ice, creek)) = active_wyckoff_box {
                    if b1 >= first && b0 < end {
                        let half_cov = width * 0.5;
                        let x0 = (x_global(b0) - half_cov).max(plot.left());
                        let x1 = (x_global(b1) + half_cov).min(plot.right());
                        if x1 > x0 + 1.0 {
                            let y_top = y(creek);
                            let y_bot = y(ice);
                            let box_rect = Rect::from_min_max(pos2(x0, y_top), pos2(x1, y_bot));
                            painter.rect_filled(
                                box_rect,
                                3.0,
                                Color32::from_rgba_unmultiplied(138, 118, 252, 16),
                            );
                            let stroke = Stroke::new(
                                (1.0 / pixels).max(0.9),
                                Color32::from_rgba_unmultiplied(192, 174, 255, 130),
                            );
                            painter.line_segment([pos2(x0, y_top), pos2(x1, y_top)], stroke);
                            painter.line_segment([pos2(x0, y_bot), pos2(x1, y_bot)], stroke);
                            painter.text(
                                pos2(x0 + 4.0, y_top - 2.0),
                                Align2::LEFT_BOTTOM,
                                format!("Creek {}", price(creek)),
                                FontId::proportional(9.0),
                                crate::ACCENT_LAVENDER,
                            );
                            painter.text(
                                pos2(x0 + 4.0, y_bot + 2.0),
                                Align2::LEFT_TOP,
                                format!("Ice {}", price(ice)),
                                FontId::proportional(9.0),
                                crate::ACCENT_LAVENDER,
                            );
                        }
                    }
                }
            }

            // 1.8) Parallel Trend Channel (solid upper/lower rails + 50% dashed midline)
            if layers.channel {
                if let Some(ref ch) = active_overlay.channel {
                    if ch.end_idx >= first && ch.start_idx < end {
                        let p_u0 = pos2(x_global(ch.start_idx), y(ch.upper_start));
                        let p_u1 = pos2(x_global(ch.end_idx), y(ch.upper_end));
                        let p_m0 = pos2(x_global(ch.start_idx), y(ch.mid_start));
                        let p_m1 = pos2(x_global(ch.end_idx), y(ch.mid_end));
                        let p_l0 = pos2(x_global(ch.start_idx), y(ch.lower_start));
                        let p_l1 = pos2(x_global(ch.end_idx), y(ch.lower_end));
                        let rail_stroke = Stroke::new(
                            (1.6 / pixels).max(1.3),
                            Color32::from_rgba_unmultiplied(245, 196, 108, 215),
                        );
                        let mid_stroke = Stroke::new(
                            (1.2 / pixels).max(1.0),
                            Color32::from_rgba_unmultiplied(245, 196, 108, 155),
                        );
                        painter.line_segment([p_u0, p_u1], rail_stroke);
                        painter.line_segment([p_l0, p_l1], rail_stroke);
                        painter.extend(egui::Shape::dashed_line(&[p_m0, p_m1], mid_stroke, 6.0, 4.0));
                        let mode_tag = if ch.log_fitted { "对数" } else { "" };
                        let right_x = p_u1.x.min(plot.right() - 4.0);
                        painter.text(
                            pos2(right_x, p_u1.y - 3.0),
                            Align2::RIGHT_BOTTOM,
                            format!("{mode_tag}通道上轨 {}", price(ch.upper_end)),
                            FontId::proportional(9.0),
                            CHANNEL_GOLD,
                        );
                        painter.text(
                            pos2(right_x, p_m1.y - 2.0),
                            Align2::RIGHT_BOTTOM,
                            format!("中轴 {}", price(ch.mid_end)),
                            FontId::proportional(8.8),
                            Color32::from_rgba_unmultiplied(245, 196, 108, 195),
                        );
                        painter.text(
                            pos2(right_x, p_l1.y + 3.0),
                            Align2::RIGHT_TOP,
                            format!("{mode_tag}通道下轨 {}", price(ch.lower_end)),
                            FontId::proportional(9.0),
                            CHANNEL_GOLD,
                        );
                    }
                }
            }

            // 1.9) Dual-Fibonacci Confluence PRZ Red Box (Blue X->A external ext × White A->B->C trend ext)
            if layers.dual_fib_prz {
                if let Some(ref prz) = active_overlay.dual_fib_prz {
                    let right_edge = (x_global(end.saturating_sub(1)) + width * 0.5).min(plot.right());
                    let px = pos2(x_global(prz.point_x.0), y(prz.point_x.1));
                    let pa = pos2(x_global(prz.point_a.0), y(prz.point_a.1));
                    let pb = pos2(x_global(prz.point_b.0), y(prz.point_b.1));
                    let pc = pos2(x_global(prz.point_c.0), y(prz.point_c.1));

                    // Blue X -> A anchor & Blue 100% (T1 S/R target) reference line
                    painter.extend(egui::Shape::dashed_line(
                        &[px, pa],
                        Stroke::new(1.1_f32, Color32::from_rgba_unmultiplied(88, 156, 255, 135)),
                        5.0,
                        4.0,
                    ));
                    let y_t1 = y(prz.target_t1);
                    let t1_x0 = px.x.max(plot.left());
                    if right_edge > t1_x0 + 8.0 {
                        painter.extend(egui::Shape::dashed_line(
                            &[pos2(t1_x0, y_t1), pos2(right_edge, y_t1)],
                            Stroke::new(0.95_f32, Color32::from_rgba_unmultiplied(88, 156, 255, 125)),
                            4.0,
                            4.0,
                        ));
                        painter.text(
                            pos2(right_edge - 4.0, y_t1 - 2.0),
                            Align2::RIGHT_BOTTOM,
                            format!("蓝100% 目标 {}", price(prz.target_t1)),
                            FontId::proportional(8.6),
                            Color32::from_rgba_unmultiplied(88, 156, 255, 210),
                        );
                    }

                    // White A -> B -> C wave skeleton
                    let white_stroke = Stroke::new(1.2_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 165));
                    painter.extend(egui::Shape::dashed_line(&[pa, pb], white_stroke, 5.0, 3.5));
                    painter.extend(egui::Shape::dashed_line(&[pb, pc], white_stroke, 5.0, 3.5));

                    for (idx_g, pt, lbl, col, above) in [
                        (prz.point_x.0, px, "X", PRZ_BLUE, !prz.bullish),
                        (prz.point_a.0, pa, "A", WOLFE_WHITE, prz.bullish),
                        (prz.point_b.0, pb, "B", WOLFE_WHITE, !prz.bullish),
                        (prz.point_c.0, pc, "C", WOLFE_WHITE, prz.bullish),
                    ] {
                        if idx_g >= first && idx_g < end {
                            painter.circle_filled(pt, 3.0, col);
                            let offset_y = if above { -10.0 } else { 10.0 };
                            painter.text(
                                pt + vec2(0.0, offset_y),
                                Align2::CENTER_CENTER,
                                lbl,
                                FontId::proportional(9.2),
                                col,
                            );
                        }
                    }

                    // Primary Red Box (PRZ Confluence Zone)
                    let box_x0 = pb.x.max(plot.left());
                    let box_x1 = right_edge.max(box_x0 + 18.0);
                    let mut y_hi = y(prz.primary.high);
                    let mut y_lo = y(prz.primary.low);
                    if (y_lo - y_hi).abs() < 6.0 {
                        let mid = 0.5 * (y_hi + y_lo);
                        y_hi = mid - 3.0;
                        y_lo = mid + 3.0;
                    }
                    let prz_rect = Rect::from_min_max(pos2(box_x0, y_hi), pos2(box_x1, y_lo));
                    painter.rect(
                        prz_rect,
                        0.0,
                        Color32::from_rgba_unmultiplied(PRZ_RED.r(), PRZ_RED.g(), PRZ_RED.b(), 34),
                        Stroke::new(2.0_f32, Color32::from_rgba_unmultiplied(PRZ_RED.r(), PRZ_RED.g(), PRZ_RED.b(), 238)),
                        egui::StrokeKind::Inside,
                    );
                    let ratio_lbl = format!(
                        "PRZ红框 {:.1}%×{:.1}% ({}–{})",
                        prz.primary.blue_ratio * 100.0,
                        prz.primary.white_ratio * 100.0,
                        price(prz.primary.low),
                        price(prz.primary.high),
                    );
                    painter.text(
                        pos2(box_x1 - 4.0, y_hi - 3.0),
                        Align2::RIGHT_BOTTOM,
                        ratio_lbl,
                        FontId::proportional(9.2),
                        PRZ_RED,
                    );

                    // Optional Secondary Defense Band (e.g. Dual 138.2% stop-hunt buffer)
                    if let Some(sec) = prz.secondary {
                        let sy_mid = y(0.5 * (sec.low + sec.high));
                        let sx0 = pc.x.max(plot.left());
                        if box_x1 > sx0 + 10.0 {
                            painter.extend(egui::Shape::dashed_line(
                                &[pos2(sx0, sy_mid), pos2(box_x1, sy_mid)],
                                Stroke::new(1.1_f32, Color32::from_rgba_unmultiplied(245, 158, 11, 180)),
                                4.0,
                                3.0,
                            ));
                            painter.text(
                                pos2(box_x1 - 4.0, sy_mid - 2.0),
                                Align2::RIGHT_BOTTOM,
                                format!(
                                    "防扫二档 {:.1}%×{:.1}% {}",
                                    sec.blue_ratio * 100.0,
                                    sec.white_ratio * 100.0,
                                    price(0.5 * (sec.low + sec.high)),
                                ),
                                FontId::proportional(8.6),
                                crate::ACCENT_AMBER,
                            );
                        }
                    }
                }
            }

            // 1.95) Actionable Spot Multi-Horizon TradePlan Projection (TrendBuy / RangeAccumulate / BearDefense)
            if layers.trade_plan {
                if let Some(tp) = trade_plan {
                    use crate::resonance::SpotMode;
                    let x0 = plot.right() - (plot.width() * 0.42).clamp(155.0, 290.0);
                    let x1 = plot.right() - 2.0;
                    let y_ent = y(tp.ambush_entry);
                    let y_sl = y(tp.stop_loss);
                    let y_tp1 = y(tp.take_profit_1);
                    let y_tp2 = y(tp.take_profit_2);
                    let y_def = y(tp.defense_add);

                    // Translucent Reward (green) & Risk/Defense (red) bands
                    let reward_rect = Rect::from_min_max(
                        pos2(x0, y_ent.min(y_tp1)),
                        pos2(x1, y_ent.max(y_tp1)),
                    );
                    painter.rect_filled(
                        reward_rect,
                        0.0,
                        Color32::from_rgba_unmultiplied(TV_FVG_BULL.r(), TV_FVG_BULL.g(), TV_FVG_BULL.b(), 20),
                    );
                    let risk_rect = Rect::from_min_max(
                        pos2(x0, y_ent.min(y_sl)),
                        pos2(x1, y_ent.max(y_sl)),
                    );
                    painter.rect_filled(
                        risk_rect,
                        0.0,
                        Color32::from_rgba_unmultiplied(TV_FVG_BEAR.r(), TV_FVG_BEAR.g(), TV_FVG_BEAR.b(), 22),
                    );

                    // Header pill showing exact Period + Horizon + Direction/Mode
                    let header_y = y_tp2.min(y_tp1).min(y_sl).max(candle_rect.top() + 14.0);
                    let header_color = match tp.mode {
                        SpotMode::TrendBuy => GAIN,
                        SpotMode::RangeAccumulate | SpotMode::ShortRange => crate::ACCENT_LAVENDER,
                        SpotMode::BearDefense | SpotMode::ShortCounter => crate::ACCENT_AMBER,
                        SpotMode::ShortTrend => LOSS,
                    };
                    painter.text(
                        pos2(x1 - 4.0, header_y - 3.0),
                        Align2::RIGHT_BOTTOM,
                        format!(
                            "{}·{} ({}) · 上限{:.0}%",
                            tp.period,
                            tp.horizon.label(),
                            tp.mode.label(),
                            tp.max_pct
                        ),
                        FontId::proportional(8.8),
                        header_color,
                    );

                    // Solid TP1 & SL, dashed TP2, cyan Ambush, amber Defense Add, optional white Confirm
                    painter.line_segment([pos2(x0, y_tp1), pos2(x1, y_tp1)], Stroke::new(1.5_f32, GAIN));
                    painter.extend(egui::Shape::dashed_line(
                        &[pos2(x0, y_tp2), pos2(x1, y_tp2)],
                        Stroke::new(1.1_f32, Color32::from_rgba_unmultiplied(GAIN.r(), GAIN.g(), GAIN.b(), 190)),
                        5.0,
                        3.5,
                    ));
                    painter.line_segment([pos2(x0, y_sl), pos2(x1, y_sl)], Stroke::new(1.5_f32, LOSS));
                    painter.extend(egui::Shape::dashed_line(
                        &[pos2(x0, y_ent), pos2(x1, y_ent)],
                        Stroke::new(1.5_f32, crate::ACCENT_CYAN),
                        6.0,
                        3.0,
                    ));
                    painter.extend(egui::Shape::dashed_line(
                        &[pos2(x0, y_def), pos2(x1, y_def)],
                        Stroke::new(1.1_f32, CHANNEL_GOLD),
                        3.5,
                        3.0,
                    ));
                    let (amb_lbl, def_lbl, sl_lbl, tp1_lbl, tp2_lbl, cfm_lbl) = match tp.mode {
                        SpotMode::TrendBuy => (
                            format!("一档低吸{:.0}%", tp.probe_pct),
                            format!("二档补仓+{:.0}%", tp.add_pct),
                            if tp.horizon.is_long_term() { "宽防守止损" } else { "防守止损" },
                            "止盈T1",
                            "主升T2",
                            format!("右侧确认{:.0}%", tp.probe_pct),
                        ),
                        SpotMode::RangeAccumulate => (
                            format!("箱底低吸{:.0}%", tp.probe_pct),
                            format!("插针补仓+{:.0}%", tp.add_pct),
                            "破箱防守",
                            "箱顶高抛T1",
                            "突破主升T2",
                            "破箱追强".to_owned(),
                        ),
                        SpotMode::BearDefense => (
                            format!("左侧接货{:.0}%", tp.probe_pct),
                            format!("深跌黄金坑+{:.0}%", tp.add_pct),
                            "破位停买线",
                            "反抽减仓T1",
                            "反转目标T2",
                            "右侧转强买点".to_owned(),
                        ),
                        SpotMode::ShortTrend => (
                            format!("反弹挂空{:.0}%", tp.probe_pct),
                            format!("二档加空+{:.0}%", tp.add_pct),
                            if tp.horizon.is_long_term() { "宽防守止损" } else { "上方止损" },
                            "空单止盈T1",
                            "空单目标T2",
                            format!("破位追空{:.0}%", tp.probe_pct),
                        ),
                        SpotMode::ShortRange => (
                            format!("箱顶挂空{:.0}%", tp.probe_pct),
                            format!("插针加空+{:.0}%", tp.add_pct),
                            "破顶止损",
                            "箱底止盈T1",
                            "破位目标T2",
                            "破箱追空".to_owned(),
                        ),
                        SpotMode::ShortCounter => (
                            format!("逆势试空{:.0}%", tp.probe_pct),
                            format!("扫高补空+{:.0}%", tp.add_pct),
                            "严控止损",
                            "回踩止盈T1",
                            "深踩目标T2",
                            "破位转空确认".to_owned(),
                        ),
                    };
                    if (tp.confirm_entry - tp.ambush_entry).abs() / tp.ambush_entry.max(1e-9) > 0.0025 {
                        let y_cfm = y(tp.confirm_entry);
                        painter.extend(egui::Shape::dashed_line(
                            &[pos2(x0, y_cfm), pos2(x1, y_cfm)],
                            Stroke::new(1.1_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 195)),
                            4.0,
                            3.0,
                        ));
                        painter.text(
                            pos2(x0 + 4.0, y_cfm - 2.0),
                            Align2::LEFT_BOTTOM,
                            format!("{cfm_lbl} {}", price(tp.confirm_entry)),
                            FontId::proportional(8.6),
                            WOLFE_WHITE,
                        );
                    }

                    painter.text(
                        pos2(x0 + 4.0, y_tp1 - 2.0),
                        Align2::LEFT_BOTTOM,
                        format!("{tp1_lbl} {}", price(tp.take_profit_1)),
                        FontId::proportional(8.8),
                        GAIN,
                    );
                    painter.text(
                        pos2(x0 + 4.0, y_tp2 - 2.0),
                        Align2::LEFT_BOTTOM,
                        format!("{tp2_lbl} {}", price(tp.take_profit_2)),
                        FontId::proportional(8.4),
                        Color32::from_rgba_unmultiplied(GAIN.r(), GAIN.g(), GAIN.b(), 210),
                    );
                    painter.text(
                        pos2(x0 + 4.0, y_ent - 2.0),
                        Align2::LEFT_BOTTOM,
                        format!("{amb_lbl} {} · {:.1}R", price(tp.ambush_entry), tp.ambush_rr),
                        FontId::proportional(8.8),
                        crate::ACCENT_CYAN,
                    );
                    painter.text(
                        pos2(x0 + 4.0, y_def - 2.0),
                        Align2::LEFT_BOTTOM,
                        format!("{def_lbl} {}", price(tp.defense_add)),
                        FontId::proportional(8.4),
                        CHANNEL_GOLD,
                    );
                    painter.text(
                        pos2(x0 + 4.0, y_sl + 2.0),
                        Align2::LEFT_TOP,
                        format!("{sl_lbl} {}", price(tp.stop_loss)),
                        FontId::proportional(8.8),
                        LOSS,
                    );
                }
            }

            // 2) Broadening Wedge upper & lower diverging rails
            if layers.broadening {
                if let Some(ref wedge) = active_overlay.broadening {
                    let rail_color = Color32::from_rgba_unmultiplied(98, 200, 245, 210);
                    let stroke = Stroke::new((1.5 / pixels).max(1.2), rail_color);
                    let (ux0, uy0, ux1, uy1) = wedge.upper_line;
                    let (lx0, ly0, lx1, ly1) = wedge.lower_line;
                    if ux1 >= first || lx1 >= first {
                        painter.line_segment(
                            [pos2(x_global(ux0), y(uy0)), pos2(x_global(ux1), y(uy1))],
                            stroke,
                        );
                        painter.line_segment(
                            [pos2(x_global(lx0), y(ly0)), pos2(x_global(lx1), y(ly1))],
                            stroke,
                        );
                        painter.text(
                            pos2(x_global(ux1).min(plot.right() - 4.0), y(uy1) - 3.0),
                            Align2::RIGHT_BOTTOM,
                            format!("扩散上轨 {}", price(uy1)),
                            FontId::proportional(9.2),
                            crate::ACCENT_CYAN,
                        );
                        painter.text(
                            pos2(x_global(lx1).min(plot.right() - 4.0), y(ly1) + 3.0),
                            Align2::RIGHT_TOP,
                            format!("扩散下轨 {}", price(ly1)),
                            FontId::proportional(9.2),
                            crate::ACCENT_CYAN,
                        );
                    }
                }
            }

            // 3) Wolfe Wave 1-2-3-4-5 (white dots + 3px translucent white dashed 1->2->3->4->5 connectors + 1-3/2-4 rails)
            // 4) 1-4 EPA target ray (pink dots + 3px translucent pink dashed line from P1 through P4 to EPA)
            if let Some(ref w) = active_overlay.wolfe {
                let (a0, ay0, a1, ay1) = w.line_13;
                let (b0, by0, b1, by1) = w.line_24;
                let (e0, ey0, e1, ey1) = w.epa_line;
                if a1 >= first || e1 >= first {
                    if layers.wolfe_wave {
                        let rail_color = Color32::from_rgba_unmultiplied(255, 255, 255, 115);
                        let rail_stroke = Stroke::new((1.3 / pixels).max(1.1), rail_color);
                        painter.line_segment(
                            [pos2(x_global(a0), y(ay0)), pos2(x_global(a1), y(ay1))],
                            rail_stroke,
                        );
                        painter.line_segment(
                            [pos2(x_global(b0), y(by0)), pos2(x_global(b1), y(by1))],
                            rail_stroke,
                        );

                        // 3px white dashed zigzag connecting 1 -> 2 -> 3 -> 4 -> 5
                        let zig_stroke = Stroke::new(
                            3.0_f32,
                            Color32::from_rgba_unmultiplied(255, 255, 255, 215),
                        );
                        for pair in w.points.windows(2) {
                            let p_from = pos2(x_global(pair[0].0), y(pair[0].1));
                            let p_to = pos2(x_global(pair[1].0), y(pair[1].1));
                            painter.extend(egui::Shape::dashed_line(
                                &[p_from, p_to],
                                zig_stroke,
                                7.0,
                                4.5,
                            ));
                        }

                        // White dots + numbered badges at points 1..5
                        let dot_fill = Color32::from_rgba_unmultiplied(255, 255, 255, 245);
                        let dot_halo = Color32::from_rgba_unmultiplied(255, 255, 255, 80);
                        for (k, &(idx, val)) in w.points.iter().enumerate() {
                            if idx < first || idx >= end {
                                continue;
                            }
                            let pt = pos2(x_global(idx), y(val));
                            painter.circle_filled(pt, 7.0, dot_halo);
                            painter.circle_filled(pt, 4.0, dot_fill);
                            painter.circle_stroke(pt, 4.0, Stroke::new(1.1_f32, crate::BADGE_WELL));

                            let is_top = if w.bullish { k % 2 == 1 } else { k % 2 == 0 };
                            let badge = pt + vec2(0.0, if is_top { -14.0 } else { 14.0 });
                            painter.circle_filled(badge, 7.0, crate::BADGE_WELL);
                            painter.circle_stroke(badge, 7.0, Stroke::new(1.3_f32, WOLFE_WHITE));
                            painter.text(
                                badge,
                                Align2::CENTER_CENTER,
                                format!("{}", k + 1),
                                FontId::proportional(9.5),
                                WOLFE_WHITE,
                            );
                        }
                    }

                    if layers.epa_target {
                        let epa_stroke = Stroke::new(
                            3.0_f32,
                            Color32::from_rgba_unmultiplied(244, 114, 182, 220),
                        );
                        let max_vis_idx = end.saturating_sub(1) as f64;
                        let (draw_idx, draw_price, is_clipped) =
                            epa_projection_at_cutoff(w, max_vis_idx, log_active);
                        let p1 = pos2(x_global(e0), y(ey0));
                        let p4 = pos2(x_global(w.points[3].0), y(w.points[3].1));
                        let x_at = |idx_f: f64| plot.left() + (idx_f as f32 - first as f32 + 0.5) * width;
                        let p_end = pos2(x_at(draw_idx).min(plot.right() - 8.0), y(draw_price));

                        // Draw exact 1->4 ray (linear segment in linear mode; sampled exact curve in log mode)
                        if log_active && draw_idx > e0 as f64 + 1.0 {
                            let steps = 16usize;
                            let mut pts = Vec::with_capacity(steps + 1);
                            for s in 0..=steps {
                                let xi = e0 as f64 + (draw_idx - e0 as f64) * (s as f64 / steps as f64);
                                if let Some(val) = w.epa_price_at(xi, true) {
                                    pts.push(pos2(x_at(xi).min(plot.right() - 8.0), y(val)));
                                }
                            }
                            if pts.len() >= 2 {
                                painter.extend(egui::Shape::dashed_line(&pts, epa_stroke, 8.0, 5.0));
                            }
                        } else {
                            painter.extend(egui::Shape::dashed_line(&[p1, p_end], epa_stroke, 8.0, 5.0));
                        }

                        // Pink anchor dots at P1 and P4; only draw target dot at p_end when true EPA is on-screen!
                        let p_fill = Color32::from_rgba_unmultiplied(244, 114, 182, 245);
                        let p_halo = Color32::from_rgba_unmultiplied(244, 114, 182, 85);
                        let mut anchors = vec![p1, p4];
                        if !is_clipped {
                            anchors.push(p_end);
                        }
                        for anchor in anchors {
                            if anchor.x >= plot.left() - 8.0 && anchor.x <= plot.right() + 8.0 {
                                painter.circle_filled(anchor, 7.2, p_halo);
                                painter.circle_filled(anchor, 4.2, p_fill);
                                painter.circle_stroke(anchor, 4.2, Stroke::new(1.1_f32, INK));
                            }
                        }
                        if is_clipped && p_end.x >= plot.left() && p_end.x <= plot.right() {
                            // Directional off-screen marker (never pretend right border is the final EPA target!)
                            let tip = p_end;
                            let tri = vec![
                                tip + vec2(4.0, 0.0),
                                tip + vec2(-5.0, -4.5),
                                tip + vec2(-5.0, 4.5),
                            ];
                            painter.add(egui::Shape::convex_polygon(tri, p_fill, Stroke::NONE));
                        }

                        let epa_x = p_end.x.clamp(plot.left() + 80.0, plot.right() - 6.0);
                        let epa_y = (p_end.y - 12.0)
                            .clamp(candle_rect.top() + 12.0, candle_rect.bottom() - 12.0);
                        let epa_label = if is_clipped {
                            let rem_bars = (e1 as f64 - draw_idx).round().max(1.0) as usize;
                            let true_target = w.epa_price_at(e1 as f64, log_active).unwrap_or(ey1);
                            format!(
                                "▶ 边界 {} (目标 EPA {} · +{}根)",
                                price(draw_price),
                                price(true_target),
                                rem_bars
                            )
                        } else {
                            format!("EPA {}", price(draw_price))
                        };
                        painter.text(
                            pos2(epa_x, epa_y),
                            Align2::RIGHT_CENTER,
                            epa_label,
                            FontId::proportional(9.8),
                            EPA_PINK,
                        );
                    }
                }
            }
        }

        // Support / Resistance dashed lines + pill tags.
        for (level, color, prefix) in [(support, SUPPORT, "支 "), (resistance, RESISTANCE, "压 ")]
        {
            if let Some(level) = level {
                let height = y(level);
                painter.extend(egui::Shape::dashed_line(
                    &[pos2(plot.left(), height), pos2(plot.right(), height)],
                    Stroke::new((1.0 / pixels).max(0.8), color),
                    4.0,
                    4.0,
                ));
                let galley = canvas.painter.layout_no_wrap(
                    format!("{prefix}{}", price(level)),
                    FontId::proportional(9.5),
                    color,
                );
                let anchor = pos2(
                    plot.right() - galley.size().x - 8.0,
                    (height - galley.size().y - 3.0).max(candle_rect.top() + 3.0),
                );
                let pill_rect = Rect::from_min_size(
                    anchor - vec2(5.0, 1.5),
                    galley.size() + vec2(10.0, 3.0),
                );
                painter.rect(
                    pill_rect,
                    99.0,
                    crate::BADGE_WELL,
                    Stroke::new(
                        1.0_f32,
                        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 120),
                    ),
                    egui::StrokeKind::Inside,
                );
                painter.galley(anchor, galley, color);
            }
        }

        // Future Trajectory Projection ("走势推演") overlay on the right-hand forecast canvas.
        if let Some(ref scenarios) = projection_scenarios {
            let now_x = x(visible.len() - 1);
            draw_projection_overlay(
                &painter,
                candle_rect,
                plot,
                now_x,
                scenarios,
                projection,
                &y,
            );
        }

        // Live last-price dashed line + glowing price tag on right axis.
        if self.pan_offset == 0 {
            let last_bar = visible[visible.len() - 1];
            let lp_y = y(last_bar.close).clamp(candle_rect.top() + 6.0, candle_rect.bottom() - 6.0);
            let lp_color = if last_bar.close >= last_bar.open {
                GAIN
            } else {
                LOSS
            };
            painter.extend(egui::Shape::dashed_line(
                &[pos2(plot.left(), lp_y), pos2(plot.right(), lp_y)],
                Stroke::new(
                    0.85_f32,
                    Color32::from_rgba_unmultiplied(lp_color.r(), lp_color.g(), lp_color.b(), 160),
                ),
                2.5,
                2.5,
            ));
            let lp_galley = canvas.painter.layout_no_wrap(
                price(last_bar.close),
                FontId::proportional(9.8),
                Color32::from_rgb(16, 18, 24),
            );
            let tag_rect = Rect::from_min_size(
                pos2(plot.right() + 3.0, lp_y - lp_galley.size().y / 2.0 - 2.0),
                lp_galley.size() + vec2(8.0, 4.0),
            );
            canvas.painter.rect_filled(tag_rect, 4.0, lp_color);
            canvas.painter.galley(
                tag_rect.min + vec2(4.0, 2.0),
                lp_galley,
                Color32::from_rgb(16, 18, 24),
            );
        }

        // Bottom Volume Histogram + MA20 Volume Curve.
        if let Some(vr) = vol_rect {
            painter.hline(
                plot.x_range(),
                vr.top() - 1.5,
                Stroke::new(0.8_f32, crate::BORDER_SUBTLE),
            );
            let max_vol = visible
                .iter()
                .filter_map(|b| b.volume)
                .fold(0.0_f64, f64::max);
            if max_vol > 0.0 {
                let mut ma_pts = Vec::with_capacity(visible.len());
                for (i, bar) in visible.iter().enumerate() {
                    let v = bar.volume.unwrap_or(0.0);
                    let h = ((v / max_vol) as f32 * (vr.height() - 6.0)).max(1.0);
                    let base_c = if bar.close >= bar.open { GAIN } else { LOSS };
                    let fill = Color32::from_rgba_unmultiplied(
                        base_c.r(),
                        base_c.g(),
                        base_c.b(),
                        128,
                    );
                    let cx = x(i);
                    painter.rect_filled(
                        Rect::from_min_max(
                            pos2(cx - body_width / 2.0, vr.bottom() - h),
                            pos2(cx + body_width / 2.0, vr.bottom()),
                        ),
                        1.4,
                        fill,
                    );
                    // MA20 rolling volume curve using full history prefix.
                    let g = first + i;
                    let win_start = g.saturating_sub(19);
                    let slice = &self.candles[win_start..=g];
                    let sum: f64 = slice.iter().filter_map(|b| b.volume).sum();
                    let avg = sum / slice.len() as f64;
                    let ma_y = vr.bottom() - ((avg / max_vol) as f32 * (vr.height() - 6.0));
                    ma_pts.push(pos2(cx, ma_y));
                }
                if ma_pts.len() > 1 {
                    painter.add(egui::Shape::line(
                        ma_pts,
                        Stroke::new(
                            1.0_f32,
                            Color32::from_rgba_unmultiplied(
                                VOL_MA_COLOR.r(),
                                VOL_MA_COLOR.g(),
                                VOL_MA_COLOR.b(),
                                180,
                            ),
                        ),
                    ));
                }
                painter.text(
                    pos2(vr.left() + 6.0, vr.top() + 2.0),
                    Align2::LEFT_TOP,
                    format!("VOL  MA20 · 峰 {}", compact_volume(max_vol)),
                    FontId::proportional(9.0),
                    crate::MUTED,
                );
            }
        }

        // Crosshair (vertical + horizontal dashed lines), right-axis hover price tag & floating OHLCV pill.
        if let (Some(pt), Some(index)) = (pointer, hover_idx) {
            let bar = visible[index];
            let cx = x(index);
            let cy = y(bar.close);
            painter.extend(egui::Shape::dashed_line(
                &[pos2(cx, plot.top()), pos2(cx, plot.bottom())],
                Stroke::new(0.8_f32, crate::MUTED),
                3.0,
                3.0,
            ));
            if candle_rect.contains(pt) {
                painter.extend(egui::Shape::dashed_line(
                    &[pos2(plot.left(), pt.y), pos2(plot.right(), pt.y)],
                    Stroke::new(0.75_f32, crate::MUTED),
                    3.0,
                    3.0,
                ));
                let cursor_price = price_at_y(pt.y);
                let cp_galley = canvas.painter.layout_no_wrap(
                    price(cursor_price),
                    FontId::proportional(9.5),
                    INK,
                );
                let cp_rect = Rect::from_min_size(
                    pos2(plot.right() + 3.0, pt.y - cp_galley.size().y / 2.0 - 2.0),
                    cp_galley.size() + vec2(8.0, 4.0),
                );
                canvas.painter.rect(
                    cp_rect,
                    4.0,
                    crate::ELEVATED,
                    Stroke::new(1.0_f32, crate::PANEL_BORDER),
                    egui::StrokeKind::Inside,
                );
                canvas
                    .painter
                    .galley(cp_rect.min + vec2(4.0, 2.0), cp_galley, INK);
            }
            // Luminous lavender focus dot on hovered candle close.
            painter.circle_filled(
                pos2(cx, cy),
                7.5,
                crate::with_alpha(crate::ACCENT_VIOLET, 48),
            );
            painter.circle_filled(pos2(cx, cy), 3.2, INK);

            let pct = if bar.open > 0.0 {
                (bar.close / bar.open - 1.0) * 100.0
            } else {
                0.0
            };
            let amp = if bar.low > 0.0 {
                (bar.high / bar.low - 1.0) * 100.0
            } else {
                0.0
            };
            let vol_str = bar
                .volume
                .map(|v| format!("  量 {}", compact_volume(v)))
                .unwrap_or_default();
            let dir_c = if bar.close >= bar.open { GAIN } else { LOSS };
            let details = format!(
                "{}  ·  开 {}  高 {}  低 {}  收 {}  ({pct:+.2}% / 振 {amp:.2}%){vol_str}",
                beijing(bar.stamp, time_format),
                price(bar.open),
                price(bar.high),
                price(bar.low),
                price(bar.close),
            );
            let label = painter.layout_no_wrap(details, FontId::proportional(9.6), INK);
            let tip_pos = plot.min + vec2(8.0, 7.0);
            let tip_rect = Rect::from_min_size(tip_pos, label.size() + vec2(24.0, 8.0));
            painter.rect_filled(
                tip_rect.translate(vec2(0.0, 3.0)),
                10.0,
                Color32::from_black_alpha(115),
            );
            painter.rect(
                tip_rect,
                11.0,
                Color32::from_rgba_premultiplied(24, 21, 38, 226),
                Stroke::new(1.0_f32, crate::PANEL_BORDER),
                egui::StrokeKind::Inside,
            );
            let dot_p = pos2(tip_rect.left() + 10.0, tip_rect.center().y);
            painter.circle_filled(dot_p, 4.5, crate::with_alpha(dir_c, 40));
            painter.circle_filled(dot_p, 2.4, dir_c);
            painter.galley(pos2(tip_rect.left() + 18.0, tip_rect.top() + 4.0), label, INK);
        }

        // Indicator pill when panned back into history.
        if self.pan_offset > 0 {
            let note = painter.layout_no_wrap(
                format!("历史视图 · 距最新 {} 根（双击重置）", self.pan_offset),
                FontId::proportional(9.5),
                crate::BUTTON_TEXT,
            );
            let pos = pos2(plot.left() + 8.0, candle_rect.bottom() - note.size().y - 8.0);
            let rect = Rect::from_min_size(pos - vec2(6.0, 2.0), note.size() + vec2(12.0, 4.0));
            painter.rect(
                rect,
                99.0,
                crate::ELEVATED,
                Stroke::new(1.0_f32, crate::PRIMARY_BORDER),
                egui::StrokeKind::Inside,
            );
            painter.galley(pos, note, crate::BUTTON_TEXT);
        }
    }
}

pub fn price(value: f64) -> String {
    if value.abs() >= 10.0 {
        format!("{value:.2}")
    } else if value.abs() >= 0.01 {
        format!("{value:.4}")
    } else {
        format!("{value:.3e}")
    }
}

fn compact_volume(v: f64) -> String {
    if v >= 1_000_000.0 {
        format!("{:.2}M", v / 1_000_000.0)
    } else if v >= 1_000.0 {
        format!("{:.2}K", v / 1_000.0)
    } else if v >= 1.0 {
        format!("{v:.2}")
    } else {
        format!("{v:.4}")
    }
}

fn ema(candles: &[Candle], period: usize) -> Vec<Option<f64>> {
    let mut values = vec![None; candles.len()];
    if candles.len() >= period {
        let alpha = 2.0 / (period as f64 + 1.0);
        let mut value = candles[..period].iter().map(|bar| bar.close).sum::<f64>() / period as f64;
        values[period - 1] = Some(value);
        for (bar, result) in candles[period..].iter().zip(&mut values[period..]) {
            value += (bar.close - value) * alpha;
            *result = Some(value);
        }
    }
    values
}

fn update_ema_tail(values: &mut Vec<Option<f64>>, candles: &[Candle], period: usize, start: usize) {
    if candles.len() < period || start < period {
        *values = ema(candles, period);
        return;
    }
    let Some(mut prev) = values.get(start - 1).copied().flatten() else {
        *values = ema(candles, period);
        return;
    };
    values.resize(candles.len(), None);
    let alpha = 2.0 / (period as f64 + 1.0);
    for i in start..candles.len() {
        prev += (candles[i].close - prev) * alpha;
        values[i] = Some(prev);
    }
}

/// Computes the exact EPA ray coordinate at `max_visible_idx` (clipped to right edge if `eta_idx > max_visible_idx`).
/// Guarantees that any clipped border coordinate uses the EXACT border crossing price instead of mislabeling
/// the off-screen final `epa_target` at the right border.
pub fn epa_projection_at_cutoff(
    w: &patterns::WolfeSignal,
    max_visible_idx: f64,
    log_scale: bool,
) -> (f64, f64, bool) {
    let (_, _, e1, ey1) = w.epa_line;
    let target_x = e1 as f64;
    let clipped = target_x > max_visible_idx;
    let draw_x = if clipped { max_visible_idx } else { target_x };
    let draw_price = w
        .epa_price_at(draw_x, log_scale)
        .unwrap_or(if clipped { w.points[3].1 } else { ey1 });
    (draw_x, draw_price, clipped)
}

fn levels(candles: &[Candle]) -> (Option<f64>, Option<f64>) {
    let Some(last) = candles.last() else {
        return (None, None);
    };
    let closed = &candles[candles.len().saturating_sub(49)..candles.len() - 1];
    let support = closed
        .windows(5)
        .filter_map(|w| {
            let low = w[2].low;
            (low < last.close && [0, 1, 3, 4].iter().all(|&i| low < w[i].low)).then_some(low)
        })
        .max_by(f64::total_cmp)
        .or_else(|| {
            closed
                .iter()
                .map(|bar| bar.low)
                .filter(|&low| low < last.close)
                .min_by(f64::total_cmp)
        });
    let resistance = closed
        .windows(5)
        .filter_map(|w| {
            let high = w[2].high;
            (high > last.close && [0, 1, 3, 4].iter().all(|&i| high > w[i].high)).then_some(high)
        })
        .min_by(f64::total_cmp)
        .or_else(|| {
            closed
                .iter()
                .map(|bar| bar.high)
                .filter(|&high| high > last.close)
                .max_by(f64::total_cmp)
        });
    (support, resistance)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(close: f64) -> Candle {
        Candle {
            stamp: 0,
            open: close,
            high: close,
            low: close,
            close,
            volume: None,
            taker_buy_volume: None,
        }
    }

    #[test]
    fn ema_requires_history_and_uses_previous_value() {
        assert_eq!(ema(&[bar(4.0)], 3), vec![None]);
        assert_eq!(
            ema(&[bar(2.0), bar(4.0), bar(6.0), bar(10.0)], 3),
            vec![None, None, Some(4.0), Some(7.0)],
        );
        let mut inc = ema(&[bar(2.0), bar(4.0), bar(6.0), bar(8.0)], 3);
        let next = [bar(2.0), bar(4.0), bar(6.0), bar(10.0), bar(14.0)];
        update_ema_tail(&mut inc, &next, 3, 3);
        assert_eq!(inc, ema(&next, 3));
    }

    #[test]
    fn levels_use_confirmed_extrema_on_either_side_of_price() {
        let candles = [10.0, 11.0, 7.0, 10.0, 11.0, 15.0, 11.0, 10.0, 12.0].map(bar);
        assert_eq!(levels(&candles), (Some(7.0), Some(15.0)));
    }

    #[test]
    fn epa_projection_reports_exact_border_crossing_when_clipped() {
        let sig = patterns::WolfeSignal {
            bullish: false,
            state: patterns::State::Confirmed,
            points: [
                (8, 110.6),
                (11, 104.0),
                (14, 112.0),
                (20, 105.4),
                (25, 114.2),
            ],
            line_13: (8, 110.6, 25, 114.57),
            line_24: (11, 104.0, 25, 106.18),
            epa_line: (8, 110.6, 42, 95.866_666_666_666_67),
            epa_target: 95.866_666_666_666_67,
            trigger: 106.18,
            invalidation: 115.0,
        };
        // Clipped at visible right edge x=27 -> must report exact crossing 102.37, NOT 95.87!
        let (x_c, p_c, clipped) = epa_projection_at_cutoff(&sig, 27.0, false);
        assert!(clipped);
        assert!((x_c - 27.0).abs() < 1e-9);
        assert!((p_c - 102.366_666_666_666_67).abs() < 1e-6, "got {p_c}");

        // Unclipped when visible right edge >= 42 -> must report exact EPA 95.87!
        let (x_f, p_f, clipped_f) = epa_projection_at_cutoff(&sig, 48.0, false);
        assert!(!clipped_f);
        assert!((x_f - 42.0).abs() < 1e-9);
        assert!((p_f - 95.866_666_666_666_67).abs() < 1e-6, "got {p_f}");
    }

    #[test]
    fn historical_replay_snapshot_is_strictly_invariant_to_future_candles() {
        let mut hist: Vec<Candle> = (0..65)
            .map(|i| {
                let p = 100.0 + ((i as f64) * 0.35).sin() * 8.0 + (i as f64) * 0.15;
                Candle {
                    stamp: i as i64 * 3_600_000,
                    open: p - 0.5,
                    high: p + 1.8,
                    low: p - 1.8,
                    close: p + 0.4,
                    volume: Some(120.0 + (i % 7) as f64 * 15.0),
                    taker_buy_volume: None,
                }
            })
            .collect();
        let cutoff = 60;
        let (lv1, ov1, wb1) = Chart::replay_snapshot(&hist, cutoff, false);

        // Append wild future crash + spike after cutoff: replay at `cutoff` MUST remain bit-for-bit identical!
        for k in 65..110 {
            let crash = if k % 2 == 0 { 40.0 } else { 240.0 };
            hist.push(Candle {
                stamp: k as i64 * 3_600_000,
                open: crash,
                high: crash + 35.0,
                low: crash - 25.0,
                close: crash + 10.0,
                volume: Some(9_999.0),
                taker_buy_volume: None,
            });
        }
        let (lv2, ov2, wb2) = Chart::replay_snapshot(&hist, cutoff, false);
        assert_eq!(lv1, lv2);
        assert_eq!(wb1, wb2);
        assert_eq!(ov1.fvgs.len(), ov2.fvgs.len());
        assert_eq!(ov1.wolfe.is_some(), ov2.wolfe.is_some());
        assert_eq!(ov1.channel.is_some(), ov2.channel.is_some());
    }

    #[test]
    fn projection_scenarios_keep_strict_price_ordering() {
        let bars: Vec<Candle> = (0..40)
            .map(|i| {
                let p = 3.70 + ((i as f64) * 0.25).sin() * 0.08;
                Candle {
                    stamp: 1_700_000_000_000 + i as i64 * 60_000,
                    open: p - 0.01,
                    high: p + 0.03,
                    low: p - 0.03,
                    close: p,
                    volume: Some(1_000.0),
                    taker_buy_volume: None,
                }
            })
            .collect();
        let last_px = bars.last().unwrap().close;
        let [bull, rng, bear] = compute_projection_scenarios(&bars, Some(3.62), Some(3.84)).unwrap();

        // Bullish: invalidation < retest < last < target1 < target2
        assert!(bull.invalidation < bull.retest);
        assert!(bull.retest < last_px);
        assert!(last_px < bull.target1);
        assert!(bull.target1 < bull.target2);

        // Bearish: invalidation > retest > last > target1 > target2
        assert!(bear.invalidation > bear.retest);
        assert!(bear.retest > last_px);
        assert!(last_px > bear.target1);
        assert!(bear.target1 > bear.target2);

        // Range: invalidation < support(target2) < mid(retest) < resistance(target1)
        assert!(rng.invalidation < rng.target2);
        assert!(rng.target2 < rng.retest);
        assert!(rng.retest < rng.target1);
    }
}
