#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod analysis;
mod chart;
mod glass;
mod icons;
mod market;
mod model;
mod patterns;
mod purchase;
mod purchase_ocr;
mod rebuy;
mod resonance;
mod wyckoff;

use chrono::{DateTime, FixedOffset};
use eframe::egui::{
    self, Color32, FontData, FontDefinitions, FontFamily, Frame, RichText, Stroke, Vec2,
};
use market::{Event, Period, Quote, Selection};
use model::{account_label, ACCOUNTS, EXCHANGES, FIELDS};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

#[inline]
fn lock_mut<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

const NAME: &str = "虚拟日记";
const PAGE: usize = 6;
const ROW_HEIGHT: f32 = 32.0;
const DIALOG_HEADER_HEIGHT: f32 = 38.0;
const DIALOG_TITLE_SIZE: f32 = 16.0;
const SECTION_GAP: f32 = 12.0;
const DASHBOARD_SIZE: [f32; 2] = [856.0, 680.0];
const DASHBOARD_MIN_SIZE: [f32; 2] = [1000.0, 680.0];
const DASHBOARD_GUTTER: f32 = 130.0;
const DASHBOARD_BODY_TOP: f32 = 47.0;
const DASHBOARD_BODY_HEIGHT: f32 = 795.0;
const HOLDING_TOP: f32 = 312.0;
const HOLDING_CARD_HEIGHT: f32 = 142.0;
const TITLE_HEIGHT: f32 = 34.0;
const DASHBOARD_SCALE_HEIGHT: f32 = 730.0;
// Translucent frosted-glass Plum-Obsidian Bento palette (blurred desktop visible through cards).
const CARD_RADIUS: f32 = 20.0;
const BG: Color32 = Color32::TRANSPARENT;
const CARD: Color32 = Color32::from_rgba_premultiplied(13, 11, 21, 138);
const WELL: Color32 = Color32::from_rgba_premultiplied(7, 6, 12, 132);
const SUBCARD: Color32 = Color32::from_rgba_premultiplied(22, 20, 34, 156);
const ELEVATED: Color32 = Color32::from_rgba_premultiplied(35, 31, 53, 184);
const MODAL_BG: Color32 = Color32::from_rgba_premultiplied(22, 20, 34, 228);
const BORDER_SUBTLE: Color32 = Color32::from_rgba_premultiplied(39, 37, 46, 46);
const PANEL_BORDER: Color32 = Color32::from_rgba_premultiplied(67, 64, 76, 76);
const SPECULAR: Color32 = Color32::from_rgba_premultiplied(44, 43, 44, 44);
const GRID_LINE: Color32 = Color32::from_rgba_premultiplied(16, 16, 21, 22);
const DIM: Color32 = Color32::from_rgb(176, 172, 202);
const MUTED: Color32 = Color32::from_rgb(126, 122, 154);
const INK: Color32 = Color32::from_rgb(248, 247, 255);
const BUTTON_FILL: Color32 = Color32::from_rgba_premultiplied(17, 16, 28, 148);
const BUTTON_TEXT: Color32 = Color32::from_rgb(232, 230, 246);
const PRIMARY_FILL: Color32 = Color32::from_rgba_premultiplied(49, 38, 87, 188);
const PRIMARY_BORDER: Color32 = Color32::from_rgb(138, 118, 252);
const ACCENT_VIOLET: Color32 = Color32::from_rgb(138, 118, 252);
const ACCENT_LAVENDER: Color32 = Color32::from_rgb(192, 174, 255);
const ACCENT_ROSE: Color32 = Color32::from_rgb(236, 140, 198);
const ACCENT_CYAN: Color32 = Color32::from_rgb(98, 200, 245);
const ACCENT_AMBER: Color32 = Color32::from_rgb(245, 186, 108);
const WINDOW_BUTTON_WIDTH: f32 = 42.0;
const GAIN: Color32 = Color32::from_rgb(90, 229, 176);
const LOSS: Color32 = Color32::from_rgb(104, 196, 250);
const ALERT: Color32 = Color32::from_rgb(244, 116, 158);

fn main() -> eframe::Result<()> {
    let image = image::load_from_memory(include_bytes!("../assets/app-icon.png"))
        .expect("bundled icon")
        .into_rgba8();
    let (width, height) = image.dimensions();
    let icon = egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    };
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(NAME)
            .with_icon(icon)
            .with_inner_size(DASHBOARD_MIN_SIZE)
            .with_min_inner_size(DASHBOARD_MIN_SIZE)
            .with_transparent(true)
            .with_decorations(false)
            .with_always_on_top(),
        ..Default::default()
    };
    eframe::run_native(
        NAME,
        options,
        Box::new(|cc| Ok(Box::new(Diary::new(&cc.egui_ctx)))),
    )
}

fn beijing(stamp: i64, format: &str) -> String {
    DateTime::from_timestamp_millis(stamp)
        .map(|time| {
            time.with_timezone(&FixedOffset::east_opt(28_800).unwrap())
                .format(format)
                .to_string()
        })
        .unwrap_or_default()
}

fn currency(asset: &str) -> &'static str {
    if asset == "USDT" {
        "CNY"
    } else {
        "USDT"
    }
}

fn price_text(asset: &str, price: Option<f64>) -> String {
    match price {
        Some(price) if price >= 1000.0 || asset == "BTC" => format!("{price:.2}"),
        Some(price) if price < 0.001 => format!("{price:.8}"),
        Some(price) => format!("{price:.4}"),
        None => "—".into(),
    }
}

fn money_color(value: f64) -> Color32 {
    if value > 0.0 {
        GAIN
    } else if value < 0.0 {
        LOSS
    } else {
        DIM
    }
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

fn with_alpha(c: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}

fn coin_accent(asset: &str) -> Color32 {
    icons::accent(asset)
}

fn action(label: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(label.into()).color(BUTTON_TEXT))
        .fill(BUTTON_FILL)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(9.0)
}

fn primary_action(label: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(label.into()).color(INK))
        .fill(PRIMARY_FILL)
        .stroke(Stroke::new(1.0_f32, with_alpha(PRIMARY_BORDER, 185)))
        .corner_radius(9.0)
}

fn seg_button(label: impl Into<String>, selected: bool) -> egui::Button<'static> {
    if selected {
        egui::Button::new(RichText::new(label.into()).color(INK))
            .fill(PRIMARY_FILL)
            .stroke(Stroke::new(1.0_f32, with_alpha(ACCENT_VIOLET, 165)))
            .corner_radius(9.0)
    } else {
        egui::Button::new(RichText::new(label.into()).color(DIM))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::NONE)
            .corner_radius(9.0)
    }
}

fn pill_action(label: impl Into<String>, selected: bool) -> egui::Button<'static> {
    if selected {
        egui::Button::new(RichText::new(label.into()).size(10.5).color(INK))
            .fill(PRIMARY_FILL)
            .stroke(Stroke::new(1.0_f32, with_alpha(ACCENT_VIOLET, 190)))
            .corner_radius(99.0)
    } else {
        egui::Button::new(RichText::new(label.into()).size(10.5).color(BUTTON_TEXT))
            .fill(SUBCARD)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(99.0)
    }
}

fn fit_zoom(window: Vec2, chart_fullscreen: bool) -> f32 {
    let by_width = window.x / DASHBOARD_SIZE[0];
    let base_height = if chart_fullscreen {
        DASHBOARD_SIZE[1]
    } else {
        DASHBOARD_SCALE_HEIGHT
    };
    let by_height = (window.y / base_height).max(1.0);
    // Keep text and controls at native 1.0x size when maximized or fullscreen;
    // only scale down when the viewport is narrower than the minimum dashboard width.
    let factor = by_width.min(by_height).clamp(0.7, 1.0);
    // Quantize subpixel changes so resizing doesn't repeatedly rebuild fonts.
    ((factor * 100.0 + 0.001).floor() / 100.0).clamp(0.7, 1.0)
}

fn close_control(ui: &mut egui::Ui, rect: egui::Rect) -> bool {
    let response = ui.interact(rect, ui.id().with("close control"), egui::Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect.shrink2(Vec2::new(4.0, 5.0)), 7.0, Color32::from_rgb(176, 54, 64));
    }
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "×",
        egui::FontId::proportional(16.0),
        if response.hovered() { INK } else { DIM },
    );
    response.on_hover_text("关闭").clicked()
}

fn popup_frame() -> Frame {
    Frame::new()
        .fill(MODAL_BG)
        .corner_radius(20)
        .inner_margin(18)
        .stroke(Stroke::new(1.0_f32, PANEL_BORDER))
        .shadow(egui::Shadow {
            offset: [0, 14],
            blur: 32,
            spread: 0,
            color: Color32::from_black_alpha(145),
        })
}

fn popup_header(ui: &mut egui::Ui, rect: egui::Rect, title: &str) -> bool {
    ui.painter().text(
        rect.left_center() + Vec2::ZERO,
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(DIALOG_TITLE_SIZE),
        INK,
    );
    close_control(
        ui,
        egui::Rect::from_min_max(
            egui::pos2(rect.right() - WINDOW_BUTTON_WIDTH, rect.top()),
            rect.max,
        ),
    )
}

#[derive(PartialEq, Eq)]
enum PopupAction {
    None,
    Dismiss,
    Primary,
}

fn show_trend_summary(ui: &mut egui::Ui, summary: analysis::Synthesis) {
    for (index, fact) in summary.facts.into_iter().enumerate() {
        if index == 0 {
            ui.strong(fact);
        } else {
            ui.label(fact);
        }
    }
    ui.add_space(SECTION_GAP);
    ui.strong("多指标对照");
    egui::Grid::new("trend comparison")
        .striped(true)
        .spacing([23.0, 9.0])
        .show(ui, |ui| {
            for (label, signal) in summary.signals {
                let color = match signal {
                    Some(wyckoff::Bias::Up) => GAIN,
                    Some(wyckoff::Bias::Down) => LOSS,
                    Some(wyckoff::Bias::Neutral) => INK,
                    None => DIM,
                };
                ui.label(label);
                ui.colored_label(color, signal.map_or("数据不足", wyckoff::Bias::label));
                ui.end_row();
            }
        });
    ui.add_space(SECTION_GAP);
    ui.strong("成交量热力图（1 秒看懂多空筹码）");
    let Some(heat) = summary.heat else {
        ui.label("成交量历史不足或价格区间过窄。");
        return;
    };
    let (total_buy, total_sell, _) = heat
        .bands
        .iter()
        .fold((0.0, 0.0, 0.0), |(b, s, f), band| {
            (b + band.buy, s + band.sell, f + band.flat)
        });
    let buy_sell_sum = (total_buy + total_sell).max(1e-12);
    let buy_pct = 100.0 * total_buy / buy_sell_sum;
    let sell_pct = 100.0 - buy_pct;
    let peak_idx = heat
        .bands
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.volume().total_cmp(&b.volume()))
        .map(|(i, _)| i);
    let peak_vol = peak_idx.map_or(0.0, |i| heat.bands[i].volume());

    // 1-second plain-English verdict card + Buy/Sell tug-of-war bar.
    Frame::new()
        .fill(WELL)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .corner_radius(10)
        .inner_margin(10)
        .show(ui, |ui| {
            let (power_text, power_color) = if buy_pct >= 54.0 {
                (format!("买盘占优（买 {buy_pct:.0}% vs 卖 {sell_pct:.0}%）"), GAIN)
            } else if sell_pct >= 54.0 {
                (format!("卖盘占优（卖 {sell_pct:.0}% vs 买 {buy_pct:.0}%）"), LOSS)
            } else {
                (format!("多空势均力敌（买 {buy_pct:.0}% vs 卖 {sell_pct:.0}%）"), INK)
            };
            ui.label(RichText::new(power_text).strong().color(power_color));
            let (bar_rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width().min(420.0), 10.0), egui::Sense::hover());
            let split_x = bar_rect.left() + bar_rect.width() * (buy_pct as f32 / 100.0).clamp(0.0, 1.0);
            ui.painter().rect_filled(bar_rect, 5.0, LOSS);
            ui.painter().rect_filled(
                egui::Rect::from_min_max(bar_rect.min, egui::pos2(split_x, bar_rect.bottom())),
                5.0,
                GAIN,
            );
            if let Some(poc) = peak_idx.map(|i| &heat.bands[i]) {
                let (pos_note, pos_color) = if heat.last_close > poc.high {
                    (
                        format!(
                            "结论：现价站在主力密集区（{}–{}）上方，下方承接较强。",
                            chart::price(poc.low),
                            chart::price(poc.high)
                        ),
                        GAIN,
                    )
                } else if heat.last_close < poc.low {
                    (
                        format!(
                            "结论：现价压在主力密集区（{}–{}）下方，上方套牢压力较大。",
                            chart::price(poc.low),
                            chart::price(poc.high)
                        ),
                        LOSS,
                    )
                } else {
                    (
                        format!(
                            "结论：现价正在主力密集区（{}–{}）内拉锯，等待选方向。",
                            chart::price(poc.low),
                            chart::price(poc.high)
                        ),
                        INK,
                    )
                };
                ui.add_space(4.0);
                ui.label(RichText::new(pos_note).color(pos_color));
            }
        });

    ui.add_space(6.0);
    // Simplified single stacked bar per price level: green (buy) + blue (sell), total length =筹码厚度.
    egui::Grid::new("volume heat simple")
        .striped(true)
        .spacing([12.0, 7.0])
        .show(ui, |ui| {
            ui.label(RichText::new("价格带").small().color(DIM));
            ui.label(RichText::new("筹码分布（绿买 / 蓝卖）").small().color(DIM));
            ui.label(RichText::new("占比").small().color(DIM));
            ui.label(RichText::new("一看就懂").small().color(DIM));
            ui.end_row();
            for (idx, band) in heat.bands.iter().enumerate() {
                let is_poc = peak_idx == Some(idx);
                let is_here = heat.last_close >= band.low && heat.last_close <= band.high;
                let range_text = format!("{}–{}", chart::price(band.low), chart::price(band.high));
                ui.label(
                    RichText::new(range_text)
                        .color(if is_here || is_poc { INK } else { DIM }),
                );
                let band_vol = band.volume();
                let frac = if peak_vol > 0.0 {
                    (band_vol / peak_vol) as f32
                } else {
                    0.0
                };
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(176.0, 12.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, 4.0, WELL);
                let fill_w = (rect.width() * frac).max(if band_vol > 0.0 { 2.0 } else { 0.0 });
                let buy_w = if band_vol > 0.0 {
                    fill_w * (band.buy / band_vol) as f32
                } else {
                    0.0
                };
                let sell_w = if band_vol > 0.0 {
                    fill_w * (band.sell / band_vol) as f32
                } else {
                    0.0
                };
                if buy_w > 0.0 {
                    ui.painter().rect_filled(
                        egui::Rect::from_min_size(rect.min, Vec2::new(buy_w, rect.height())),
                        3.0,
                        GAIN,
                    );
                }
                if sell_w > 0.0 {
                    ui.painter().rect_filled(
                        egui::Rect::from_min_size(
                            egui::pos2(rect.left() + buy_w, rect.top()),
                            Vec2::new(sell_w, rect.height()),
                        ),
                        3.0,
                        LOSS,
                    );
                }
                let flat_w = (fill_w - buy_w - sell_w).max(0.0);
                if flat_w > 0.5 {
                    ui.painter().rect_filled(
                        egui::Rect::from_min_size(
                            egui::pos2(rect.left() + buy_w + sell_w, rect.top()),
                            Vec2::new(flat_w, rect.height()),
                        ),
                        3.0,
                        MUTED,
                    );
                }
                resp.on_hover_text(format!(
                    "买 {} / 卖 {}（总 {}）",
                    chart::price(band.buy),
                    chart::price(band.sell),
                    chart::price(band_vol)
                ));

                ui.label(
                    RichText::new(format!("{:.0}%", 100.0 * band_vol / heat.total))
                        .color(if is_poc { INK } else { DIM }),
                );
                let (tag, tag_color) = if is_poc && is_here {
                    ("★ 主力区 · 现价", GAIN)
                } else if is_poc {
                    ("★ 主力密集区", PRIMARY_BORDER)
                } else if is_here {
                    ("● 当前现价", INK)
                } else if band.buy > band.sell * 1.25 {
                    ("买盘托底", GAIN)
                } else if band.sell > band.buy * 1.25 {
                    ("卖盘偏重", LOSS)
                } else {
                    ("筹码一般", MUTED)
                };
                ui.label(RichText::new(tag).small().color(tag_color));
                ui.end_row();
            }
        });
    ui.add_space(3.0);
    ui.label(
        RichText::new(format!(
            "绿条=买盘托底 · 蓝条=卖盘压制 · 条越长说明该价位筹码越厚（支撑或阻力越强）。{}",
            if heat.exact_side {
                "数据来自交易所主动成交量。"
            } else {
                "按 K 线涨跌归类估算。"
            }
        ))
        .small()
        .color(MUTED),
    );
}

struct Board {
    painter: egui::Painter,
    origin: egui::Pos2,
    content_scale_x: f32,
}

impl Board {
    fn pos(&self, x: f32, y: f32) -> egui::Pos2 {
        let content_x = (x - DASHBOARD_GUTTER).max(0.0);
        self.origin + Vec2::new(x + content_x * (self.content_scale_x - 1.0), y)
    }

    fn rect(&self, x: f32, y: f32, width: f32, height: f32) -> egui::Rect {
        egui::Rect::from_min_max(self.pos(x, y), self.pos(x + width, y + height))
    }

    fn panel(&self, x: f32, y: f32, width: f32, height: f32) {
        self.panel_styled(x, y, width, height, BORDER_SUBTLE, None);
    }

    fn panel_styled(
        &self,
        x: f32,
        y: f32,
        width: f32,
        height: f32,
        border: Color32,
        _tint: Option<Color32>,
    ) {
        let rect = self.rect(x, y, width, height);
        let radius = CARD_RADIUS.min(rect.width() * 0.5).min(rect.height() * 0.5);
        // Subtle dark outer separation hairline (clean over light or dark blurred desktops).
        self.painter.rect_stroke(
            rect,
            radius,
            Stroke::new(1.0_f32, Color32::from_black_alpha(52)),
            egui::StrokeKind::Outside,
        );
        // Translucent frosted glass surface with smooth rounded corners & luminous glass rim.
        self.painter.rect(
            rect,
            radius,
            CARD,
            Stroke::new(1.0_f32, border),
            egui::StrokeKind::Inside,
        );
        // Clean specular top reflection strictly on the flat top edge (never touching corner arcs).
        let inset = (radius + 2.0).min(rect.width() * 0.45);
        if rect.width() > inset * 2.0 + 4.0 {
            self.painter.line_segment(
                [
                    egui::pos2(rect.left() + inset, rect.top() + 1.0),
                    egui::pos2(rect.right() - inset, rect.top() + 1.0),
                ],
                Stroke::new(1.0_f32, SPECULAR),
            );
        }
    }

    fn recessed(&self, x: f32, y: f32, width: f32, height: f32, radius: f32) {
        let rect = self.rect(x, y, width, height);
        let r = radius.max(11.0).min(rect.height() * 0.5).min(rect.width() * 0.5);
        self.painter.rect(
            rect,
            r,
            WELL,
            Stroke::new(1.0_f32, BORDER_SUBTLE),
            egui::StrokeKind::Inside,
        );
    }

    fn recessed_grid(&self, x: f32, y: f32, width: f32, height: f32, radius: f32) {
        let rect = self.rect(x, y, width, height);
        let r = radius.max(12.0).min(rect.height() * 0.5).min(rect.width() * 0.5);
        self.painter.rect(
            rect,
            r,
            WELL,
            Stroke::new(1.0_f32, BORDER_SUBTLE),
            egui::StrokeKind::Inside,
        );
        // Keep micro-grid safely inset from rounded corners so gridlines never poke outside arcs.
        let safe_inset = (r * 0.45).max(5.0);
        let inner = rect.shrink(safe_inset);
        if inner.width() <= 4.0 || inner.height() <= 4.0 {
            return;
        }
        let clip = self.painter.with_clip_rect(inner);
        let step = 12.0;
        let line_c = GRID_LINE;
        let mut gx = inner.left() + step;
        while gx < inner.right() {
            clip.vline(gx, inner.y_range(), Stroke::new(0.5_f32, line_c));
            gx += step;
        }
        let mut gy = inner.top() + step;
        while gy < inner.bottom() {
            clip.hline(inner.x_range(), gy, Stroke::new(0.5_f32, line_c));
            gy += step;
        }
    }

    fn dot(&self, x: f32, y: f32, radius: f32, color: Color32) {
        self.dot_at(self.pos(x, y), radius, color);
    }

    fn dot_at(&self, p: egui::Pos2, radius: f32, color: Color32) {
        self.painter
            .circle_filled(p, radius + 3.6, with_alpha(color, 20));
        self.painter
            .circle_filled(p, radius + 1.8, with_alpha(color, 52));
        self.painter.circle_filled(p, radius, color);
    }

    fn pill_tinted(
        &self,
        x: f32,
        y: f32,
        text: &str,
        text_color: Color32,
        fill: Color32,
        border_color: Color32,
    ) {
        self.pill_at(self.pos(x, y), text, text_color, fill, border_color);
    }

    fn pill_at(
        &self,
        pos: egui::Pos2,
        text: &str,
        text_color: Color32,
        fill: Color32,
        border_color: Color32,
    ) -> f32 {
        let galley =
            self.painter
                .layout_no_wrap(text.into(), egui::FontId::proportional(10.0), text_color);
        let pad = Vec2::new(8.0, 2.8);
        let size = galley.size() + pad * 2.0;
        let rect = egui::Rect::from_min_size(pos, size);
        self.painter.rect(
            rect,
            99.0,
            fill,
            Stroke::new(1.0_f32, border_color),
            egui::StrokeKind::Inside,
        );
        self.painter.galley(pos + pad, galley, text_color);
        size.x
    }

    fn pill_right(
        &self,
        right_top: egui::Pos2,
        text: &str,
        text_color: Color32,
        fill: Color32,
        border_color: Color32,
    ) -> f32 {
        let galley =
            self.painter
                .layout_no_wrap(text.into(), egui::FontId::proportional(10.0), text_color);
        let pad = Vec2::new(8.0, 2.8);
        let size = galley.size() + pad * 2.0;
        let pos = egui::pos2(right_top.x - size.x, right_top.y);
        let rect = egui::Rect::from_min_size(pos, size);
        self.painter.rect(
            rect,
            99.0,
            fill,
            Stroke::new(1.0_f32, border_color),
            egui::StrokeKind::Inside,
        );
        self.painter.galley(pos + pad, galley, text_color);
        size.x
    }

    fn equalizer_in(&self, rect: egui::Rect, levels: &[f32], colors: (Color32, Color32)) {
        if levels.is_empty() {
            return;
        }
        let (start, end) = colors;
        let count = levels.len();
        let step = rect.width() / count as f32;
        let bar_w = (step * 0.48).clamp(1.6, 3.2);
        for (i, &lvl) in levels.iter().enumerate() {
            let t = if count > 1 {
                i as f32 / (count - 1) as f32
            } else {
                0.5
            };
            let c = lerp_color(start, end, t);
            let h = (rect.height() * lvl.clamp(0.16, 1.0)).max(2.0);
            let cx = rect.left() + (i as f32 + 0.5) * step;
            let bar = egui::Rect::from_center_size(
                egui::pos2(cx, rect.center().y),
                Vec2::new(bar_w, h),
            );
            self.painter.rect_filled(bar, bar_w * 0.5, c);
        }
    }

    fn fear_gauge(&self, cx: f32, cy: f32, radius: f32, score: Option<u8>) {
        let center = self.pos(cx, cy);
        let steps = 28usize;
        let start_angle = std::f32::consts::PI;
        let end_angle = 0.0_f32;
        let pt = |angle: f32, r: f32| {
            egui::pos2(center.x + angle.cos() * r, center.y - angle.sin() * r)
        };
        // Recessed background track arc.
        let track: Vec<_> = (0..=steps)
            .map(|i| {
                let t = i as f32 / steps as f32;
                pt(start_angle + (end_angle - start_angle) * t, radius)
            })
            .collect();
        self.painter.add(egui::Shape::line(
            track,
            Stroke::new(4.2_f32, Color32::from_rgb(38, 35, 58)),
        ));

        let fraction = score.map(|s| (s as f32 / 100.0).clamp(0.0, 1.0)).unwrap_or(0.0);
        // Gradient luminous arc (violet -> orchid -> rose) with soft ambient outer halo.
        for i in 0..steps {
            let t0 = i as f32 / steps as f32;
            let t1 = (i + 1) as f32 / steps as f32;
            let a0 = start_angle + (end_angle - start_angle) * t0;
            let a1 = start_angle + (end_angle - start_angle) * t1;
            let grad = if t0 < 0.5 {
                lerp_color(ACCENT_VIOLET, ACCENT_LAVENDER, t0 * 2.0)
            } else {
                lerp_color(ACCENT_LAVENDER, ACCENT_ROSE, (t0 - 0.5) * 2.0)
            };
            let active = score.is_none() || t0 <= fraction;
            let stroke_color = if active { grad } else { with_alpha(grad, 38) };
            if active && score.is_some() {
                self.painter.line_segment(
                    [pt(a0, radius), pt(a1, radius)],
                    Stroke::new(7.5_f32, with_alpha(grad, 28)),
                );
            }
            self.painter.line_segment(
                [pt(a0, radius), pt(a1, radius)],
                Stroke::new(3.6_f32, stroke_color),
            );
        }

        // Crisp tapered needle indicator matching reference Fear & Greed dial.
        if let Some(s) = score {
            let frac = (s as f32 / 100.0).clamp(0.0, 1.0);
            let angle = start_angle + (end_angle - start_angle) * frac;
            let tip = pt(angle, radius - 4.0);
            let base = pt(angle, radius * 0.42);
            let perp = egui::vec2(angle.sin(), angle.cos()) * 2.1;
            self.painter.add(egui::Shape::convex_polygon(
                vec![tip, base + perp, base - perp],
                with_alpha(INK, 230),
                Stroke::NONE,
            ));
            let knob = pt(angle, radius);
            let knob_c = if frac < 0.5 {
                lerp_color(ACCENT_VIOLET, ACCENT_LAVENDER, frac * 2.0)
            } else {
                lerp_color(ACCENT_LAVENDER, ACCENT_ROSE, (frac - 0.5) * 2.0)
            };
            self.painter
                .circle_filled(knob, 5.0, with_alpha(knob_c, 64));
            self.painter.circle_filled(knob, 2.8, INK);
        }
    }

    fn allocation_bar(&self, x: f32, y: f32, width: f32, height: f32, segments: &[(f32, Color32)]) {
        let rect = self.rect(x, y, width, height);
        self.painter
            .rect_filled(rect, height * 0.5, Color32::from_rgb(35, 32, 52));
        if segments.is_empty() {
            return;
        }
        let gap = 2.0_f32;
        let total_gaps = gap * segments.len().saturating_sub(1) as f32;
        let usable = (rect.width() - total_gaps).max(0.0);
        let mut cursor = rect.left();
        for &(frac, color) in segments {
            let seg_w = (usable * frac).max(3.0).min(rect.right() - cursor);
            if seg_w <= 0.5 {
                continue;
            }
            let seg = egui::Rect::from_min_size(egui::pos2(cursor, rect.top()), Vec2::new(seg_w, rect.height()));
            self.painter.rect_filled(seg, rect.height() * 0.5, color);
            cursor += seg_w + gap;
            if cursor >= rect.right() {
                break;
            }
        }
    }

    fn text(&self, x: f32, y: f32, text: impl ToString, size: f32, color: Color32) {
        self.text_at(self.pos(x, y), text, size, color);
    }

    fn text_at(&self, pos: egui::Pos2, text: impl ToString, size: f32, color: Color32) {
        self.painter.text(
            pos,
            egui::Align2::LEFT_TOP,
            text,
            egui::FontId::proportional(size),
            color,
        );
    }

    fn detail(&self, x: f32, y: f32, value: impl AsRef<str>, color: Color32) {
        self.detail_max(x, y, value, color, 204.0);
    }

    fn detail_max(&self, x: f32, y: f32, value: impl AsRef<str>, color: Color32, max_w: f32) {
        self.detail_at(self.pos(x, y), value, color, max_w);
    }

    fn detail_at(&self, pos: egui::Pos2, value: impl AsRef<str>, color: Color32, max_w: f32) {
        let text = value.as_ref();
        for size in [11.5, 10.5, 9.8] {
            let galley =
                self.painter
                    .layout_no_wrap(text.to_owned(), egui::FontId::proportional(size), color);
            if galley.size().x <= max_w {
                self.painter.galley(pos, galley, color);
                return;
            }
        }
        // Single-pass native ellipsis truncation instead of O(L^2) char-by-char re-layout.
        let mut job = egui::text::LayoutJob::single_section(
            text.to_owned(),
            egui::TextFormat::simple(egui::FontId::proportional(9.8), color),
        );
        job.wrap = egui::text::TextWrapping {
            max_width: max_w,
            max_rows: 1,
            break_anywhere: true,
            overflow_character: Some('…'),
        };
        let galley = self.painter.layout_job(job);
        self.painter.galley(pos, galley, color);
    }

    fn line(&self, points: &[(f32, f32)], color: Color32, width: f32) {
        let points = points.iter().map(|&(x, y)| self.pos(x, y)).collect();
        self.painter
            .add(egui::Shape::line(points, Stroke::new(width, color)));
    }

    fn coin_sized(&self, asset: &str, x: f32, y: f32, radius: f32) {
        icons::paint(
            &self.painter,
            self.pos(x, y),
            radius,
            asset,
            WELL,
            SUBCARD,
            INK,
        );
    }
}

struct Draft {
    data: Value,
    profile: String,
    new_asset: String,
    rebuy_tab: bool,
    rebuy: rebuy::Draft,
    fields: HashMap<(String, String, &'static str), String>,
    error: String,
}

impl Draft {
    fn new(data: &Value, profile: &str) -> Self {
        let mut draft = Self {
            data: data.clone(),
            profile: profile.into(),
            new_asset: String::new(),
            rebuy_tab: false,
            rebuy: rebuy::Draft::new(&data["_rebuy"]),
            fields: HashMap::new(),
            error: String::new(),
        };
        for asset in model::assets(data) {
            for account in std::iter::once("").chain(ACCOUNTS) {
                let source = if account.is_empty() {
                    data[&asset].clone()
                } else {
                    model::account_record(&data[&asset], account)
                };
                for (field, _) in FIELDS {
                    if let Some(value) = model::number(&source, field) {
                        draft
                            .fields
                            .insert((asset.clone(), account.into(), field), value.to_string());
                    }
                }
            }
        }
        draft
    }

    fn add(&mut self) {
        let typed = self.new_asset.trim().to_uppercase();
        let asset = if typed == "USDT/CNY" || typed == "USDT/USDC" {
            "USDT"
        } else {
            typed.strip_suffix("/USDT").unwrap_or(&typed)
        };
        if !model::valid_asset(asset) {
            self.error = "请输入币种代码，例如 SOL。".into();
        } else if self.data.get(asset).is_some() {
            self.error = format!("{asset} 已在表中，请填写当前账户的持仓。");
        } else {
            self.data[asset] = if asset == "USDT" {
                json!({"quote_currency":"CNY"})
            } else {
                json!({})
            };
            self.new_asset.clear();
            self.error = format!("已添加 {asset}。行情取决于交易所是否提供该交易对。");
        }
    }

    fn clear(&mut self, asset: &str) {
        if self.profile.is_empty() {
            self.data.as_object_mut().unwrap().remove(asset);
            self.fields.retain(|(key, _, _), _| key != asset);
            if self.rebuy.asset == asset {
                self.rebuy = rebuy::Draft::new(&Value::Null);
            }
            if asset == "USDT" {
                self.data["_balances"] = json!({});
            }
        } else {
            self.fields
                .retain(|(key, account, _), _| key != asset || account != &self.profile);
            if asset == "USDT" {
                if let Some(balances) = self.data["_balances"].as_object_mut() {
                    balances.remove(&self.profile);
                }
            }
        }
    }

    fn finish(
        &self,
        preferred: &str,
        rebuy_reference: Option<(f64, &str)>,
    ) -> Result<Value, String> {
        let mut data = self.data.clone();
        data["_exchange"] = json!(preferred);
        for asset in model::assets(&data) {
            let row = data[&asset].as_object_mut().unwrap();
            for (key, _) in FIELDS {
                row.remove(key);
            }
            // Preserve unknown accounts and unknown fields instead of wiping the whole "accounts" object.
            if let Some(accounts) = row.get_mut("accounts").and_then(Value::as_object_mut) {
                for acc in ACCOUNTS {
                    match accounts.get_mut(acc) {
                        Some(Value::Number(_)) => {
                            accounts.remove(acc);
                        }
                        Some(Value::Object(map)) => {
                            for (key, _) in FIELDS {
                                map.remove(key);
                            }
                            if map.is_empty() {
                                accounts.remove(acc);
                            }
                        }
                        _ => {}
                    }
                }
                if accounts.is_empty() {
                    row.remove("accounts");
                }
            }
        }
        for ((asset, account, field), value) in &self.fields {
            if value.trim().is_empty() {
                continue;
            }
            let minimum = if ["quantity", "cost"].contains(field) {
                0.0
            } else {
                1e-12
            };
            let amount = value
                .trim()
                .replace(',', "")
                .parse::<f64>()
                .ok()
                .filter(|v| (minimum..=1e15).contains(v))
                .ok_or_else(|| {
                    format!(
                        "{}的 {asset} {}数值无效。",
                        account_label(account),
                        FIELDS.iter().find(|(key, _)| key == field).unwrap().1
                    )
                })?;
            if account.is_empty() {
                data[asset][*field] = json!(amount);
            } else {
                data[asset]["accounts"][account][*field] = json!(amount);
            }
        }
        for asset in model::assets(&data) {
            model::ensure_inventory(&data[&asset]).map_err(|error| format!("{asset}：{error}"))?;
        }
        self.rebuy.save(&mut data, rebuy_reference)?;
        Ok(data)
    }
}

struct MiniLayout {
    width: f32,
    height: f32,
    pager_width: f32,
}

#[derive(Clone, Copy, PartialEq)]
enum DashboardTab {
    Holdings,
    Rebuy,
    Chart,
}

impl DashboardTab {
    const ALL: [Self; 3] = [Self::Holdings, Self::Rebuy, Self::Chart];

    fn label(self) -> &'static str {
        match self {
            Self::Holdings => "多账户持仓",
            Self::Rebuy => "卖出回买测算",
            Self::Chart => "K 线与技术分析",
        }
    }
}

fn holding_cards_bottom(count: usize) -> f32 {
    let rows = count.div_ceil(3).max(1);
    HOLDING_TOP + rows as f32 * HOLDING_CARD_HEIGHT + (rows - 1) as f32 * SECTION_GAP
}

#[derive(Clone, Copy, Default, Eq, PartialEq)]
enum HomeAnalysisMode {
    #[default]
    Wyckoff,
    Resonance,
}

impl HomeAnalysisMode {
    const ALL: [Self; 2] = [Self::Wyckoff, Self::Resonance];

    fn label(self) -> &'static str {
        match self {
            Self::Wyckoff => "威科夫走势",
            Self::Resonance => "多维度共振验证",
        }
    }
}

struct WyckoffSnapshot {
    asset: String,
    requested: String,
    period: Period,
    source: String,
    bars: Vec<market::Candle>,
    reading: wyckoff::Reading,
    resonance: Option<resonance::Report>,
    received: Instant,
    updated_stamp: i64,
}

struct Diary {
    purchase: Option<purchase::Dialog>,
    wyckoff: [Option<WyckoffSnapshot>; 4],
    derivatives: HashMap<String, market::DerivativesSnapshot>,
    structure_layers: chart::StructureLayers,
    ema_layers: chart::EmaLayers,
    chart_log_scale: bool,
    home_analysis_mode: HomeAnalysisMode,
    resonance_period_idx: usize,
    dashboard_tab: DashboardTab,
    holding_asset: Option<String>,
    holding_notice: String,
    scroll_to_holding: bool,
    config: Value,
    cache: model::PortfolioCache,
    config_error: Option<String>,
    notice: Option<String>,
    selection: Arc<Mutex<Selection>>,
    stop: Arc<AtomicBool>,
    rx: mpsc::Receiver<Event>,
    system_font_rx: Option<mpsc::Receiver<Vec<u8>>>,
    base_fonts: FontDefinitions,
    preferred: String,
    actual: String,
    view: String,
    page: usize,
    quotes: HashMap<String, Quote>,
    supplemental: HashMap<String, Quote>,
    chart: chart::Chart,
    analysis: analysis::Panel,
    chart_asset: String,
    chart_period: Period,
    chart_input: String,
    chart_error: Option<String>,
    chart_fullscreen: bool,
    rate: Option<f64>,
    fear: Option<(u8, String, i64)>,
    status: String,
    editor: Option<Draft>,
    unlocked: bool,
    password: Option<String>,
    password_needs_focus: bool,
    bad_password: bool,
    compact: bool,
    topmost: bool,
    topmost_suspended: bool,
    zoomed: bool,
    normal: Option<(egui::Pos2, Vec2)>,
    compact_position: Option<egui::Pos2>,
    glass: Arc<Mutex<glass::Glass>>,
    zoom_before_compact: bool,
    window_blur_applied: bool,
}

impl Diary {
    fn new(ctx: &egui::Context) -> Self {
        let mut fonts = FontDefinitions::default();
        fonts.font_data.insert(
            "noto-sc".into(),
            std::sync::Arc::new(FontData::from_static(include_bytes!(
                "../assets/NotoSansSC-subset.ttf"
            ))),
        );
        fonts.font_data.insert(
            "noto-sc-chart".into(),
            Arc::new(FontData::from_static(include_bytes!(
                "../assets/NotoSansSC-chart.ttf"
            ))),
        );
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts
                .families
                .entry(family)
                .or_default()
                .extend(["noto-sc".into(), "noto-sc-chart".into()]);
        }
        ctx.set_fonts(fonts.clone());
        let (font_tx, font_rx) = mpsc::channel();
        let font_ctx = ctx.clone();
        std::thread::spawn(move || {
            let system_fonts = [
                "C:/Windows/Fonts/msyh.ttc",
                "/System/Library/Fonts/PingFang.ttc",
                "/System/Library/Fonts/LanguageSupport/PingFang.ttc",
                "/System/Library/Fonts/STHeiti Medium.ttc",
            ];
            if let Some(data) = system_fonts
                .into_iter()
                .find_map(|path| std::fs::read(path).ok())
            {
                if font_tx.send(data).is_ok() {
                    font_ctx.request_repaint();
                }
            }
        });
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = BG;
        visuals.window_fill = MODAL_BG;
        visuals.window_corner_radius = egui::CornerRadius::same(16);
        visuals.window_stroke = Stroke::new(1.0_f32, PANEL_BORDER);
        visuals.extreme_bg_color = WELL;
        visuals.faint_bg_color = WELL;
        visuals.widgets.noninteractive.bg_fill = CARD;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
        visuals.widgets.noninteractive.fg_stroke.color = DIM;
        visuals.widgets.noninteractive.corner_radius = egui::CornerRadius::same(9);
        visuals.widgets.inactive.bg_fill = BUTTON_FILL;
        visuals.widgets.inactive.weak_bg_fill = BUTTON_FILL;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
        visuals.widgets.inactive.fg_stroke.color = BUTTON_TEXT;
        visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(9);
        visuals.widgets.hovered.bg_fill = ELEVATED;
        visuals.widgets.hovered.weak_bg_fill = ELEVATED;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, with_alpha(ACCENT_VIOLET, 165));
        visuals.widgets.hovered.fg_stroke.color = INK;
        visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(9);
        visuals.widgets.active.bg_fill = PRIMARY_FILL;
        visuals.widgets.active.weak_bg_fill = PRIMARY_FILL;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_VIOLET);
        visuals.widgets.active.fg_stroke.color = INK;
        visuals.widgets.active.corner_radius = egui::CornerRadius::same(9);
        visuals.widgets.open.bg_fill = ELEVATED;
        visuals.widgets.open.weak_bg_fill = ELEVATED;
        visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, ACCENT_VIOLET);
        visuals.widgets.open.fg_stroke.color = INK;
        visuals.widgets.open.corner_radius = egui::CornerRadius::same(9);
        visuals.selection.bg_fill = PRIMARY_FILL;
        visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT_VIOLET);
        visuals.popup_shadow = egui::Shadow {
            offset: [0, 8],
            blur: 20,
            spread: 0,
            color: Color32::from_black_alpha(110),
        };
        ctx.set_theme(egui::Theme::Dark);
        ctx.set_visuals(visuals);
        let (config, config_error) = match model::load() {
            Ok(value) => (value, None),
            Err(e) => (json!({}), Some(format!("本机配置读取失败：{e}"))),
        };
        let mut cache = model::PortfolioCache::default();
        cache.rebuild(&config);
        let preferred = model::preferred(&config).to_owned();
        let assets = cache.assets.clone();
        let chart_asset = config["_chart_asset"]
            .as_str()
            .filter(|asset| model::valid_asset(asset))
            .map(str::to_owned)
            .or_else(|| assets.first().cloned())
            .unwrap_or_else(|| "BTC".into());
        let chart_period = Period::ALL
            .into_iter()
            .find(|period| config["_chart_period"].as_str() == Some(period.id()))
            .unwrap_or_default();
        let chart_log_scale = config["_chart_log_scale"].as_bool().unwrap_or(true);
        let ema_layers = config["_chart_ema_layers"]
            .as_array()
            .filter(|arr| arr.len() == 4)
            .and_then(|arr| {
                Some(chart::EmaLayers::from_array([
                    arr[0].as_bool()?,
                    arr[1].as_bool()?,
                    arr[2].as_bool()?,
                    arr[3].as_bool()?,
                ]))
            })
            .unwrap_or_default();
        let selection = Arc::new(Mutex::new(Selection {
            preferred: preferred.clone(),
            actual: String::new(),
            assets,
            chart_asset: chart_asset.clone(),
            chart_revision: 0,
            chart_period,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let rx = market::start(selection.clone(), stop.clone(), ctx.clone());
        Self {
            purchase: None,
            wyckoff: [None, None, None, None],
            derivatives: HashMap::new(),
            structure_layers: chart::StructureLayers::default(),
            ema_layers,
            chart_log_scale,
            home_analysis_mode: HomeAnalysisMode::Wyckoff,
            resonance_period_idx: 0,
            dashboard_tab: DashboardTab::Holdings,
            holding_asset: None,
            holding_notice: String::new(),
            scroll_to_holding: false,
            config,
            cache,
            config_error,
            notice: None,
            selection,
            stop,
            rx,
            system_font_rx: Some(font_rx),
            base_fonts: fonts,
            preferred,
            actual: String::new(),
            view: String::new(),
            page: 0,
            quotes: HashMap::new(),
            supplemental: HashMap::new(),
            chart: chart::Chart::default(),
            analysis: analysis::Panel::default(),
            chart_input: chart_asset.clone(),
            chart_asset,
            chart_period,
            chart_error: None,
            chart_fullscreen: false,
            rate: None,
            fear: None,
            status: "正在连接行情…".into(),
            editor: None,
            unlocked: false,
            password: None,
            password_needs_focus: false,
            bad_password: false,
            compact: false,
            topmost: true,
            topmost_suspended: false,
            zoomed: false,
            normal: None,
            compact_position: None,
            glass: Arc::new(Mutex::new(glass::Glass::default())),
            zoom_before_compact: false,
            window_blur_applied: false,
        }
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Quotes {
                preferred,
                actual,
                quotes,
            } if preferred == self.preferred => {
                let previous_source = if self.actual.is_empty() {
                    &self.preferred
                } else {
                    &self.actual
                };
                let source_changed = &actual != previous_source;
                if source_changed {
                    self.chart.clear();
                }
                self.actual = actual;
                self.quotes = quotes;
                let time = self
                    .quotes
                    .values()
                    .map(|q| q.stamp)
                    .max()
                    .map(|stamp| beijing(stamp, "%H:%M:%S"))
                    .unwrap_or_default();
                self.status = if self.actual == self.preferred {
                    format!("{time} · 每秒刷新")
                } else {
                    format!(
                        "{} 暂不可用 · {} 备用 · {time}",
                        self.preferred, self.actual
                    )
                };
                let mut selection = lock_mut(&self.selection);
                selection.actual = self.actual.clone();
                selection.chart_revision += u64::from(source_changed);
                drop(selection);
                self.refresh_wyckoff_live();
            }
            Event::Error(preferred) if preferred == self.preferred => {
                self.status = "报价未更新，正在重试".into()
            }
            Event::Supplement(quotes) => self.supplemental = quotes,
            Event::Rate(rate) => {
                if rate.is_some() {
                    self.rate = rate;
                }
            }
            Event::Fear(fear) => {
                if fear.is_some() {
                    self.fear = fear;
                }
            }
            Event::Wyckoff {
                asset,
                requested,
                index,
                period,
                source,
                mut bars,
                mut reading,
            } if asset == self.chart_asset && requested == self.wyckoff_market() => {
                let now_ms = chrono::Utc::now().timestamp_millis();
                if let (Some(live_price), Some(last)) = (
                    self.quotes.get(&asset).map(|q| q.price),
                    bars.last_mut(),
                ) {
                    last.close = live_price;
                    last.high = last.high.max(live_price);
                    last.low = last.low.min(live_price);
                    reading = wyckoff::read_live(&bars, period.duration_ms(), now_ms);
                }
                if index < self.wyckoff.len() {
                    self.wyckoff[index] = Some(WyckoffSnapshot {
                        asset,
                        requested,
                        period,
                        source,
                        bars,
                        reading,
                        resonance: None,
                        received: Instant::now(),
                        updated_stamp: now_ms,
                    });
                }
                self.recompute_resonance();
            }
            Event::Derivatives { asset, snapshot } => {
                let is_active = asset == self.chart_asset;
                self.derivatives.insert(asset, snapshot);
                if is_active {
                    self.recompute_resonance();
                }
            }
            Event::Chart {
                revision,
                requested,
                source,
                asset,
                candles,
            } if asset == self.chart_asset
                && revision == lock_mut(&self.selection).chart_revision
                && &requested
                    == if self.actual.is_empty() {
                        &self.preferred
                    } else {
                        &self.actual
                    } =>
            {
                self.chart.update(source, candles);
            }
            _ => {}
        }
    }

    fn choose(&mut self, view: String) {
        if EXCHANGES.contains(&view.as_str()) && self.preferred != view {
            let mut next = self.config.clone();
            next["_exchange"] = json!(view);
            if self.config_error.is_none() {
                if let Err(error) = model::save(&next) {
                    self.notice = Some(format!("保存来源失败：{error}"));
                    return;
                }
            }
            self.set_config(next);
            self.preferred = view.clone();
            self.actual.clear();
            self.quotes.clear();
            self.supplemental.clear();
            self.chart.clear();
            self.status = format!("正在连接 {}…", self.preferred);
            let mut selection = lock_mut(&self.selection);
            selection.preferred = self.preferred.clone();
            selection.actual.clear();
            selection.chart_revision += 1;
        }
        self.view = view;
        self.page = 0;
        self.collapse_holding();
    }

    fn set_config(&mut self, next: Value) {
        self.config = next;
        self.cache.rebuild(&self.config);
    }

    fn scoped_assets(&self) -> Vec<String> {
        self.cache.scoped_assets(&self.view)
    }

    fn record(&self, asset: &str) -> model::Position {
        self.cache.record(asset, &self.view)
    }

    fn page_assets(&mut self) -> (Vec<String>, usize) {
        let assets = self.scoped_assets();
        let pages = assets.len().div_ceil(PAGE).max(1);
        self.page = self.page.min(pages - 1);
        (
            assets
                .into_iter()
                .skip(self.page * PAGE)
                .take(PAGE)
                .collect(),
            pages,
        )
    }

    fn open_editor(&mut self) {
        if self.editor.is_none()
            && self.purchase.is_none()
            && self.password.is_none()
            && !self.analysis.open
            && self.config_error.is_none()
        {
            let mut draft = Draft::new(&self.config, &self.view);
            if draft.rebuy.asset.is_empty() {
                let assets = model::assets(&self.config);
                if self.chart_asset != "USDT" && assets.contains(&self.chart_asset) {
                    draft.rebuy.asset.clone_from(&self.chart_asset);
                } else if let Some(asset) = assets.into_iter().find(|asset| asset != "USDT") {
                    draft.rebuy.asset = asset;
                }
            }
            if draft.rebuy.exchange.is_empty() {
                draft.rebuy.exchange.clone_from(&self.preferred);
            }
            self.editor = Some(draft);
        }
    }

    fn mini_layout(&self, assets: &[String], pages: usize, monitor_width: f32) -> MiniLayout {
        let controls_width = 3.0 * WINDOW_BUTTON_WIDTH + 6.0;
        let pager_width = if pages > 1 { 40.0 } else { 0.0 };
        let lead_width = 24.0;
        let max_width = (monitor_width - 24.0).clamp(320.0, 960.0);
        if assets.is_empty() {
            return MiniLayout {
                width: (lead_width + 170.0 + controls_width).min(max_width),
                height: TITLE_HEIGHT,
                pager_width: 0.0,
            };
        }
        let available = (max_width - lead_width - pager_width - controls_width).max(96.0);
        let tile_width = (available / assets.len() as f32).clamp(92.0, 146.0).floor();
        let width = (lead_width + tile_width * assets.len() as f32 + pager_width + controls_width)
            .min(max_width);
        MiniLayout {
            width,
            height: TITLE_HEIGHT,
            pager_width,
        }
    }

    fn mini_geometry(&mut self, ctx: &egui::Context, place: bool) {
        let (assets, pages) = self.page_assets();
        let scale = ctx.zoom_factor();
        let monitor = ctx
            .input(|input| input.viewport().monitor_size)
            .map(|size| size * scale)
            .unwrap_or(Vec2::new(1280.0, 800.0));
        let layout = self.mini_layout(&assets, pages, monitor.x);
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(
            Vec2::new(layout.width, layout.height) / scale,
        ));
        if place {
            let position = self.compact_position.unwrap_or_else(|| {
                if let Some((pos, size)) = self.normal {
                    egui::pos2(
                        (pos.x + (size.x - layout.width) * 0.5)
                            .clamp(0.0, (monitor.x - layout.width).max(0.0)),
                        pos.y.clamp(0.0, (monitor.y - layout.height).max(0.0)),
                    )
                } else {
                    egui::pos2((monitor.x - layout.width) / 2.0, 12.0)
                }
            });
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(
                (position.to_vec2() / scale).to_pos2(),
            ));
        }
    }

    fn remember_window(&mut self, ctx: &egui::Context) {
        let scale = ctx.zoom_factor();
        self.normal = ctx.input(|input| {
            let viewport = input.viewport();
            Some((
                (viewport.outer_rect?.min.to_vec2() * scale).to_pos2(),
                viewport.inner_rect?.size() * scale,
            ))
        });
    }

    fn minimize(&mut self, ctx: &egui::Context) {
        if !self.zoomed {
            self.remember_window(ctx);
        }
        self.zoom_before_compact = self.zoomed;
        self.compact = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(
            Vec2::new(180.0, TITLE_HEIGHT) / ctx.zoom_factor(),
        ));
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
            egui::WindowLevel::AlwaysOnTop,
        ));
        self.mini_geometry(ctx, true);
        ctx.set_zoom_factor(1.0);
    }

    fn restore(&mut self, ctx: &egui::Context) {
        let scale = ctx.zoom_factor();
        self.compact_position = ctx.input(|input| {
            input
                .viewport()
                .outer_rect
                .map(|rect| (rect.min.to_vec2() * scale).to_pos2())
        });
        self.compact = false;
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(
            Vec2::from(DASHBOARD_MIN_SIZE) / scale,
        ));
        if let Some((position, size)) = self.normal {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(
                (position.to_vec2() / scale).to_pos2(),
            ));
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size / scale));
        }
        self.zoomed = self.zoom_before_compact;
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(self.zoomed));
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if self.topmost {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        }));
    }

    fn zoom(&mut self, ctx: &egui::Context) {
        if !self.zoomed {
            self.remember_window(ctx);
        }
        self.zoomed = !self.zoomed;
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(self.zoomed));
    }

    fn titlebar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, window: egui::Rect) {
        let source = if self.actual.is_empty() {
            self.preferred.as_str()
        } else {
            self.actual.as_str()
        };
        let fallback = if !self.actual.is_empty() && self.actual != self.preferred {
            " · 备用"
        } else {
            ""
        };
        let bar_rect = egui::Rect::from_min_max(
            window.min + Vec2::new(10.0, 3.0),
            egui::pos2(window.right() - 10.0, window.top() + TITLE_HEIGHT - 2.0),
        );
        let controls_right = bar_rect.right() - 4.0;
        let drag = egui::Rect::from_min_max(
            bar_rect.min,
            egui::pos2(controls_right - 3.0 * WINDOW_BUTTON_WIDTH, bar_rect.bottom()),
        );
        // Floating frosted-glass titlebar capsule with smooth rounded corners.
        ui.painter().rect_stroke(
            bar_rect,
            14.0,
            Stroke::new(1.0_f32, Color32::from_black_alpha(48)),
            egui::StrokeKind::Outside,
        );
        ui.painter().rect(
            bar_rect,
            14.0,
            CARD,
            Stroke::new(1.0_f32, BORDER_SUBTLE),
            egui::StrokeKind::Inside,
        );
        ui.painter().line_segment(
            [
                egui::pos2(bar_rect.left() + 16.0, bar_rect.top() + 1.0),
                egui::pos2(bar_rect.right() - 16.0, bar_rect.top() + 1.0),
            ],
            Stroke::new(1.0_f32, SPECULAR),
        );
        let dot_colors = [
            with_alpha(ALERT, 185),
            with_alpha(ACCENT_AMBER, 185),
            with_alpha(GAIN, 185),
        ];
        for (i, dot_c) in dot_colors.into_iter().enumerate() {
            ui.painter().circle_filled(
                egui::pos2(bar_rect.left() + 14.0 + i as f32 * 11.0, bar_rect.center().y),
                3.0,
                dot_c,
            );
        }
        let live_color = if !self.actual.is_empty() {
            if self.actual == self.preferred {
                ACCENT_CYAN
            } else {
                ACCENT_AMBER
            }
        } else {
            MUTED
        };
        let status_text = format!("{NAME}  ·  {source} 现货行情{fallback}");
        let status_galley = ui.painter().layout_no_wrap(
            status_text,
            egui::FontId::proportional(11.0),
            BUTTON_TEXT,
        );
        let pill_rect = egui::Rect::from_min_size(
            egui::pos2(bar_rect.left() + 50.0, bar_rect.center().y - 10.0),
            Vec2::new(status_galley.size().x + 28.0, 20.0),
        );
        ui.painter().rect(
            pill_rect,
            99.0,
            WELL,
            Stroke::new(1.0_f32, BORDER_SUBTLE),
            egui::StrokeKind::Inside,
        );
        let dot_pos = egui::pos2(pill_rect.left() + 11.0, pill_rect.center().y);
        ui.painter()
            .circle_filled(dot_pos, 5.2, with_alpha(live_color, 38));
        ui.painter().circle_filled(dot_pos, 2.7, live_color);
        ui.painter().galley(
            egui::pos2(
                pill_rect.left() + 20.0,
                pill_rect.center().y - status_galley.size().y * 0.5,
            ),
            status_galley,
            BUTTON_TEXT,
        );
        let response = ui.interact(
            drag,
            ui.id().with("drag header"),
            egui::Sense::click_and_drag(),
        );
        if response.double_clicked() {
            self.zoom(ctx);
        }
        if response.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        for (index, glyph) in ["−", if self.zoomed { "❐" } else { "□" }]
            .iter()
            .enumerate()
        {
            let rect = egui::Rect::from_min_size(
                egui::pos2(
                    controls_right - 3.0 * WINDOW_BUTTON_WIDTH + WINDOW_BUTTON_WIDTH * index as f32,
                    bar_rect.top(),
                ),
                Vec2::new(WINDOW_BUTTON_WIDTH, bar_rect.height()),
            );
            let control = ui.interact(
                rect,
                ui.id().with(("window button", index)),
                egui::Sense::click(),
            );
            if control.hovered() {
                ui.painter().rect_filled(
                    rect.shrink2(Vec2::new(4.0, 3.0)),
                    8.0,
                    ELEVATED,
                );
            }
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                glyph,
                egui::FontId::proportional(14.5),
                if control.hovered() { INK } else { DIM },
            );
            if control.clicked() {
                match index {
                    0 => self.minimize(ctx),
                    1 => self.zoom(ctx),
                    _ => unreachable!(),
                }
            }
        }
        let close = egui::Rect::from_min_max(
            egui::pos2(controls_right - WINDOW_BUTTON_WIDTH, bar_rect.top()),
            egui::pos2(controls_right, bar_rect.bottom()),
        );
        if close_control(ui, close) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }
    fn select_chart_asset(&mut self, input: &str) {
        let input = input.trim().to_uppercase();
        let base = input
            .strip_suffix("/USDT")
            .or_else(|| input.strip_suffix("/CNY"))
            .unwrap_or(&input);
        if !model::valid_asset(base)
            || (input.ends_with("/CNY") && base != "USDT")
            || (input.ends_with("/USDT") && base == "USDT")
        {
            self.chart_error = Some("请输入币种代码，例如 ETH".into());
            return;
        }
        self.chart_error = None;
        self.chart_input = base.into();
        if self.chart_asset == base {
            return;
        }
        self.chart_asset = base.into();
        self.chart.clear();
        {
            let mut selection = lock_mut(&self.selection);
            selection.chart_asset = base.into();
            selection.chart_revision += 1;
        }
        self.save_chart_preferences();
    }

    fn set_chart_period(&mut self, period: Period) {
        if self.chart_period == period {
            return;
        }
        self.chart_period = period;
        self.chart.clear();
        {
            let mut selection = lock_mut(&self.selection);
            selection.chart_period = period;
            selection.chart_revision += 1;
        }
        self.save_chart_preferences();
    }

    fn save_chart_preferences(&mut self) {
        if self.config_error.is_none() {
            let mut next = self.config.clone();
            next["_chart_asset"] = json!(self.chart_asset);
            next["_chart_period"] = json!(self.chart_period.id());
            next["_chart_log_scale"] = json!(self.chart_log_scale);
            next["_chart_ema_layers"] = json!(self.ema_layers.to_array());
            match model::save(&next) {
                Ok(()) => self.config = next,
                Err(error) => self.notice = Some(format!("保存图表设置失败：{error}")),
            }
        }
    }

    fn toggle_chart_fullscreen(&mut self, ctx: &egui::Context) {
        self.chart_fullscreen = !self.chart_fullscreen;
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.chart_fullscreen));
        if !self.chart_fullscreen {
            ctx.send_viewport_cmd(egui::ViewportCommand::CursorVisible(true));
        }
    }

    fn chart_panel(&mut self, ui: &mut egui::Ui, bounds: egui::Rect) {
        let canvas = Board {
            origin: bounds.min,
            painter: ui.painter().clone(),
            content_scale_x: 1.0,
        };
        canvas.panel(0.0, 0.0, bounds.width(), bounds.height());
        let mut selected = None;
        let icon_offset = if !self.chart_asset.is_empty() {
            canvas.coin_sized(&self.chart_asset, 26.0, 23.0, 9.5);
            26.0
        } else {
            0.0
        };
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(canvas.rect(16.0 + icon_offset, 12.0, 118.0, 24.0)),
            |ui| {
                egui::ComboBox::from_id_salt("chart coin")
                    .width(104.0)
                    .truncate()
                    .selected_text(if self.chart_asset.is_empty() {
                        "选择币种".into()
                    } else {
                        format!("{}/{}", self.chart_asset, currency(&self.chart_asset))
                    })
                    .show_ui(ui, |ui| {
                        for asset in &self.cache.assets {
                            let label = format!("{asset}/{}", currency(asset));
                            if ui
                                .selectable_label(*asset == self.chart_asset, label)
                                .clicked()
                            {
                                selected = Some(asset.clone());
                            }
                        }
                    });
            },
        );
        let edit = ui.put(
            canvas.rect(141.0 + icon_offset, 12.0, 118.0, 22.0),
            egui::TextEdit::singleline(&mut self.chart_input)
                .hint_text("输入币种")
                .char_limit(25),
        );
        if ui
            .put(canvas.rect(266.0 + icon_offset, 12.0, 47.0, 22.0), action("切换"))
            .clicked()
            || (edit.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)))
        {
            selected = Some(self.chart_input.clone());
        }
        if let Some(asset) = selected {
            self.select_chart_asset(&asset);
        }
        let (fullscreen, button_width) = if self.chart_fullscreen {
            ("退出全屏", 80.0)
        } else {
            ("全屏", 55.0)
        };
        if ui
            .put(
                canvas.rect(
                    bounds.width() - 111.0 - button_width,
                    12.0,
                    button_width,
                    22.0,
                ),
                action(fullscreen),
            )
            .clicked()
        {
            self.toggle_chart_fullscreen(ui.ctx());
        }
        let zoom_in = ui
            .put(
                canvas.rect(bounds.width() - 107.0, 12.0, 23.0, 22.0),
                action("+"),
            )
            .on_hover_text("放大")
            .clicked();
        let zoom_out = ui
            .put(
                canvas.rect(bounds.width() - 80.0, 12.0, 23.0, 22.0),
                action("−"),
            )
            .on_hover_text("缩小")
            .clicked();
        if ui
            .put(
                canvas.rect(bounds.width() - 53.0, 12.0, 37.0, 22.0),
                action("重置"),
            )
            .clicked()
        {
            self.chart.reset_zoom();
        }
        if zoom_in || zoom_out {
            self.chart.zoom(zoom_in);
        }
        let plot = canvas.rect(16.0, 80.0, bounds.width() - 107.0, bounds.height() - 111.0);
        let area = ui.interact(
            plot,
            ui.id().with("candlestick plot"),
            egui::Sense::click_and_drag(),
        );
        if area.hovered() {
            let scroll = ui.input(|input| input.raw_scroll_delta.y);
            if scroll != 0.0 {
                self.chart.zoom(scroll > 0.0);
            }
        }
        if area.dragged() {
            self.chart.pan(area.drag_delta().x, plot.width());
        }
        if area.double_clicked() {
            self.chart.reset_zoom();
        }
        let mut period = self.chart_period;
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(canvas.rect(bounds.width() - 104.0, 38.0, 88.0, 22.0)),
            |ui| {
                egui::ComboBox::from_id_salt("chart period")
                    .width(88.0)
                    .height(280.0)
                    .selected_text(period.label())
                    .show_ui(ui, |ui| {
                        for option in Period::ALL {
                            ui.selectable_value(&mut period, option, option.label());
                        }
                    });
            },
        );
        self.set_chart_period(period);
        let quote = (self.actual == self.chart.source())
            .then(|| self.quotes.get(&self.chart_asset))
            .flatten();
        let status = if let Some(error) = &self.chart_error {
            error.clone()
        } else if self.chart.source().is_empty() {
            format!("{} K 线", period.label())
        } else if self.chart_asset == "USDT" {
            format!(
                "{} K 线 · {} · 人民币参考折算",
                period.label(),
                self.chart.source()
            )
        } else if let Some(quote) = quote {
            format!(
                "{} · {} · 24h {:+.2}% · 高 {} · 低 {}",
                period.label(),
                self.chart.source(),
                quote.change,
                chart::price(quote.high),
                chart::price(quote.low)
            )
        } else {
            format!("{} K 线 · {}", period.label(), self.chart.source())
        };
        let status_painter =
            canvas
                .painter
                .with_clip_rect(canvas.rect(17.0, 38.0, (bounds.width() - 392.0).max(80.0), 20.0));
        status_painter.text(
            canvas.pos(17.0, 41.0),
            egui::Align2::LEFT_TOP,
            status,
            egui::FontId::proportional(11.0),
            DIM,
        );
        let active_emas = self.ema_layers.active_count();
        let ema_label = match active_emas {
            0 | chart::EmaLayers::TOTAL => "EMA ▾".to_owned(),
            n => format!("EMA({n}) ▾"),
        };
        let ema_btn = if active_emas > 0 {
            primary_action(&ema_label)
        } else {
            action(&ema_label)
        };
        let ema_resp = ui
            .put(
                canvas.rect(bounds.width() - 371.0, 38.0, 60.0, 21.0),
                ema_btn,
            )
            .on_hover_text("独立显示或隐藏 EMA144 / EMA166 / EMA200 / EMA360 均线（隐藏后自动缩放 K 线）");
        let ema_popup_id = ui.make_persistent_id("chart ema layers");
        if ema_resp.clicked() {
            ui.memory_mut(|mem| mem.toggle_popup(ema_popup_id));
        }
        let mut ema_changed = false;
        egui::popup_below_widget(
            ui,
            ema_popup_id,
            &ema_resp,
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                ui.set_min_width(176.0);
                ui.horizontal(|ui| {
                    if ui.add(action("全部显示")).clicked() {
                        self.ema_layers.set_all(true);
                        ema_changed = true;
                    }
                    if ui.add(action("全部隐藏")).clicked() {
                        self.ema_layers.set_all(false);
                        ema_changed = true;
                    }
                });
                ui.separator();
                let mut ema_row = |flag: &mut bool, period_num: usize, color: Color32| {
                    ui.horizontal(|ui| {
                        let (dot_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                        ui.painter()
                            .circle_filled(dot_rect.center(), 3.6, color);
                        if ui.checkbox(flag, format!("EMA{period_num}")).changed() {
                            ema_changed = true;
                        }
                    });
                };
                ema_row(&mut self.ema_layers.ema144, chart::EMA_STYLES[0].0, chart::EMA_STYLES[0].1);
                ema_row(&mut self.ema_layers.ema166, chart::EMA_STYLES[1].0, chart::EMA_STYLES[1].1);
                ema_row(&mut self.ema_layers.ema200, chart::EMA_STYLES[2].0, chart::EMA_STYLES[2].1);
                ema_row(&mut self.ema_layers.ema360, chart::EMA_STYLES[3].0, chart::EMA_STYLES[3].1);
            },
        );
        if ema_changed {
            self.save_chart_preferences();
        }
        let log_btn = if self.chart_log_scale {
            primary_action("对数")
        } else {
            action("线性")
        };
        if ui
            .put(
                canvas.rect(bounds.width() - 306.0, 38.0, 45.0, 21.0),
                log_btn,
            )
            .on_hover_text("切换对数坐标 / 线性坐标（大周期通道强烈建议开启对数坐标）")
            .clicked()
        {
            self.chart_log_scale = !self.chart_log_scale;
            self.save_chart_preferences();
            self.recompute_resonance();
        }
        self.chart.ensure_overlay_scale(self.chart_log_scale);
        let active_layers = self.structure_layers.active_count();
        let struct_label = match active_layers {
            0 | chart::StructureLayers::TOTAL => "结构线 ▾".to_owned(),
            n => format!("结构({n}) ▾"),
        };
        let struct_btn = if active_layers > 0 {
            primary_action(&struct_label)
        } else {
            action(&struct_label)
        };
        let struct_resp = ui
            .put(
                canvas.rect(bounds.width() - 256.0, 38.0, 73.0, 21.0),
                struct_btn,
            )
            .on_hover_text("独立控制威科夫箱体、平行通道中轴、FVG 缺口、扩散楔形、沃尔夫浪(1–5)与 1-4 EPA");
        let struct_popup_id = ui.make_persistent_id("chart structure layers");
        if struct_resp.clicked() {
            ui.memory_mut(|mem| mem.toggle_popup(struct_popup_id));
        }
        let (has_box, has_channel, has_fvg, has_wedge, has_wolfe) = self.chart.layer_status();
        egui::popup_below_widget(
            ui,
            struct_popup_id,
            &struct_resp,
            egui::PopupCloseBehavior::CloseOnClickOutside,
            |ui| {
                ui.set_min_width(244.0);
                ui.horizontal(|ui| {
                    if ui.add(action("全部显示")).clicked() {
                        self.structure_layers.set_all(true);
                    }
                    if ui.add(action("全部隐藏")).clicked() {
                        self.structure_layers.set_all(false);
                    }
                });
                ui.separator();
                let mut layer_row = |flag: &mut bool, color: Color32, text: &str, found: bool| {
                    ui.horizontal(|ui| {
                        let (dot_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                        ui.painter()
                            .circle_filled(dot_rect.center(), 3.6, color);
                        ui.checkbox(flag, text);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                egui::RichText::new(if found { "已识别" } else { "当前无" })
                                    .size(10.0)
                                    .color(if found { GAIN } else { MUTED }),
                            );
                        });
                    });
                };
                layer_row(
                    &mut self.structure_layers.wyckoff_box,
                    ACCENT_LAVENDER,
                    "威科夫箱体 (Creek/Ice)",
                    has_box,
                );
                layer_row(
                    &mut self.structure_layers.channel,
                    ACCENT_AMBER,
                    "平行通道 + 中轴虚线",
                    has_channel,
                );
                layer_row(
                    &mut self.structure_layers.fvg,
                    GAIN,
                    "FVG 未回补缺口",
                    has_fvg,
                );
                layer_row(
                    &mut self.structure_layers.broadening,
                    ACCENT_CYAN,
                    "扩散楔形上下轨",
                    has_wedge,
                );
                layer_row(
                    &mut self.structure_layers.wolfe_wave,
                    Color32::WHITE,
                    "沃尔夫浪 1–5 (白虚线)",
                    has_wolfe,
                );
                layer_row(
                    &mut self.structure_layers.epa_target,
                    Color32::from_rgb(244, 114, 182),
                    "1-4 EPA 目标 (粉虚线)",
                    has_wolfe,
                );
            },
        );
        if ui
            .put(
                canvas.rect(bounds.width() - 178.0, 38.0, 69.0, 21.0),
                action("行情分析"),
            )
            .clicked()
        {
            self.analysis.open = true;
        }
        self.chart.draw(
            &canvas,
            plot,
            area.hover_pos(),
            self.chart_asset.is_empty(),
            period,
            self.structure_layers,
            self.ema_layers,
            self.chart_log_scale,
        );
    }

    fn account_toolbar(&mut self, ui: &mut egui::Ui, canvas: &Board, ctx: &egui::Context) {
        let bar = canvas.rect(132.0, 12.0, 708.0, ROW_HEIGHT);
        let y = bar.top();
        let mut lx = bar.left();
        let mut view = self.view.clone();
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(egui::Rect::from_min_size(
                egui::pos2(lx, y),
                Vec2::new(108.0, ROW_HEIGHT),
            )),
            |ui| {
                ui.spacing_mut().interact_size.y = ROW_HEIGHT;
                egui::ComboBox::from_id_salt("accounts")
                    .width(104.0)
                    .selected_text(account_label(&view))
                    .show_ui(ui, |ui| {
                        for account in std::iter::once("").chain(ACCOUNTS) {
                            ui.selectable_value(
                                &mut view,
                                account.to_owned(),
                                account_label(account),
                            );
                        }
                    });
            },
        );
        if view != self.view {
            self.choose(view);
        }
        lx += 116.0;
        if ui
            .put(
                egui::Rect::from_min_size(egui::pos2(lx, y), Vec2::new(116.0, ROW_HEIGHT)),
                action("编辑 / 添加持仓"),
            )
            .clicked()
        {
            self.open_editor();
        }
        lx += 124.0;
        for (label, details) in [("录入成交", false), ("成交明细", true)] {
            if ui
                .put(
                    egui::Rect::from_min_size(egui::pos2(lx, y), Vec2::new(84.0, ROW_HEIGHT)),
                    action(label),
                )
                .clicked()
            {
                self.open_purchase(details);
            }
            lx += 92.0;
        }
        let pin = if self.topmost {
            "取消置顶"
        } else {
            "置顶"
        };
        let pin_w = 78.0;
        let mini_w = 98.0;
        let pin_x = bar.right() - pin_w;
        let mini_x = pin_x - 8.0 - mini_w;
        if ui
            .put(
                egui::Rect::from_min_size(egui::pos2(mini_x, y), Vec2::new(mini_w, ROW_HEIGHT)),
                action("迷你行情条"),
            )
            .clicked()
        {
            self.minimize(ctx);
        }
        if ui
            .put(
                egui::Rect::from_min_size(egui::pos2(pin_x, y), Vec2::new(pin_w, ROW_HEIGHT)),
                action(pin),
            )
            .clicked()
        {
            self.topmost = !self.topmost;
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if self.topmost {
                egui::WindowLevel::AlwaysOnTop
            } else {
                egui::WindowLevel::Normal
            }));
        }
    }

    fn overview(&mut self, ui: &mut egui::Ui, canvas: &Board) {
        // Card 1: Net Worth hero card with native-pixel inner alignment.
        let c1 = canvas.rect(132.0, 129.0, 274.0, 108.0);
        canvas.panel_styled(132.0, 129.0, 274.0, 108.0, BORDER_SUBTLE, Some(ACCENT_VIOLET));
        canvas.text_at(egui::pos2(c1.left() + 14.0, c1.top() + 10.0), "总资产", 13.0, ACCENT_LAVENDER);
        canvas.text_at(egui::pos2(c1.left() + 60.0, c1.top() + 12.0), "· 四账户估值", 10.5, MUTED);

        let label = if self.unlocked { "隐藏" } else { "查看" };
        if ui
            .put(
                egui::Rect::from_min_size(
                    egui::pos2(c1.right() - 14.0 - 52.0, c1.top() + 9.0),
                    Vec2::new(52.0, 21.0),
                ),
                pill_action(label, self.unlocked),
            )
            .clicked()
        {
            if self.unlocked {
                self.unlocked = false;
            } else {
                self.password = Some(String::new());
                self.password_needs_focus = true;
                self.bad_password = false;
            }
        }

        if self.unlocked {
            let max_age = Duration::from_secs(60);
            let mut prices: HashMap<_, _> = self
                .supplemental
                .iter()
                .filter(|(_, q)| q.received.elapsed() <= max_age)
                .map(|(asset, q)| (asset.clone(), q.price))
                .collect();
            prices.extend(
                self.quotes
                    .iter()
                    .filter(|(_, q)| q.received.elapsed() <= max_age)
                    .map(|(asset, q)| (asset.clone(), q.price)),
            );
            let (value, count, missing) = self.cache.portfolio(&prices, self.rate);
            let amount = match value {
                Some(value) if value < 100.0 => format!("≈ ¥ {:.4} 万", value / 10_000.0),
                Some(value) => format!("≈ ¥ {:.2} 万", value / 10_000.0),
                None => "≈ ¥ — 万".into(),
            };
            canvas.text_at(egui::pos2(c1.left() + 14.0, c1.top() + 32.0), amount, 22.0, INK);

            let breakdown = self.cache.portfolio_breakdown(&prices, self.rate);
            let sum: f64 = breakdown.iter().map(|(_, v)| *v).sum();
            if sum > 0.0 && !breakdown.is_empty() {
                let mut segs: Vec<(f32, Color32)> = Vec::new();
                let mut other = 0.0_f64;
                for (i, (asset, val)) in breakdown.iter().enumerate() {
                    if i < 4 {
                        segs.push(((*val / sum) as f32, coin_accent(asset)));
                    } else {
                        other += *val;
                    }
                }
                if other > 0.0 {
                    segs.push(((other / sum) as f32, MUTED));
                }
                canvas.allocation_bar(146.0, 195.0, 246.0, 6.5, &segs);

                let mut lx = c1.left() + 14.0;
                for (asset, val) in breakdown.iter().take(4) {
                    let pct = (val / sum) * 100.0;
                    let c = coin_accent(asset);
                    let tag = format!("{asset} {pct:.0}%");
                    let w = canvas
                        .painter
                        .layout_no_wrap(tag.clone(), egui::FontId::proportional(10.0), DIM)
                        .size()
                        .x;
                    if lx + 9.0 + w > c1.right() - 12.0 {
                        break;
                    }
                    canvas.dot_at(egui::pos2(lx + 3.0, c1.top() + 87.0), 2.2, c);
                    canvas.text_at(egui::pos2(lx + 9.0, c1.top() + 80.5), tag, 10.0, DIM);
                    lx += w + 20.0;
                }
            } else {
                canvas.allocation_bar(146.0, 195.0, 246.0, 6.5, &[]);
                let note = if missing > 0 && count == 0 {
                    if self.rate.is_none() && !prices.contains_key("USDT") {
                        "等待人民币折算汇率".into()
                    } else {
                        format!("{missing} 个币种待报价")
                    }
                } else if missing > 0 {
                    format!("部分估值 · {missing} 个待报价")
                } else if count == 0 {
                    "在设置中填写持币数量".into()
                } else {
                    format!("已计入 {count} 个币种")
                };
                canvas.text_at(egui::pos2(c1.left() + 14.0, c1.top() + 80.0), note, 10.0, MUTED);
            }
        } else {
            canvas.text_at(egui::pos2(c1.left() + 14.0, c1.top() + 33.0), "• • • • •", 21.0, INK);
            canvas.allocation_bar(
                146.0,
                195.0,
                246.0,
                6.5,
                &[
                    (0.46, with_alpha(ACCENT_VIOLET, 90)),
                    (0.28, with_alpha(ACCENT_ROSE, 90)),
                    (0.16, with_alpha(ACCENT_CYAN, 90)),
                    (0.10, with_alpha(GAIN, 90)),
                ],
            );
            canvas.text_at(
                egui::pos2(c1.left() + 14.0, c1.top() + 80.0),
                "输入密码后查看资产分布与估值",
                10.0,
                MUTED,
            );
        }

        // Card 2: USDT / CNY rate pulse card with native-pixel inner alignment.
        let c2 = canvas.rect(412.0, 129.0, 204.0, 108.0);
        canvas.panel_styled(412.0, 129.0, 204.0, 108.0, BORDER_SUBTLE, Some(ACCENT_CYAN));
        let usdt = self
            .quotes
            .get("USDT")
            .into_iter()
            .chain(self.supplemental.get("USDT"))
            .find(|quote| quote.received.elapsed() <= Duration::from_secs(60))
            .map(|quote| quote.price)
            .or(self.rate);
        canvas.text_at(egui::pos2(c2.left() + 14.0, c2.top() + 10.0), "USDT / CNY", 12.0, INK);
        let rate_dot = if usdt.is_some() { ACCENT_CYAN } else { MUTED };
        let rate_label = if usdt.is_some() { "实时" } else { "待定" };
        let rl_w = canvas
            .painter
            .layout_no_wrap(rate_label.into(), egui::FontId::proportional(10.0), rate_dot)
            .size()
            .x;
        let rl_x = c2.right() - 14.0 - rl_w;
        canvas.dot_at(egui::pos2(rl_x - 8.0, c2.top() + 16.5), 2.3, rate_dot);
        canvas.text_at(egui::pos2(rl_x, c2.top() + 10.5), rate_label, 10.0, rate_dot);
        canvas.recessed_grid(424.0, 158.0, 180.0, 67.0, 10.0);
        let well2 = canvas.rect(424.0, 158.0, 180.0, 67.0);
        canvas.text_at(
            egui::pos2(well2.left() + 12.0, well2.top() + 10.0),
            price_text("USDT", usdt),
            21.0,
            INK,
        );
        let active_ratio = (self.quotes.len().min(6) as f32 / 6.0).max(0.25);
        let eq_levels = [
            0.35 * active_ratio,
            0.62 * active_ratio,
            0.48 * active_ratio,
            0.88 * active_ratio,
            0.70 * active_ratio,
            0.95 * active_ratio,
            0.55 * active_ratio,
        ];
        canvas.equalizer_in(
            egui::Rect::from_min_size(
                egui::pos2(well2.right() - 12.0 - 46.0, well2.top() + 13.0),
                Vec2::new(46.0, 22.0),
            ),
            &eq_levels,
            (ACCENT_VIOLET, ACCENT_CYAN),
        );
        let rate_sub = if self.actual.is_empty() {
            "人民币参考折算".into()
        } else {
            format!("人民币参考 · {}", self.actual)
        };
        canvas.text_at(
            egui::pos2(well2.left() + 12.0, well2.top() + 44.0),
            rate_sub,
            10.0,
            MUTED,
        );

        // Card 3: Fear & Greed Index card with native-pixel alignment.
        let c3 = canvas.rect(622.0, 129.0, 218.0, 108.0);
        canvas.panel_styled(622.0, 129.0, 218.0, 108.0, BORDER_SUBTLE, Some(ACCENT_ROSE));
        canvas.text_at(egui::pos2(c3.left() + 14.0, c3.top() + 10.0), "恐慌贪婪指数", 12.0, INK);
        let (score_opt, caption_text, date_tag, caption_color) =
            if let Some((score, caption, stamp)) = &self.fear {
                let (label, color) = match caption.as_str() {
                    "Extreme Fear" => ("极度恐慌", ALERT),
                    "Fear" => ("恐慌", ACCENT_CYAN),
                    "Neutral" => ("中性", ACCENT_LAVENDER),
                    "Greed" => ("贪婪", GAIN),
                    "Extreme Greed" => ("极度贪婪", GAIN),
                    _ => ("未知", MUTED),
                };
                (
                    Some(*score),
                    label,
                    beijing(*stamp * 1000, "%m-%d"),
                    color,
                )
            } else {
                (None, "读取中…", "每日".into(), MUTED)
            };
        canvas.painter.text(
            egui::pos2(c3.right() - 14.0, c3.top() + 11.0),
            egui::Align2::RIGHT_TOP,
            date_tag,
            egui::FontId::proportional(10.0),
            MUTED,
        );
        canvas.recessed_grid(634.0, 158.0, 194.0, 67.0, 10.0);
        canvas.fear_gauge(731.0, 213.0, 44.0, score_opt);
        let score_str = score_opt
            .map(|s| s.to_string())
            .unwrap_or_else(|| "—".into());
        canvas.painter.text(
            egui::pos2(c3.center().x, c3.top() + 69.0),
            egui::Align2::CENTER_CENTER,
            score_str,
            egui::FontId::proportional(20.0),
            INK,
        );
        canvas.painter.text(
            egui::pos2(c3.center().x, c3.top() + 86.5),
            egui::Align2::CENTER_CENTER,
            caption_text,
            egui::FontId::proportional(10.0),
            caption_color,
        );
    }

    fn card(&self, canvas: &Board, asset: &str, x: f32, y: f32, hovered: bool) {
        let accent = coin_accent(asset);
        let border = if hovered {
            with_alpha(accent, 175)
        } else {
            BORDER_SUBTLE
        };
        let r = canvas.rect(x, y, 232.0, HOLDING_CARD_HEIGHT);
        canvas.panel_styled(x, y, 232.0, HOLDING_CARD_HEIGHT, border, Some(accent));
        icons::paint(
            &canvas.painter,
            egui::pos2(r.left() + 26.0, r.top() + 24.0),
            12.0,
            asset,
            WELL,
            SUBCARD,
            INK,
        );
        canvas
            .painter
            .with_clip_rect(egui::Rect::from_min_size(
                egui::pos2(r.left() + 46.0, r.top() + 11.0),
                Vec2::new((r.width() - 60.0).max(60.0), 24.0),
            ))
            .text(
                egui::pos2(r.left() + 46.0, r.top() + 13.0),
                egui::Align2::LEFT_TOP,
                asset,
                egui::FontId::proportional(13.0),
                INK,
            );
        canvas.text_at(
            egui::pos2(r.left() + 46.0, r.top() + 27.5),
            format!(
                "{}{}",
                currency(asset),
                if asset == "USDT" { " 参考" } else { " 现货" }
            ),
            9.5,
            MUTED,
        );
        let position = self.record(asset);
        let quote = self.quotes.get(asset);
        let price = quote.map(|q| q.price);
        canvas.text_at(
            egui::pos2(r.left() + 14.0, r.top() + 43.0),
            price_text(asset, price),
            20.5,
            INK,
        );

        // 24h change capsule badge right-aligned to the card edge.
        if let Some(q) = quote.filter(|q| asset != "USDT" && q.change.is_finite()) {
            let (arrow, ch_c) = if q.change >= 0.0 {
                ("↗", GAIN)
            } else {
                ("↘", ALERT)
            };
            let badge = format!("{:+.2}% {arrow}", q.change);
            let g = canvas
                .painter
                .layout_no_wrap(badge, egui::FontId::proportional(9.8), ch_c);
            let pad = Vec2::new(6.0, 2.2);
            let rect = egui::Rect::from_min_size(
                egui::pos2(r.right() - 14.0 - g.size().x - pad.x * 2.0, r.top() + 46.5),
                g.size() + pad * 2.0,
            );
            canvas.painter.rect(
                rect,
                99.0,
                with_alpha(ch_c, 22),
                Stroke::new(1.0_f32, with_alpha(ch_c, 85)),
                egui::StrokeKind::Inside,
            );
            canvas.painter.galley(rect.min + pad, g, ch_c);
        }

        // Recessed inner stats well with left semantic accent bar and full native width.
        let well = egui::Rect::from_min_max(
            egui::pos2(r.left() + 12.0, r.top() + 71.0),
            egui::pos2(r.right() - 12.0, r.top() + 131.0),
        );
        canvas.painter.rect(
            well,
            11.0,
            WELL,
            Stroke::new(1.0_f32, BORDER_SUBTLE),
            egui::StrokeKind::Inside,
        );
        let pnl_opt = position.pnl(price);
        let bar_c = pnl_opt.map(|(v, _)| money_color(v)).unwrap_or(BORDER_SUBTLE);
        let strip_rect = egui::Rect::from_min_size(
            egui::pos2(well.left() + 5.0, well.top() + 7.0),
            Vec2::new(2.5, 46.0),
        );
        canvas.painter.rect_filled(strip_rect, 2.0, bar_c);

        let text_x = well.left() + 14.0;
        let max_w = (well.right() - text_x - 8.0).max(120.0);
        let average = position
            .average
            .map(|v| format!("均价 {v:.4}"))
            .unwrap_or_else(|| "均价 —".into());
        let value = position.quantity.zip(price).map(|(q, p)| q * p);
        let info = if position.cost.is_none() {
            value
                .map(|v| format!("市值 {v:.2} · {average}"))
                .unwrap_or(average)
        } else {
            average
        };
        canvas.detail_at(egui::pos2(text_x, well.top() + 5.0), info, DIM, max_w);
        let (profit, color) = pnl_opt
            .map(|(value, ratio)| {
                (
                    format!(
                        "浮盈亏 {value:+.2} {} ({:+.2}%)",
                        currency(asset),
                        ratio * 100.0
                    ),
                    money_color(value),
                )
            })
            .unwrap_or_else(|| ("浮盈亏 —".into(), MUTED));
        canvas.detail_at(egui::pos2(text_x, well.top() + 22.5), profit, color, max_w);
        let watch = position.watch;
        let reached = watch
            .zip(price)
            .is_some_and(|(level, price)| price <= level);
        let label = watch
            .map(|level| {
                let mark = price
                    .filter(|_| level > 0.0)
                    .map(|p| {
                        format!(
                            " · {} {:+.2}%",
                            if reached { "已触及" } else { "距离" },
                            (p / level - 1.0) * 100.0
                        )
                    })
                    .unwrap_or_default();
                format!("观察价 {level:.4}{mark}")
            })
            .unwrap_or_else(|| "观察价 —".into());
        if reached {
            canvas.dot_at(egui::pos2(text_x + 4.0, well.top() + 46.5), 2.3, ALERT);
            canvas.detail_at(
                egui::pos2(text_x + 12.0, well.top() + 40.5),
                label,
                ALERT,
                (max_w - 12.0).max(80.0),
            );
        } else {
            canvas.detail_at(egui::pos2(text_x, well.top() + 40.5), label, MUTED, max_w);
        }
    }

    fn wyckoff_market(&self) -> &str {
        if self.actual.is_empty() {
            &self.preferred
        } else {
            &self.actual
        }
    }

    fn refresh_wyckoff_live(&mut self) {
        let Some(quote) = self.quotes.get(&self.chart_asset) else {
            return;
        };
        let live_price = quote.price;
        if !live_price.is_finite() || live_price <= 0.0 {
            return;
        }
        let now_ms = chrono::Utc::now().timestamp_millis();
        let market = self.wyckoff_market().to_owned();
        let mut updated = false;
        for item in self.wyckoff.iter_mut().flatten() {
            if item.asset != self.chart_asset || item.requested != market || item.bars.is_empty() {
                continue;
            }
            let period_ms = item.period.duration_ms();
            if let Some(last) = item.bars.last_mut() {
                let is_forming = now_ms >= last.stamp && now_ms < last.stamp + period_ms;
                if !is_forming {
                    if item.resonance.is_none() {
                        updated = true;
                    }
                    continue;
                }
                let price_changed = (last.close - live_price).abs() > 1e-12;
                if !price_changed && item.resonance.is_some() {
                    continue;
                }
                last.close = live_price;
                last.high = last.high.max(live_price);
                last.low = last.low.min(live_price);
            }
            item.reading = wyckoff::read_live(&item.bars, period_ms, now_ms);
            item.updated_stamp = now_ms;
            updated = true;
        }
        if updated {
            self.recompute_resonance();
        }
    }

    fn recompute_resonance(&mut self) {
        let market = self.wyckoff_market().to_owned();
        let matches = |s: &&WyckoffSnapshot| s.asset == self.chart_asset && s.requested == market;
        let effective_bias = |slot: usize| -> Option<wyckoff::Bias> {
            let snap = self.wyckoff[slot].as_ref().filter(matches)?;
            if snap.reading.bias != wyckoff::Bias::Neutral {
                Some(snap.reading.bias)
            } else {
                let trend = wyckoff::macro_trend_bias(&snap.bars);
                (trend != wyckoff::Bias::Neutral).then_some(trend)
            }
        };
        let weekly_bias = effective_bias(3);
        let daily_bias = effective_bias(2).or(weekly_bias);
        let h4_bias = effective_bias(1).or(daily_bias);
        let macro_for = [h4_bias, daily_bias, weekly_bias];

        let weekly_ch = self.wyckoff[3]
            .as_ref()
            .filter(matches)
            .and_then(|s| resonance::macro_channel_levels(&s.bars, true));
        let daily_ch = self.wyckoff[2]
            .as_ref()
            .filter(matches)
            .and_then(|s| resonance::macro_channel_levels(&s.bars, true));
        let h4_ch = self.wyckoff[1]
            .as_ref()
            .filter(matches)
            .and_then(|s| resonance::macro_channel_levels(&s.bars, self.chart_log_scale));
        let macro_channels = [
            (h4_ch.or(daily_ch), if h4_ch.is_some() { "4H" } else { "日K" }),
            (daily_ch.or(weekly_ch), if daily_ch.is_some() { "日K" } else { "周K" }),
            (weekly_ch, "周K"),
        ];
        let now_ms = chrono::Utc::now().timestamp_millis();
        let deriv = self
            .derivatives
            .get(&self.chart_asset)
            .filter(|d| now_ms.saturating_sub(d.updated_stamp) <= 300_000)
            .cloned();
        let labels = ["1H", "4H", "日K"];
        for i in 0..3 {
            if let Some(item) = self.wyckoff[i].as_mut() {
                if item.asset == self.chart_asset && item.requested == market {
                    let ctx = resonance::AnalysisContext {
                        macro_bias: macro_for[i],
                        macro_channel: macro_channels[i].0,
                        macro_period: macro_channels[i].1,
                        derivatives: deriv.as_ref(),
                        use_log: i >= 2 || self.chart_log_scale,
                    };
                    item.resonance = resonance::analyze_with_context(
                        &item.bars,
                        &item.reading,
                        &ctx,
                        labels[i],
                    );
                }
            }
        }
    }

    fn portfolio_usd(&self) -> Option<f64> {
        if !self.unlocked {
            return None;
        }
        let fx = self.rate.filter(|r| *r > 0.0)?;
        let max_age = Duration::from_secs(60);
        let mut prices: HashMap<_, _> = self
            .supplemental
            .iter()
            .filter(|(_, q)| q.received.elapsed() <= max_age)
            .map(|(asset, q)| (asset.clone(), q.price))
            .collect();
        prices.extend(
            self.quotes
                .iter()
                .filter(|(_, q)| q.received.elapsed() <= max_age)
                .map(|(asset, q)| (asset.clone(), q.price)),
        );
        let (cny_val, _, _) = self.cache.portfolio(&prices, self.rate);
        cny_val.filter(|v| *v > 0.0).map(|v| v / fx)
    }

    fn wyckoff_panel(&mut self, ui: &mut egui::Ui, canvas: &Board) {
        let waiting = match self.chart_asset.as_str() {
            "" => "请在 K 线中选择币种",
            "USDT" => "折算行情缺少对应现货成交量",
            _ => "等待实时量价数据",
        };
        let instrument = if self.chart_asset.is_empty() {
            String::new()
        } else {
            format!("{} / {}", self.chart_asset, currency(&self.chart_asset))
        };
        let live_price = self.quotes.get(&self.chart_asset).map(|q| q.price);
        let chart_accent = if self.chart_asset.is_empty() {
            ACCENT_VIOLET
        } else {
            coin_accent(&self.chart_asset)
        };
        let panel_h = if self.home_analysis_mode == HomeAnalysisMode::Resonance {
            382.0
        } else {
            274.0
        };
        let panel = canvas.rect(132.0, 50.0, 708.0, panel_h);
        canvas.panel_styled(132.0, 50.0, 708.0, panel_h, BORDER_SUBTLE, Some(ACCENT_VIOLET));

        // Top header bar: flow left controls in native pixels, pin "趋势总览" to right edge.
        let mut hx = panel.left() + 14.0;
        let hy = panel.top() + 6.0;
        let mode_rect = egui::Rect::from_min_size(egui::pos2(hx, hy), Vec2::new(152.0, 24.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(mode_rect), |ui| {
            egui::ComboBox::from_id_salt("home analysis mode")
                .width(152.0)
                .selected_text(
                    RichText::new(self.home_analysis_mode.label())
                        .size(13.0)
                        .strong()
                        .color(ACCENT_LAVENDER),
                )
                .show_ui(ui, |ui| {
                    for option in HomeAnalysisMode::ALL {
                        ui.selectable_value(&mut self.home_analysis_mode, option, option.label());
                    }
                });
        });
        hx += 162.0;

        if !instrument.is_empty() {
            icons::paint(
                &canvas.painter,
                egui::pos2(hx + 8.0, hy + 12.0),
                8.0,
                &self.chart_asset,
                WELL,
                SUBCARD,
                INK,
            );
            hx += 21.0;
            let pill_w = canvas.pill_at(
                egui::pos2(hx, hy + 2.5),
                &instrument,
                INK,
                with_alpha(chart_accent, 26),
                with_alpha(chart_accent, 130),
            );
            hx += pill_w + 10.0;
        }

        if self.home_analysis_mode == HomeAnalysisMode::Resonance {
            for (idx, label) in ["1H", "4H", "日K"].into_iter().enumerate() {
                let active = self.resonance_period_idx == idx;
                let btn = egui::Button::new(
                    RichText::new(label)
                        .size(10.5)
                        .color(if active { INK } else { DIM }),
                )
                .fill(if active {
                    with_alpha(ACCENT_VIOLET, 52)
                } else {
                    WELL
                })
                .stroke(Stroke::new(
                    1.0_f32,
                    if active {
                        with_alpha(ACCENT_VIOLET, 180)
                    } else {
                        BORDER_SUBTLE
                    },
                ))
                .corner_radius(6.0);
                if ui
                    .put(
                        egui::Rect::from_min_size(egui::pos2(hx, hy + 1.5), Vec2::new(32.0, 21.0)),
                        btn,
                    )
                    .clicked()
                {
                    self.resonance_period_idx = idx;
                }
                hx += 36.0;
            }
            hx += 6.0;
        }

        let overview_w = 92.0;
        let overview_x = panel.right() - 14.0 - overview_w;
        if ui
            .put(
                egui::Rect::from_min_size(egui::pos2(overview_x, hy), Vec2::new(overview_w, 25.0)),
                primary_action("趋势总览"),
            )
            .clicked()
        {
            self.analysis.method = analysis::Method::Synthesis;
            self.analysis.open = true;
        }

        let market = self.wyckoff_market();
        let snap_at = |idx: usize, max_age: u64| {
            self.wyckoff[idx].as_ref().filter(|item| {
                item.asset == self.chart_asset
                    && item.requested == market
                    && item.received.elapsed() <= Duration::from_secs(max_age)
            })
        };
        let snapshots = [snap_at(0, 45), snap_at(1, 45), snap_at(2, 45)];
        let weekly_snap = snap_at(3, 120);
        let latest_stamp = snapshots.iter().flatten().map(|s| s.updated_stamp).max();

        if self.home_analysis_mode == HomeAnalysisMode::Resonance {
            self.resonance_panel_body(ui, canvas, panel, hx, hy + 2.5, &snapshots, waiting, live_price);
            return;
        }

        if let Some(stamp) = latest_stamp {
            let live_text = format!("实时 · {}", beijing(stamp, "%H:%M:%S"));
            let g = canvas
                .painter
                .layout_no_wrap(live_text, egui::FontId::proportional(10.0), DIM);
            let pill_pos = egui::pos2(hx, hy + 2.5);
            let pill_rect = egui::Rect::from_min_size(pill_pos, Vec2::new(g.size().x + 24.0, 19.0));
            canvas.painter.rect(
                pill_rect,
                99.0,
                WELL,
                Stroke::new(1.0_f32, BORDER_SUBTLE),
                egui::StrokeKind::Inside,
            );
            canvas.dot_at(egui::pos2(pill_rect.left() + 9.5, pill_rect.center().y), 2.3, ACCENT_CYAN);
            canvas.painter.galley(
                egui::pos2(pill_rect.left() + 18.0, pill_rect.center().y - g.size().y * 0.5),
                g,
                DIM,
            );
            hx += pill_rect.width() + 8.0;
        }
        // Multi-timeframe (MTF) resonance verdict pill (Week/Day = macro, 4H = swing, 1H = timing).
        let eff = |snap: Option<&WyckoffSnapshot>| {
            snap.map(|s| {
                if s.reading.bias != wyckoff::Bias::Neutral {
                    s.reading.bias
                } else {
                    wyckoff::macro_trend_bias(&s.bars)
                }
            })
        };
        let macro_anchor = match (eff(snapshots[2]), eff(weekly_snap)) {
            (Some(b), _) if b != wyckoff::Bias::Neutral => Some(b),
            (_, Some(w)) if w != wyckoff::Bias::Neutral => Some(w),
            (d, _) => d,
        };
        let biases = [
            snapshots[0].map(|s| s.reading.bias),
            snapshots[1].map(|s| s.reading.bias),
            macro_anchor,
        ];
        let (mtf_text, mtf_color) = match biases {
            [Some(wyckoff::Bias::Up), Some(wyckoff::Bias::Up), Some(wyckoff::Bias::Up)] => {
                ("三周期共振偏多", GAIN)
            }
            [Some(wyckoff::Bias::Down), Some(wyckoff::Bias::Down), Some(wyckoff::Bias::Down)] => {
                ("三周期共振偏空", LOSS)
            }
            [_, Some(wyckoff::Bias::Up), Some(wyckoff::Bias::Up)] => ("大中周期偏多 · 顺势低吸", GAIN),
            [_, Some(wyckoff::Bias::Down), Some(wyckoff::Bias::Down)] => ("大中周期偏空 · 防守为主", LOSS),
            [Some(wyckoff::Bias::Up), _, Some(wyckoff::Bias::Down)]
            | [_, Some(wyckoff::Bias::Up), Some(wyckoff::Bias::Down)] => {
                ("大空小多 · 反弹防诱多", ALERT)
            }
            [Some(wyckoff::Bias::Down), _, Some(wyckoff::Bias::Up)]
            | [_, Some(wyckoff::Bias::Down), Some(wyckoff::Bias::Up)] => {
                ("大多小空 · 回调看承接", LOSS)
            }
            [Some(_), Some(_), Some(_)] => ("多周期分歧 · 观察结构", ACCENT_LAVENDER),
            _ => ("", MUTED),
        };
        if !mtf_text.is_empty() && hx + 110.0 < overview_x {
            canvas.pill_at(
                egui::pos2(hx, hy + 2.5),
                mtf_text,
                mtf_color,
                with_alpha(mtf_color, 26),
                with_alpha(mtf_color, 120),
            );
        }
        let col_left = panel.left() + 14.0;
        canvas.text_at(egui::pos2(col_left + 12.0, panel.top() + 38.0), "时间周期", 10.5, MUTED);
        canvas.text_at(egui::pos2(col_left + 162.0, panel.top() + 38.0), "实时方向判断", 10.5, MUTED);

        for (i, (title, period)) in [
            ("未来 24 小时", "1小时K"),
            ("未来 3–7 天", "4小时K"),
            ("未来 1–4 周", "日K"),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 109.0 + i as f32 * 28.0;
            let row = canvas.rect(146.0, y - 3.5, 680.0, 24.0);
            canvas.recessed(146.0, y - 3.5, 680.0, 24.0, 8.0);
            canvas.text_at(egui::pos2(row.left() + 12.0, row.top() + 4.5), title, 12.0, BUTTON_TEXT);
            let mut right_edge = row.right() - 10.0;
            let (text, color, dot_color, conf_ratio) = if let Some(item) = snapshots[i] {
                let reading = &item.reading;
                let color = match reading.bias {
                    wyckoff::Bias::Up => GAIN,
                    wyckoff::Bias::Down => LOSS,
                    wyckoff::Bias::Neutral => INK,
                };
                let range = if i == 1 && reading.volume_ratio.is_some() && !reading.live {
                    reading
                        .range
                        .map(|(low, high)| {
                            format!(" · {}–{}", chart::price(low), chart::price(high))
                        })
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                let direction = if reading.volume_ratio.is_some() {
                    let tag = if reading.event_tag.is_empty() {
                        String::new()
                    } else {
                        format!(" [{}]", reading.event_tag)
                    };
                    let conf = if reading.confidence >= 52 {
                        format!(" · {}", reading.confidence_label())
                    } else {
                        String::new()
                    };
                    let detail = if range.is_empty() {
                        format!(" · {}", reading.evidence)
                    } else {
                        range
                    };
                    format!("{}{tag}{conf}{detail}", reading.bias.label())
                } else if item.source.is_empty() {
                    "行情暂不可用".into()
                } else {
                    reading.evidence.into()
                };
                if !item.source.is_empty() {
                    let badge = match reading.volume_ratio {
                        Some(r) if r.is_finite() => {
                            format!("{period} · {r:.1}× · {}", item.source)
                        }
                        _ => format!("{period} · {}", item.source),
                    };
                    let bw = canvas.pill_right(
                        egui::pos2(row.right() - 8.0, row.top() + 2.5),
                        &badge,
                        if reading.live { BUTTON_TEXT } else { DIM },
                        if reading.live {
                            with_alpha(ACCENT_VIOLET, 30)
                        } else {
                            SUBCARD
                        },
                        if reading.live {
                            with_alpha(ACCENT_VIOLET, 130)
                        } else {
                            BORDER_SUBTLE
                        },
                    );
                    right_edge = row.right() - 8.0 - bw - 10.0;
                }
                (
                    direction,
                    color,
                    if reading.volume_ratio.is_some() {
                        color
                    } else {
                        MUTED
                    },
                    (reading.confidence as f32 / 100.0).clamp(0.2, 1.0),
                )
            } else {
                (waiting.into(), MUTED, MUTED, 0.2)
            };
            let eq = [
                0.35 * conf_ratio,
                0.65 * conf_ratio,
                0.95 * conf_ratio,
                0.55 * conf_ratio,
                0.78 * conf_ratio,
            ];
            canvas.equalizer_in(
                egui::Rect::from_min_size(
                    egui::pos2(row.left() + 114.0, row.top() + 5.5),
                    Vec2::new(28.0, 12.0),
                ),
                &eq,
                (ACCENT_VIOLET, dot_color),
            );
            canvas.dot_at(egui::pos2(row.left() + 153.0, row.center().y), 2.4, dot_color);
            let dir_x = row.left() + 162.0;
            canvas
                .painter
                .with_clip_rect(egui::Rect::from_min_max(
                    egui::pos2(dir_x, row.top() + 2.0),
                    egui::pos2(right_edge.max(dir_x + 40.0), row.bottom() - 2.0),
                ))
                .text(
                    egui::pos2(dir_x, row.top() + 4.5),
                    egui::Align2::LEFT_TOP,
                    text,
                    egui::FontId::proportional(12.0),
                    color,
                );
        }
        let daily = snapshots[2].map(|item| &item.reading);
        let bearish = daily.is_some_and(|reading| reading.bias == wyckoff::Bias::Down);
        let targets = if bearish {
            daily.and_then(wyckoff::Reading::downside_targets)
        } else {
            daily.and_then(wyckoff::Reading::targets)
        };
        let confirmed = daily.is_some_and(|reading| {
            reading.breakout
                && reading.bias
                    == if bearish {
                        wyckoff::Bias::Down
                    } else {
                        wyckoff::Bias::Up
                    }
        });
        let last_close = daily.and_then(|r| r.last_close);
        let (primary_label, ext_label, primary_text, ext_text) = {
            let verb = if bearish { "下破" } else { "上破" };
            let pair = |levels: &[f64]| match levels {
                [a, b, ..] => format!("{} → {}", chart::price(*a), chart::price(*b)),
                [a] => chart::price(*a),
                [] => String::new(),
            };
            let primary = match &targets {
                Some(levels) => format!(
                    "{} 第一目标 {}",
                    if confirmed {
                        format!("日线已放量{verb}")
                    } else {
                        format!("日线放量{verb}后")
                    },
                    pair(levels)
                ),
                None if bearish => "下破量度目标不可用（箱体过宽或价位过低）".into(),
                None => format!("等待日线放量{verb}箱体边界"),
            };
            let ext = match targets.as_ref().and_then(|l| l.get(2).map(|e| (l[1], *e))) {
                Some((near, far)) => {
                    let passed = last_close.is_some_and(|c| if bearish { c < near } else { c > near });
                    if confirmed && passed {
                        format!("已越过第一目标区，下一观察位 {}", chart::price(far))
                    } else {
                        format!(
                            "{} {} 后看 {}",
                            if bearish { "失守" } else { "站上" },
                            chart::price(near),
                            chart::price(far)
                        )
                    }
                }
                None => "无更远的量度目标（仅作结构参考）".into(),
            };
            if bearish {
                ("中期下跌目标", "中期弱势延伸目标", primary, ext)
            } else {
                ("中期上涨目标", "中期强势延伸目标", primary, ext)
            }
        };
        let tbox = canvas.rect(146.0, 193.0, 680.0, 48.0);
        canvas.recessed(146.0, 193.0, 680.0, 48.0, 9.0);
        for (dy, label, value) in [
            (5.5, primary_label, primary_text),
            (28.5, ext_label, ext_text),
        ] {
            canvas.text_at(egui::pos2(tbox.left() + 12.0, tbox.top() + dy), label, 11.5, DIM);
            canvas.text_at(
                egui::pos2(tbox.left() + 162.0, tbox.top() + dy),
                value,
                11.5,
                if targets.is_some() { INK } else { MUTED },
            );
        }
        canvas.painter.line_segment(
            [
                egui::pos2(tbox.left() + 12.0, tbox.top() + 24.5),
                egui::pos2(tbox.right() - 12.0, tbox.top() + 24.5),
            ],
            Stroke::new(0.8_f32, GRID_LINE),
        );
        let levels = [
            (
                "底部防守",
                snapshots[1].and_then(|s| s.reading.range.map(|(low, _)| low)),
                GAIN,
            ),
            (
                "短线转强",
                snapshots[0].and_then(|s| s.reading.range.map(|(_, high)| high)),
                ACCENT_CYAN,
            ),
            (
                "结构突破",
                snapshots[2].and_then(|s| s.reading.range.map(|(_, high)| high)),
                ACCENT_ROSE,
            ),
        ];
        for (i, (label, level, accent)) in levels.into_iter().enumerate() {
            let bx = 146.0 + i as f32 * 230.0;
            let b = canvas.rect(bx, 249.0, 220.0, 48.0);
            canvas.recessed(bx, 249.0, 220.0, 48.0, 10.0);
            let delta = level.zip(live_price).filter(|(lv, _)| *lv > 0.0).map(|(lv, p)| {
                (p / lv - 1.0) * 100.0
            });
            let triggered = match (i, delta) {
                (0, Some(d)) => d <= 0.0,
                (1 | 2, Some(d)) => d >= 0.0,
                _ => false,
            };
            let dot_c = if triggered {
                if i == 0 { ALERT } else { GAIN }
            } else if level.is_some() {
                accent
            } else {
                MUTED
            };
            canvas.dot_at(egui::pos2(b.left() + 12.0, b.top() + 12.0), 2.2, dot_c);
            canvas.text_at(egui::pos2(b.left() + 21.0, b.top() + 5.0), label, 10.5, DIM);
            if let Some(d) = delta {
                let arrow = if d >= 0.0 { "↗" } else { "↘" };
                let tag = if i == 0 && d <= 0.0 {
                    format!("已失守 {d:+.2}% {arrow}")
                } else if i != 0 && d >= 0.0 {
                    format!("已突破 {d:+.2}% {arrow}")
                } else {
                    format!("{d:+.2}% {arrow}")
                };
                canvas.painter.text(
                    egui::pos2(b.right() - 12.0, b.top() + 5.0),
                    egui::Align2::RIGHT_TOP,
                    tag,
                    egui::FontId::proportional(10.0),
                    if triggered { dot_c } else { DIM },
                );
            }
            canvas.text_at(
                egui::pos2(b.left() + 12.0, b.top() + 21.0),
                level.map_or_else(|| "—".into(), chart::price),
                14.5,
                if level.is_some() { INK } else { MUTED },
            );
            // Subtle bottom accent hairline reflecting proximity to structural level.
            let bar_frac = delta
                .map(|d| (1.0 - (d.abs() as f32 / 15.0)).clamp(0.18, 1.0))
                .unwrap_or(0.15);
            let track = egui::Rect::from_min_max(
                egui::pos2(b.left() + 12.0, b.bottom() - 6.0),
                egui::pos2(b.right() - 12.0, b.bottom() - 3.5),
            );
            canvas
                .painter
                .rect_filled(track, 2.0, Color32::from_rgb(35, 32, 52));
            let fill_rect = egui::Rect::from_min_size(
                track.min,
                Vec2::new(track.width() * bar_frac, track.height()),
            );
            canvas.painter.rect_filled(fill_rect, 2.0, with_alpha(dot_c, 185));
        }
        let structure_note: String = snapshots[2].map_or_else(
            || "等待日线数据".into(),
            |s| {
                if s.reading.structural {
                    format!("日线有效箱体 {} 根（多次测试支撑/压力）", s.reading.range_bars)
                } else {
                    "日线未形成有效箱体 · 信号已降权".into()
                }
            },
        );
        let invalidation_note = snapshots[2]
            .and_then(|s| s.reading.invalidation)
            .or_else(|| snapshots[1].and_then(|s| s.reading.invalidation))
            .map(|lv| format!(" · 结构失效参考 {}", chart::price(lv)))
            .unwrap_or_default();
        canvas.text_at(
            egui::pos2(panel.left() + 16.0, panel.top() + 253.0),
            format!("{structure_note}{invalidation_note}"),
            10.0,
            MUTED,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn resonance_panel_body(
        &self,
        ui: &mut egui::Ui,
        canvas: &Board,
        panel: egui::Rect,
        verdict_x: f32,
        verdict_y: f32,
        snapshots: &[Option<&WyckoffSnapshot>; 3],
        waiting: &'static str,
        live_price: Option<f64>,
    ) {
        let idx = self.resonance_period_idx.min(2);
        let active = snapshots[idx];
        let report = active.and_then(|s| s.resonance.as_ref());

        let dim_color = |dim: &resonance::Dimension| -> Color32 {
            if dim.caution {
                ACCENT_AMBER
            } else {
                match dim.bias {
                    wyckoff::Bias::Up => GAIN,
                    wyckoff::Bias::Down => LOSS,
                    wyckoff::Bias::Neutral => MUTED,
                }
            }
        };

        // Top-bar confluence verdict badge positioned in native pixels right after period tabs.
        let (verdict_text, verdict_color) = match report {
            Some(r) => {
                let c = if r.plan.live_break_pending || r.plan.chase_warning || r.macro_conflict {
                    ACCENT_AMBER
                } else {
                    match r.bias {
                        wyckoff::Bias::Up => GAIN,
                        wyckoff::Bias::Down => LOSS,
                        wyckoff::Bias::Neutral => ACCENT_LAVENDER,
                    }
                };
                (r.verdict_badge.as_str(), c)
            }
            None => ("等待共振数据", MUTED),
        };
        if verdict_x + 120.0 < panel.right() - 110.0 {
            canvas.pill_at(
                egui::pos2(verdict_x, verdict_y),
                verdict_text,
                verdict_color,
                with_alpha(verdict_color, 26),
                with_alpha(verdict_color, 130),
            );
        }

        // Logic chain strip laid out in crisp native pixels from panel left.
        let mut sx = panel.left() + 16.0;
        let sy = panel.top() + 41.0;
        for (i, pillar) in resonance::PILLARS.iter().enumerate() {
            let c = report.map_or(MUTED, |r| dim_color(&r.dimensions[i]));
            canvas.dot_at(egui::pos2(sx + 4.0, sy + 6.5), 2.4, c);
            canvas.text_at(
                egui::pos2(sx + 13.0, sy),
                pillar.short,
                10.5,
                if report.is_some() { DIM } else { MUTED },
            );
            sx += 44.0;
            if i < 3 {
                canvas.text_at(egui::pos2(sx, sy - 0.5), "→", 10.5, MUTED);
                sx += 20.0;
            }
        }

        let right_meta = match (active, report) {
            (Some(snap), Some(r)) => {
                let src = if snap.source.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", snap.source)
                };
                format!(
                    "{}/{} 项一致 · 信号{} · {}{src}",
                    r.aligned,
                    r.total,
                    r.strength.label(),
                    beijing(snap.updated_stamp, "%H:%M:%S"),
                )
            }
            (Some(snap), None) => format!("更新 {} · 至少需 24 根 K 线", beijing(snap.updated_stamp, "%H:%M:%S")),
            (None, _) => waiting.into(),
        };
        canvas.painter.text(
            egui::pos2(panel.right() - 16.0, sy),
            egui::Align2::RIGHT_TOP,
            right_meta,
            egui::FontId::proportional(10.0),
            MUTED,
        );

        // 2x2 grid of the 4 analysis pillars (native inner padding, responsive outer width).
        for (i, pillar) in resonance::PILLARS.iter().enumerate() {
            let cx = 146.0 + (i % 2) as f32 * 346.0;
            let cy = 114.0 + (i / 2) as f32 * 80.0;
            canvas.recessed(cx, cy, 334.0, 70.0, 10.0);
            let card_rect = canvas.rect(cx, cy, 334.0, 70.0);
            let dim = report.map(|r| &r.dimensions[i]);
            let accent = dim.map_or(MUTED, dim_color);

            canvas.painter.rect_filled(
                egui::Rect::from_min_size(
                    egui::pos2(card_rect.left() + 4.0, card_rect.top() + 11.0),
                    Vec2::new(2.6, 48.0),
                ),
                2.0,
                with_alpha(accent, 210),
            );
            canvas.text_at(
                egui::pos2(card_rect.left() + 14.0, card_rect.top() + 9.5),
                pillar.code,
                10.5,
                ACCENT_LAVENDER,
            );
            canvas.text_at(
                egui::pos2(card_rect.left() + 34.0, card_rect.top() + 9.0),
                pillar.name,
                11.5,
                INK,
            );

            let tag_str = dim.map_or("待数据", |d| d.tag.as_str());
            let tag_galley = canvas.painter.layout_no_wrap(
                tag_str.to_owned(),
                egui::FontId::proportional(9.8),
                accent,
            );
            let tag_pad = Vec2::new(7.0, 2.5);
            let tag_size = tag_galley.size() + tag_pad * 2.0;
            let tag_pos = egui::pos2(card_rect.right() - tag_size.x - 10.0, card_rect.top() + 7.5);
            canvas.painter.rect(
                egui::Rect::from_min_size(tag_pos, tag_size),
                99.0,
                with_alpha(accent, 26),
                Stroke::new(1.0_f32, with_alpha(accent, 120)),
                egui::StrokeKind::Inside,
            );
            canvas.painter.galley(tag_pos + tag_pad, tag_galley, accent);

            let text_x = card_rect.left() + 14.0;
            let text_max_w = (card_rect.right() - text_x - 12.0).max(160.0);
            canvas.detail_at(
                egui::pos2(text_x, card_rect.top() + 30.0),
                dim.map_or(waiting, |d| d.summary.as_str()),
                if dim.is_some() { BUTTON_TEXT } else { MUTED },
                text_max_w,
            );
            canvas.detail_at(
                egui::pos2(text_x, card_rect.top() + 49.0),
                dim.map_or(pillar.role, |d| d.detail.as_str()),
                MUTED,
                text_max_w,
            );

            // Lazy hover UI: zero string formatting unless the pointer actually hovers this card.
            let resp = ui.interact(
                card_rect,
                ui.id().with(("resonance dim", idx, i)),
                egui::Sense::hover(),
            );
            if let Some(d) = dim {
                resp.on_hover_ui(|ui| {
                    let state = if i == 3 {
                        if d.caution { "先别急着动手" } else if d.bias == wyckoff::Bias::Neutral { "继续观望" } else { "时机成熟" }
                    } else if d.caution {
                        "注意风险"
                    } else {
                        d.bias.label()
                    };
                    ui.label(
                        RichText::new(format!("{} {}（{}）", pillar.code, pillar.name, state))
                            .strong()
                            .color(accent),
                    );
                    ui.label(&d.summary);
                    ui.label(RichText::new(&d.detail).small().color(DIM));
                    ui.label(RichText::new(format!("说明：{}", pillar.role)).small().color(MUTED));
                });
            }
        }

        // Dual-scenario execution panel with fixed native label column.
        canvas.recessed(146.0, 274.0, 680.0, 60.0, 10.0);
        let plan_rect = canvas.rect(146.0, 274.0, 680.0, 60.0);
        let text_start_x = plan_rect.left() + 132.0;
        let scenario_text_w = (plan_rect.right() - text_start_x - 12.0).max(200.0);
        let (a_label, a_text, a_color, b_label, b_text, b_color) = match report {
            Some(r) => {
                let ac = match r.bias {
                    wyckoff::Bias::Up => GAIN,
                    wyckoff::Bias::Down => LOSS,
                    wyckoff::Bias::Neutral => ACCENT_LAVENDER,
                };
                let bc = if r.plan.chase_warning || r.plan.live_break_pending || r.plan.resweep_warning {
                    ACCENT_AMBER
                } else {
                    DIM
                };
                (
                    r.plan.scenario_a_label.as_str(),
                    r.plan.scenario_a_text.as_str(),
                    ac,
                    r.plan.scenario_b_label.as_str(),
                    r.plan.scenario_b_text.as_str(),
                    bc,
                )
            }
            None => (
                "顺势怎么做",
                waiting,
                MUTED,
                "走反怎么办",
                "需要至少 24 根有效 K 线才能给出操作建议",
                MUTED,
            ),
        };
        canvas.dot_at(egui::pos2(plan_rect.left() + 12.0, plan_rect.top() + 15.0), 2.2, a_color);
        canvas.text_at(egui::pos2(plan_rect.left() + 21.0, plan_rect.top() + 8.5), a_label, 11.0, a_color);
        canvas.detail_at(
            egui::pos2(text_start_x, plan_rect.top() + 8.5),
            a_text,
            if report.is_some() { INK } else { MUTED },
            scenario_text_w,
        );
        canvas.painter.line_segment(
            [
                egui::pos2(plan_rect.left() + 12.0, plan_rect.top() + 30.0),
                egui::pos2(plan_rect.right() - 12.0, plan_rect.top() + 30.0),
            ],
            Stroke::new(0.8_f32, GRID_LINE),
        );
        canvas.dot_at(egui::pos2(plan_rect.left() + 12.0, plan_rect.top() + 45.0), 2.2, b_color);
        canvas.text_at(egui::pos2(plan_rect.left() + 21.0, plan_rect.top() + 38.5), b_label, 11.0, b_color);
        canvas.detail_at(
            egui::pos2(text_start_x, plan_rect.top() + 38.5),
            b_text,
            if report.is_some() { DIM } else { MUTED },
            scenario_text_w,
        );

        let plan_resp = ui.interact(
            plan_rect,
            ui.id().with(("resonance plan", idx)),
            egui::Sense::hover(),
        );
        if let Some(r) = report {
            plan_resp.on_hover_ui(|ui| {
                ui.label(RichText::new(format!("逻辑链：{}", r.chain_note)).small().color(ACCENT_LAVENDER));
                ui.label(format!("{}：{}", r.plan.scenario_a_label, r.plan.scenario_a_text));
                ui.label(format!("{}：{}", r.plan.scenario_b_label, r.plan.scenario_b_text));
            });
        }

        // Bottom 3 key structural & risk reference cards with native-pixel inner alignment.
        let key_levels = [
            ("下方支撑", report.and_then(|r| r.plan.support), GAIN),
            ("止损 / 认错位", report.and_then(|r| r.plan.invalidation), ALERT),
            ("上方阻力", report.and_then(|r| r.plan.resistance), ACCENT_CYAN),
        ];
        for (i, (label, level, accent)) in key_levels.into_iter().enumerate() {
            let bx = 146.0 + i as f32 * 230.0;
            let b = canvas.rect(bx, 344.0, 220.0, 42.0);
            canvas.recessed(bx, 344.0, 220.0, 42.0, 10.0);
            let dot_c = if level.is_some() { accent } else { MUTED };
            canvas.dot_at(egui::pos2(b.left() + 12.0, b.top() + 12.5), 2.1, dot_c);
            canvas.text_at(egui::pos2(b.left() + 21.0, b.top() + 6.0), label, 10.0, DIM);
            if let Some(d) = level.zip(live_price).filter(|(lv, _)| *lv > 0.0).map(|(lv, p)| (p / lv - 1.0) * 100.0) {
                let arrow = if d >= 0.0 { "↗" } else { "↘" };
                canvas.painter.text(
                    egui::pos2(b.right() - 12.0, b.top() + 6.0),
                    egui::Align2::RIGHT_TOP,
                    format!("{d:+.2}% {arrow}"),
                    egui::FontId::proportional(9.8),
                    DIM,
                );
            }
            canvas.text_at(
                egui::pos2(b.left() + 12.0, b.top() + 22.0),
                level.map_or_else(|| "—".into(), chart::price),
                13.0,
                if level.is_some() { INK } else { MUTED },
            );
            if let Some(r) = report {
                if i == 1 {
                    if let Some(rr) = r.plan.rr_ratio {
                        canvas.painter.text(
                            egui::pos2(b.right() - 12.0, b.top() + 24.0),
                            egui::Align2::RIGHT_TOP,
                            format!("盈亏比 {rr:.1}:1"),
                            egui::FontId::proportional(9.8),
                            if rr >= 1.5 { GAIN } else { ACCENT_AMBER },
                        );
                    }
                } else if i == 0 {
                    if let Some(pos) = r.plan.range_position {
                        let pct = pos * 100.0;
                        let zone = if pct <= 28.0 {
                            "偏低"
                        } else if pct >= 72.0 {
                            "偏高"
                        } else {
                            "中位"
                        };
                        canvas.painter.text(
                            egui::pos2(b.right() - 12.0, b.top() + 24.0),
                            egui::Align2::RIGHT_TOP,
                            format!("{zone} {pct:.0}%"),
                            egui::FontId::proportional(9.8),
                            MUTED,
                        );
                    }
                }
            }
        }

        // Bottom strip: Derivatives (Funding/OI) + Macro Log-Rail Confluence + 5%/30% Position Sizing
        canvas.recessed(146.0, 392.0, 680.0, 32.0, 10.0);
        let strip_rect = canvas.rect(146.0, 392.0, 680.0, 32.0);
        let mut lx = strip_rect.left() + 10.0;
        let ly = strip_rect.top() + 7.5;
        if let Some(r) = report {
            if let Some((ref tag, bias, caution)) = r.derivatives_tag {
                let dc = if caution {
                    ACCENT_AMBER
                } else {
                    match bias {
                        wyckoff::Bias::Up => GAIN,
                        wyckoff::Bias::Down => LOSS,
                        wyckoff::Bias::Neutral => ACCENT_CYAN,
                    }
                };
                let pw = canvas.pill_at(
                    egui::pos2(lx, ly - 1.0),
                    tag,
                    dc,
                    with_alpha(dc, 24),
                    with_alpha(dc, 120),
                );
                lx += pw + 8.0;
            } else {
                canvas.text_at(egui::pos2(lx, ly + 1.0), "永续费率读取中…", 9.8, MUTED);
                lx += 88.0;
            }
            if let Some(ref conf) = r.macro_confluence {
                let max_conf_w = (strip_rect.right() - lx - 245.0).max(80.0);
                canvas.detail_at(egui::pos2(lx, ly + 1.0), conf, ACCENT_AMBER, max_conf_w);
            } else if let Some(ref detail) = r.derivatives_detail {
                let max_d_w = (strip_rect.right() - lx - 245.0).max(80.0);
                canvas.detail_at(egui::pos2(lx, ly + 1.0), detail, DIM, max_d_w);
            }
            let sizing_text = if let Some(usd) = self.portfolio_usd() {
                let probe = usd * (r.plan.sizing.probe_pct / 100.0);
                let cap = usd * (r.plan.sizing.max_pct / 100.0);
                format!(
                    "仓控: 首仓{:.0}%≈${probe:.0} · 补+{:.0}% · 上限{:.0}%≈${cap:.0}",
                    r.plan.sizing.probe_pct, r.plan.sizing.add_pct, r.plan.sizing.max_pct,
                )
            } else {
                format!(
                    "仓控: 首仓{:.0}%试探 · 补仓+{:.0}% · 总仓≤{:.0}%",
                    r.plan.sizing.probe_pct, r.plan.sizing.add_pct, r.plan.sizing.max_pct,
                )
            };
            canvas.painter.text(
                egui::pos2(strip_rect.right() - 12.0, strip_rect.center().y),
                egui::Align2::RIGHT_CENTER,
                sizing_text,
                egui::FontId::proportional(9.8),
                ACCENT_LAVENDER,
            );
        } else {
            canvas.text_at(
                egui::pos2(lx, ly + 1.0),
                "等待永续资金费率、大周期对数通道共振与 5%/30% 分批仓控数据…",
                9.8,
                MUTED,
            );
        }
        let strip_resp = ui.interact(
            strip_rect,
            ui.id().with(("resonance deriv sizing", idx)),
            egui::Sense::hover(),
        );
        if let Some(r) = report {
            strip_resp.on_hover_ui(|ui| {
                ui.label(RichText::new("实战情绪与分批仓控（meeting_01 体系）").strong().color(ACCENT_LAVENDER));
                if let Some(ref detail) = r.derivatives_detail {
                    ui.label(detail);
                }
                if let Some(ref conf) = r.macro_confluence {
                    ui.label(RichText::new(format!("大周期对数共振：{conf}")).color(ACCENT_AMBER));
                }
                if let Some(add_px) = r.plan.sizing.add_trigger {
                    ui.label(format!(
                        "仓位纪律：首仓 5% 试仓，若出现二次扫损至 {} 附近再补 5%，总仓严控 ≤30%（解锁总资产可自动换算 USDT 金额）",
                        chart::price(add_px)
                    ));
                } else {
                    ui.label("仓位纪律：首仓 5% 试仓，次级结构位补 5%，总仓严控 ≤30%");
                }
            });
        }
    }

    fn dashboard(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let window = ui.max_rect();
        self.titlebar(ui, ctx, window);
        let base_content = DASHBOARD_SIZE[0] - DASHBOARD_GUTTER;
        let content_scale_x = ((window.width() - DASHBOARD_GUTTER) / base_content).max(1.0);
        let layout_width = DASHBOARD_GUTTER + base_content * content_scale_x;
        let origin = window.min
            + Vec2::new(
                ((window.width() - layout_width) / 2.0).max(0.0),
                TITLE_HEIGHT,
            );
        let canvas = Board {
            painter: ui.painter().clone(),
            origin,
            content_scale_x,
        };
        let sidebar_height = (window.bottom() - origin.y - 20.0).max(205.0);
        canvas.panel_styled(10.0, 10.0, 110.0, sidebar_height, BORDER_SUBTLE, Some(ACCENT_VIOLET));
        canvas.text(22.0, 24.0, "虚拟", 16.5, ACCENT_LAVENDER);
        canvas.text(56.0, 24.0, "日记", 16.5, INK);
        canvas.text(22.0, 45.0, "SPOT LEDGER", 8.5, MUTED);
        canvas.line(&[(20.0, 61.0), (110.0, 61.0)], GRID_LINE, 1.0);
        for (index, (tab, label)) in [
            (DashboardTab::Holdings, "持仓"),
            (DashboardTab::Chart, "K 线行情"),
            (DashboardTab::Rebuy, "回买测算"),
        ]
        .into_iter()
        .enumerate()
        {
            let active = self.dashboard_tab == tab;
            let y = 71.0 + index as f32 * (ROW_HEIGHT + 8.0);
            if ui
                .put(canvas.rect(18.0, y, 94.0, ROW_HEIGHT), seg_button(label, active))
                .clicked()
            {
                self.dashboard_tab = tab;
            }
            if active {
                let bar = egui::Rect::from_min_size(
                    canvas.pos(19.5, y + 7.5),
                    Vec2::new(2.8, ROW_HEIGHT - 15.0),
                );
                canvas.painter.rect_filled(bar, 2.0, ACCENT_LAVENDER);
            }
        }
        canvas.line(
            &[
                (20.0, sidebar_height - ROW_HEIGHT - 12.0),
                (110.0, sidebar_height - ROW_HEIGHT - 12.0),
            ],
            GRID_LINE,
            1.0,
        );
        if ui
            .put(
                canvas.rect(18.0, sidebar_height - ROW_HEIGHT, 94.0, ROW_HEIGHT),
                action("设置"),
            )
            .clicked()
            || ctx.input(|input| input.key_pressed(egui::Key::F2))
        {
            self.open_editor();
        }
        self.account_toolbar(ui, &canvas, ctx);
        let area = canvas.rect(
            DASHBOARD_GUTTER,
            DASHBOARD_BODY_TOP,
            base_content,
            (window.bottom() - origin.y - DASHBOARD_BODY_TOP - 6.0).max(0.0),
        );
        let extra_h = if self.home_analysis_mode == HomeAnalysisMode::Resonance {
            108.0
        } else {
            0.0
        };
        let sections_y = 207.0 + extra_h;
        let chart_start = sections_y + 312.0 - DASHBOARD_BODY_TOP;
        let chart_height = (area.height() - chart_start - 10.0).max(291.0);
        let (holding_page, pages) = self.page_assets();
        ui.scope_builder(egui::UiBuilder::new().max_rect(area), |ui| {
            egui::ScrollArea::vertical()
                .id_salt("dashboard content")
                .max_height(area.height())
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let content_height = match self.dashboard_tab {
                        DashboardTab::Chart => chart_start + chart_height + 10.0,
                        DashboardTab::Holdings => {
                            sections_y - DASHBOARD_BODY_TOP
                                + holding_cards_bottom(holding_page.len())
                                + if pages > 1 { 40.0 } else { SECTION_GAP }
                        }
                        DashboardTab::Rebuy => DASHBOARD_BODY_HEIGHT + extra_h,
                    };
                    let (content, _) = ui.allocate_exact_size(
                        Vec2::new(710.0 * content_scale_x, content_height),
                        egui::Sense::hover(),
                    );
                    let canvas = Board {
                        painter: ui.painter().clone(),
                        origin: content.min - Vec2::new(DASHBOARD_GUTTER, DASHBOARD_BODY_TOP),
                        content_scale_x,
                    };
                    self.wyckoff_panel(ui, &canvas);
                    self.dashboard_sections(
                        ui,
                        &Board {
                            painter: canvas.painter.clone(),
                            origin: canvas.pos(0.0, sections_y),
                            content_scale_x,
                        },
                        chart_height,
                        &holding_page,
                        pages,
                    );
                    if self.dashboard_tab == DashboardTab::Holdings {
                        if let Some(asset) = self
                            .holding_asset
                            .clone()
                            .filter(|asset| holding_page.contains(asset))
                        {
                            ui.advance_cursor_after_rect(content);
                            self.holding_details(ui, &asset);
                        }
                    }
                });
        });
    }

    fn dashboard_sections(
        &mut self,
        ui: &mut egui::Ui,
        canvas: &Board,
        chart_height: f32,
        assets: &[String],
        pages: usize,
    ) {
        self.overview(ui, canvas);
        canvas.dot(
            140.0,
            252.0,
            2.3,
            if self.actual.is_empty() { MUTED } else { ACCENT_CYAN },
        );
        canvas.detail(149.0, 245.5, &self.status, MUTED);
        // Segmented Plum-Obsidian Bento tab track.
        canvas.recessed(132.0, 264.0, 708.0, 38.0, 12.0);
        for (index, tab) in DashboardTab::ALL.into_iter().enumerate() {
            let x = 136.0 + index as f32 * 234.0;
            let selected = self.dashboard_tab == tab;
            if ui
                .put(
                    canvas.rect(x, 268.0, 232.0, 30.0),
                    seg_button(tab.label(), selected),
                )
                .clicked()
            {
                self.dashboard_tab = tab;
            }
        }
        match self.dashboard_tab {
            DashboardTab::Holdings => self.holdings(ui, canvas, assets, pages),
            DashboardTab::Rebuy => {
                canvas.panel_styled(132.0, 312.0, 708.0, 114.0, BORDER_SUBTLE, Some(ACCENT_VIOLET));
                self.rebuy_summary(ui, canvas);
            }
            DashboardTab::Chart => {
                self.chart_panel(ui, canvas.rect(132.0, 312.0, 708.0, chart_height))
            }
        }
    }

    fn holdings(&mut self, ui: &mut egui::Ui, canvas: &Board, assets: &[String], pages: usize) {
        if assets.is_empty() {
            canvas.panel_styled(132.0, HOLDING_TOP, 708.0, 94.0, BORDER_SUBTLE, Some(ACCENT_VIOLET));
            canvas.text(152.0, HOLDING_TOP + 20.0, "当前账户暂无持仓", 18.0, INK);
            canvas.text(
                152.0,
                HOLDING_TOP + 48.0,
                "打开设置添加币种，或切换到其他账户。",
                12.5,
                DIM,
            );
        }
        let pointer = ui.input(|i| i.pointer.hover_pos());
        for (index, asset) in assets.iter().enumerate() {
            let x = 132.0 + (index % 3) as f32 * 238.0;
            let y = HOLDING_TOP + (index / 3) as f32 * (HOLDING_CARD_HEIGHT + SECTION_GAP);
            let card_rect = canvas.rect(x, y, 232.0, HOLDING_CARD_HEIGHT);
            let hovered = pointer.is_some_and(|p| card_rect.contains(p));
            self.card(canvas, asset, x, y, hovered);
            if ui
                .interact(
                    canvas.rect(x, y + 39.0, 232.0, HOLDING_CARD_HEIGHT - 39.0),
                    ui.id().with(("holding chart", asset)),
                    egui::Sense::click(),
                )
                .on_hover_text("查看 K 线、威科夫与多维度共振验证")
                .clicked()
            {
                self.chart_input.clone_from(asset);
                self.select_chart_asset(asset);
                self.dashboard_tab = DashboardTab::Chart;
            }
            let expanded = self.holding_asset.as_ref() == Some(asset);
            if ui
                .put(
                    canvas.rect(x + 176.0, y + 12.0, 46.0, 21.0),
                    pill_action(if expanded { "收起" } else { "持仓" }, expanded),
                )
                .on_hover_text(if expanded {
                    "收起此币种的持仓明细"
                } else {
                    "展开此币种的持仓明细"
                })
                .clicked()
            {
                if expanded {
                    self.collapse_holding();
                } else {
                    self.holding_asset = Some(asset.clone());
                    self.holding_notice.clear();
                    self.scroll_to_holding = true;
                }
            }
        }
        if pages > 1 {
            let y = holding_cards_bottom(assets.len()) + SECTION_GAP;
            if ui
                .put(canvas.rect(715.0, y, 32.0, 23.0), action("◀"))
                .clicked()
            {
                self.page = (self.page + pages - 1) % pages;
                self.collapse_holding();
            }
            canvas.painter.text(
                canvas.pos(776.0, y + 12.0),
                egui::Align2::CENTER_CENTER,
                format!("{} / {pages}", self.page + 1),
                egui::FontId::proportional(13.0),
                INK,
            );
            if ui
                .put(canvas.rect(808.0, y, 32.0, 23.0), action("▶"))
                .clicked()
            {
                self.page = (self.page + 1) % pages;
                self.collapse_holding();
            }
        }
    }

    fn collapse_holding(&mut self) {
        self.holding_asset = None;
        self.holding_notice.clear();
        self.scroll_to_holding = false;
    }

    fn holding_details(&mut self, ui: &mut egui::Ui, asset: &str) {
        let mut open = false;
        let mut collapse = false;
        Frame::new()
            .fill(CARD)
            .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
            .corner_radius(20)
            .inner_margin(16)
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    let heading = ui.label(
                        RichText::new(format!("{asset}/{} 持仓与成交", currency(asset)))
                            .size(15.0)
                            .strong()
                            .color(INK),
                    );
                    if self.purchase.is_none() && std::mem::take(&mut self.scroll_to_holding) {
                        heading.scroll_to_me(Some(egui::Align::TOP));
                    }
                    ui.label(RichText::new(account_label(&self.view)).color(DIM));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        collapse = ui.add(action("收起")).clicked();
                        open = ui.add(action("查看全部成交")).clicked();
                    });
                });
                ui.separator();
                ui.add_space(SECTION_GAP / 2.0);
                ui.strong(purchase::holding_line_pos(asset, &self.record(asset)));
                if !self.holding_notice.is_empty() {
                    ui.label(RichText::new(&self.holding_notice).color(DIM));
                }
                let account = (!self.view.is_empty()).then_some(self.view.as_str());
                purchase::holding_trades(ui, asset, &self.config[asset], account);
            });
        if collapse {
            self.collapse_holding();
            ui.ctx().request_repaint();
        } else if open {
            self.open_purchase_for(true, asset.to_owned());
        }
    }

    fn rebuy_quote(&self, asset: &str) -> Option<(&Quote, &str)> {
        let source = self.actual.as_str();
        if source.is_empty() {
            return None;
        }
        // Use monotonic local elapsed time so host wall-clock skew never drops live quotes.
        self.quotes
            .get(asset)
            .filter(|quote| quote.received.elapsed() <= Duration::from_secs(12))
            .map(|quote| (quote, source))
    }

    fn rebuy_summary(&mut self, ui: &mut egui::Ui, canvas: &Board) {
        canvas.text(148.0, 323.0, "卖出回买", 14.0, ACCENT_LAVENDER);
        canvas.text(207.0, 323.0, "测算", 14.0, INK);
        let plan = &self.config["_rebuy"];
        if let (Some(asset), Some(estimate)) = (plan["asset"].as_str(), rebuy::Estimate::new(plan))
        {
            let unit = currency(asset);
            let kind = if plan["reference_source"].is_string() {
                "模拟回买"
            } else {
                "实盘回买"
            };
            let accent = coin_accent(asset);
            canvas.coin_sized(asset, 250.0, 331.5, 7.6);
            canvas.pill_tinted(
                264.0,
                322.0,
                &format!("{asset} · {kind}"),
                INK,
                with_alpha(accent, 26),
                with_alpha(accent, 130),
            );
            // 3 Bento sub-tiles: Break-even, Target, and Live Estimate.
            canvas.recessed(148.0, 354.0, 152.0, 58.0, 10.0);
            canvas.text(158.0, 361.0, "保本回买价", 10.0, MUTED);
            canvas.text(
                158.0,
                378.0,
                format!("{} {unit}", chart::price(estimate.break_even())),
                14.0,
                INK,
            );

            canvas.recessed(310.0, 354.0, 152.0, 58.0, 10.0);
            canvas.text(320.0, 361.0, "目标回买价", 10.0, MUTED);
            let target_val = if estimate.target > 0.0 {
                format!("{} {unit}", chart::price(estimate.target_price()))
            } else {
                "未设置".into()
            };
            canvas.text(
                320.0,
                378.0,
                target_val,
                14.0,
                if estimate.target > 0.0 { ACCENT_LAVENDER } else { MUTED },
            );

            canvas.recessed(472.0, 354.0, 352.0, 58.0, 10.0);
            canvas.text(482.0, 361.0, "实时回买盈亏测算", 10.0, MUTED);
            let live_quote = self.rebuy_quote(asset);
            let (line, color) = if plan["fixed_budget"].as_bool() == Some(true) {
                if let Some(result) =
                    estimate.fixed_budget(plan, live_quote.map(|(quote, _)| quote.price))
                {
                    let price = chart::price(result.price);
                    (
                        format!(
                            "{price} 回买 · 币差 {:+.6} · 净差 {:+.2} U · 回原价 {:+.2} U",
                            result.extra_coins, result.net_at_buy, result.net_at_sell
                        ),
                        if result.net_at_buy >= 0.0 { GAIN } else { LOSS },
                    )
                } else {
                    ("固定金额回买 · 等待实时行情".into(), DIM)
                }
            } else if let Some((quote, source)) = live_quote {
                let surplus = estimate.surplus(quote.price);
                let state = if surplus < 0.0 {
                    "未到保本价"
                } else if estimate.target > 0.0 && surplus < estimate.target {
                    "未到目标"
                } else if estimate.target > 0.0 {
                    "已达目标"
                } else {
                    "已到保本价"
                };
                (
                    format!("{source} 现价 {surplus:+.2} {unit} · {state}"),
                    if surplus >= 0.0 { GAIN } else { LOSS },
                )
            } else {
                (
                    format!("回买 {:.6} {asset} · 等待实时行情", estimate.quantity),
                    DIM,
                )
            };
            canvas.detail_max(482.0, 379.0, line, color, 332.0);
        } else {
            canvas.recessed(148.0, 354.0, 676.0, 58.0, 10.0);
            canvas.text(
                162.0,
                374.0,
                "尚未配置卖出回买计划，点击右上角「配置回买」开始测算。",
                12.0,
                DIM,
            );
        }
        if ui
            .put(canvas.rect(722.0, 321.0, 102.0, 25.0), primary_action("配置回买"))
            .clicked()
        {
            self.open_editor();
            if let Some(draft) = self.editor.as_mut() {
                draft.rebuy_tab = true;
            }
        }
    }

    fn strip(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let (assets, pages) = self.page_assets();
        let monitor = ctx
            .input(|input| input.viewport().monitor_size)
            .unwrap_or(Vec2::new(1280.0, 800.0));
        let size = self.mini_layout(&assets, pages, monitor.x);
        let bounds = ui.max_rect();
        let bar_rect = egui::Rect::from_min_max(
            bounds.min + Vec2::new(1.0, 1.0),
            egui::pos2(
                bounds.min.x + size.width.min(bounds.width()) - 1.0,
                bounds.min.y + TITLE_HEIGHT - 1.0,
            ),
        );
        let controls_right = bar_rect.right() - 3.0;
        let controls_left = controls_right - 3.0 * WINDOW_BUTTON_WIDTH;
        let pager_left = controls_left - size.pager_width;
        let canvas = Board {
            painter: ui.painter().clone(),
            origin: bar_rect.min,
            content_scale_x: 1.0,
        };
        let drag_rect = egui::Rect::from_min_max(
            bar_rect.min,
            egui::pos2(pager_left.max(bar_rect.left() + 1.0), bar_rect.bottom()),
        );
        let drag_response = ui.interact(
            drag_rect,
            ui.id().with("compact drag"),
            egui::Sense::click_and_drag(),
        );
        if drag_response.double_clicked() {
            self.restore(ctx);
            return;
        }
        if drag_response.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        // Unified frosted-glass top toolbar capsule matching main titlebar() height (TITLE_HEIGHT).
        ui.painter().rect_stroke(
            bar_rect,
            14.0,
            Stroke::new(1.0_f32, Color32::from_black_alpha(48)),
            egui::StrokeKind::Outside,
        );
        ui.painter().rect(
            bar_rect,
            14.0,
            CARD,
            Stroke::new(1.0_f32, BORDER_SUBTLE),
            egui::StrokeKind::Inside,
        );
        ui.painter().line_segment(
            [
                egui::pos2(bar_rect.left() + 16.0, bar_rect.top() + 1.0),
                egui::pos2(bar_rect.right() - 16.0, bar_rect.top() + 1.0),
            ],
            Stroke::new(1.0_f32, SPECULAR),
        );
        let cy = bar_rect.height() * 0.5;
        let live_color = if !self.actual.is_empty() {
            if self.actual == self.preferred {
                ACCENT_CYAN
            } else {
                ACCENT_AMBER
            }
        } else {
            MUTED
        };
        let dot_pos = canvas.pos(12.0, cy);
        ui.painter()
            .circle_filled(dot_pos, 4.8, with_alpha(live_color, 36));
        ui.painter().circle_filled(dot_pos, 2.5, live_color);

        let stamp = self.quotes.values().map(|q| q.stamp).max();
        let status_tip = stamp
            .map(|s| format!("更新 {}", beijing(s, "%H:%M:%S")))
            .unwrap_or_else(|| "连接中…".into());

        if assets.is_empty() {
            ui.painter().text(
                canvas.pos(24.0, cy),
                egui::Align2::LEFT_CENTER,
                format!("{NAME} · 暂无行情 ({status_tip})"),
                egui::FontId::proportional(11.0),
                DIM,
            );
        } else {
            let content_left = 22.0;
            let content_width = (pager_left - bar_rect.left() - content_left - 4.0).max(1.0);
            let tile_w = content_width / assets.len() as f32;
            for (index, asset) in assets.iter().enumerate() {
                let x = content_left + index as f32 * tile_w;
                if index > 0 {
                    ui.painter().vline(
                        bar_rect.left() + x,
                        (bar_rect.top() + 7.0)..=(bar_rect.bottom() - 7.0),
                        Stroke::new(1.0_f32, BORDER_SUBTLE),
                    );
                }
                let tile_rect = egui::Rect::from_min_size(
                    canvas.pos(x + 2.0, 2.0),
                    Vec2::new((tile_w - 4.0).max(1.0), bar_rect.height() - 4.0),
                );
                let quote = self.quotes.get(asset);
                let price = quote.map(|q| q.price);
                let row = self.record(asset);
                let clipped = ui.painter().with_clip_rect(tile_rect);

                // Crisp mini coin logo scaled to fit inside the 34px toolbar.
                let icon_center = canvas.pos(x + 13.0, cy);
                icons::paint(&clipped, icon_center, 7.6, asset, WELL, SUBCARD, INK);

                // Inline ticker + live price + compact delta/PnL badge.
                let mut cursor_x = x + 24.0;
                let sym_galley = clipped.layout_no_wrap(
                    asset.clone(),
                    egui::FontId::proportional(10.0),
                    DIM,
                );
                clipped.galley(
                    canvas.pos(cursor_x, cy - sym_galley.size().y * 0.5),
                    sym_galley.clone(),
                    DIM,
                );
                cursor_x += sym_galley.size().x + 4.5;

                let price_galley = clipped.layout_no_wrap(
                    price_text(asset, price),
                    egui::FontId::proportional(11.5),
                    INK,
                );
                clipped.galley(
                    canvas.pos(cursor_x, cy - price_galley.size().y * 0.5),
                    price_galley.clone(),
                    INK,
                );
                cursor_x += price_galley.size().x + 4.5;

                let metric = if let Some((pnl, _)) = row.pnl(price) {
                    let text = if pnl.abs() >= 100.0 {
                        format!("{pnl:+.0}")
                    } else {
                        format!("{pnl:+.1}")
                    };
                    Some((text, money_color(pnl)))
                } else {
                    quote
                        .filter(|q| asset != "USDT" && q.change.is_finite())
                        .map(|q| {
                            (
                                format!("{:+.1}%", q.change),
                                if q.change >= 0.0 { GAIN } else { ALERT },
                            )
                        })
                };
                if let Some((badge_text, badge_color)) = metric {
                    let badge_galley = clipped.layout_no_wrap(
                        badge_text,
                        egui::FontId::proportional(9.5),
                        badge_color,
                    );
                    if cursor_x + badge_galley.size().x <= x + tile_w - 3.0 {
                        clipped.galley(
                            canvas.pos(cursor_x, cy - badge_galley.size().y * 0.5),
                            badge_galley,
                            badge_color,
                        );
                    }
                }

                // Rich hover tooltip for full details without taking vertical space.
                if ui.rect_contains_pointer(tile_rect) {
                    let mut lines = vec![format!(
                        "{asset} / {}  {}",
                        currency(asset),
                        price_text(asset, price)
                    )];
                    if let Some(q) = quote.filter(|q| asset != "USDT" && q.change.is_finite()) {
                        lines.push(format!("24h 涨跌：{:+.2}%", q.change));
                    }
                    if let Some((pnl, pct)) = row.pnl(price) {
                        lines.push(format!("浮盈亏：{pnl:+.2} ({pct:+.2}%)"));
                    } else if let Some((qty, p)) = row.quantity.zip(price) {
                        lines.push(format!("持仓市值：{:.2}", qty * p));
                    }
                    lines.push(status_tip.clone());
                    egui::show_tooltip_at_pointer(
                        ctx,
                        ui.layer_id(),
                        ui.id().with(("mini tip", index)),
                        |ui| {
                            for line in &lines {
                                ui.label(line);
                            }
                        },
                    );
                }
            }
        }

        // Optional compact page switcher when there are more than 6 assets.
        if pages > 1 {
            let pager_rect = egui::Rect::from_min_size(
                egui::pos2(pager_left + 2.0, bar_rect.top() + 5.0),
                Vec2::new(size.pager_width - 4.0, bar_rect.height() - 10.0),
            );
            let pager_btn = ui.interact(
                pager_rect,
                ui.id().with("compact pager"),
                egui::Sense::click(),
            );
            ui.painter().rect(
                pager_rect,
                7.0,
                if pager_btn.hovered() { ELEVATED } else { WELL },
                Stroke::new(1.0_f32, BORDER_SUBTLE),
                egui::StrokeKind::Inside,
            );
            ui.painter().text(
                pager_rect.center(),
                egui::Align2::CENTER_CENTER,
                format!("{}/{}", self.page + 1, pages),
                egui::FontId::proportional(9.5),
                if pager_btn.hovered() { INK } else { DIM },
            );
            if pager_btn.clicked() {
                self.page = (self.page + 1) % pages;
                self.mini_geometry(ctx, false);
            }
        }

        // Hairline divider before the 3 standard top window buttons (最小化 / 放大还原 / 关闭).
        ui.painter().vline(
            controls_left - 1.0,
            (bar_rect.top() + 7.0)..=(bar_rect.bottom() - 7.0),
            Stroke::new(1.0_f32, BORDER_SUBTLE),
        );
        for (index, (glyph, tip)) in [("−", "最小化到程序坞"), ("□", "展开完整界面")]
            .iter()
            .enumerate()
        {
            let rect = egui::Rect::from_min_size(
                egui::pos2(
                    controls_left + WINDOW_BUTTON_WIDTH * index as f32,
                    bar_rect.top(),
                ),
                Vec2::new(WINDOW_BUTTON_WIDTH, bar_rect.height()),
            );
            let control = ui
                .interact(
                    rect,
                    ui.id().with(("compact window button", index)),
                    egui::Sense::click(),
                )
                .on_hover_text(*tip);
            if control.hovered() {
                ui.painter().rect_filled(
                    rect.shrink2(Vec2::new(4.0, 3.0)),
                    8.0,
                    ELEVATED,
                );
            }
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                glyph,
                egui::FontId::proportional(14.5),
                if control.hovered() { INK } else { DIM },
            );
            if control.clicked() {
                match index {
                    0 => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
                    1 => self.restore(ctx),
                    _ => unreachable!(),
                }
            }
        }
        let close = egui::Rect::from_min_max(
            egui::pos2(controls_right - WINDOW_BUTTON_WIDTH, bar_rect.top()),
            egui::pos2(controls_right, bar_rect.bottom()),
        );
        if close_control(ui, close) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.restore(ctx);
        }
    }

    fn popup(
        glass: &Arc<Mutex<glass::Glass>>,
        ctx: &egui::Context,
        name: &str,
        title: &str,
        dismiss: &str,
        primary: &str,
        body: impl FnOnce(&mut egui::Ui) -> bool,
    ) -> PopupAction {
        let id = egui::Id::new(name);
        glass::Glass::backdrop(ctx, id, glass);
        let viewport = ctx.screen_rect();
        let max_width = (viewport.width() - 44.0).clamp(1.0, 680.0);
        let response = egui::Modal::new(id)
            .area(egui::Modal::default_area(id).default_width(max_width + 34.0))
            .frame(popup_frame())
            .backdrop_color(Color32::from_black_alpha(126))
            .show(ctx, |ui| {
                ui.set_max_width(max_width);
                ui.spacing_mut().item_spacing = Vec2::new(12.0, 10.0);
                let chrome_height = DIALOG_HEADER_HEIGHT
                    + ROW_HEIGHT
                    + SECTION_GAP
                    + 4.0 * ui.spacing().item_spacing.y
                    + 52.0;
                let max_body = (viewport.height() - chrome_height).max(1.0);
                let width_of = |label: &str, font: egui::FontId| {
                    ui.fonts(|fonts| fonts.layout_no_wrap(label.into(), font, INK).size().x)
                };
                let button_font = egui::TextStyle::Button.resolve(ui.style());
                let button_width = (width_of(primary, button_font.clone())
                    .max(width_of(dismiss, button_font))
                    + 20.0)
                    .max(74.0);
                let gap = ui.spacing().item_spacing.x;
                let chrome_width = (2.0 * button_width + gap).max(
                    width_of(title, egui::FontId::proportional(DIALOG_TITLE_SIZE))
                        + WINDOW_BUTTON_WIDTH
                        + 12.0,
                );
                let (mut header, _) = ui.allocate_exact_size(
                    Vec2::new(chrome_width, DIALOG_HEADER_HEIGHT),
                    egui::Sense::hover(),
                );
                let enabled = egui::ScrollArea::vertical()
                    .max_height(max_body)
                    .min_scrolled_height(0.0)
                    .show(ui, body)
                    .inner;
                let right = ui.min_rect().right();
                header.max.x = right;
                ui.add_space(4.0);
                let (_, divider) = ui.allocate_space(Vec2::new(header.width(), 1.0));
                ui.painter().hline(
                    divider.x_range(),
                    divider.center().y,
                    Stroke::new(1.0_f32, PANEL_BORDER),
                );
                let (footer, _) = ui.allocate_exact_size(
                    Vec2::new(header.width(), ROW_HEIGHT),
                    egui::Sense::hover(),
                );
                let button_rect = |right| {
                    egui::Rect::from_min_size(
                        egui::pos2(right - button_width, footer.top()),
                        Vec2::new(button_width, footer.height()),
                    )
                };
                let dismissed = ui
                    .put(
                        button_rect(right - button_width - gap),
                        action(dismiss).stroke(Stroke::new(1.0_f32, PANEL_BORDER)),
                    )
                    .clicked();
                let applied = ui
                    .add_enabled_ui(enabled, |ui| {
                        ui.put(button_rect(right), primary_action(primary))
                    })
                    .inner
                    .clicked();
                if popup_header(ui, header, title) || dismissed {
                    PopupAction::Dismiss
                } else if applied {
                    PopupAction::Primary
                } else {
                    PopupAction::None
                }
            });
        if response.is_top_modal
            && !response.any_popup_open
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            PopupAction::Dismiss
        } else {
            response.inner
        }
    }

    fn analysis_dialog(&mut self, ctx: &egui::Context) {
        if let Some(receiver) = &self.analysis.pending {
            match receiver.try_recv() {
                Ok(result) => {
                    self.analysis.result = Some(result);
                    self.analysis.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.analysis.result = Some(Err("AI 请求已中断。"));
                    self.analysis.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if !self.analysis.open {
            return;
        }
        let closed_len = self.chart.closed_candles().len();
        let ready = self.chart.analysis_ready() && closed_len > 0;
        let period = self.chart_period.label();
        let latest = self
            .chart
            .closed_candles()
            .last()
            .map(|bar| beijing(bar.stamp, "%Y-%m-%d %H:%M:%S"))
            .unwrap_or_default();
        let label = format!(
            "{}/{} · {} · {period} · K线起始 {latest} 北京时间",
            self.chart_asset,
            currency(&self.chart_asset),
            self.chart.source()
        );
        let action = Self::popup(
            &self.glass,
            ctx,
            "market analysis modal",
            "行情分析",
            "关闭",
            "请 AI 解读",
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    for method in analysis::Method::ALL {
                        ui.selectable_value(&mut self.analysis.method, method, method.label());
                    }
                });
                ui.add_space(6.0);
                ui.label(RichText::new("本机分析").strong());
                if ready {
                    ui.label(RichText::new(&label).small().color(DIM));
                    if let Some(summary) = (self.analysis.method == analysis::Method::Synthesis)
                        .then(|| self.chart.synthesis())
                        .flatten()
                    {
                        show_trend_summary(ui, summary);
                    } else {
                        for fact in self.chart.analysis_facts(self.analysis.method) {
                            ui.label(fact);
                        }
                    }
                } else {
                    ui.label("等待可用的已结束 K 线。");
                }
                if let Some(result) = &self.analysis.result {
                    ui.add_space(10.0);
                    ui.label(RichText::new("AI 解读").strong());
                    ui.label(
                        RichText::new(&self.analysis.request_label)
                            .small()
                            .color(DIM),
                    );
                    match result {
                        Ok(text) => ui.label(text),
                        Err(error) => ui.colored_label(ALERT, *error),
                    };
                }
                ui.add_space(10.0);
                Frame::new()
                    .fill(WELL)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .corner_radius(10)
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("AI 引擎").color(DIM));
                            let mut provider = self.analysis.provider;
                            for option in analysis::Provider::ALL {
                                ui.selectable_value(&mut provider, option, option.label());
                            }
                            self.analysis.set_provider(provider);
                            ui.add_space(6.0);
                            ui.label(RichText::new("模型").color(DIM));
                            egui::ComboBox::from_id_salt("ai model picker")
                                .width(154.0)
                                .selected_text(&self.analysis.model)
                                .show_ui(ui, |ui| {
                                    for &m in self.analysis.provider.models() {
                                        ui.selectable_value(&mut self.analysis.model, m.into(), m);
                                    }
                                });
                        });
                        ui.add_space(6.0);
                        let active_env = self.analysis.provider.env_key();
                        if let Some((env_name, _)) = active_env {
                            ui.label(
                                RichText::new(format!("● 已从环境变量读取 {env_name}"))
                                    .small()
                                    .color(GAIN),
                            );
                        } else {
                            let hint = self.analysis.provider.key_hint();
                            let url = self.analysis.provider.key_url();
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::TextEdit::singleline(self.analysis.active_key_mut())
                                        .password(true)
                                        .desired_width(270.0)
                                        .hint_text(hint),
                                );
                                ui.hyperlink_to("获取密钥", url);
                            });
                        }
                        ui.add_space(3.0);
                        ui.label(
                            RichText::new(
                                "AI 解读可选。点击后发送公开 K 线和指标，可能产生 API 费用。",
                            )
                            .small()
                            .color(MUTED),
                        );
                    });
                if self.analysis.pending.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(format!(
                            "正在使用 {} ({}) 生成解读…",
                            self.analysis.provider.label(),
                            self.analysis.model
                        ));
                    });
                }
                let has_key = self.analysis.provider.env_key().is_some()
                    || !self.analysis.active_key().trim().is_empty();
                self.analysis.pending.is_none() && ready && has_key
            },
        );
        if action == PopupAction::Dismiss {
            self.analysis.open = false;
        } else if action == PopupAction::Primary {
            let provider = self.analysis.provider;
            let model = self.analysis.model.clone();
            let key = provider
                .env_key()
                .map(|(_, value)| value)
                .unwrap_or_else(|| self.analysis.active_key().trim().into());
            let method = self.analysis.method;
            let facts = self.chart.analysis_facts(method);
            let market_label = label.clone();
            let closed = self.chart.closed_candles();
            let data = closed[closed.len().saturating_sub(48)..].to_vec();
            let (send, receive) = mpsc::channel();
            let ctx = ctx.clone();
            self.analysis.request_label = format!(
                "{} ({model}) · {} · {label}",
                provider.label(),
                method.label()
            );
            self.analysis.result = None;
            self.analysis.pending = Some(receive);
            std::thread::spawn(move || {
                let _ = send.send(analysis::analyze(
                    provider,
                    &model,
                    key.trim(),
                    &market_label,
                    method,
                    &facts,
                    &data,
                ));
                ctx.request_repaint();
            });
        }
    }

    fn rebuy_settings(&self, ui: &mut egui::Ui, draft: &mut Draft) {
        ui.horizontal(|ui| {
            ui.label("测算币种");
            egui::ComboBox::from_id_salt("rebuy coin")
                .selected_text(if draft.rebuy.asset.is_empty() {
                    "选择币种"
                } else {
                    &draft.rebuy.asset
                })
                .show_ui(ui, |ui| {
                    for asset in model::assets(&draft.data)
                        .into_iter()
                        .filter(|asset| asset != "USDT")
                    {
                        let label = format!("{asset}/{}", currency(&asset));
                        ui.selectable_value(&mut draft.rebuy.asset, asset, label);
                    }
                });
            ui.label("费率来源");
            egui::ComboBox::from_id_salt("rebuy exchange")
                .selected_text(&draft.rebuy.exchange)
                .show_ui(ui, |ui| {
                    for market in EXCHANGES {
                        ui.selectable_value(&mut draft.rebuy.exchange, market.into(), market);
                    }
                });
            if ui.add(action("清除测算")).clicked() {
                draft.rebuy.inputs.iter_mut().for_each(String::clear);
                draft.rebuy.custom_fees = false;
                draft.rebuy.fee_in_coin = true;
                draft.rebuy.fixed_budget = false;
                draft.rebuy.buy_budget.clear();
                draft.rebuy.buy_price.clear();
            }
        });
        ui.add_space(6.0);
        let sell_fee = rebuy::default_fee(&draft.rebuy.exchange, model::Side::Sell);
        let buy_fee = rebuy::default_fee(&draft.rebuy.exchange, model::Side::Buy);
        let reference = self.rebuy_quote(&draft.rebuy.asset);
        let price_hint = reference
            .map(|(quote, _)| chart::price(quote.price))
            .unwrap_or_else(|| "留空用现价".into());
        let fields: &[usize] = if draft.rebuy.custom_fees {
            &[0, 1, 2, 3, 4]
        } else {
            &[0, 1, 4]
        };
        egui::Grid::new("rebuy values")
            .num_columns(fields.len())
            .spacing([9.0, 5.0])
            .show(ui, |ui| {
                for &i in fields {
                    ui.label(rebuy::FIELDS[i].1);
                }
                ui.end_row();
                for &i in fields {
                    let hint = match i {
                        1 => price_hint.clone(),
                        2 => sell_fee.to_string(),
                        3 => buy_fee.to_string(),
                        _ => rebuy::FIELDS[i].2.into(),
                    };
                    ui.add_sized(
                        [108.0, 22.0],
                        egui::TextEdit::singleline(&mut draft.rebuy.inputs[i])
                            .font(egui::TextStyle::Monospace)
                            .desired_width(108.0)
                            .hint_text(hint),
                    );
                }
                ui.end_row();
            });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.label(format!(
                "默认估算 · 卖出 {sell_fee:.2}% · 买回 {buy_fee:.2}%"
            ));
            ui.checkbox(&mut draft.rebuy.custom_fees, "自定义费率");
        });
        if draft.rebuy.exchange == "OKX" && !draft.rebuy.custom_fees {
            ui.label(
                RichText::new("OKX 买回费率参考现货买入样本，手续费从到账币中扣除。")
                    .small()
                    .color(DIM),
            );
        }
        if draft.rebuy.custom_fees {
            ui.checkbox(&mut draft.rebuy.fee_in_coin, "买回手续费从到账币中扣除");
        }
        ui.checkbox(&mut draft.rebuy.fixed_budget, "按固定金额回买");
        if draft.rebuy.fixed_budget {
            ui.horizontal(|ui| {
                ui.label("回买投入");
                ui.add(
                    egui::TextEdit::singleline(&mut draft.rebuy.buy_budget)
                        .desired_width(122.0)
                        .hint_text("默认同卖出金额"),
                );
                ui.label("回买价");
                ui.add(
                    egui::TextEdit::singleline(&mut draft.rebuy.buy_price)
                        .desired_width(122.0)
                        .hint_text("留空跟随现价"),
                );
            });
            ui.label(
                RichText::new("首页净差以一直持有为基准，已扣买卖费和额外投入。")
                    .small()
                    .color(DIM),
            );
        }
        let price_note = if let Some((quote, source)) = reference {
            format!(
                "已成交请填实际价。留空则按保存时的 {source} 现价模拟（现价 {} USDT）。",
                chart::price(quote.price)
            )
        } else {
            "已成交请填实际成交价。行情可用时，成交价留空会按现价模拟。".into()
        };
        ui.label(RichText::new(price_note).small().color(DIM));
        ui.label(
            RichText::new("卖出金额填扣费前成交额。按相同币数买回估算，目标净收益可留空。")
                .small()
                .color(DIM),
        );
        if !draft.error.is_empty() {
            ui.label(RichText::new(&draft.error).color(ALERT));
        }
    }

    fn open_purchase(&mut self, details: bool) {
        let assets = model::assets(&self.config);
        let asset = assets
            .iter()
            .find(|asset| **asset == self.chart_asset)
            .or_else(|| assets.first())
            .cloned()
            .unwrap_or_default();
        self.open_purchase_for(details, asset);
    }

    fn open_purchase_for(&mut self, details: bool, asset: String) {
        if self.editor.is_some()
            || self.purchase.is_some()
            || self.password.is_some()
            || self.analysis.open
            || self.config_error.is_some()
        {
            return;
        }
        let account = if details && self.view.is_empty() {
            "*".into()
        } else {
            self.view.clone()
        };
        let mode = if details {
            purchase::Mode::History
        } else {
            purchase::Mode::Add
        };
        self.purchase = Some(purchase::Dialog::new(asset, account, mode));
    }

    fn purchase_dialog(&mut self, ctx: &egui::Context) {
        use purchase::Mode;
        let Some(mut draft) = self.purchase.take() else {
            return;
        };
        let (id, title, dismiss, primary) = match draft.mode {
            Mode::History => ("purchase history", "现货成交明细", "关闭", "录入成交"),
            Mode::Add => ("purchase add", "录入现货成交", "取消", "保存"),
            Mode::Edit(_) => ("purchase edit", "修改成交", "取消", "保存"),
            Mode::Delete(_) => ("purchase delete", "删除成交记录", "取消", "确认删除"),
        };
        let mut requested = None;
        let action = Self::popup(&self.glass, ctx, id, title, dismiss, primary, |ui| {
            draft.show(ui, &self.config, &self.cache, &mut requested)
        });
        if action == PopupAction::Dismiss {
            self.purchase = draft
                .history_account
                .map(|account| purchase::Dialog::new(draft.asset, account, Mode::History));
            return;
        }
        if draft.mode == Mode::History {
            if let Some(mode @ (Mode::Edit(index) | Mode::Delete(index))) = requested {
                if let Some(trade) = model::purchase_at(&self.config[&draft.asset], index) {
                    self.purchase = Some(purchase::Dialog::from_record(
                        draft.asset,
                        draft.account,
                        mode,
                        trade,
                    ));
                    return;
                }
                draft.error = "这笔成交记录不存在。".into();
            } else if action == PopupAction::Primary {
                let account = if draft.account == "*" {
                    self.view.clone()
                } else {
                    draft.account.clone()
                };
                let mut entry = purchase::Dialog::new(draft.asset, account, Mode::Add);
                entry.history_account = Some(draft.account);
                self.purchase = Some(entry);
                return;
            }
        } else if action == PopupAction::Primary {
            let mut next = self.config.clone();
            let result = match draft.mode {
                Mode::Add => draft.apply_add(&mut next),
                Mode::Edit(index) => draft
                    .entry()
                    .and_then(|entry| model::update_purchase(&mut next, &draft.asset, index, entry))
                    .map(|()| (draft.asset.clone(), String::new()))
                    .map_err(str::to_owned),
                Mode::Delete(index) => model::remove_purchase(&mut next, &draft.asset, index)
                    .map(|()| (draft.asset.clone(), String::new()))
                    .map_err(str::to_owned),
                Mode::History => unreachable!("history does not change records"),
            }
            .and_then(|output| model::save(&next).map(|()| output));
            match result {
                Ok((asset, notice)) => {
                    self.set_config(next);
                    lock_mut(&self.selection).assets = self.cache.assets.clone();
                    if !self.view.is_empty() && self.view != draft.account {
                        self.view.clear();
                    }
                    self.page = self
                        .scoped_assets()
                        .iter()
                        .position(|coin| *coin == asset)
                        .map_or(0, |index| index / PAGE);
                    self.dashboard_tab = DashboardTab::Holdings;
                    self.holding_asset = Some(asset.clone());
                    self.holding_notice = if notice.is_empty() {
                        "已保存，持仓已更新。".into()
                    } else {
                        notice
                    };
                    self.scroll_to_holding = true;
                    if draft.mode == Mode::Add {
                        ctx.request_repaint();
                        return;
                    }
                    let account = match draft.history_account {
                        Some(account)
                            if account == "*" || matches!(draft.mode, Mode::Delete(_)) =>
                        {
                            account
                        }
                        _ => draft.account,
                    };
                    self.purchase = Some(purchase::Dialog::history(
                        asset,
                        account,
                        self.holding_notice.clone(),
                    ));
                    return;
                }
                Err(error) => draft.error = error,
            }
        }
        self.purchase = Some(draft);
    }

    fn sync_topmost_for_image(&mut self, ctx: &egui::Context) {
        let busy = self
            .purchase
            .as_ref()
            .is_some_and(purchase::Dialog::image_busy);
        if busy {
            if self.topmost && !self.topmost_suspended {
                self.topmost_suspended = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                    egui::WindowLevel::Normal,
                ));
                ctx.request_repaint();
            }
        } else if self.topmost_suspended {
            self.topmost_suspended = false;
            if self.topmost && !self.compact {
                ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                    egui::WindowLevel::AlwaysOnTop,
                ));
            }
        }
    }

    fn settings(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.editor.take() else {
            return;
        };
        let card = || {
            Frame::new()
                .fill(WELL)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(11)
                .inner_margin(14)
        };
        let action = Self::popup(
            &self.glass,
            ctx,
            "settings modal",
            "自选币种与持仓",
            "取消",
            "保存",
            |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .selectable_value(&mut draft.rebuy_tab, false, "持仓")
                        .changed()
                    {
                        draft.error.clear();
                    }
                    if ui
                        .selectable_value(&mut draft.rebuy_tab, true, "回买测算")
                        .changed()
                    {
                        draft.error.clear();
                    }
                });
                ui.add_space(6.0);
                if draft.rebuy_tab {
                    card().show(ui, |ui| self.rebuy_settings(ui, &mut draft));
                } else {
                    card().show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("持仓账户").color(INK));
                            egui::ComboBox::from_id_salt("settings profiles")
                                .selected_text(if draft.profile.is_empty() {
                                    "未分账户"
                                } else {
                                    account_label(&draft.profile)
                                })
                                .show_ui(ui, |ui| {
                                    for account in ACCOUNTS {
                                        ui.selectable_value(
                                            &mut draft.profile,
                                            account.into(),
                                            account_label(account),
                                        );
                                    }
                                    ui.selectable_value(
                                        &mut draft.profile,
                                        String::new(),
                                        "未分账户",
                                    );
                                });
                            ui.label(
                                RichText::new("这里填写原始持仓，现货买入与卖出会自动合并计算。")
                                    .small()
                                    .color(DIM),
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut draft.new_asset)
                                    .hint_text("例如 SOL")
                                    .desired_width(110.0),
                            );
                            if ui.add(action("添加币种")).clicked() {
                                draft.add();
                            }
                        });
                        if !draft.error.is_empty() {
                            ui.label(RichText::new(&draft.error).color(DIM));
                        }
                    });
                    ui.add_space(8.0);
                    let mut removal = None;
                    card().show(ui, |ui| {
                        let font = egui::TextStyle::Monospace.resolve(ui.style());
                        let field_width = ui.fonts(|fonts| {
                            fonts
                                .layout_no_wrap("000000000000".into(), font, BUTTON_TEXT)
                                .size()
                                .x
                        }) + 12.0;
                        egui::Grid::new("holdings")
                            .spacing([9.0, 7.0])
                            .show(ui, |ui| {
                                ui.label(RichText::new("交易对").color(DIM));
                                for (_, label) in FIELDS {
                                    ui.label(RichText::new(label).color(DIM));
                                }
                                ui.end_row();
                                for asset in model::assets(&draft.data) {
                                    ui.label(
                                        RichText::new(format!("{asset}/{}", currency(&asset)))
                                            .color(INK),
                                    );
                                    for (field, _) in FIELDS {
                                        let value = draft
                                            .fields
                                            .entry((asset.clone(), draft.profile.clone(), field))
                                            .or_default();
                                        ui.add_sized(
                                            [field_width, 22.0],
                                            egui::TextEdit::singleline(value)
                                                .font(egui::TextStyle::Monospace)
                                                .desired_width(field_width),
                                        );
                                    }
                                    let label = if draft.profile.is_empty() {
                                        "删除币种"
                                    } else {
                                        "清空"
                                    };
                                    if ui.add(action(label).small()).clicked() {
                                        removal = Some(asset);
                                    }
                                    ui.end_row();
                                }
                            });
                    });
                    if let Some(asset) = removal {
                        draft.clear(&asset);
                    }
                    let profile_slot = model::account_index(&draft.profile).unwrap_or(0);
                    let with_trades: Vec<_> = model::assets(&draft.data)
                        .into_iter()
                        .filter(|asset| {
                            self.cache
                                .entries
                                .get(asset)
                                .is_some_and(|e| e.has_trades_in_account[profile_slot])
                        })
                        .collect();
                    if !with_trades.is_empty() {
                        ui.add_space(8.0);
                        card().show(ui, |ui| {
                            ui.strong("已保存持仓");
                            for asset in with_trades {
                                let position = self.cache.record(&asset, &draft.profile);
                                ui.label(purchase::holding_line_pos(&asset, &position));
                            }
                        });
                    }
                }
                true
            },
        );
        if action == PopupAction::Primary {
            match draft
                .finish(
                    &self.preferred,
                    self.rebuy_quote(&draft.rebuy.asset)
                        .map(|(quote, source)| (quote.price, source)),
                )
                .and_then(|value| model::save(&value).map(|()| value))
            {
                Ok(value) => {
                    self.set_config(value);
                    let assets = self.cache.assets.clone();
                    if self.chart_asset.is_empty() {
                        if let Some(first) = assets.first() {
                            self.select_chart_asset(first);
                        }
                    }
                    lock_mut(&self.selection).assets = assets;
                    self.page = 0;
                    return;
                }
                Err(e) => draft.error = format!("保存失败：{e}"),
            }
        }
        if action != PopupAction::Dismiss {
            self.editor = Some(draft);
        }
    }

    fn password_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut password) = self.password.take() else {
            return;
        };
        let mut enter = false;
        let needs_focus = std::mem::take(&mut self.password_needs_focus);
        let action = Self::popup(
            &self.glass,
            ctx,
            "password modal",
            "查看总市值",
            "取消",
            "确认",
            |ui| {
                ui.label("请输入密码");
                let input = ui.add(
                    egui::TextEdit::singleline(&mut password)
                        .id(egui::Id::new("total password input"))
                        .password(true)
                        .desired_width(155.0),
                );
                if needs_focus {
                    input.request_focus();
                }
                if self.bad_password {
                    ui.colored_label(ALERT, "密码错误");
                }
                enter = (input.has_focus() || input.lost_focus())
                    && ui.input(|input| input.key_pressed(egui::Key::Enter));
                true
            },
        );
        if action == PopupAction::Dismiss {
            return;
        }
        let submit = action == PopupAction::Primary || enter;
        if submit && password == "123" {
            self.unlocked = true;
            return;
        }
        if submit {
            self.bad_password = true;
            self.password_needs_focus = true;
            password.clear();
        }
        self.password = Some(password);
    }
}

impl Drop for Diary {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.analysis.scrub_key();
    }
}

impl eframe::App for Diary {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.stop.store(true, Ordering::Relaxed);
        self.analysis.scrub_key();
        if let Some(gl) = gl {
            lock_mut(&self.glass).release(gl);
        }
    }
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        if !self.window_blur_applied {
            self.window_blur_applied = glass::enable_window_blur(42);
        }
        if let Some(rx) = &self.system_font_rx {
            match rx.try_recv() {
                Ok(data) => {
                    self.base_fonts
                        .font_data
                        .insert("system-cjk".into(), Arc::new(FontData::from_owned(data)));
                    self.base_fonts
                        .families
                        .entry(FontFamily::Proportional)
                        .or_default()
                        .push("system-cjk".into());
                    ctx.set_fonts(self.base_fonts.clone());
                    self.system_font_rx = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => self.system_font_rx = None,
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.chart_fullscreen {
            if let Some(false) = ctx.input(|i| i.viewport().fullscreen) {
                self.chart_fullscreen = false;
                ctx.send_viewport_cmd(egui::ViewportCommand::CursorVisible(true));
            }
        }
        if self.compact {
            ctx.set_zoom_factor(1.0);
        } else {
            let native_size = ctx.screen_rect().size() * ctx.zoom_factor();
            ctx.set_zoom_factor(fit_zoom(native_size, self.chart_fullscreen));
            if !self.chart_fullscreen {
                if let Some(maximized) = ctx.input(|input| input.viewport().maximized) {
                    self.zoomed = maximized;
                }
            }
        }
        while let Ok(event) = self.rx.try_recv() {
            self.event(event);
        }
        if self.chart_fullscreen
            && !self.analysis.open
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.toggle_chart_fullscreen(ctx);
        }
        egui::CentralPanel::default()
            .frame(Frame::new().fill(Color32::TRANSPARENT).inner_margin(0))
            .show(ctx, |ui| {
                if self.compact {
                    self.strip(ui, ctx);
                } else if self.chart_fullscreen {
                    self.chart_panel(ui, ui.max_rect().shrink(10.0));
                } else {
                    if let Some(error) = &self.config_error {
                        ui.colored_label(ALERT, error);
                    }
                    if let Some(notice) = &self.notice {
                        ui.colored_label(ALERT, notice);
                    }
                    self.dashboard(ui, ctx);
                }
            });
        if !self.compact {
            self.analysis_dialog(ctx);
        }
        if self.chart_fullscreen {
            chart::draw_fullscreen_cursor(ctx);
        } else if !self.compact {
            self.settings(ctx);
            self.password_dialog(ctx);
            self.purchase_dialog(ctx);
        }
        self.sync_topmost_for_image(ctx);
        ctx.request_repaint_after(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod popup_tests {
    use super::*;

    #[test]
    fn responsive_zoom_preserves_workspace_and_native_geometry() {
        assert_eq!(fit_zoom(Vec2::from(DASHBOARD_SIZE), false), 1.0);
        let wide = Vec2::new(1920.0, 1080.0);
        assert_eq!(fit_zoom(wide, false), 1.0);
        assert_eq!(fit_zoom(wide, true), 1.0);
        assert_eq!(fit_zoom(Vec2::new(2560.0, 1440.0), false), 1.0);
        assert!(fit_zoom(Vec2::new(800.0, 1000.0), true) < 1.0);
        assert_eq!(DASHBOARD_MIN_SIZE[0], 1000.0);

        let ctx = egui::Context::default();
        let board = Board {
            painter: ctx.layer_painter(egui::LayerId::background()),
            origin: egui::Pos2::ZERO,
            content_scale_x: 1.5,
        };
        assert_eq!(board.rect(10.0, 10.0, 110.0, 55.0).width(), 110.0);
        let card = board.rect(132.0, 268.0, 232.0, 130.0);
        assert_eq!(card.left_top(), board.pos(132.0, 268.0));
        assert_eq!(card.width(), 348.0);
    }

    #[test]
    fn popup_resizes_with_content_and_caps_long_bodies() {
        let ctx = egui::Context::default();
        let glass = Arc::new(Mutex::new(glass::Glass::default()));
        let frame = |width, rows| {
            for _ in 0..3 {
                let _ = ctx.run(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            Vec2::new(720.0, 420.0),
                        )),
                        ..Default::default()
                    },
                    |ctx| {
                        Diary::popup(
                            &glass,
                            ctx,
                            "popup test",
                            "Title",
                            "Cancel",
                            "Confirm",
                            |ui| {
                                for _ in 0..rows {
                                    ui.allocate_space(Vec2::new(width, 20.0));
                                }
                                true
                            },
                        );
                    },
                );
            }
            ctx.memory(|memory| memory.area_rect(egui::Id::new("popup test")).unwrap())
        };
        let short = frame(155.0, 1);
        let bigger = frame(365.0, 6);
        let long = frame(365.0, 40);
        let small_again = frame(155.0, 1);
        assert!(
            bigger.width() > short.width() + 190.0,
            "{short:?} {bigger:?}"
        );
        assert!(bigger.height() > short.height() + 90.0);
        assert!(long.height() > bigger.height() && long.height() < 420.0);
        assert_eq!(short.size(), small_again.size());
    }

    #[test]
    fn draft_finish_preserves_unknown_accounts_and_extra_fields() {
        let initial = json!({
            "BTC": {
                "accounts": {
                    "Binance": {"quantity": 1.0, "average": 50000.0, "custom_tag": "keep"},
                    "Bybit": {"quantity": 2.5, "average": 48000.0}
                }
            }
        });
        let draft = Draft::new(&initial, "Binance");
        let saved = draft.finish("Binance", None).unwrap();
        assert_eq!(saved["BTC"]["accounts"]["Bybit"]["quantity"], 2.5);
        assert_eq!(saved["BTC"]["accounts"]["Binance"]["custom_tag"], "keep");
    }

    #[test]
    fn cached_frame_portfolio_and_chart_analysis_speedup() {
        // Build a realistic heavy workload: 12 assets x 150 trades each (1,800 trades total).
        let mut root = serde_json::Map::new();
        let mut prices = HashMap::new();
        for a in 0..12 {
            let sym = format!("COIN{a}");
            prices.insert(sym.clone(), 100.0 + a as f64);
            let mut trades = Vec::with_capacity(150);
            for t in 0..150 {
                let acc = ACCOUNTS[t % ACCOUNTS.len()];
                trades.push(json!({
                    "account": acc,
                    "side": if t % 3 == 2 { "sell" } else { "buy" },
                    "stamp": 1_700_000_000_000_i64 + (t as i64) * 60_000,
                    "quantity": if t % 3 == 2 { 0.5 } else { 1.0 },
                    "price": 90.0 + (t % 20) as f64,
                    "fee": 0.05
                }));
            }
            root.insert(sym, json!({ "purchases": trades }));
        }
        let config = Value::Object(root);
        let mut cache = model::PortfolioCache::default();
        cache.rebuild(&config);

        const FRAMES: usize = 60;
        let t0 = Instant::now();
        for _ in 0..FRAMES {
            let _ = model::portfolio(&config, &prices, Some(7.2));
            for a in 0..6 {
                let _ = model::shown_position(&config[format!("COIN{a}")], "");
            }
        }
        let uncached = t0.elapsed();

        let t1 = Instant::now();
        for _ in 0..FRAMES {
            let _ = cache.portfolio(&prices, Some(7.2));
            for a in 0..6 {
                let _ = cache.record(&format!("COIN{a}"), "");
            }
        }
        let cached = t1.elapsed();

        let speedup = uncached.as_nanos() as f64 / cached.as_nanos().max(1) as f64;
        eprintln!(
            "[BENCH] Portfolio 60 frames: uncached={uncached:?}, cached={cached:?}, speedup={speedup:.1}x"
        );
        assert_eq!(
            model::portfolio(&config, &prices, Some(7.2)),
            cache.portfolio(&prices, Some(7.2))
        );
        assert!(speedup > 50.0, "expected >50x speedup, got {speedup:.1}x");

        // Benchmark chart incremental EMA + cached analysis across 60 frames.
        let mut candles: Vec<market::Candle> = (0..600)
            .map(|i| {
                let base = 100.0 + (i as f64 * 0.17).sin() * 10.0 + i as f64 * 0.05;
                market::Candle {
                    stamp: 1_700_000_000_000 + i * 60_000,
                    open: base,
                    high: base + 2.0,
                    low: base - 2.0,
                    close: base + 0.5,
                    volume: Some(100.0 + (i % 17) as f64 * 10.0),
                    taker_buy_volume: Some(55.0),
                }
            })
            .collect();
        let mut chart = chart::Chart::default();
        chart.update("Binance".into(), candles.clone());
        let _ = chart.analysis_facts(analysis::Method::Patterns);
        let _ = chart.synthesis();

        let t2 = Instant::now();
        for _ in 0..FRAMES {
            let _ = analysis::report(
                analysis::Method::Patterns,
                chart.closed_candles(),
                [None; 4],
                (None, None),
            );
            let _ = analysis::synthesis(chart.closed_candles(), [None; 4], (None, None));
        }
        let uncached_ta = t2.elapsed();

        let t3 = Instant::now();
        // Realistic 1-second 60fps window: 1 live tick update + 60 UI frames reading analysis.
        candles.last_mut().unwrap().close += 0.01;
        chart.update("Binance".into(), candles.clone());
        for _ in 0..FRAMES {
            let _ = chart.analysis_facts(analysis::Method::Patterns);
            let _ = chart.synthesis();
        }
        let cached_ta = t3.elapsed();
        let ta_speedup = uncached_ta.as_nanos() as f64 / cached_ta.as_nanos().max(1) as f64;
        eprintln!(
            "[BENCH] Chart+TA 60 frames: uncached={uncached_ta:?}, cached={cached_ta:?}, speedup={ta_speedup:.1}x"
        );
        assert!(ta_speedup > 15.0, "expected >15x TA speedup, got {ta_speedup:.1}x");
    }
}
