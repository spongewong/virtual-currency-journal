use crate::{analysis::true_range, chart::price, market::Candle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Waiting,
    Touched,
    Confirmed,
    Failed,
}

#[derive(Clone, Debug)]
pub struct WolfeSignal {
    pub bullish: bool,
    pub state: State,
    pub points: [(usize, f64); 5],
    pub line_13: (usize, f64, usize, f64),
    pub line_24: (usize, f64, usize, f64),
    pub epa_line: (usize, f64, usize, f64),
    pub epa_target: f64,
    pub trigger: f64,
    pub invalidation: f64,
}

impl WolfeSignal {
    /// Evaluates the exact mathematical 1→4 EPA ray at bar index `x` (linear or log-price space),
    /// ensuring the rendered line, anchor P1/P4, border crossing, and target price always agree.
    pub fn epa_price_at(&self, x: f64, log_scale: bool) -> Option<f64> {
        let (i1, p1) = self.points[0];
        let (i4, p4) = self.points[3];
        let dx = i4 as f64 - i1 as f64;
        if dx.abs() < 1e-9 || !(p1.is_finite() && p4.is_finite()) {
            return None;
        }
        let t = (x - i1 as f64) / dx;
        let val = if log_scale && p1 > 0.0 && p4 > 0.0 {
            (p1.ln() + (p4.ln() - p1.ln()) * t).exp()
        } else {
            p1 + (p4 - p1) * t
        };
        (val.is_finite() && val > 0.0).then_some(val)
    }
}

#[derive(Clone, Debug)]
pub struct BroadeningSignal {
    pub ascending: bool,
    pub upper_line: (usize, f64, usize, f64),
    pub lower_line: (usize, f64, usize, f64),
    pub upper_now: f64,
    pub lower_now: f64,
    pub position: f64,
}

#[derive(Clone, Debug)]
pub struct ParallelChannelSignal {
    pub descending: bool,
    pub log_fitted: bool,
    pub start_idx: usize,
    pub end_idx: usize,
    pub upper_start: f64,
    pub upper_end: f64,
    pub mid_start: f64,
    pub mid_end: f64,
    pub lower_start: f64,
    pub lower_end: f64,
}

#[derive(Clone, Debug)]
pub struct FvgZone {
    pub bullish: bool,
    pub start_idx: usize,
    pub top: f64,
    pub bottom: f64,
    pub orig_top: f64,
    pub orig_bottom: f64,
    pub formed_atr: f64,
    pub touched_mid: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct FibCluster {
    pub blue_ratio: f64,
    pub white_ratio: f64,
    pub low: f64,
    pub high: f64,
}

#[derive(Clone, Debug)]
pub struct DualFibPrzSignal {
    pub bullish: bool,
    pub state: State,
    pub point_x: (usize, f64),
    pub point_a: (usize, f64),
    pub point_b: (usize, f64),
    pub point_c: (usize, f64),
    pub primary: FibCluster,
    pub secondary: Option<FibCluster>,
    pub target_t1: f64,
    pub target_t2: f64,
    pub invalidation: f64,
}

#[derive(Clone, Debug, Default)]
pub struct StructureOverlay {
    pub wolfe: Option<WolfeSignal>,
    pub broadening: Option<BroadeningSignal>,
    pub channel: Option<ParallelChannelSignal>,
    pub fvgs: Vec<FvgZone>,
    pub dual_fib_prz: Option<DualFibPrzSignal>,
}

#[derive(Clone, Copy)]
struct Direction(f64);

const BULL: Direction = Direction(1.0);
const BEAR: Direction = Direction(-1.0);

// Reflect bearish prices so both variants share identical thresholds.
impl Direction {
    fn close(self, bar: &Candle) -> f64 {
        self.0 * bar.close
    }

    fn high(self, bar: &Candle) -> f64 {
        if self.0 > 0.0 {
            bar.high
        } else {
            -bar.low
        }
    }

    fn low(self, bar: &Candle) -> f64 {
        if self.0 > 0.0 {
            bar.low
        } else {
            -bar.high
        }
    }

    fn price(self, level: f64) -> String {
        price(self.0 * level)
    }

    fn cmp_word(self, above: bool) -> &'static str {
        if (self.0 > 0.0) == above {
            "高于"
        } else {
            "低于"
        }
    }
}

#[derive(Debug)]
struct Flag {
    state: State,
    breakout: f64,
    failure: f64,
}

pub fn report(candles: &[Candle]) -> Vec<String> {
    if candles.len() < 20 {
        return vec!["形态识别需要至少 20 根已收盘 K 线。".into()];
    }
    let slice = &candles[candles.len().saturating_sub(180)..];
    let mut results = Vec::with_capacity(8);
    for (name, dir) in [("牛旗", BULL), ("熊旗", BEAR)] {
        results.push(match flag(slice, dir) {
            Some(signal) => {
                let status = match signal.state {
                    State::Confirmed => "收盘确认突破",
                    State::Failed => "形态失效",
                    _ => "等待突破",
                };
                format!(
                    "{name} · {status}｜收盘{} {} 确认 · 收盘{} {} 失效",
                    dir.cmp_word(true),
                    dir.price(signal.breakout),
                    dir.cmp_word(false),
                    dir.price(signal.failure),
                )
            }
            None => format!("{name} · 暂未识别"),
        });
    }
    let pivots = pivots(slice);
    for (name, dir) in [("多头沃尔夫浪", BULL), ("空头沃尔夫浪", BEAR)] {
        results.push(match wolfe(slice, &pivots, dir) {
            Some(signal) => {
                let status = match signal.state {
                    State::Confirmed => "破轨确认 · 指向 EPA",
                    State::Touched => "点5 触及/扫轨 · 等破轨确认",
                    State::Failed => "形态失效",
                    State::Waiting => "5点结构成型中",
                };
                format!(
                    "{name} · {status}｜1-4 目标(EPA) {} · 触发 {} · 失效 {}",
                    price(signal.epa_target),
                    price(signal.trigger),
                    price(signal.invalidation),
                )
            }
            None => format!("{name} · 暂未识别"),
        });
    }
    if let Some(wedge) = detect_broadening(candles) {
        let name = if wedge.ascending {
            "上升扩散楔形"
        } else {
            "下降扩散楔形"
        };
        let pos_note = if wedge.position >= 0.80 {
            "逼近上轨压力"
        } else if wedge.position <= 0.22 {
            "逼近下轨支撑"
        } else {
            "处于楔形内部"
        };
        results.push(format!(
            "{name} · {pos_note}（位置 {:.0}%）｜下轨支撑 {} · 上轨压力 {}",
            wedge.position * 100.0,
            price(wedge.lower_now),
            price(wedge.upper_now),
        ));
    }
    for (name, dir) in [("多头谐波鲨鱼", BULL), ("空头谐波鲨鱼", BEAR)] {
        results.push(match shark(slice, &pivots, dir) {
            Some(signal) => {
                let status = match signal.state {
                    State::Waiting => "等待触及反转区",
                    State::Touched => "已触及 · 等待收盘确认",
                    State::Confirmed => "收盘确认反应",
                    State::Failed => "形态失效",
                };
                let (lower, upper) = if dir.0 > 0.0 {
                    (signal.far, signal.near)
                } else {
                    (signal.near, signal.far)
                };
                let confirmation = signal.confirmation.map_or_else(String::new, |level| {
                    format!(" · 收盘{} {} 确认", dir.cmp_word(true), dir.price(level))
                });
                format!(
                    "{name} · {status}｜反转区 {}–{}{confirmation} · {} {} 失效",
                    dir.price(lower),
                    dir.price(upper),
                    if dir.0 > 0.0 {
                        "最低价低于"
                    } else {
                        "最高价高于"
                    },
                    dir.price(signal.far)
                )
            }
            None => format!("{name} · 暂未识别"),
        });
    }
    if let Some(prz) = detect_dual_fib_prz(candles) {
        let dir_label = if prz.bullish {
            "多头双菲波共振 PRZ"
        } else {
            "空头双菲波共振 PRZ"
        };
        let status = match prz.state {
            State::Confirmed => "红框受阻确认",
            State::Touched => "已进入红框区",
            State::Waiting => "逼近红框区",
            State::Failed => "形态失效",
        };
        let sec = prz.secondary.map_or_else(String::new, |s| {
            format!(
                " · 防扫二档({:.1}%×{:.1}%) {}–{}",
                s.blue_ratio * 100.0,
                s.white_ratio * 100.0,
                price(s.low),
                price(s.high)
            )
        });
        results.push(format!(
            "{dir_label} · {status}｜红框({:.1}%×{:.1}%) {}–{}{sec} · 目标 {} → {} · 失效 {}",
            prz.primary.blue_ratio * 100.0,
            prz.primary.white_ratio * 100.0,
            price(prz.primary.low),
            price(prz.primary.high),
            price(prz.target_t1),
            price(prz.target_t2),
            price(prz.invalidation),
        ));
    }
    results.push("已覆盖旗形（短/中/长）、沃尔夫浪(1-2-3-4-5)、扩散楔形、双菲波PRZ与谐波鲨鱼。".into());
    results
}

/// Extract chartable structural overlays (Wolfe Wave 1-2-3-4-5 + EPA, Broadening Wedge,
/// Parallel Channel + dashed midline, and unmitigated FVG gaps) indexed in `candles`.
pub fn detect_overlay(candles: &[Candle]) -> StructureOverlay {
    detect_overlay_scaled(candles, false)
}

pub fn detect_overlay_scaled(candles: &[Candle], log_scale: bool) -> StructureOverlay {
    if candles.len() < 20 {
        return StructureOverlay::default();
    }
    let mut wolfe_best: Option<WolfeSignal> = None;
    for &(win, radius) in &[(180usize, 2usize), (180, 3), (240, 5), (420, 8)] {
        if candles.len() < radius * 2 + 12 {
            continue;
        }
        let offset = candles.len().saturating_sub(win);
        let slice = &candles[offset..];
        let piv = pivots_with_radius(slice, radius);
        let candidate = [wolfe(slice, &piv, BEAR), wolfe(slice, &piv, BULL)]
            .into_iter()
            .flatten()
            .filter(|w| w.state != State::Failed)
            .max_by_key(|w| (w.state == State::Confirmed, w.state == State::Touched, w.points[4].0));
        if let Some(mut w) = candidate {
            for p in &mut w.points {
                p.0 += offset;
            }
            w.line_13.0 += offset;
            w.line_13.2 += offset;
            w.line_24.0 += offset;
            w.line_24.2 += offset;
            w.epa_line.0 += offset;
            w.epa_line.2 += offset;
            let better = wolfe_best.as_ref().is_none_or(|cur| {
                (w.state == State::Confirmed, w.state == State::Touched, w.points[4].0)
                    > (cur.state == State::Confirmed, cur.state == State::Touched, cur.points[4].0)
            });
            if better {
                wolfe_best = Some(w);
            }
        }
    }
    let broadening = detect_broadening_scaled(candles, log_scale);
    let channel = detect_parallel_channel(candles, log_scale);
    let fvgs = detect_fvgs(candles);
    let dual_fib_prz = detect_dual_fib_prz(candles);
    StructureOverlay {
        wolfe: wolfe_best,
        broadening,
        channel,
        fvgs,
        dual_fib_prz,
    }
}

/// Detect active Dual-Fibonacci Confluence PRZ (2-pt X->A external Fib extension overlapped
/// with 3-pt A->B->C trend-based Fib extension) in global `candles` coordinates.
pub fn detect_dual_fib_prz(candles: &[Candle]) -> Option<DualFibPrzSignal> {
    if candles.len() < 24 {
        return None;
    }
    let mut best: Option<(f64, DualFibPrzSignal)> = None;
    for &(win, radius) in &[(180usize, 2usize), (220, 3), (320, 5)] {
        if candles.len() < radius * 2 + 16 {
            continue;
        }
        let offset = candles.len().saturating_sub(win);
        let slice = &candles[offset..];
        let piv = pivots_with_radius(slice, radius);
        if piv.len() < 4 {
            continue;
        }
        for bullish in [false, true] {
            if let Some((score, mut sig)) = find_dual_fib_prz_dir(slice, &piv, bullish) {
                sig.point_x.0 += offset;
                sig.point_a.0 += offset;
                sig.point_b.0 += offset;
                sig.point_c.0 += offset;
                if best.as_ref().is_none_or(|(s, _)| score > *s) {
                    best = Some((score, sig));
                }
            }
        }
    }
    best.map(|(_, sig)| sig)
}

fn find_dual_fib_prz_dir(
    slice: &[Candle],
    pivots: &[Pivot],
    bullish: bool,
) -> Option<(f64, DualFibPrzSignal)> {
    const BLUE_RATIOS: [f64; 4] = [1.13, 1.272, 1.382, 1.618];
    const WHITE_RATIOS: [f64; 4] = [1.0, 1.272, 1.382, 1.618];

    let n = slice.len();
    let last_idx = n - 1;
    let last_close = slice[last_idx].close;
    if !last_close.is_finite() || last_close <= 0.0 {
        return None;
    }
    let mut tr_sum = 0.0;
    let mut tr_cnt = 0usize;
    for w in slice[n.saturating_sub(20)..].windows(2) {
        let tr = true_range(w[0].close, &w[1]);
        if tr.is_finite() && tr > 0.0 {
            tr_sum += tr;
            tr_cnt += 1;
        }
    }
    let atr = if tr_cnt > 0 {
        (tr_sum / tr_cnt as f64).max(last_close * 0.002)
    } else {
        last_close * 0.005
    };

    // sign = +1 for BEAR reversal PRZ above price (X high -> A low -> B high -> C low -> rally into PRZ)
    // sign = -1 for BULL reversal PRZ below price (X low -> A high -> B low -> C high -> drop into PRZ)
    let sign = if bullish { -1.0 } else { 1.0 };
    let x_is_high = !bullish;
    let xs: Vec<Pivot> = pivots.iter().copied().filter(|p| p.high == x_is_high).collect();
    let ys: Vec<Pivot> = pivots.iter().copied().filter(|p| p.high != x_is_high).collect();
    if xs.len() < 2 || ys.len() < 2 {
        return None;
    }
    let x_cand = &xs[xs.len().saturating_sub(10)..];
    let y_cand = &ys[ys.len().saturating_sub(10)..];

    let mut best: Option<(f64, DualFibPrzSignal)> = None;
    for &px in x_cand {
        for &pa in y_cand {
            if pa.index <= px.index + 2 {
                continue;
            }
            let xa = (px.price - pa.price) * sign;
            if xa < 2.2 * atr {
                continue;
            }
            // A must be the dominant extreme between X and A (no significantly deeper extreme right next to it).
            let between_xa_ok = slice[px.index..=pa.index]
                .iter()
                .all(|bar| {
                    let ext = if bullish { bar.high } else { bar.low };
                    (ext - pa.price) * sign >= -0.15 * atr
                });
            if !between_xa_ok {
                continue;
            }
            for &pb in x_cand {
                if pb.index <= pa.index + 1 {
                    continue;
                }
                let ab = (pb.price - pa.price) * sign;
                if ab <= 0.0 {
                    continue;
                }
                let b_ret = ab / xa;
                if !(0.45..=0.93).contains(&b_ret) {
                    continue;
                }
                for &pc in y_cand {
                    if pc.index <= pb.index + 1 || last_idx.saturating_sub(pc.index) > 95 {
                        continue;
                    }
                    // C must hold above A (in reflected space) and retrace a healthy 35%–86% of A->B.
                    if (pc.price - pa.price) * sign <= 0.12 * xa {
                        continue;
                    }
                    let c_ret = (pb.price - pc.price) * sign / ab;
                    if !(0.35..=0.86).contains(&c_ret) {
                        continue;
                    }
                    // No candle between A and C may break beyond A.
                    let a_held = slice[pa.index..=pc.index].iter().all(|bar| {
                        let ext = if bullish { bar.high } else { bar.low };
                        (ext - pa.price) * sign >= -0.15 * atr
                    });
                    if !a_held {
                        continue;
                    }
                    // Collect all tight Dual-Fib confluence clusters strictly beyond X (in direction `sign`).
                    let mut clusters: Vec<FibCluster> = Vec::new();
                    for &rb in &BLUE_RATIOS {
                        let b_lvl = pa.price + sign * rb * xa;
                        if b_lvl <= 0.0 {
                            continue;
                        }
                        for &rw in &WHITE_RATIOS {
                            let w_lvl = pc.price + sign * rw * ab;
                            if w_lvl <= 0.0 {
                                continue;
                            }
                            let lo = b_lvl.min(w_lvl);
                            let hi = b_lvl.max(w_lvl);
                            let gap_pct = (hi - lo) / lo.max(1e-9);
                            if gap_pct <= 0.011 && (0.5 * (lo + hi) - px.price) * sign > 0.0 {
                                clusters.push(FibCluster {
                                    blue_ratio: rb,
                                    white_ratio: rw,
                                    low: lo,
                                    high: hi,
                                });
                            }
                        }
                    }
                    if clusters.is_empty() {
                        continue;
                    }
                    // Order clusters progressively away from A (closest beyond X first).
                    clusters.sort_by(|u, v| {
                        let du = (0.5 * (u.low + u.high) - pa.price) * sign;
                        let dv = (0.5 * (v.low + v.high) - pa.price) * sign;
                        du.total_cmp(&dv)
                    });
                    // Prefer the iconic dual-1.272 (or 1.272x*) cluster when present; otherwise tightest first cluster.
                    let prim_idx = clusters
                        .iter()
                        .position(|c| (c.blue_ratio - 1.272).abs() < 0.01 && (c.white_ratio - 1.272).abs() < 0.01)
                        .or_else(|| {
                            clusters.iter().position(|c| {
                                (c.blue_ratio - 1.272).abs() < 0.01 || (c.white_ratio - 1.272).abs() < 0.01
                            })
                        })
                        .unwrap_or(0);
                    let primary = clusters[prim_idx];
                    let prim_far = if bullish { primary.low } else { primary.high };
                    let prim_near = if bullish { primary.high } else { primary.low };
                    let secondary = clusters
                        .iter()
                        .skip(prim_idx + 1)
                        .copied()
                        .find(|c| {
                            let c_near = if bullish { c.high } else { c.low };
                            (c_near - prim_far) * sign > 0.002 * prim_far
                        });
                    let outer_edge = secondary.map_or(prim_far, |s| if bullish { s.low } else { s.high });
                    let invalidation = (outer_edge + sign * 0.55 * atr).max(1e-9);

                    // Check post-C price action: must not be invalidated or already collapsed below A.
                    let post_c = &slice[pc.index + 1..];
                    if post_c.is_empty() {
                        continue;
                    }
                    let blown_past = post_c.iter().any(|bar| (bar.close - invalidation) * sign > 0.0);
                    let broke_a = post_c.iter().any(|bar| {
                        let ext = if bullish { bar.high } else { bar.low };
                        (ext - pa.price) * sign < -0.25 * atr
                    });
                    if blown_past || broke_a {
                        continue;
                    }

                    // Price must have actually launched past C toward B/X (approaching or testing PRZ).
                    let max_progress = post_c
                        .iter()
                        .map(|bar| {
                            let ext = if bullish { bar.low } else { bar.high };
                            (ext - pa.price) * sign
                        })
                        .fold(f64::NEG_INFINITY, f64::max);
                    let prim_dist = (prim_near - pa.price) * sign;
                    if max_progress < ab * 0.85 {
                        continue;
                    }

                    let touched_prz = max_progress >= prim_dist - 0.30 * atr;
                    let cur_dist = (last_close - pa.price) * sign;
                    let in_zone_now = cur_dist >= prim_dist - 0.35 * atr
                        && (last_close - invalidation) * sign <= 0.0;
                    let state = if touched_prz && cur_dist < prim_dist - 0.45 * atr {
                        State::Confirmed
                    } else if in_zone_now {
                        State::Touched
                    } else if cur_dist >= ab * 0.72 {
                        State::Waiting
                    } else {
                        continue;
                    };

                    // Score: reward active state, clean B/C Fib pre-validation, tight cluster, dual-127.2%, and recency.
                    let b_fit = 1.0 - (b_ret - 0.786).abs().min((b_ret - 0.618).abs()) * 3.0;
                    let c_fit = 1.0 - (c_ret - 0.618).abs().min((c_ret - 0.50).abs()) * 3.0;
                    let gap_pct = (primary.high - primary.low) / primary.low.max(1e-9);
                    let state_bonus = match state {
                        State::Touched => 36.0,
                        State::Confirmed => 30.0,
                        State::Waiting => 18.0,
                        State::Failed => -100.0,
                    };
                    let dual_1272_bonus = if (primary.blue_ratio - 1.272).abs() < 0.01
                        && (primary.white_ratio - 1.272).abs() < 0.01
                    {
                        16.0
                    } else {
                        0.0
                    };
                    let sec_bonus = if secondary.is_some() { 10.0 } else { 0.0 };
                    let recency = 12.0 - (last_idx.saturating_sub(pc.index) as f64) * 0.12;
                    let prominence = (xa / atr).min(12.0) * 1.6;
                    let score = state_bonus
                        + dual_1272_bonus
                        + sec_bonus
                        + b_fit * 12.0
                        + c_fit * 12.0
                        + (0.012 - gap_pct) * 1200.0
                        + recency
                        + prominence;

                    let sig = DualFibPrzSignal {
                        bullish,
                        state,
                        point_x: (px.index, px.price),
                        point_a: (pa.index, pa.price),
                        point_b: (pb.index, pb.price),
                        point_c: (pc.index, pc.price),
                        primary,
                        secondary,
                        target_t1: px.price,
                        target_t2: pb.price,
                        invalidation,
                    };
                    if best.as_ref().is_none_or(|(s, _)| score > *s) {
                        best = Some((score, sig));
                    }
                }
            }
        }
    }
    best
}

/// Detect active (non-failed) Wolfe Wave on the tail of a candle series for resonance integration.
pub fn detect_wolfe(candles: &[Candle]) -> Option<WolfeSignal> {
    detect_overlay(candles).wolfe
}

#[inline]
fn to_space(p: f64, log_scale: bool) -> f64 {
    if log_scale {
        p.max(1e-12).ln()
    } else {
        p
    }
}

#[inline]
fn from_space(y: f64, log_scale: bool) -> f64 {
    if log_scale {
        y.clamp(-30.0, 30.0).exp()
    } else {
        y
    }
}

/// Fit an active parallel trend channel (solid upper/lower rails + 50% dashed midline)
/// in either linear or logarithmic price coordinates.
pub fn detect_parallel_channel(candles: &[Candle], log_scale: bool) -> Option<ParallelChannelSignal> {
    let n = candles.len();
    if n < 24 {
        return None;
    }
    let mut best: Option<(f64, ParallelChannelSignal)> = None;
    for &win in &[36usize, 56, 84, 120, 180] {
        if win > n {
            continue;
        }
        let start = n - win;
        let slice = &candles[start..];
        if slice.iter().any(|c| !c.high.is_finite() || !c.low.is_finite() || c.low <= 0.0 || c.high <= 0.0) {
            continue;
        }
        let mid_x = (win - 1) as f64 * 0.5;
        let (mut cov, mut var, mut bar_span_sum) = (0.0, 0.0, 0.0);
        for (i, c) in slice.iter().enumerate() {
            let yh = to_space(c.high, log_scale);
            let yl = to_space(c.low, log_scale);
            let ym = 0.5 * (yh + yl);
            let dx = i as f64 - mid_x;
            cov += dx * ym;
            var += dx * dx;
            bar_span_sum += (yh - yl).max(1e-9);
        }
        if var <= 0.0 {
            continue;
        }
        let slope = cov / var;
        let mut up_res: Vec<f64> = slice
            .iter()
            .enumerate()
            .map(|(i, c)| to_space(c.high, log_scale) - slope * i as f64)
            .collect();
        let mut lo_res: Vec<f64> = slice
            .iter()
            .enumerate()
            .map(|(i, c)| to_space(c.low, log_scale) - slope * i as f64)
            .collect();
        up_res.sort_by(f64::total_cmp);
        lo_res.sort_by(f64::total_cmp);
        // Robust 96th / 4th percentile envelope prevents a single spike wick from ruining the channel.
        let hi_idx = ((win as f64 * 0.96).floor() as usize).min(win - 1);
        let lo_idx = ((win as f64 * 0.04).ceil() as usize).min(win - 1);
        let up_b = up_res[hi_idx];
        let lo_b = lo_res[lo_idx];
        let chan_w = up_b - lo_b;
        let avg_bar_span = (bar_span_sum / win as f64).max(1e-9);
        if chan_w < avg_bar_span * 1.4 || chan_w > avg_bar_span * 16.0 {
            continue;
        }
        let inside = slice
            .iter()
            .enumerate()
            .filter(|(i, c)| {
                let yc = to_space(c.close, log_scale);
                let u = up_b + slope * *i as f64;
                let l = lo_b + slope * *i as f64;
                let tol = chan_w * 0.08;
                yc >= l - tol && yc <= u + tol
            })
            .count();
        if inside * 100 < win * 84 {
            continue;
        }
        // Check that both upper and lower halves are actually visited (real channel, not one-sided curve).
        let touch_hi = slice
            .iter()
            .enumerate()
            .filter(|(i, c)| to_space(c.high, log_scale) >= up_b + slope * *i as f64 - chan_w * 0.16)
            .count();
        let touch_lo = slice
            .iter()
            .enumerate()
            .filter(|(i, c)| to_space(c.low, log_scale) <= lo_b + slope * *i as f64 + chan_w * 0.16)
            .count();
        if touch_hi < 2 || touch_lo < 2 {
            continue;
        }
        let mid_b = 0.5 * (up_b + lo_b);
        let dx_end = (win - 1) as f64;
        let upper_start = from_space(up_b, log_scale);
        let upper_end = from_space(up_b + slope * dx_end, log_scale);
        let mid_start = from_space(mid_b, log_scale);
        let mid_end = from_space(mid_b + slope * dx_end, log_scale);
        let lower_start = from_space(lo_b, log_scale);
        let lower_end = from_space(lo_b + slope * dx_end, log_scale);
        if !(upper_start > lower_start && upper_end > lower_end && lower_start > 0.0 && lower_end > 0.0) {
            continue;
        }
        let compactness = chan_w / avg_bar_span;
        let score = (inside as f64 / win as f64) * 100.0 + (win as f64).ln() * 14.0 - compactness * 3.5;
        let sig = ParallelChannelSignal {
            descending: slope < 0.0,
            log_fitted: log_scale,
            start_idx: start,
            end_idx: n - 1,
            upper_start,
            upper_end,
            mid_start,
            mid_end,
            lower_start,
            lower_end,
        };
        if best.as_ref().is_none_or(|(s, _)| score > *s) {
            best = Some((score, sig));
        }
    }
    best.map(|(_, sig)| sig)
}

/// Detect the nearest truly unmitigated 3-candle Fair Value Gaps (FVG / 未回补失衡缺口).
/// Uses strictly causal formation-time ATR (`candles[..=i+1]`) so later volatility changes never
/// retroactively repaint whether an earlier FVG qualified. Any portion later touched by subsequent
/// candle highs/lows is trimmed away so `[bottom, top]` remains pure unmitigated imbalance space.
pub fn detect_fvgs(candles: &[Candle]) -> Vec<FvgZone> {
    let n = candles.len();
    if n < 16 {
        return Vec::new();
    }
    // Precompute causal rolling 14-bar ATR at every candle index `k` using ONLY `candles[..=k]`.
    let mut causal_atr = vec![0.0_f64; n];
    let mut tr_window = [0.0_f64; 14];
    let mut tr_sum = 0.0_f64;
    let mut tr_cnt = 0usize;
    for k in 1..n {
        let tr = true_range(candles[k - 1].close, &candles[k]);
        if tr.is_finite() && tr > 0.0 {
            let slot = (k - 1) % 14;
            if tr_cnt >= 14 {
                tr_sum -= tr_window[slot];
            } else {
                tr_cnt += 1;
            }
            tr_window[slot] = tr;
            tr_sum += tr;
        }
        causal_atr[k] = if tr_cnt > 0 { tr_sum / tr_cnt as f64 } else { 0.0 };
    }

    let lookback_start = n.saturating_sub(120);
    let last_close = candles[n - 1].close;
    let mut found = Vec::new();
    for i in (lookback_start + 1)..(n - 1) {
        // Confirmed only after candle `i + 1` closes; evaluate threshold using causal ATR at `i + 1`.
        let formed_atr = causal_atr[i + 1];
        if formed_atr <= 0.0 {
            continue;
        }
        let min_gap = formed_atr * 0.30;
        let prev = &candles[i - 1];
        let mid = &candles[i];
        let next = &candles[i + 1];
        if mid.close > mid.open && next.low > prev.high + min_gap {
            let orig_bottom = prev.high;
            let orig_top = next.low;
            let mid_ce = 0.5 * (orig_bottom + orig_top);
            let bottom = orig_bottom;
            let mut top = orig_top;
            let mut touched_mid = false;
            for c in &candles[i + 2..] {
                if c.low <= mid_ce {
                    touched_mid = true;
                }
                top = top.min(c.low);
                if top <= bottom + min_gap {
                    break;
                }
            }
            if top > bottom + min_gap {
                found.push(FvgZone {
                    bullish: true,
                    start_idx: i,
                    top,
                    bottom,
                    orig_top,
                    orig_bottom,
                    formed_atr,
                    touched_mid,
                });
            }
        } else if mid.close < mid.open && next.high + min_gap < prev.low {
            let orig_bottom = next.high;
            let orig_top = prev.low;
            let mid_ce = 0.5 * (orig_bottom + orig_top);
            let mut bottom = orig_bottom;
            let top = orig_top;
            let mut touched_mid = false;
            for c in &candles[i + 2..] {
                if c.high >= mid_ce {
                    touched_mid = true;
                }
                bottom = bottom.max(c.high);
                if top <= bottom + min_gap {
                    break;
                }
            }
            if top > bottom + min_gap {
                found.push(FvgZone {
                    bullish: false,
                    start_idx: i,
                    top,
                    bottom,
                    orig_top,
                    orig_bottom,
                    formed_atr,
                    touched_mid,
                });
            }
        }
    }
    // Keep up to 3 most relevant unmitigated FVGs closest to current price.
    found.sort_by(|a, b| {
        let da = (0.5 * (a.top + a.bottom) - last_close).abs();
        let db = (0.5 * (b.top + b.bottom) - last_close).abs();
        da.total_cmp(&db)
    });
    found.truncate(3);
    found
}

fn find_broadening_in_window(
    candles: &[Candle],
    offset: usize,
    radius: usize,
    log_scale: bool,
) -> Option<BroadeningSignal> {
    let slice = &candles[offset..];
    if slice.len() < 24 {
        return None;
    }
    let piv = pivots_with_radius(slice, radius);
    let highs: Vec<Pivot> = piv.iter().copied().filter(|p| p.high).collect();
    let lows: Vec<Pivot> = piv.iter().copied().filter(|p| !p.high).collect();
    if highs.len() < 2 || lows.len() < 2 {
        return None;
    }
    let last_local = slice.len() - 1;
    let last_close = slice[last_local].close;
    if !last_close.is_finite() || last_close <= 0.0 {
        return None;
    }

    // Search outer pivot pairs (not just the very last pivot, which may be a lower-high bounce
    // after touching the upper rail—exactly like BTC 2026-09 $87k after 2025-10 $126k!).
    let mut best: Option<(f64, BroadeningSignal)> = None;
    let h_slice = &highs[highs.len().saturating_sub(8)..];
    let l_slice = &lows[lows.len().saturating_sub(8)..];
    for i in 0..h_slice.len() {
        for j in (i + 1)..h_slice.len() {
            let (h1, h2) = (h_slice[i], h_slice[j]);
            if h2.index <= h1.index + 3 {
                continue;
            }
            let h1_y = to_space(h1.price, log_scale);
            let h2_y = to_space(h2.price, log_scale);
            let up_slope = (h2_y - h1_y) / (h2.index - h1.index) as f64;
            for a in 0..l_slice.len() {
                for b in (a + 1)..l_slice.len() {
                    let (l1, l2) = (l_slice[a], l_slice[b]);
                    if l2.index <= l1.index + 3 {
                        continue;
                    }
                    let l1_y = to_space(l1.price, log_scale);
                    let l2_y = to_space(l2.price, log_scale);
                    let lo_slope = (l2_y - l1_y) / (l2.index - l1.index) as f64;
                    let ascending = up_slope > 0.0 && lo_slope > 0.0 && up_slope > lo_slope * 1.20;
                    let descending = up_slope < 0.0 && lo_slope < 0.0 && lo_slope < up_slope * 1.20;
                    if !ascending && !descending {
                        continue;
                    }
                    let start_x = h1.index.min(l1.index);
                    let end_anchor = h2.index.max(l2.index);
                    let span = end_anchor.saturating_sub(start_x);
                    if span < 12 || last_local.saturating_sub(end_anchor) > span.max(24) {
                        continue;
                    }
                    let eval_up_y = |x: usize| h1_y + up_slope * (x as f64 - h1.index as f64);
                    let eval_lo_y = |x: usize| l1_y + lo_slope * (x as f64 - l1.index as f64);
                    let (up_start_y, lo_start_y) = (eval_up_y(start_x), eval_lo_y(start_x));
                    let (up_now_y, lo_now_y) = (eval_up_y(last_local), eval_lo_y(last_local));
                    if up_start_y <= lo_start_y || up_now_y <= lo_now_y {
                        continue;
                    }
                    let widen_ratio = (up_now_y - lo_now_y) / (up_start_y - lo_start_y);
                    if widen_ratio < 1.18 {
                        continue;
                    }
                    let (up_now, lo_now) = (from_space(up_now_y, log_scale), from_space(lo_now_y, log_scale));
                    if lo_now <= 0.0 || up_now <= lo_now {
                        continue;
                    }
                    let window = &slice[start_x..=last_local];
                    let inside = window
                        .iter()
                        .enumerate()
                        .filter(|(k, bar)| {
                            let x = start_x + k;
                            let u = eval_up_y(x);
                            let l = eval_lo_y(x);
                            let tol = (u - l) * 0.10;
                            let c = to_space(bar.close, log_scale);
                            c >= l - tol && c <= u + tol
                        })
                        .count();
                    if inside * 100 < window.len() * 78 {
                        continue;
                    }
                    let containment = inside as f64 / window.len() as f64;
                    let score = containment * 100.0 + (window.len() as f64).ln() * 12.0;
                    let pos = ((to_space(last_close, log_scale) - lo_now_y) / (up_now_y - lo_now_y))
                        .clamp(0.0, 1.0);
                    let sig = BroadeningSignal {
                        ascending,
                        upper_line: (offset + h1.index, h1.price, offset + last_local, up_now),
                        lower_line: (offset + l1.index, l1.price, offset + last_local, lo_now),
                        upper_now: up_now,
                        lower_now: lo_now,
                        position: pos,
                    };
                    if best.as_ref().is_none_or(|(s, _)| score > *s) {
                        best = Some((score, sig));
                    }
                }
            }
        }
    }
    best.map(|(_, sig)| sig)
}

/// Detect macro or swing Ascending/Descending Broadening Wedge (megaphone / expanding channel).
pub fn detect_broadening(candles: &[Candle]) -> Option<BroadeningSignal> {
    detect_broadening_scaled(candles, false)
}

pub fn detect_broadening_scaled(candles: &[Candle], log_scale: bool) -> Option<BroadeningSignal> {
    if candles.len() < 24 {
        return None;
    }
    let n = candles.len();
    // Try swing scale (recent 160 bars) AND macro scale (full history) so both small and large
    // timeframes detect active broadening wedges reliably.
    let mut configs: Vec<(usize, usize)> = Vec::new();
    if n >= 200 {
        configs.push((0, (n / 35).clamp(8, 16)));
    }
    if n >= 90 {
        configs.push((n.saturating_sub(180), 4));
    }
    configs.push((n.saturating_sub(120), 2));
    for (offset, radius) in configs {
        if let Some(sig) = find_broadening_in_window(candles, offset, radius, log_scale) {
            return Some(sig);
        }
    }
    None
}

fn flag(candles: &[Candle], dir: Direction) -> Option<Flag> {
    let mut waiting = None;
    let mut latest_event = None;
    for end in (candles.len().saturating_sub(3)..=candles.len()).rev() {
        for length in (5..=38).rev() {
            if length > end {
                continue;
            }
            let start = end - length;
            let Some((upper, lower, slope)) =
                flag_channel(candles, &candles[start..end], start, dir)
            else {
                continue;
            };
            let mut outcome = Flag {
                state: State::Waiting,
                breakout: upper,
                failure: lower,
            };
            let mut event = None;
            for (offset, bar) in candles[end..].iter().enumerate() {
                let shift = slope * offset as f64;
                let close = dir.close(bar);
                if close < lower + shift {
                    outcome = Flag {
                        state: State::Failed,
                        breakout: upper + shift,
                        failure: lower + shift,
                    };
                    event = Some(end + offset);
                    break;
                }
                if outcome.state == State::Waiting && close > upper + shift {
                    outcome = Flag {
                        state: State::Confirmed,
                        breakout: upper + shift,
                        failure: lower + shift,
                    };
                    event = Some(end + offset);
                }
            }
            if let Some(index) = event {
                if latest_event
                    .as_ref()
                    .is_none_or(|(latest, _)| index > *latest)
                {
                    latest_event = Some((index, outcome));
                }
            } else if end == candles.len() && waiting.is_none() {
                waiting = Some(outcome);
            }
        }
    }
    latest_event.map(|(_, signal)| signal).or(waiting)
}

fn flag_channel(
    candles: &[Candle],
    channel: &[Candle],
    start: usize,
    dir: Direction,
) -> Option<(f64, f64, f64)> {
    let (min_low, max_high) = channel
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), bar| {
            (lo.min(dir.low(bar)), hi.max(dir.high(bar)))
        });
    let (high_center, high_slope) = line(channel.iter().map(|b| dir.high(b)), channel.len());
    let (low_center, low_slope) = line(channel.iter().map(|b| dir.low(b)), channel.len());
    let slope = (high_slope + low_slope) / 2.0;
    let midpoint = (channel.len() - 1) as f64 / 2.0;
    for length in 5..=16 {
        let Some(begin) = start.checked_sub(length) else {
            break;
        };
        let pole = &candles[begin..start];
        let first = dir.close(&pole[0]);
        let last = dir.close(pole.last()?);
        let rise = last - first;
        let average_range = pole
            .windows(2)
            .map(|p| true_range(p[0].close, &p[1]))
            .sum::<f64>()
            / (length - 1) as f64;
        let path = pole
            .windows(2)
            .map(|p| (p[1].close - p[0].close).abs())
            .sum::<f64>();
        if rise <= 0.0
            || rise < 2.5 * average_range
            || rise < 0.65 * path
            || !(0.08 * rise..=0.50 * rise).contains(&(last - min_low))
            || max_high > last + 0.12 * rise
            || slope > 0.01 * rise
            || (high_slope - low_slope).abs() * (2.0 * midpoint) > 0.15 * rise
        {
            continue;
        }
        let (upper, lower) = channel.iter().enumerate().fold(
            (f64::NEG_INFINITY, f64::INFINITY),
            |(hi, lo), (i, bar)| {
                let s = slope * i as f64;
                (hi.max(dir.high(bar) - s), lo.min(dir.low(bar) - s))
            },
        );
        if upper - lower > 0.35 * rise || high_center - low_center < 0.35 * (upper - lower) {
            continue;
        }
        let shift = slope * channel.len() as f64;
        return Some((upper + shift, lower + shift, slope));
    }
    None
}

fn line(values: impl Iterator<Item = f64>, length: usize) -> (f64, f64) {
    let midpoint = (length - 1) as f64 / 2.0;
    let (sum, covariance, variance) =
        values
            .enumerate()
            .fold((0.0, 0.0, 0.0), |(sum, cov, var), (i, price)| {
                let x = i as f64 - midpoint;
                (sum + price, cov + x * price, var + x * x)
            });
    (sum / length as f64, covariance / variance)
}

#[derive(Clone, Copy)]
struct Pivot {
    index: usize,
    price: f64,
    high: bool,
}

fn pivots(candles: &[Candle]) -> Vec<Pivot> {
    pivots_with_radius(candles, 2)
}

fn pivots_with_radius(candles: &[Candle], radius: usize) -> Vec<Pivot> {
    let mut result: Vec<Pivot> = Vec::new();
    let win = radius * 2 + 1;
    if candles.len() < win {
        return result;
    }
    for offset in 0..=candles.len() - win {
        let idx = offset + radius;
        let center = &candles[idx];
        let left = &candles[offset..idx];
        let right = &candles[idx + 1..offset + win];
        let high = left.iter().chain(right.iter()).all(|bar| center.high > bar.high);
        let low = left.iter().chain(right.iter()).all(|bar| center.low < bar.low);
        if high == low {
            continue;
        }
        let pivot = Pivot {
            index: idx,
            price: if high { center.high } else { center.low },
            high,
        };
        match result.last_mut() {
            Some(prev) if prev.high == high => {
                if (high && pivot.price > prev.price) || (!high && pivot.price < prev.price) {
                    *prev = pivot;
                }
            }
            _ => result.push(pivot),
        }
    }
    result
}

/// Detect 5-point Wolfe Wave (`1-2-3-4-5`) with `1-4` EPA projection and `2-4` breakout rail.
/// `BEAR` detects a bearish rising 5-point wedge/channel (P1 high, P2 low, P3 higher high,
/// P4 higher low with P4 < P1 so 1-4 EPA projects downward, P5 touching/sweeping 1-3 rail);
/// `BULL` is the exact mathematical mirror targeting upward.
fn wolfe(candles: &[Candle], pivots: &[Pivot], dir: Direction) -> Option<WolfeSignal> {
    if candles.len() < 20 || pivots.len() < 5 {
        return None;
    }
    let last_idx = candles.len() - 1;
    // Reflect coordinates so both BEAR (s=+1) and BULL (s=-1) solve identical rising-wedge math.
    let s = -dir.0;
    let expect_p1_high = dir.0 < 0.0;

    for pts in pivots.windows(5).rev() {
        if pts[0].high != expect_p1_high {
            continue;
        }
        let [i1, i2, i3, i4, i5] = std::array::from_fn(|k| pts[k].index);
        if last_idx.saturating_sub(i5) > 45 || i5.saturating_sub(i1) < 8 || i5.saturating_sub(i1) > 160 {
            continue;
        }
        let [p1, p2, p3, p4, p5] = std::array::from_fn(|k| s * pts[k].price);
        // Core Wolfe Wave structure:
        //   P3 > P1 (higher high), P4 > P2 (higher low), P2 < P1, and P4 < P1 (so 1->4 EPA slopes toward target!)
        if !(p2 < p1 && p3 > p1 && p4 > p2 && p4 < p1 && p5 > p4) {
            continue;
        }
        let d13 = (i3 - i1) as f64;
        let d24 = (i4 - i2) as f64;
        let d14 = (i4 - i1) as f64;
        if d13 <= 0.0 || d24 <= 0.0 || d14 <= 0.0 {
            continue;
        }
        let slope_13 = (p3 - p1) / d13;
        let slope_24 = (p4 - p2) / d24;
        // Upper and lower rails must slope upward and converge or stay roughly parallel.
        if slope_13 <= 0.0 || slope_24 <= 0.0 || slope_24 < slope_13 * 0.40 || slope_24 > slope_13 * 3.5 {
            continue;
        }
        let eval_13 = |x: usize| p1 + slope_13 * (x as f64 - i1 as f64);
        let eval_24 = |x: usize| p2 + slope_24 * (x as f64 - i2 as f64);
        let eval_14 = |x: usize| p1 + (p4 - p1) / d14 * (x as f64 - i1 as f64);

        let chan_h = (eval_13(i4) - p4).max(p1 - p2);
        if chan_h <= 0.0 {
            continue;
        }
        // Point 5 must reach near or overshoot the 1-3 upper rail (Sweet Zone).
        let rail13_at_5 = eval_13(i5);
        if p5 < rail13_at_5 - 0.35 * chan_h || p5 > rail13_at_5 + 0.85 * chan_h {
            continue;
        }

        // Compute ETA (intersection of 1-3 & 2-4 if converging, else project forward symmetrically).
        let span = i5 - i1;
        let eta_idx = if (slope_24 - slope_13) > 1e-12 {
            let num = (p1 - slope_13 * i1 as f64) - (p2 - slope_24 * i2 as f64);
            let x_apex = num / (slope_24 - slope_13);
            if x_apex.is_finite() && x_apex > i5 as f64 {
                (x_apex.round() as usize).clamp(last_idx + 2, last_idx + span.max(12))
            } else {
                last_idx + (span / 2).clamp(6, 24)
            }
        } else {
            last_idx + (span / 2).clamp(6, 24)
        };

        // Evaluate state from P5 through last_idx.
        let inv_raw = p5.max(rail13_at_5) + 0.18 * chan_h;
        let mut state = State::Waiting;
        for (idx, bar) in candles.iter().enumerate().skip(i5) {
            let c = s * bar.close;
            let rail13 = eval_13(idx);
            let rail24 = eval_24(idx);
            if c > inv_raw.max(rail13 + 0.45 * chan_h) {
                state = State::Failed;
                break;
            }
            if c < rail24 - 0.05 * chan_h {
                state = State::Confirmed;
            } else if state == State::Waiting && c <= rail13 {
                state = State::Touched;
            }
        }
        let target_raw = eval_14(eta_idx);
        let target = s * target_raw;
        let cur = candles[last_idx].close;
        // Preserve exact 1->4 anchor geometry: reject non-positive or runaway projections rather than
        // warping the endpoint off the true P1->P4 ray.
        if !target.is_finite() || target <= cur * 0.15 || target >= cur * 4.0 {
            continue;
        }
        let trigger = (s * eval_24(last_idx)).max(1e-12);
        let invalidation = (s * inv_raw).max(1e-12);
        let raw_points = std::array::from_fn(|k| (pts[k].index, pts[k].price));
        return Some(WolfeSignal {
            bullish: dir.0 > 0.0,
            state,
            points: raw_points,
            line_13: (i1, pts[0].price, last_idx, s * eval_13(last_idx)),
            line_24: (i2, pts[1].price, last_idx, s * eval_24(last_idx)),
            epa_line: (i1, pts[0].price, eta_idx, target),
            epa_target: target,
            trigger,
            invalidation,
        });
    }
    None
}

#[derive(Debug)]
struct Shark {
    state: State,
    far: f64,
    near: f64,
    confirmation: Option<f64>,
}

fn shark(candles: &[Candle], pivots: &[Pivot], dir: Direction) -> Option<Shark> {
    for points in pivots.windows(4).rev() {
        let b_index = points[3].index;
        if candles.len() - b_index > 27 {
            break;
        }
        if points[0].high == (dir.0 > 0.0) {
            continue;
        }
        let [o, x, a, b] = std::array::from_fn(|i| dir.0 * points[i].price);
        let (ox, xa, ab) = (x - o, x - a, b - a);
        if ox <= 0.0
            || !(0.382..=0.618).contains(&(xa / ox))
            || !(1.13..=1.618).contains(&(ab / xa))
        {
            continue;
        }
        let far = (x - 1.13 * ox).max(b - 2.24 * ab);
        let near = (x - 0.886 * ox).min(b - 1.618 * ab);
        if far >= near || dir.0 * far <= 0.0 || dir.0 * near <= 0.0 {
            continue;
        }
        let mut signal = Shark {
            state: State::Waiting,
            far,
            near,
            confirmation: None,
        };
        let mut event = b_index;
        for (i, bar) in candles.iter().enumerate().skip(b_index + 1) {
            let low = dir.low(bar);
            if low < far {
                signal.state = State::Failed;
                event = i;
                break;
            }
            if signal.state == State::Touched
                && signal
                    .confirmation
                    .is_some_and(|level| dir.close(bar) > level)
            {
                signal.state = State::Confirmed;
                event = i;
            }
            if signal.state == State::Waiting && low <= near {
                signal.state = State::Touched;
                event = i;
            }
            if signal.state == State::Touched {
                signal.confirmation = Some(dir.high(bar));
            }
        }
        let freshness = if signal.state == State::Waiting {
            13
        } else {
            7
        };
        if candles.len() - event <= freshness {
            return Some(signal);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bars(prices: &[f64], direction: Direction) -> Vec<Candle> {
        prices
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let close = if direction.0 > 0.0 { *p } else { 250.0 - p };
                Candle {
                    stamp: i as i64,
                    open: close,
                    high: close + 0.6,
                    low: close - 0.6,
                    close,
                    volume: None,
                    taker_buy_volume: None,
                }
            })
            .collect()
    }

    #[test]
    fn flags_wait_confirm_and_fail_in_both_directions() {
        let base = [
            100., 100.1, 99.9, 100., 100.1, 99.8, 100., 100.3, 100., 103., 106., 109., 112., 115.,
            118., 117., 116.5, 116., 115.5, 115.,
        ];
        for direction in [BULL, BEAR] {
            let mut data = base.to_vec();
            for (next, expected) in [
                (None, State::Waiting),
                (Some(118.), State::Confirmed),
                (Some(109.), State::Failed),
            ] {
                data.extend(next);
                let signal = flag(&bars(&data, direction), direction).unwrap();
                assert_eq!(signal.state, expected);
                assert!(signal.breakout > signal.failure);
                data.truncate(base.len());
            }
        }
        let straight: Vec<_> = (0..40).map(|i| 100.0 + i as f64).collect();
        assert!(flag(&bars(&straight, BULL), BULL).is_none());
        assert!(flag(&bars(&[100.; 40], BULL), BULL).is_none());
    }

    #[test]
    fn shark_uses_intersecting_zones_and_requires_next_close() {
        let mut prices = vec![
            108., 104., 100.6, 105., 111., 116., 119.4, 116., 113., 110.6, 114., 118., 124.4, 120.,
            115., 111., 109., 107., 106., 104.,
        ];
        for (added, expected) in [
            (None, State::Waiting),
            (Some(101.1), State::Touched),
            (Some(104.), State::Confirmed),
            (Some(97.), State::Failed),
        ] {
            prices.extend(added);
            for direction in [BULL, BEAR] {
                let candles = bars(&prices, direction);
                let signal = shark(&candles, &pivots(&candles), direction).unwrap();
                let offset = if direction.0 > 0.0 { 0.0 } else { 250.0 };
                assert!((signal.far + offset - 97.4).abs() < 0.00001);
                assert!((signal.near + offset - 100.73).abs() < 0.00001);
                assert_eq!(signal.state, expected);
            }
        }
        let flat = bars(&[100.; 40], BULL);
        assert!(shark(&flat, &pivots(&flat), BULL).is_none());
    }

    #[test]
    fn detects_bearish_and_bullish_wolfe_wave_with_epa_target() {
        // Synthetic 5-point bearish Wolfe Wave (Image 2 pattern):
        // P1=110 (high), P2=100 (low), P3=114 (high), P4=106 (low, < P1!), P5=118.5 (overshoots 1-3), then pulls back.
        let prices = [
            125.0, 118.0, 110.0, 102.0, 96.0, 99.0, 104.0, 108.0,
            110.0, // P1 (idx 8)
            106.0, 103.0, 101.0,
            100.0, // P2 (idx 12)
            104.0, 108.0, 111.0,
            114.0, // P3 (idx 16)
            111.0, 109.0, 107.0,
            106.0, // P4 (idx 20)
            109.0, 112.0, 115.0,
            118.5, // P5 (idx 24, sweeps 1-3 = 118.0)
            114.0, 111.0, // back inside channel -> Touched
        ];
        let bear_candles = bars(&prices, BULL);
        let bear_sig = wolfe(&bear_candles, &pivots(&bear_candles), BEAR).unwrap();
        assert!(!bear_sig.bullish);
        assert_eq!(bear_sig.state, State::Touched);
        assert!(bear_sig.epa_target < 106.0, "1-4 EPA must project downward below P4");
        assert!(bear_sig.invalidation > 118.5);

        // Exact mirror -> Bullish Wolfe Wave
        let bull_candles = bars(&prices, BEAR);
        let bull_sig = wolfe(&bull_candles, &pivots(&bull_candles), BULL).unwrap();
        assert!(bull_sig.bullish);
        assert_eq!(bull_sig.state, State::Touched);
        assert!(bull_sig.epa_target > 250.0 - 106.0);
    }

    #[test]
    fn detects_ascending_broadening_wedge_macro_structure() {
        // Mirrors Image 1: 2017 peak 20k -> 2018 low 3k -> 2021 peak 69k -> 2022 low 15.5k -> 2025 peak 126k -> pullback 48k
        let keyframes: [(usize, f64); 8] = [
            (0, 10_000.0),
            (5, 20_000.0),
            (12, 3_200.0),
            (22, 69_000.0),
            (30, 15_500.0),
            (42, 126_000.0),
            (48, 85_000.0),
            (54, 48_000.0),
        ];
        let mut series = Vec::new();
        for w in keyframes.windows(2) {
            let (i0, p0) = w[0];
            let (i1, p1) = w[1];
            let steps = i1 - i0;
            for k in 0..steps {
                let p = p0 + (p1 - p0) * (k as f64 / steps as f64);
                series.push(p);
            }
        }
        series.push(48_000.0);
        let candles = bars(&series, BULL);
        let wedge = detect_broadening(&candles).unwrap();
        assert!(wedge.ascending);
        assert!(wedge.upper_now > 120_000.0);
        assert!(wedge.lower_now > 20_000.0 && wedge.lower_now < 45_000.0);
    }

    #[test]
    fn detects_log_parallel_channel_and_unmitigated_fvg() {
        // Exponentially decaying parallel descending channel (constant % decline per bar).
        let mut candles = Vec::new();
        for i in 0..64 {
            let trend = 120_000.0 * (-0.012_f64 * i as f64).exp();
            let osc = ((i as f64 * 0.7).sin()) * 0.08;
            let close = trend * (1.0 + osc);
            candles.push(Candle {
                stamp: i as i64 * 86_400_000,
                open: close * 1.005,
                high: close * 1.025,
                low: close * 0.975,
                close,
                volume: Some(1000.0),
                taker_buy_volume: None,
            });
        }
        let ch = detect_parallel_channel(&candles, true).expect("log descending channel");
        assert!(ch.descending);
        assert!(ch.log_fitted);
        assert!(ch.upper_end > ch.mid_end && ch.mid_end > ch.lower_end);
        // Geometric midline check in log space: mid^2 ≈ upper * lower
        let geom = (ch.upper_end * ch.lower_end).sqrt();
        assert!((ch.mid_end - geom).abs() / geom < 0.005);

        // Inject a sharp unmitigated bearish FVG near the end
        let mut fvg_bars = candles[..20].to_vec();
        fvg_bars.push(Candle {
            stamp: 20 * 86_400_000,
            open: 90_000.0,
            high: 91_000.0,
            low: 88_000.0,
            close: 89_000.0,
            volume: Some(1000.0),
            taker_buy_volume: None,
        });
        fvg_bars.push(Candle {
            stamp: 21 * 86_400_000,
            open: 89_000.0,
            high: 89_200.0,
            low: 76_000.0,
            close: 77_000.0,
            volume: Some(3000.0),
            taker_buy_volume: None,
        });
        fvg_bars.push(Candle {
            stamp: 22 * 86_400_000,
            open: 77_000.0,
            high: 80_000.0,
            low: 75_000.0,
            close: 76_000.0,
            volume: Some(1500.0),
            taker_buy_volume: None,
        });
        let fvgs = detect_fvgs(&fvg_bars);
        assert!(
            fvgs.iter().any(|z| !z.bullish && (z.top - 88_000.0).abs() < 1.0 && (z.bottom - 80_000.0).abs() < 1.0),
            "expected unmitigated bearish FVG 80k..88k, got {fvgs:?}"
        );
        // Partial retest up to 84,000 must trim the filled lower half so only 84k..88k remains empty!
        fvg_bars.push(Candle {
            stamp: 23 * 86_400_000,
            open: 76_000.0,
            high: 84_000.0,
            low: 75_500.0,
            close: 78_000.0,
            volume: Some(1200.0),
            taker_buy_volume: None,
        });
        let trimmed = detect_fvgs(&fvg_bars);
        assert!(
            trimmed.iter().any(|z| !z.bullish && (z.top - 88_000.0).abs() < 1.0 && (z.bottom - 84_000.0).abs() < 1.0),
            "expected partially-filled bearish FVG trimmed to 84k..88k, got {trimmed:?}"
        );
    }

    #[test]
    fn detects_dual_fib_prz_red_box_and_bullish_mirror() {
        // Exact BTC Dec 5-6 structure from @老鸭头一森赫 chart:
        // X = 46,121.73, A = 40,838.57, B = 44,997.96 (78.6% of XA), C = 42,517.45 (~60% of AB),
        // then rally to 46,722 (AB=CD 100%) targeting Dual-127.2% Red Box 47,559–47,808 & Dual-138.2% 48,140–48,266.
        let keyframes: [(usize, f64); 8] = [
            (0, 49_000.0),
            (4, 44_200.0),
            (8, 46_121.73),  // X (Blue 100%)
            (16, 40_838.57), // A (Blue 0% / White A)
            (22, 44_997.96), // B (White B, ~78.6% of XA)
            (28, 42_517.45), // C (White 0%, ~60% of AB)
            (34, 45_200.0),
            (38, 46_722.0),  // Approaching Red Box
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
        series.push(46_722.0);
        let bear_bars: Vec<Candle> = series
            .iter()
            .enumerate()
            .map(|(i, &p)| Candle {
                stamp: i as i64 * 900_000,
                open: p,
                high: p + 120.0,
                low: p - 120.0,
                close: p,
                volume: Some(1000.0),
                taker_buy_volume: None,
            })
            .collect();
        let prz = detect_dual_fib_prz(&bear_bars).expect("bearish Dual-Fib PRZ");
        assert!(!prz.bullish);
        assert_eq!(prz.state, State::Waiting);
        assert!((prz.primary.blue_ratio - 1.272).abs() < 0.01);
        assert!((prz.primary.white_ratio - 1.272).abs() < 0.01);
        assert!(
            prz.primary.low > 47_200.0 && prz.primary.high < 48_100.0,
            "expected Red Box near 47,559..47,808, got {:?}",
            prz.primary
        );
        let sec = prz.secondary.expect("dual 138.2% secondary defense");
        assert!(sec.low > prz.primary.high && sec.high < 48_600.0);

        // Exact mirror -> Bullish Dual-Fib PRZ below price
        let bull_bars: Vec<Candle> = series
            .iter()
            .enumerate()
            .map(|(i, &p)| {
                let mp = 100_000.0 - p;
                Candle {
                    stamp: i as i64 * 900_000,
                    open: mp,
                    high: mp + 120.0,
                    low: mp - 120.0,
                    close: mp,
                    volume: Some(1000.0),
                    taker_buy_volume: None,
                }
            })
            .collect();
        let bull_prz = detect_dual_fib_prz(&bull_bars).expect("bullish Dual-Fib PRZ mirror");
        assert!(bull_prz.bullish);
        assert!((bull_prz.primary.blue_ratio - 1.272).abs() < 0.01);
        assert!((bull_prz.primary.white_ratio - 1.272).abs() < 0.01);
    }

    #[test]
    fn wolfe_epa_ray_preserves_exact_anchor_collinearity_linear_and_log() {
        // Exact arithmetic check from V2.19.5 technical audit:
        // P1 = (8, 110.6), P4 = (20, 105.4) -> x=27 => 102.3667, x=42 => 95.8667.
        let sig = WolfeSignal {
            bullish: false,
            state: State::Confirmed,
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
        let at_27 = sig.epa_price_at(27.0, false).unwrap();
        let at_42 = sig.epa_price_at(42.0, false).unwrap();
        assert!((at_27 - 102.366_666_666_666_67).abs() < 1e-6, "got {at_27}");
        assert!((at_42 - 95.866_666_666_666_67).abs() < 1e-6, "got {at_42}");
        // Anchors P1 and P4 must match exactly in both linear and log mode.
        assert!((sig.epa_price_at(8.0, true).unwrap() - 110.6).abs() < 1e-9);
        assert!((sig.epa_price_at(20.0, true).unwrap() - 105.4).abs() < 1e-9);
        // Log projection stays strictly positive and monotonic.
        let log_42 = sig.epa_price_at(42.0, true).unwrap();
        assert!(log_42 > 0.0 && log_42 < 105.4);
    }

    #[test]
    fn fvg_uses_causal_formation_atr_so_future_volatility_never_repaints() {
        let mut bars: Vec<Candle> = (0..22)
            .map(|i| Candle {
                stamp: i as i64 * 3_600_000,
                open: 100.0,
                high: 101.0,
                low: 99.0,
                close: 100.5,
                volume: Some(100.0),
                taker_buy_volume: None,
            })
            .collect();
        // Clean bullish FVG across indices 21, 22, 23: prev.high=101.0, next.low=104.0 (gap=3.0, ATR~2.0)
        bars.push(Candle {
            stamp: 22 * 3_600_000,
            open: 100.5,
            high: 106.0,
            low: 100.5,
            close: 105.5,
            volume: Some(300.0),
            taker_buy_volume: None,
        });
        bars.push(Candle {
            stamp: 23 * 3_600_000,
            open: 105.5,
            high: 107.0,
            low: 104.0,
            close: 106.5,
            volume: Some(180.0),
            taker_buy_volume: None,
        });
        let before = detect_fvgs(&bars);
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].start_idx, 22);
        let atr_before = before[0].formed_atr;

        // Append massive volatility future bars (far above gap so gap stays unmitigated, ATR skyrockets 10x!).
        // With causal ATR, the earlier FVG at idx=22 must STILL be recognized with identical formed_atr!
        for k in 24..44 {
            let base = 130.0 + (k as f64 - 24.0) * 5.0;
            bars.push(Candle {
                stamp: k as i64 * 3_600_000,
                open: base,
                high: base + 40.0,
                low: base - 15.0,
                close: base + 10.0,
                volume: Some(500.0),
                taker_buy_volume: None,
            });
        }
        let after = detect_fvgs(&bars);
        let kept = after
            .iter()
            .find(|z| z.start_idx == 22)
            .expect("future volatility explosion must NOT retroactively erase earlier confirmed FVG");
        assert!((kept.formed_atr - atr_before).abs() < 1e-12);
    }
}
