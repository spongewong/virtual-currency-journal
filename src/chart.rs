use crate::{
    beijing,
    market::{Candle, Period},
    Board, DIM, GAIN, INK, LOSS,
};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Pos2, Rect, Stroke};

const EMA_STYLES: [(usize, Color32, f32); 4] = [
    (144, Color32::from_rgb(255, 210, 66), 1.0),
    (166, Color32::from_rgb(255, 94, 156), 1.0),
    (200, Color32::from_rgb(75, 137, 255), 1.0),
    (360, Color32::WHITE, 3.0),
];
const SUPPORT: Color32 = Color32::from_rgb(92, 205, 151);
const RESISTANCE: Color32 = Color32::from_rgb(255, 144, 124);
const MIN_BARS: usize = 12;
const MAX_BARS: usize = 240;
const DEFAULT_BARS: usize = 48;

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
    // The native cursor is replaced only while the chart can paint the pointer.
    ctx.set_cursor_icon(egui::CursorIcon::None);
}

pub struct Chart {
    candles: Vec<Candle>,
    averages: [Vec<Option<f64>>; 4],
    source: String,
    bars: usize,
    failed: bool,
    updated_at: Option<std::time::Instant>,
}

impl Default for Chart {
    fn default() -> Self {
        Self {
            candles: Vec::new(),
            averages: Default::default(),
            source: String::new(),
            bars: DEFAULT_BARS,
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
        self.source.clear();
        self.failed = false;
        self.updated_at = None;
    }

    pub fn update(&mut self, source: String, candles: Vec<Candle>) {
        self.failed = candles.is_empty();
        if !self.failed {
            self.averages = EMA_STYLES.map(|(period, _, _)| ema(&candles, period));
            self.candles = candles;
            self.source = source;
            self.updated_at = Some(std::time::Instant::now());
        }
    }

    pub fn closed_candles(&self) -> &[Candle] {
        &self.candles[..self.candles.len().saturating_sub(1)]
    }

    pub fn analysis_facts(&self, method: crate::analysis::Method) -> Vec<String> {
        let closed = self.closed_candles();
        crate::analysis::report(
            method,
            closed,
            self.closed_averages(closed.len()),
            levels(closed),
        )
    }

    pub fn synthesis(&self) -> Option<crate::analysis::Synthesis> {
        let closed = self.closed_candles();
        crate::analysis::synthesis(closed, self.closed_averages(closed.len()), levels(closed))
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
    }

    pub fn zoom(&mut self, inward: bool) {
        self.bars = if inward {
            (self.bars * 4 / 5).max(MIN_BARS)
        } else {
            (self.bars * 5).div_ceil(4).min(MAX_BARS)
        };
    }

    pub fn draw(
        &self,
        canvas: &Board,
        plot: Rect,
        pointer: Option<Pos2>,
        empty: bool,
        period: Period,
    ) {
        let time_format = period.time_format();
        let font = FontId::proportional(10.0);
        let pixels = canvas.painter.ctx().pixels_per_point();
        let (support, resistance) = levels(&self.candles);
        for (i, (period, color, width)) in EMA_STYLES.into_iter().enumerate() {
            let x = 17.0 + 74.0 * i as f32;
            let color = if self.candles.is_empty() || self.candles.len() > period {
                color
            } else {
                Color32::from_gray(119)
            };
            canvas.line(&[(x, 67.0), (x + 12.0, 67.0)], color, width / pixels);
            canvas.text(x + 17.0, 60.0, format!("EMA{period}"), 10.0, color);
        }
        canvas.text(319.0, 60.0, "支撑", 10.0, SUPPORT);
        canvas.text(380.0, 60.0, "压力", 10.0, RESISTANCE);

        if self.candles.is_empty() {
            canvas.text(
                17.0,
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

        let first = self.candles.len().saturating_sub(self.bars);
        let visible = &self.candles[first..];
        let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
        for candle in visible {
            low = low.min(candle.low);
            high = high.max(candle.high);
        }
        for level in self
            .averages
            .iter()
            .flat_map(|line| line[first..].iter().flatten())
            .copied()
            .chain([support, resistance].into_iter().flatten())
        {
            low = low.min(level);
            high = high.max(level);
        }
        let padding = ((high - low) * 0.065).max(high * 0.00001);
        low -= padding;
        high += padding;
        let width = plot.width() / visible.len() as f32;
        let x = |i: usize| plot.left() + (i as f32 + 0.5) * width;
        let y = |value: f64| plot.bottom() - ((value - low) / (high - low)) as f32 * plot.height();
        let painter = canvas.painter.with_clip_rect(plot);

        for i in 0..=3 {
            let value = low + (high - low) * f64::from(i) / 3.0;
            let level_y = y(value);
            painter.hline(
                plot.x_range(),
                level_y,
                Stroke::new(0.55_f32, Color32::from_gray(64)),
            );
            canvas.painter.text(
                pos2(plot.right() + 5.0, level_y),
                Align2::LEFT_CENTER,
                price(value),
                font.clone(),
                DIM,
            );
        }
        let body_width = (width * 0.68).clamp(0.8, 15.0);
        for (i, bar) in visible.iter().enumerate() {
            let color = if bar.close >= bar.open { GAIN } else { LOSS };
            painter.vline(
                x(i),
                y(bar.high)..=y(bar.low),
                Stroke::new(1.0 / pixels, color),
            );
            let top = y(bar.open.max(bar.close));
            let bottom = y(bar.open.min(bar.close)).max(top + 1.0 / pixels);
            painter.rect_filled(
                Rect::from_min_max(
                    pos2(x(i) - body_width / 2.0, top),
                    pos2(x(i) + body_width / 2.0, bottom),
                ),
                0,
                color,
            );
        }
        for (line, (_, color, weight)) in self.averages.iter().zip(EMA_STYLES) {
            let points: Vec<_> = line[first..]
                .iter()
                .enumerate()
                .filter_map(|(i, value)| Some(pos2(x(i), y((*value)?))))
                .collect();
            if points.len() > 1 {
                painter.add(egui::Shape::line(
                    points,
                    Stroke::new(weight / pixels, color),
                ));
            }
        }
        for (level, color) in [(support, SUPPORT), (resistance, RESISTANCE)] {
            if let Some(level) = level {
                let height = y(level);
                for offset in (0..plot.width() as usize).step_by(8) {
                    let left = plot.left() + offset as f32;
                    painter.line_segment(
                        [pos2(left, height), pos2(left + 4.0, height)],
                        Stroke::new(1.0 / pixels, color),
                    );
                }
                let label = price(level);
                let galley = canvas.painter.layout_no_wrap(label, font.clone(), color);
                let anchor = pos2(
                    plot.right() - galley.size().x - 3.0,
                    (height - galley.size().y).max(plot.top()),
                );
                painter.rect_filled(
                    Rect::from_min_size(anchor - vec2(2.0, 0.0), galley.size() + vec2(4.0, 0.0)),
                    1,
                    crate::CARD,
                );
                painter.galley(anchor, galley, color);
            }
        }

        canvas.painter.text(
            pos2(plot.left(), plot.bottom() + 5.0),
            Align2::LEFT_TOP,
            beijing(visible[0].stamp, time_format),
            font.clone(),
            DIM,
        );
        let last = visible[visible.len() - 1];
        canvas.painter.text(
            pos2(plot.right(), plot.bottom() + 5.0),
            Align2::RIGHT_TOP,
            if self.failed {
                "旧行情 · 重试中".into()
            } else {
                beijing(last.stamp, time_format)
            },
            font.clone(),
            DIM,
        );
        if let Some(pointer) = pointer {
            let index = (((pointer.x - plot.left()) / width) as usize).min(visible.len() - 1);
            let bar = visible[index];
            painter.vline(x(index), plot.y_range(), Stroke::new(0.65_f32, DIM));
            let details = format!(
                "{}  开 {}  高 {}  低 {}  收 {}",
                beijing(bar.stamp, time_format),
                price(bar.open),
                price(bar.high),
                price(bar.low),
                price(bar.close),
            );
            let label = painter.layout_no_wrap(details, font, INK);
            painter.rect_filled(
                Rect::from_min_size(plot.min, label.size() + vec2(6.0, 2.0)),
                2,
                crate::CARD,
            );
            painter.galley(plot.min + vec2(3.0, 1.0), label, INK);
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

fn levels(candles: &[Candle]) -> (Option<f64>, Option<f64>) {
    let Some(last) = candles.last() else {
        return (None, None);
    };
    let closed = &candles[candles.len().saturating_sub(49)..candles.len() - 1];
    let support = closed
        .windows(5)
        .map(|window| (window[2].low, window))
        .filter(|(low, window)| {
            *low < last.close && [0, 1, 3, 4].iter().all(|&i| *low < window[i].low)
        })
        .map(|(low, _)| low)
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
        .map(|window| (window[2].high, window))
        .filter(|(high, window)| {
            *high > last.close && [0, 1, 3, 4].iter().all(|&i| *high > window[i].high)
        })
        .map(|(high, _)| high)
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
    }

    #[test]
    fn levels_use_confirmed_extrema_on_either_side_of_price() {
        let candles = [10.0, 11.0, 7.0, 10.0, 11.0, 15.0, 11.0, 10.0, 12.0].map(bar);
        assert_eq!(levels(&candles), (Some(7.0), Some(15.0)));
    }
}
