use crate::{
    analysis, beijing,
    market::{Candle, Period},
    patterns, wyckoff, Board, DIM, GAIN, INK, LOSS,
};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Stroke};
use std::collections::HashMap;

const EMA_STYLES: [(usize, Color32, f32); 4] = [
    (144, Color32::from_rgb(245, 196, 108), 1.0),
    (166, Color32::from_rgb(236, 140, 198), 1.0),
    (200, Color32::from_rgb(138, 118, 252), 1.1),
    (360, Color32::from_rgb(245, 244, 252), 2.0),
];
const SUPPORT: Color32 = Color32::from_rgb(90, 229, 176);
const RESISTANCE: Color32 = Color32::from_rgb(244, 116, 158);
const VOL_MA_COLOR: Color32 = Color32::from_rgb(192, 174, 255);
const MIN_BARS: usize = 12;
const MAX_BARS: usize = 240;
const DEFAULT_BARS: usize = 60;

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

pub struct Chart {
    candles: Vec<Candle>,
    averages: [Vec<Option<f64>>; 4],
    live_levels: (Option<f64>, Option<f64>),
    closed_levels: (Option<f64>, Option<f64>),
    closed_key: Option<(usize, i64)>,
    cached_synthesis: Option<analysis::Synthesis>,
    cached_reports: HashMap<analysis::Method, Vec<String>>,
    cached_overlay: patterns::StructureOverlay,
    cached_wyckoff_box: Option<(usize, usize, f64, f64)>,
    source: String,
    bars: usize,
    pan_offset: usize,
    pan_accum_px: f32,
    failed: bool,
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
            cached_wyckoff_box: None,
            source: String::new(),
            bars: DEFAULT_BARS,
            pan_offset: 0,
            pan_accum_px: 0.0,
            failed: false,
            updated_at: None,
        }
    }
}

impl Chart {
    pub fn source(&self) -> &str {
        &self.source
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
        self.source.clear();
        self.pan_offset = 0;
        self.pan_accum_px = 0.0;
        self.failed = false;
        self.updated_at = None;
    }

    pub fn update(&mut self, source: String, candles: Vec<Candle>) {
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
            self.cached_overlay = patterns::detect_overlay(closed);
            self.cached_wyckoff_box = wyckoff::range_window(closed);
        }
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

    pub fn reset_zoom(&mut self) {
        self.bars = DEFAULT_BARS;
        self.pan_offset = 0;
        self.pan_accum_px = 0.0;
    }

    pub fn zoom(&mut self, inward: bool) {
        self.bars = if inward {
            (self.bars * 4 / 5).max(MIN_BARS)
        } else {
            (self.bars * 5).div_ceil(4).min(MAX_BARS)
        };
        let max_pan = self.candles.len().saturating_sub(self.bars);
        self.pan_offset = self.pan_offset.min(max_pan);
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
        }
    }

    pub fn draw(
        &self,
        canvas: &Board,
        plot: Rect,
        pointer: Option<Pos2>,
        empty: bool,
        period: Period,
        show_structure: bool,
    ) {
        let time_format = period.time_format();
        let font = FontId::proportional(10.0);
        let pixels = canvas.painter.ctx().pixels_per_point();
        let (support, resistance) = self.live_levels;

        let end = self.candles.len().saturating_sub(self.pan_offset);
        let first = end.saturating_sub(self.bars);
        let visible = if end > first {
            &self.candles[first..end]
        } else {
            &[][..]
        };

        // Determine hovered bar index early so the top EMA legend reflects live/hovered EMA values.
        let hover_idx = pointer.and_then(|pt| {
            if visible.is_empty() || !plot.contains(pt) {
                return None;
            }
            let width = plot.width() / visible.len() as f32;
            Some((((pt.x - plot.left()).max(0.0) / width) as usize).min(visible.len() - 1))
        });
        let inspect_global = hover_idx
            .map(|i| first + i)
            .or_else(|| visible.len().checked_sub(1).map(|last| first + last));

        // Top indicator legend with live EMA numeric readouts.
        let mut cursor_x = 17.0;
        for (i, (ema_period, color, width)) in EMA_STYLES.into_iter().enumerate() {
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
            if show_structure && cursor_x < plot.right() - 165.0 {
                if self.cached_overlay.wolfe.is_some() {
                    canvas.text(cursor_x + 68.0, 60.0, "沃尔夫/EPA", 9.8, crate::ACCENT_AMBER);
                } else if self.cached_overlay.broadening.is_some() {
                    canvas.text(cursor_x + 68.0, 60.0, "扩散楔形", 9.8, crate::ACCENT_CYAN);
                } else if self.cached_wyckoff_box.is_some() {
                    canvas.text(cursor_x + 68.0, 60.0, "威科夫箱体", 9.8, crate::ACCENT_LAVENDER);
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
            .flat_map(|line| line[first..end].iter().flatten())
            .copied()
            .chain([support, resistance].into_iter().flatten())
        {
            low = low.min(level);
            high = high.max(level);
        }
        let padding = ((high - low) * 0.08).max(high * 0.00001).max(1e-12);
        low -= padding;
        high += padding;
        let width = plot.width() / visible.len() as f32;
        let x = |i: usize| plot.left() + (i as f32 + 0.5) * width;
        let y = |value: f64| {
            candle_rect.bottom() - ((value - low) / (high - low)) as f32 * candle_rect.height()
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
            let value = low + (high - low) * f64::from(i) / 4.0;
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

        // EMA curves.
        for (line, (_, color, weight)) in self.averages.iter().zip(EMA_STYLES) {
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

        // Optional structural overlay: Wyckoff box, Broadening Wedge rails, and Wolfe Wave 1-2-3-4-5 + 1-4 EPA.
        if show_structure {
            let x_global = |g: usize| plot.left() + (g as f32 - first as f32 + 0.5) * width;
            if let Some((b0, b1, ice, creek)) = self.cached_wyckoff_box {
                if b1 >= first && b0 < end {
                    let x0 = x_global(b0).max(plot.left());
                    let x1 = x_global(b1).min(plot.right());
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
            if let Some(ref wedge) = self.cached_overlay.broadening {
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
            if let Some(ref w) = self.cached_overlay.wolfe {
                let rail_color = if w.bullish {
                    Color32::from_rgba_unmultiplied(90, 229, 176, 195)
                } else {
                    Color32::from_rgba_unmultiplied(244, 116, 158, 195)
                };
                let rail_stroke = Stroke::new((1.3 / pixels).max(1.1), rail_color);
                let (a0, ay0, a1, ay1) = w.line_13;
                let (b0, by0, b1, by1) = w.line_24;
                let (e0, ey0, e1, ey1) = w.epa_line;
                if a1 >= first {
                    painter.line_segment(
                        [pos2(x_global(a0), y(ay0)), pos2(x_global(a1), y(ay1))],
                        rail_stroke,
                    );
                    painter.line_segment(
                        [pos2(x_global(b0), y(by0)), pos2(x_global(b1), y(by1))],
                        rail_stroke,
                    );
                    painter.extend(egui::Shape::dashed_line(
                        &[pos2(x_global(e0), y(ey0)), pos2(x_global(e1), y(ey1))],
                        Stroke::new((1.4 / pixels).max(1.2), crate::ACCENT_AMBER),
                        5.0,
                        4.0,
                    ));
                    for (k, &(idx, val)) in w.points.iter().enumerate() {
                        if idx < first || idx >= end {
                            continue;
                        }
                        let pt = pos2(x_global(idx), y(val));
                        let is_top = if w.bullish { k % 2 == 1 } else { k % 2 == 0 };
                        let badge = pt + vec2(0.0, if is_top { -11.0 } else { 11.0 });
                        painter.circle_filled(badge, 6.5, crate::WELL);
                        painter.circle_stroke(badge, 6.5, Stroke::new(1.0_f32, rail_color));
                        painter.text(
                            badge,
                            Align2::CENTER_CENTER,
                            format!("{}", k + 1),
                            FontId::proportional(9.0),
                            INK,
                        );
                    }
                    let epa_x = x_global(e1).clamp(plot.left() + 56.0, plot.right() - 6.0);
                    let epa_y = y(ey1).clamp(candle_rect.top() + 12.0, candle_rect.bottom() - 12.0);
                    painter.text(
                        pos2(epa_x, epa_y),
                        Align2::RIGHT_CENTER,
                        format!("EPA {}", price(w.epa_target)),
                        FontId::proportional(9.5),
                        crate::ACCENT_AMBER,
                    );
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
                    crate::WELL,
                    Stroke::new(
                        1.0_f32,
                        Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 120),
                    ),
                    egui::StrokeKind::Inside,
                );
                painter.galley(anchor, galley, color);
            }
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
                let cursor_price =
                    low + ((candle_rect.bottom() - pt.y) / candle_rect.height()) as f64 * (high - low);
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
}
