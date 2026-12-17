#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod analysis;
mod calibration;
mod chart;
mod glass;
mod icons;
mod intel;
mod market;
mod model;
mod notify;
mod paper_ui;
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
const MINI_POPOVER_TITLE: &str = "虚拟日记浮层";
const MINI_POPOVER_GAP: f32 = 6.0;
const MINI_POPOVER_HEIGHT: f32 = 30.0;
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
// Keep the native surface transparent. A single tinted layer covers the main
// window, including the title controls and the gaps between content panels.
const CARD_RADIUS: f32 = 8.0;
const BG: Color32 = Color32::TRANSPARENT;
const WINDOW_GLASS: Color32 = Color32::from_rgba_premultiplied(12, 11, 20, 218);
const CARD: Color32 = Color32::from_rgba_premultiplied(21, 18, 34, 224);
const WELL: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 56);
const SUBCARD: Color32 = Color32::from_rgba_premultiplied(16, 15, 28, 56);
const BUTTON_FILL: Color32 = Color32::from_rgba_premultiplied(25, 24, 42, 224);
const STRIP_DRAWER_BG: Color32 = Color32::from_rgba_premultiplied(23, 20, 36, 232);
const BADGE_WELL: Color32 = Color32::from_rgba_premultiplied(12, 10, 19, 230);
const ICON_SUBCARD: Color32 = Color32::from_rgba_premultiplied(32, 29, 49, 224);

const ELEVATED: Color32 = Color32::from_rgba_premultiplied(43, 37, 65, 224);
const MODAL_BG: Color32 = Color32::from_rgba_premultiplied(22, 20, 34, 236);
const BORDER_SUBTLE: Color32 = Color32::from_rgba_premultiplied(39, 37, 46, 46);
const PANEL_BORDER: Color32 = Color32::from_rgba_premultiplied(67, 64, 76, 76);
const SPECULAR: Color32 = Color32::from_rgba_premultiplied(44, 43, 44, 44);
const GRID_LINE: Color32 = Color32::from_rgba_premultiplied(16, 16, 21, 22);
const DIM: Color32 = Color32::from_rgb(176, 172, 202);
const MUTED: Color32 = Color32::from_rgb(126, 122, 154);
const INK: Color32 = Color32::from_rgb(248, 247, 255);
const BUTTON_TEXT: Color32 = Color32::from_rgb(232, 230, 246);
const PRIMARY_FILL: Color32 = Color32::from_rgba_premultiplied(58, 45, 103, 224);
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

fn paint_equity_vs_hold_chart(ui: &mut egui::Ui, points: &[(i64, f64, f64)]) {
    if points.len() < 2 {
        return;
    }
    let width = ui.available_width().clamp(260.0, 640.0);
    let height = 74.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    let painter = ui.painter();
    painter.rect(
        rect,
        8.0,
        WELL,
        Stroke::new(1.0_f32, BORDER_SUBTLE),
        egui::StrokeKind::Inside,
    );
    let plot = rect.shrink2(Vec2::new(10.0, 10.0));
    if plot.width() <= 8.0 || plot.height() <= 8.0 {
        return;
    }
    let mut min_v = 0.0_f64;
    let mut max_v = 0.0_f64;
    for &(_, s, bh) in points {
        min_v = min_v.min(s).min(bh);
        max_v = max_v.max(s).max(bh);
    }
    let pad = ((max_v - min_v) * 0.14).max(1.0);
    min_v -= pad;
    max_v += pad;
    let span = (max_v - min_v).max(1e-6);
    let y_of = |v: f64| plot.bottom() - ((v - min_v) / span) as f32 * plot.height();
    let x_of = |i: usize| {
        plot.left() + (i as f32 / (points.len() - 1) as f32) * plot.width()
    };

    // Zero baseline
    let y0 = y_of(0.0);
    painter.hline(
        plot.x_range(),
        y0,
        Stroke::new(0.8_f32, with_alpha(MUTED, 90)),
    );

    // Buy & Hold benchmark curve (muted slate)
    let bh_pts: Vec<egui::Pos2> = points
        .iter()
        .enumerate()
        .map(|(i, &(_, _, bh))| egui::pos2(x_of(i), y_of(bh)))
        .collect();
    painter.add(egui::Shape::line(
        bh_pts,
        Stroke::new(1.4_f32, with_alpha(DIM, 165)),
    ));

    // Strategy cumulative return curve (luminous violet/emerald)
    let final_s = points.last().map_or(0.0, |p| p.1);
    let strat_col = if final_s >= 0.0 { GAIN } else { ALERT };
    let s_pts: Vec<egui::Pos2> = points
        .iter()
        .enumerate()
        .map(|(i, &(_, s, _))| egui::pos2(x_of(i), y_of(s)))
        .collect();
    painter.add(egui::Shape::line(
        s_pts,
        Stroke::new(2.0_f32, strat_col),
    ));

    painter.text(
        egui::pos2(plot.left() + 2.0, plot.top() - 2.0),
        egui::Align2::LEFT_TOP,
        format!("{max_v:+.1}%"),
        egui::FontId::proportional(8.8),
        MUTED,
    );
    painter.text(
        egui::pos2(plot.left() + 2.0, plot.bottom() + 2.0),
        egui::Align2::LEFT_BOTTOM,
        format!("{min_v:+.1}%"),
        egui::FontId::proportional(8.8),
        MUTED,
    );
    painter.text(
        egui::pos2(plot.right() - 2.0, plot.top() - 2.0),
        egui::Align2::RIGHT_TOP,
        "━ 策略  ━ 买入持有",
        egui::FontId::proportional(8.8),
        DIM,
    );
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

// ScrollArea takes its handle color from the parent's widget palette.
// Restore the original style for the contents and all following controls.
trait DarkScroll {
    fn show_dark<R>(self, ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui) -> R) -> R;
}

impl DarkScroll for egui::ScrollArea {
    fn show_dark<R>(self, ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui) -> R) -> R {
        let original = ui.style().clone();
        let scroll = &mut ui.spacing_mut().scroll;
        scroll.foreground_color = false;
        scroll.dormant_handle_opacity = 1.0;
        scroll.active_handle_opacity = 1.0;
        scroll.interact_handle_opacity = 1.0;
        let visuals = ui.visuals_mut();
        visuals.extreme_bg_color = Color32::TRANSPARENT;
        let widgets = &mut visuals.widgets;
        for widget in [&mut widgets.inactive, &mut widgets.hovered, &mut widgets.active] {
            widget.bg_fill = Color32::from_rgba_unmultiplied(232, 224, 255, 204);
        }
        let output = self.show(ui, |content| {
            content.set_style(original.clone());
            body(content)
        });
        ui.set_style(original);
        output.inner
    }
}

fn paint_window_glass(ui: &egui::Ui, square: bool) {
    ui.painter().rect(
        ui.max_rect(),
        if square { 0.0 } else { 14.0 },
        WINDOW_GLASS,
        Stroke::new(1.0_f32, Color32::from_white_alpha(32)),
        egui::StrokeKind::Inside,
    );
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
        .corner_radius(8)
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
        .corner_radius(8)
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
            BADGE_WELL,
            ICON_SUBCARD,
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

struct MiniPopover {
    anchor_x: f32,
    head: String,
    chg_seg: Option<(String, Color32)>,
    pnl_seg: Option<(String, Color32)>,
    time_txt: String,
}

#[derive(Clone, Copy, PartialEq)]
enum DashboardTab {
    Holdings,
    Rebuy,
    Chart,
    Paper,
    Live,
}

impl DashboardTab {
    const ALL: [Self; 5] = [
        Self::Holdings,
        Self::Rebuy,
        Self::Chart,
        Self::Paper,
        Self::Live,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Holdings => "多账户持仓",
            Self::Rebuy => "卖出回买测算",
            Self::Chart => "K 线与技术分析",
            Self::Paper => "模拟交易",
            Self::Live => "实盘交易",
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
    backtest: resonance::BacktestStats,
    backtest_key: (usize, i64),
    received: Instant,
    updated_stamp: i64,
}

type ChartPlanKey = (
    String,
    Period,
    Option<(usize, i64)>,
    bool,
    resonance::TradeDirection,
);
type GeminiBgOutput = Result<
    (
        Vec<market::Candle>,
        String,
        calibration::CalibrationProposal,
        analysis::AiEvolveReply,
    ),
    String,
>;

struct GeminiEvolveJob {
    slot: usize,
    provider: analysis::Provider,
    asset: String,
    period: String,
    period_enum: Period,
    use_log: bool,
    auto_apply: bool,
    rx: mpsc::Receiver<GeminiBgOutput>,
}

struct DeepHistoryJob {
    slot: usize,
    asset: String,
    period: Period,
    rx: mpsc::Receiver<Option<(String, Vec<market::Candle>)>>,
}

type BatchBlindEntry = (
    usize,
    String,
    Period,
    String,
    Vec<market::Candle>,
    calibration::CalibrationProposal,
);

struct BatchBlindJob {
    rx: mpsc::Receiver<Vec<BatchBlindEntry>>,
}

struct Diary {
    purchase: Option<purchase::Dialog>,
    wyckoff: [Option<WyckoffSnapshot>; 5],
    chart_history_cache: HashMap<(String, &'static str), (String, Vec<market::Candle>)>,
    deep_fetch_pending: Option<DeepHistoryJob>,
    batch_blind_pending: Option<BatchBlindJob>,
    deep_fetch_attempted: HashMap<(String, &'static str), Instant>,
    chart_plan_cache_key: Option<ChartPlanKey>,
    chart_plan_cache: Option<resonance::TradePlan>,
    ledger: calibration::StrategyLedger,
    calibration_open: bool,
    calibration_period_idx: usize,
    calibration_proposal: Option<calibration::CalibrationProposal>,
    calibration_status: Option<String>,
    archive_import_open: bool,
    archive_import_input: String,
    ai_conn_test_pending: Option<mpsc::Receiver<Result<String, String>>>,
    ai_conn_test_status: Option<Result<String, String>>,
    gemini_evolve_pending: Option<GeminiEvolveJob>,
    evolve_provider: analysis::Provider,
    gemini_model: String,
    ai_proxy_override: String,
    detected_sys_proxy: Option<String>,
    detected_sys_proxy_at: Option<Instant>,
    pending_auto_gemini_slot: Option<usize>,
    last_auto_gemini_stamp: i64,
    derivatives: HashMap<String, market::DerivativesSnapshot>,
    intel: HashMap<String, intel::IntelSnapshot>,
    scan_results: HashMap<String, market::ScanSnapshot>,
    structure_layers: chart::StructureLayers,
    ema_layers: chart::EmaLayers,
    chart_log_scale: bool,
    live_chart_height: f32,
    alert_notify: bool,
    notified_keys: HashMap<String, Instant>,
    home_analysis_mode: HomeAnalysisMode,
    trade_direction: resonance::TradeDirection,
    resonance_period_idx: usize,
    dismissed_opportunity_key: Option<String>,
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
    paper_ui: paper_ui::PaperSentinelPanel,
    chart_asset: String,
    chart_period: Period,
    chart_input: String,
    chart_error: Option<String>,
    chart_feed_error: Option<String>,
    chart_fullscreen: bool,
    scanner_preview: Option<(virtual_diary::exchange::ExchangeKind, virtual_diary::exchange::MarketKind)>,
    rate: Option<f64>,
    fear: Option<(u8, String, i64)>,
    status: String,
    editor: Option<Draft>,
    unlocked: bool,
    live_unlocked: bool,
    live_password: String,
    password: Option<String>,
    password_needs_focus: bool,
    bad_password: bool,
    live_change_pw_mode: bool,
    live_pw_old: String,
    live_pw_new: String,
    live_pw_confirm: String,
    live_pw_msg: Option<(bool, String)>,
    compact: bool,
    compact_popover_rect: Option<egui::Rect>,
    popover_blur_applied: bool,
    windows_blur_applied: bool,
    topmost: bool,
    topmost_suspended: bool,
    zoomed: bool,
    normal: Option<(egui::Pos2, Vec2)>,
    compact_position: Option<egui::Pos2>,
    glass: Arc<Mutex<glass::Glass>>,
    zoom_before_compact: bool,
    window_blur_applied: bool,
    projection: chart::ProjectionConfig,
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
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/truetype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
                "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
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
        visuals.window_corner_radius = egui::CornerRadius::same(8);
        visuals.menu_corner_radius = egui::CornerRadius::same(8);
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
        let live_chart_height = config["_live_chart_height"]
            .as_f64()
            .map(|v| (v as f32).clamp(260.0, 780.0))
            .unwrap_or(340.0);
        let live_password = config["_live_password"]
            .as_str()
            .filter(|s| !s.is_empty())
            .unwrap_or("sponge")
            .to_owned();
        let alert_notify = config["_alert_notify"].as_bool().unwrap_or(true);
        let trade_direction = config["_trade_direction"]
            .as_str()
            .and_then(resonance::TradeDirection::from_id)
            .unwrap_or_default();
        let ai_proxy_override = config["_ai_proxy"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_owned();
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
        let mut paper_ui = paper_ui::PaperSentinelPanel::default();
        let mut initial_assets = assets;
        for sym in paper_ui.tracked_symbols() {
            if !initial_assets.iter().any(|a| a.eq_ignore_ascii_case(&sym)) {
                initial_assets.push(sym);
            }
        }
        let _ = paper_ui.take_tracked_symbols_dirty();
        let selection = Arc::new(Mutex::new(Selection {
            preferred: preferred.clone(),
            actual: String::new(),
            assets: initial_assets,
            chart_asset: chart_asset.clone(),
            live_chart: None,
            chart_proxy: analysis::normalize_proxy_url(&ai_proxy_override),
            chart_revision: 0,
            chart_period,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let rx = market::start(selection.clone(), stop.clone(), ctx.clone());
        let mut analysis_panel = analysis::Panel::default();
        let restored_ai = analysis_panel.load_saved_keys();
        let (default_evolve_provider, default_evolve_model) = if let Some((p, m)) = restored_ai {
            (p, m)
        } else if analysis::Provider::Gemini.env_key().is_some() {
            (
                analysis::Provider::Gemini,
                analysis::Provider::Gemini.default_model().into(),
            )
        } else if analysis::Provider::DeepSeek.env_key().is_some() {
            (
                analysis::Provider::DeepSeek,
                analysis::Provider::DeepSeek.default_model().into(),
            )
        } else if analysis::Provider::OpenAI.env_key().is_some() {
            (
                analysis::Provider::OpenAI,
                analysis::Provider::OpenAI.default_model().into(),
            )
        } else {
            (
                analysis::Provider::Gemini,
                analysis::Provider::Gemini.default_model().into(),
            )
        };
        Self {
            purchase: None,
            wyckoff: [None, None, None, None, None],
            chart_history_cache: HashMap::new(),
            deep_fetch_pending: None,
            batch_blind_pending: None,
            deep_fetch_attempted: HashMap::new(),
            chart_plan_cache_key: None,
            chart_plan_cache: None,
            ledger: calibration::StrategyLedger::load(),
            calibration_open: false,
            calibration_period_idx: 1,
            calibration_proposal: None,
            calibration_status: None,
            archive_import_open: false,
            archive_import_input: String::new(),
            ai_conn_test_pending: None,
            ai_conn_test_status: None,
            gemini_evolve_pending: None,
            evolve_provider: default_evolve_provider,
            gemini_model: default_evolve_model,
            ai_proxy_override,
            detected_sys_proxy: None,
            detected_sys_proxy_at: None,
            pending_auto_gemini_slot: None,
            last_auto_gemini_stamp: 0,
            derivatives: HashMap::new(),
            intel: HashMap::new(),
            scan_results: HashMap::new(),
            structure_layers: chart::StructureLayers::default(),
            ema_layers,
            chart_log_scale,
            live_chart_height,
            alert_notify,
            notified_keys: HashMap::new(),
            home_analysis_mode: HomeAnalysisMode::Wyckoff,
            trade_direction,
            resonance_period_idx: 0,
            dismissed_opportunity_key: None,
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
            analysis: analysis_panel,
            paper_ui,
            chart_input: chart_asset.clone(),
            chart_asset,
            chart_period,
            chart_error: None,
            chart_feed_error: None,
            chart_fullscreen: false,
            scanner_preview: None,
            rate: None,
            fear: None,
            status: "正在连接行情…".into(),
            editor: None,
            unlocked: true,
            live_unlocked: cfg!(debug_assertions)
                && std::env::var("VIRTUAL_DIARY_DEBUG_UNLOCK_LIVE").as_deref() == Ok("1"),
            live_password,
            password: None,
            password_needs_focus: false,
            bad_password: false,
            live_change_pw_mode: false,
            live_pw_old: String::new(),
            live_pw_new: String::new(),
            live_pw_confirm: String::new(),
            live_pw_msg: None,
            compact: false,
            compact_popover_rect: None,
            popover_blur_applied: false,
            windows_blur_applied: false,
            topmost: true,
            topmost_suspended: false,
            zoomed: false,
            normal: None,
            compact_position: None,
            glass: Arc::new(Mutex::new(glass::Glass::default())),
            zoom_before_compact: false,
            window_blur_applied: false,
            projection: chart::ProjectionConfig::default(),
        }
    }

    /// Unified quote lookup combining primary exchange quotes with cross-exchange supplemental quotes
    /// (so coins listed only on Gate/Binance/OKX such as BTW always show live prices everywhere).
    fn quote_for(&self, asset: &str) -> Option<&Quote> {
        self.quotes
            .get(asset)
            .or_else(|| self.supplemental.get(asset))
    }

    /// Returns a merged quote map (primary exchange quotes taking precedence over supplemental quotes).
    fn merged_quotes(&self) -> HashMap<String, Quote> {
        let mut merged = self.supplemental.clone();
        for (k, v) in &self.quotes {
            merged.insert(k.clone(), v.clone());
        }
        merged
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
                let source_changed =
                    &actual != previous_source && lock_mut(&self.selection).live_chart.is_none();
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
            Event::Supplement(quotes) => {
                for (asset, quote) in quotes {
                    self.supplemental.insert(asset, quote);
                }
                self.refresh_wyckoff_live();
            }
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
                index,
                period,
                source,
                mut bars,
                mut reading,
            } if asset == self.chart_asset && !bars.is_empty() => {
                let requested = self.wyckoff_market().to_owned();
                let now_ms = chrono::Utc::now().timestamp_millis();
                if let (Some(live_price), Some(last)) = (
                    self.quote_for(&asset).map(|q| q.price),
                    bars.last_mut(),
                ) {
                    last.close = live_price;
                    last.high = last.high.max(live_price);
                    last.low = last.low.min(live_price);
                    reading = wyckoff::read_live(&bars, period.duration_ms(), now_ms);
                }
                if bars.len() >= 20 {
                    let cache_key = (asset.clone(), period.id());
                    let replace = self
                        .chart_history_cache
                        .get(&cache_key)
                        .is_none_or(|(_, old)| bars.len() >= old.len());
                    if replace {
                        self.chart_history_cache
                            .insert(cache_key, (source.clone(), bars.clone()));
                    }
                }
                if index < self.wyckoff.len() {
                    let closed_len = bars.len().saturating_sub(1);
                    let closed_stamp = closed_len
                        .checked_sub(1)
                        .and_then(|i| bars.get(i))
                        .map_or(0, |b| b.stamp);
                    let bt_key = (closed_len, closed_stamp);
                    let lbl = ["1H", "4H", "日K", "周K", "月K"][index.min(4)];
                    let settled = self.ledger.update_with_bars(&asset, lbl, &bars, now_ms);
                    if settled > 0 {
                        if self.ledger.auto_calibrate {
                            if let Some(prop) = self.ledger.maybe_auto_calibrate(
                                &asset,
                                lbl,
                                &bars,
                                index >= 2 || self.chart_log_scale,
                            ) {
                                self.calibration_status = Some(format!(
                                    "自动温和校准已更新：{asset} {lbl}（盲测期望 {:+.2}R）",
                                    prop.candidate_oos.expectancy_r
                                ));
                            }
                        }
                        if self.ledger.survival.auto_gemini_evolve
                            && self.ledger.survival.can_fund_gemini()
                            && self.gemini_evolve_pending.is_none()
                            && now_ms.saturating_sub(self.last_auto_gemini_stamp) >= 1_800_000
                        {
                            self.pending_auto_gemini_slot = Some(index.min(4));
                        }
                    }
                    let backtest = if index < 5 {
                        if let Some(prev) = self.wyckoff[index]
                            .as_ref()
                            .filter(|p| p.asset == asset && p.backtest_key == bt_key)
                        {
                            prev.backtest
                        } else {
                            resonance::backtest_recent(&bars, index >= 2 || self.chart_log_scale, lbl)
                        }
                    } else {
                        resonance::BacktestStats::default()
                    };
                    self.wyckoff[index] = Some(WyckoffSnapshot {
                        asset,
                        requested,
                        period,
                        source,
                        bars,
                        reading,
                        resonance: None,
                        backtest,
                        backtest_key: bt_key,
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
            Event::Intel(snapshot) => {
                self.intel.insert(snapshot.asset.clone(), snapshot);
            }
            Event::Scan(snap) => {
                // High-frequency background verification: settle open records & log qualified 1H/4H opportunities!
                let p_lbl = calibration::period_slot_label(snap.period);
                if !snap.recent_bars.is_empty() {
                    let _ = self.ledger.update_with_bars(
                        &snap.asset,
                        p_lbl,
                        &snap.recent_bars,
                        snap.updated_stamp,
                    );
                }
                if snap.opportunity.is_some() {
                    let _ = self.ledger.record_scan_opportunity(&snap);
                }
                // Keep home radar pill preferring 4H (or whichever scan has an active opportunity).
                let replace_radar = snap.period == Period::FourHours
                    || self
                        .scan_results
                        .get(&snap.asset)
                        .is_none_or(|old| old.opportunity.is_none() && snap.opportunity.is_some());
                if replace_radar {
                    self.scan_results.insert(snap.asset.clone(), snap);
                    self.maybe_notify_opportunity();
                }
            }
            Event::Chart {
                revision,
                missing,
                requested,
                source,
                asset,
                candles,
                error,
            } if lock_mut(&self.selection).accepts_chart(&asset, &requested, revision) =>
            {
                self.chart_feed_error = error;
                if missing {
                    self.chart.mark_missing();
                    self.chart_plan_cache_key = None;
                    self.chart_plan_cache = None;
                    if lock_mut(&self.selection).live_chart == Some(self.paper_ui.live_chart_route())
                        && self.paper_ui.current_symbol() == asset
                    {
                        self.paper_ui.mark_missing_instrument();
                    }
                    return;
                }
                let cache = self.dashboard_tab != DashboardTab::Live && candles.len() >= 20;
                self.chart.update(source.clone(), candles);
                if cache {
                    self.chart_history_cache.insert(
                        (asset, self.chart_period.id()),
                        (source, self.chart.candles().to_vec()),
                    );
                }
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
            self.status = format!("正在连接 {}…", self.preferred);
            let mut selection = lock_mut(&self.selection);
            selection.preferred = self.preferred.clone();
            selection.actual.clear();
            if selection.live_chart.is_none() {
                self.chart.clear();
                selection.chart_revision += 1;
            }
        }
        self.view = view;
        self.page = 0;
        self.collapse_holding();
    }

    fn set_config(&mut self, next: Value) {
        self.config = next;
        self.cache.rebuild(&self.config);
    }

    fn sync_market_assets(&self) {
        let mut merged = self.cache.assets.clone();
        for sym in self.paper_ui.tracked_symbols() {
            if !merged.iter().any(|a| a.eq_ignore_ascii_case(&sym)) {
                merged.push(sym);
            }
        }
        lock_mut(&self.selection).assets = merged;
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
            && !self.calibration_open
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

    fn mini_page_capacity(total: usize, monitor_width: f32) -> (usize, f32) {
        let controls_width = 3.0 * WINDOW_BUTTON_WIDTH + 6.0;
        let lead_width = 24.0;
        let max_width = (monitor_width - 24.0).clamp(360.0, 1280.0);
        let min_tile_w = 154.0_f32;
        if total == 0 {
            return (1, max_width);
        }
        let avail_no_pager = (max_width - lead_width - controls_width).max(min_tile_w);
        let fit_no_pager = ((avail_no_pager / min_tile_w).floor() as usize).clamp(1, PAGE);
        if total <= fit_no_pager {
            return (fit_no_pager, max_width);
        }
        let pager_width = 48.0;
        let avail_with_pager = (max_width - lead_width - pager_width - controls_width).max(min_tile_w);
        let fit_with_pager = ((avail_with_pager / min_tile_w).floor() as usize).clamp(1, PAGE);
        (fit_with_pager, max_width)
    }

    fn mini_page_assets(&mut self, monitor_width: f32) -> (Vec<String>, usize) {
        let assets = self.scoped_assets();
        let (per_page, _) = Self::mini_page_capacity(assets.len(), monitor_width);
        let pages = assets.len().div_ceil(per_page).max(1);
        self.page = self.page.min(pages - 1);
        (
            assets
                .into_iter()
                .skip(self.page * per_page)
                .take(per_page)
                .collect(),
            pages,
        )
    }

    fn mini_layout(&self, assets: &[String], pages: usize, monitor_width: f32) -> MiniLayout {
        let controls_width = 3.0 * WINDOW_BUTTON_WIDTH + 6.0;
        let pager_width = if pages > 1 { 48.0 } else { 0.0 };
        let lead_width = 24.0;
        let max_width = (monitor_width - 24.0).clamp(360.0, 1280.0);
        if assets.is_empty() {
            return MiniLayout {
                width: (lead_width + 170.0 + controls_width).min(max_width),
                height: TITLE_HEIGHT,
                pager_width: 0.0,
            };
        }
        let available = (max_width - lead_width - pager_width - controls_width).max(120.0);
        let tile_width = (available / assets.len() as f32).clamp(154.0, 178.0).floor();
        let width = (lead_width + tile_width * assets.len() as f32 + pager_width + controls_width)
            .min(max_width);
        MiniLayout {
            width,
            height: TITLE_HEIGHT,
            pager_width,
        }
    }

    fn mini_geometry(&mut self, ctx: &egui::Context, place: bool) {
        let scale = ctx.zoom_factor().max(0.1);
        let monitor = ctx
            .input(|input| input.viewport().monitor_size)
            .map(|size| size * scale)
            .unwrap_or(Vec2::new(1280.0, 800.0));
        let (assets, pages) = self.mini_page_assets(monitor.x);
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
            let clamped = egui::pos2(
                position.x.clamp(0.0, (monitor.x - layout.width).max(0.0)),
                position.y.clamp(0.0, (monitor.y - layout.height).max(0.0)),
            );
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(
                (clamped.to_vec2() / scale).to_pos2(),
            ));
        } else if let Some(outer) = ctx.input(|input| input.viewport().outer_rect) {
            let outer_x = outer.min.x * scale;
            let outer_y = outer.min.y * scale;
            let max_x = (monitor.x - layout.width).max(0.0);
            if outer_x > max_x + 1.0 {
                let clamped = egui::pos2(max_x, outer_y.clamp(0.0, (monitor.y - layout.height).max(0.0)));
                ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(
                    (clamped.to_vec2() / scale).to_pos2(),
                ));
            }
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
        self.compact_popover_rect = None;
        self.popover_blur_applied = false;
        ctx.set_zoom_factor(1.0);
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(
            Vec2::new(180.0, TITLE_HEIGHT),
        ));
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
            egui::WindowLevel::AlwaysOnTop,
        ));
        self.mini_geometry(ctx, true);
    }

    fn restored_window_rect(
        saved: Option<(egui::Pos2, Vec2)>,
        monitor: Vec2,
    ) -> (egui::Pos2, Vec2) {
        let min_size = Vec2::from(DASHBOARD_MIN_SIZE);
        let safe_top = if cfg!(target_os = "macos") { 28.0 } else { 0.0 };
        let avail_w = monitor.x.max(320.0);
        let avail_h = (monitor.y - safe_top).max(320.0);
        let raw_size = saved.map(|(_, size)| size).unwrap_or(min_size);
        let size = Vec2::new(
            raw_size.x.max(min_size.x).min(avail_w),
            raw_size.y.max(min_size.y).min(avail_h),
        );
        let default_pos = egui::pos2(
            ((monitor.x - size.x) * 0.5).max(0.0),
            (safe_top + (avail_h - size.y) * 0.5).max(safe_top),
        );
        let pos = match saved {
            Some((pos, _))
                if pos.x.is_finite()
                    && pos.y.is_finite()
                    && (pos.x < -size.x * 0.25
                        || pos.x >= monitor.x
                        || pos.y < -size.y * 0.25
                        || pos.y >= monitor.y) =>
            {
                // Window belongs to an external secondary display; keep its coordinates intact.
                pos
            }
            Some((pos, _)) if pos.x.is_finite() && pos.y.is_finite() => {
                let max_x = (monitor.x - size.x).max(0.0);
                let max_y = (monitor.y - size.y).max(safe_top);
                egui::pos2(pos.x.clamp(0.0, max_x), pos.y.clamp(safe_top, max_y))
            }
            _ => default_pos,
        };
        (pos, size)
    }

    fn restore(&mut self, ctx: &egui::Context) {
        let scale = ctx.zoom_factor();
        self.compact_position = ctx.input(|input| {
            input
                .viewport()
                .outer_rect
                .map(|rect| (rect.min.to_vec2() * scale).to_pos2())
        });
        let monitor = ctx
            .input(|input| input.viewport().monitor_size)
            .map(|size| size * scale)
            .unwrap_or(Vec2::new(1440.0, 900.0));
        let (position, size) = Self::restored_window_rect(self.normal, monitor);
        self.normal = Some((position, size));
        self.compact = false;
        self.compact_popover_rect = None;
        self.popover_blur_applied = false;
        // Order matters on macOS AppKit: set MinInnerSize & InnerSize FIRST so the window frame has
        // its full restored height before OuterPosition converts top-left coordinates to Cocoa's
        // bottom-left origin; otherwise setContentSize grows upward and pushes the top off-screen.
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(
            Vec2::from(DASHBOARD_MIN_SIZE) / scale,
        ));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size / scale));
        ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(
            (position.to_vec2() / scale).to_pos2(),
        ));
        self.zoomed = self.zoom_before_compact;
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(self.zoomed));
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(if self.topmost {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        }));
        ctx.request_repaint();
    }

    fn zoom(&mut self, ctx: &egui::Context) {
        if !self.zoomed {
            self.remember_window(ctx);
        }
        self.zoomed = !self.zoomed;
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(self.zoomed));
    }

    fn titlebar(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        window: egui::Rect,
        left_x: f32,
        right_x: f32,
    ) {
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
            egui::pos2(left_x, window.top() + 6.0),
            egui::pos2(right_x.max(left_x + 240.0), window.top() + TITLE_HEIGHT + 2.0),
        );
        let controls_right = bar_rect.right() - 4.0;
        let drag = egui::Rect::from_min_max(
            bar_rect.min,
            egui::pos2(controls_right - 3.0 * WINDOW_BUTTON_WIDTH, bar_rect.bottom()),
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
        let dot_pos = egui::pos2(bar_rect.left() + 58.0, bar_rect.center().y);
        ui.painter()
            .circle_filled(dot_pos, 5.2, with_alpha(live_color, 38));
        ui.painter().circle_filled(dot_pos, 2.7, live_color);
        ui.painter().galley(
            egui::pos2(
                dot_pos.x + 10.0,
                dot_pos.y - status_galley.size().y * 0.5,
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
    fn sync_chart_route(&mut self) {
        if !self.chart_fullscreen || self.dashboard_tab != DashboardTab::Live {
            self.scanner_preview = None;
        }
        let live = (self.dashboard_tab == DashboardTab::Live)
            .then(|| self.scanner_preview.unwrap_or_else(|| self.paper_ui.live_chart_route()));
        let proxy = analysis::normalize_proxy_url(&self.ai_proxy_override);
        let changed = lock_mut(&self.selection).set_chart_route(live, proxy);
        if changed {
            self.chart.clear();
            self.chart_feed_error = None;
            self.chart_plan_cache_key = None;
            self.chart_plan_cache = None;
        }
        if live.is_some() && self.scanner_preview.is_none() {
            let sym = self.paper_ui.current_symbol();
            if sym != self.chart_asset && model::valid_asset(&sym) {
                self.select_chart_asset(&sym);
            }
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
        self.chart_feed_error = None;
        self.chart_asset = base.into();
        self.dismissed_opportunity_key = None;
        self.chart_plan_cache_key = None;
        self.chart_plan_cache = None;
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
        self.chart_feed_error = None;
        self.chart_period = period;
        self.chart_plan_cache_key = None;
        self.chart_plan_cache = None;
        self.resonance_period_idx = match period {
            Period::FourHours => 1,
            Period::Day | Period::FourDays => 2,
            Period::Week => 3,
            Period::Month | Period::FourMonths | Period::Year => 4,
            _ => 0,
        };
        self.chart.clear();
        if let Some((src, cached)) = self
            .chart_history_cache
            .get(&(self.chart_asset.clone(), period.id()))
            .filter(|_| self.dashboard_tab != DashboardTab::Live)
            .cloned()
        {
            self.chart.update(src, cached);
        }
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
            if self.scanner_preview.is_none() {
                next["_chart_asset"] = json!(self.chart_asset);
            }
            next["_chart_period"] = json!(self.chart_period.id());
            next["_chart_log_scale"] = json!(self.chart_log_scale);
            next["_live_chart_height"] = json!(self.live_chart_height.round());
            next["_live_password"] = json!(self.live_password);
            next["_chart_ema_layers"] = json!(self.ema_layers.to_array());
            next["_alert_notify"] = json!(self.alert_notify);
            next["_trade_direction"] = json!(self.trade_direction.id());
            next["_ai_proxy"] = json!(self.ai_proxy_override.trim());
            match model::save(&next) {
                Ok(()) => self.config = next,
                Err(error) => self.notice = Some(format!("保存图表设置失败：{error}")),
            }
        }
    }

    fn set_trade_direction(&mut self, dir: resonance::TradeDirection) {
        if self.trade_direction != dir {
            self.trade_direction = dir;
            self.chart_plan_cache_key = None;
            self.recompute_resonance();
            self.save_chart_preferences();
        }
    }

    fn direction_toggle_buttons(
        &mut self,
        ui: &mut egui::Ui,
        origin_x: f32,
        origin_y: f32,
        btn_h: f32,
    ) -> f32 {
        let mut chosen = self.trade_direction;
        let btn_w = 40.0;
        for (idx, dir) in resonance::TradeDirection::ALL.into_iter().enumerate() {
            let accent = if dir.is_short() { LOSS } else { GAIN };
            let active = chosen == dir;
            let btn = egui::Button::new(
                RichText::new(dir.label())
                    .size(10.5)
                    .strong()
                    .color(if active { accent } else { DIM }),
            )
            .fill(if active { with_alpha(accent, 42) } else { WELL })
            .stroke(Stroke::new(
                1.0_f32,
                if active {
                    with_alpha(accent, 195)
                } else {
                    BORDER_SUBTLE
                },
            ))
            .corner_radius(6.5);
            let rect = egui::Rect::from_min_size(
                egui::pos2(origin_x + idx as f32 * (btn_w + 3.0), origin_y),
                Vec2::new(btn_w, btn_h),
            );
            if ui
                .put(rect, btn)
                .on_hover_text(if dir.is_short() {
                    "切换至「做空」技术分析视角：联动威科夫下破目标、多维度共振做空评估、挂空/上方止损/下看止盈与 K 线计划线"
                } else {
                    "切换至「做多」技术分析视角：联动威科夫上破目标、多维度共振做多评估、低吸/防守止损/止盈与 K 线计划线"
                })
                .clicked()
            {
                chosen = dir;
            }
        }
        self.set_trade_direction(chosen);
        btn_w * 2.0 + 3.0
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
            if self.dashboard_tab == DashboardTab::Live && self.scanner_preview.is_none() {
                self.paper_ui.sync_symbol_from_chart(&asset);
                self.sync_chart_route();
            } else {
                self.select_chart_asset(&asset);
            }
        }
        let dir_x = bounds.min.x + 320.0 + icon_offset;
        if dir_x + 88.0 < bounds.right() - 175.0 {
            self.direction_toggle_buttons(ui, dir_x, bounds.min.y + 12.0, 22.0);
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
        let plot_top = if self.projection.enabled { 108.0 } else { 80.0 };
        let plot = canvas.rect(
            16.0,
            plot_top,
            bounds.width() - 107.0,
            (bounds.height() - plot_top - 67.0).max(110.0),
        );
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
        let quote = self.quote_for(&self.chart_asset);
        let hist_count = self.chart.candles().len();
        let hist_note = if hist_count >= 20 {
            format!(" · 历史 {hist_count} 根")
        } else {
            String::new()
        };
        let status = if let Some(error) = &self.chart_error {
            error.clone()
        } else if let Some(reason) = &self.chart_feed_error {
            reason.clone()
        } else if self.chart.source().is_empty() {
            format!("{} K 线", period.label())
        } else if self.chart_asset == "USDT" {
            format!(
                "{} K 线 · {} · 人民币参考折算",
                period.label(),
                self.chart.source()
            )
        } else if let Some(quote) = quote.filter(|_| self.dashboard_tab != DashboardTab::Live) {
            format!(
                "{} · {} · 24h {:+.2}% · 高 {} · 低 {}{hist_note}",
                period.label(),
                self.chart.source(),
                quote.change,
                chart::price(quote.high),
                chart::price(quote.low)
            )
        } else {
            format!("{} K 线 · {}{hist_note}", period.label(), self.chart.source())
        };
        let status_painter =
            canvas
                .painter
                .with_clip_rect(canvas.rect(17.0, 38.0, (bounds.width() - 418.0).max(60.0), 20.0));
        status_painter.text(
            canvas.pos(17.0, 41.0),
            egui::Align2::LEFT_TOP,
            status,
            egui::FontId::proportional(11.0),
            DIM,
        );
        let active_emas = self.ema_layers.active_count();
        let ema_label = match active_emas {
            0 | chart::EmaLayers::TOTAL => "EMA".to_owned(),
            n => format!("EMA({n})"),
        };
        let ema_btn = if active_emas > 0 {
            primary_action(&ema_label)
        } else {
            action(&ema_label)
        };
        let ema_resp = ui
            .put(
                canvas.rect(bounds.width() - 398.0, 38.0, 52.0, 21.0),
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
                canvas.rect(bounds.width() - 342.0, 38.0, 44.0, 21.0),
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
            0 | chart::StructureLayers::TOTAL => "结构线".to_owned(),
            n => format!("结构({n})"),
        };
        let struct_btn = if active_layers > 0 {
            primary_action(&struct_label)
        } else {
            action(&struct_label)
        };
        let struct_resp = ui
            .put(
                canvas.rect(bounds.width() - 294.0, 38.0, 62.0, 21.0),
                struct_btn,
            )
            .on_hover_text("独立控制威科夫箱体、平行通道中轴、FVG 缺口、双菲波PRZ红框、扩散楔形、沃尔夫浪(1–5)与 1-4 EPA");
        let struct_popup_id = ui.make_persistent_id("chart structure layers");
        if struct_resp.clicked() {
            ui.memory_mut(|mem| mem.toggle_popup(struct_popup_id));
        }
        let (has_box, has_channel, has_fvg, has_prz, has_wedge, has_wolfe) = self.chart.layer_status();
        let active_tp = self.active_chart_trade_plan();
        let has_trade_plan = active_tp.is_some();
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
                    &mut self.structure_layers.dual_fib_prz,
                    Color32::from_rgb(239, 68, 68),
                    "双菲波共振 (PRZ红框)",
                    has_prz,
                );
                layer_row(
                    &mut self.structure_layers.trade_plan,
                    GAIN,
                    "挂单点位计划 (现货低吸/防守/止盈)",
                    has_trade_plan,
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
                canvas.rect(bounds.width() - 228.0, 38.0, 66.0, 21.0),
                action("行情分析"),
            )
            .clicked()
        {
            self.analysis.open = true;
        }
        let proj_btn = if self.projection.enabled {
            primary_action("推演")
        } else {
            action("推演")
        };
        if ui
            .put(
                canvas.rect(bounds.width() - 158.0, 38.0, 50.0, 21.0),
                proj_btn,
            )
            .on_hover_text("开启/关闭右侧未来走势推演（看涨 / 震荡 / 看跌三情景路径、失效位与目标位）")
            .clicked()
        {
            self.projection.enabled = !self.projection.enabled;
            if self.projection.enabled {
                self.projection.mode = match self.trade_direction {
                    resonance::TradeDirection::Long => chart::ProjectionMode::Bullish,
                    resonance::TradeDirection::Short => chart::ProjectionMode::Bearish,
                };
            }
        }

        // Compact "走势推演" Scenario Bar when projection is enabled
        if self.projection.enabled {
            let bar_rect = canvas.rect(16.0, 80.0, (bounds.width() - 32.0).max(200.0), 24.0);
            canvas.recessed(16.0, 80.0, bar_rect.width(), 24.0, 7.0);
            ui.scope_builder(
                egui::UiBuilder::new().max_rect(bar_rect.shrink2(Vec2::new(6.0, 2.0))),
                |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(egui::RichText::new("走势推演").size(11.0).strong().color(INK));
                        for mode in chart::ProjectionMode::ALL {
                            let active = self.projection.mode == mode;
                            let accent = match mode {
                                chart::ProjectionMode::Bullish => GAIN,
                                chart::ProjectionMode::Range => ACCENT_CYAN,
                                chart::ProjectionMode::Bearish => LOSS,
                            };
                            let btn = egui::Button::new(
                                egui::RichText::new(mode.label())
                                    .size(11.0)
                                    .strong()
                                    .color(if active { accent } else { DIM }),
                            )
                            .fill(if active {
                                with_alpha(accent, 34)
                            } else {
                                Color32::TRANSPARENT
                            })
                            .stroke(if active {
                                Stroke::new(1.0_f32, with_alpha(accent, 140))
                            } else {
                                Stroke::NONE
                            })
                            .corner_radius(5.0);
                            if ui.add_sized(Vec2::new(42.0, 19.0), btn).clicked() {
                                self.projection.mode = mode;
                            }
                        }
                        ui.checkbox(
                            &mut self.projection.overlay_all,
                            egui::RichText::new("叠加对比").size(11.0).color(DIM),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let ahead = self.projection.bars_ahead;
                            let span_txt = if let Some(last_ts) = self.chart.latest_bar_stamp() {
                                let end_ts = last_ts + period.duration_ms() * ahead as i64;
                                format!(
                                    "{} - {} · 未来 {ahead} 根",
                                    beijing(last_ts, "%m/%d %H:%M"),
                                    beijing(end_ts, "%m/%d %H:%M")
                                )
                            } else {
                                format!("未来 {ahead} 根")
                            };
                            ui.label(egui::RichText::new(span_txt).size(10.5).color(MUTED));
                        });
                    });
                },
            );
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
            active_tp.as_ref(),
            self.projection,
        );

        // Bottom Spot Strategy Strip tailored to the currently viewed K-line period (4H / 1D / 1W / 1M / etc.)
        let strip_y = bounds.height() - 37.0;
        let strip_w = (bounds.width() - 32.0).max(200.0);
        let strip_rect = canvas.rect(16.0, strip_y, strip_w, 29.0);
        canvas.recessed(16.0, strip_y, strip_w, 29.0, 9.0);
        let toggle_w = 78.0;
        let cal_btn_w = 46.0;
        let paper_btn_w = 60.0;
        let toggle_rect = egui::Rect::from_min_size(
            egui::pos2(strip_rect.right() - toggle_w - 6.0, strip_rect.top() + 4.0),
            Vec2::new(toggle_w, 21.0),
        );
        let cal_btn_rect = egui::Rect::from_min_size(
            egui::pos2(toggle_rect.left() - cal_btn_w - 5.0, strip_rect.top() + 4.0),
            Vec2::new(cal_btn_w, 21.0),
        );
        let paper_btn_rect = egui::Rect::from_min_size(
            egui::pos2(cal_btn_rect.left() - paper_btn_w - 5.0, strip_rect.top() + 4.0),
            Vec2::new(paper_btn_w, 21.0),
        );
        if let Some(ref tp) = active_tp {
            use resonance::SpotMode;
            let mode_color = match tp.mode {
                SpotMode::TrendBuy => GAIN,
                SpotMode::RangeAccumulate | SpotMode::ShortRange => ACCENT_LAVENDER,
                SpotMode::BearDefense | SpotMode::ShortCounter => ACCENT_AMBER,
                SpotMode::ShortTrend => LOSS,
            };
            let pill_txt = format!("{}·{} {}", period.label(), tp.horizon.label(), tp.mode.label());
            let mut sx = strip_rect.left() + 8.0;
            let pw = canvas.pill_at(
                egui::pos2(sx, strip_rect.top() + 5.0),
                &pill_txt,
                mode_color,
                with_alpha(mode_color, 26),
                with_alpha(mode_color, 130),
            );
            sx += pw + 10.0;
            let summary_line = match tp.mode {
                SpotMode::TrendBuy => format!(
                    "一档低吸({:.0}%) {} · 二档补(+{:.0}%) {} · {} {} · 止盈 T1 {} → T2 {}（上限{:.0}%）",
                    tp.probe_pct,
                    chart::price(tp.ambush_entry),
                    tp.add_pct,
                    chart::price(tp.defense_add),
                    if tp.horizon.is_long_term() { "宽防守" } else { "防守" },
                    chart::price(tp.stop_loss),
                    chart::price(tp.take_profit_1),
                    chart::price(tp.take_profit_2),
                    tp.max_pct,
                ),
                SpotMode::RangeAccumulate => format!(
                    "箱底低吸({:.0}%) {} · 插针补(+{:.0}%) {} · 破箱防守 {} · 高抛 T1 {} → 突破 T2 {}（上限{:.0}%）",
                    tp.probe_pct,
                    chart::price(tp.ambush_entry),
                    tp.add_pct,
                    chart::price(tp.defense_add),
                    chart::price(tp.stop_loss),
                    chart::price(tp.take_profit_1),
                    chart::price(tp.take_profit_2),
                    tp.max_pct,
                ),
                SpotMode::BearDefense => format!(
                    "偏空防守：反抽减仓 {} · 左侧接货({:.0}%) {} · 深跌黄金坑(+{:.0}%) {} · 站回 {} 转强",
                    chart::price(tp.take_profit_1),
                    tp.probe_pct,
                    chart::price(tp.ambush_entry),
                    tp.add_pct,
                    chart::price(tp.defense_add),
                    chart::price(tp.confirm_entry),
                ),
                SpotMode::ShortTrend => format!(
                    "反弹挂空({:.0}%) {} · 二档加空(+{:.0}%) {} · 上方止损 {} · 空单止盈 T1 {} → T2 {}（上限{:.0}%）",
                    tp.probe_pct,
                    chart::price(tp.ambush_entry),
                    tp.add_pct,
                    chart::price(tp.defense_add),
                    chart::price(tp.stop_loss),
                    chart::price(tp.take_profit_1),
                    chart::price(tp.take_profit_2),
                    tp.max_pct,
                ),
                SpotMode::ShortRange => format!(
                    "箱顶挂空({:.0}%) {} · 插针加空(+{:.0}%) {} · 破顶止损 {} · 箱底止盈 T1 {} → 破位 T2 {}（上限{:.0}%）",
                    tp.probe_pct,
                    chart::price(tp.ambush_entry),
                    tp.add_pct,
                    chart::price(tp.defense_add),
                    chart::price(tp.stop_loss),
                    chart::price(tp.take_profit_1),
                    chart::price(tp.take_profit_2),
                    tp.max_pct,
                ),
                SpotMode::ShortCounter => format!(
                    "逆势做空警戒：强压轻试({:.0}%) {} · 扫高补空 {} · 严控止损 {} · 回踩止盈 T1 {}（破 {} 转空）",
                    tp.probe_pct,
                    chart::price(tp.ambush_entry),
                    chart::price(tp.defense_add),
                    chart::price(tp.stop_loss),
                    chart::price(tp.take_profit_1),
                    chart::price(tp.confirm_entry),
                ),
            };
            let max_text_w = (paper_btn_rect.left() - sx - 8.0).max(60.0);
            canvas.detail_at(
                egui::pos2(sx, strip_rect.top() + 7.5),
                &summary_line,
                INK,
                max_text_w,
            );
            let is_live_tab = self.dashboard_tab == DashboardTab::Live;
            let preview = self.scanner_preview.is_some();
            let plan_btn_lbl = if preview { "仅预览" } else if is_live_tab { "填入实盘" } else { "模拟下单" };
            let plan_btn_tip = if preview {
                "榜单市场与下单市场不同，退出全屏后恢复下单市场"
            } else if is_live_tab {
                "将当前交易计划的币种、方向与参考入场价一键带入下方实盘下单表单（仍需二次确认）"
            } else {
                "将当前交易计划的币种、方向、入场位、止损与止盈一键带入模拟盘下单表单"
            };
            let paper_resp = ui
                .put(paper_btn_rect, action(plan_btn_lbl))
                .on_hover_text(plan_btn_tip);
            if !preview && paper_resp.clicked() {
                let sym = self.chart_asset.clone();
                let note = format!("{}·{}", period.label(), tp.mode.label());
                if is_live_tab {
                    self.paper_ui.prefill_live_from_plan(
                        &sym,
                        tp.is_short(),
                        Some(tp.ambush_entry),
                        Some(tp.stop_loss),
                        Some(tp.take_profit_1),
                        &note,
                    );
                } else {
                    self.paper_ui.prefill_from_plan(
                        &sym,
                        tp.is_short(),
                        Some(tp.ambush_entry),
                        tp.stop_loss,
                        tp.take_profit_1,
                        &note,
                    );
                    self.sync_market_assets();
                    self.dashboard_tab = DashboardTab::Paper;
                }
            }
            let slot_lbl = calibration::period_slot_label(period);
            let cal_active = self.ledger.active_profile(&self.chart_asset, slot_lbl).is_some();
            let surv_lbl = match self.ledger.survival.state() {
                calibration::SurvivalState::Terminated => "断供",
                calibration::SurvivalState::Critical => "濒危",
                _ if cal_active => "已校准",
                _ => "AI校准",
            };
            let cal_btn = if cal_active || self.ledger.survival.state() == calibration::SurvivalState::Thriving {
                primary_action(surv_lbl)
            } else {
                action(surv_lbl)
            };
            let cal_resp = ui
                .put(cal_btn_rect, cal_btn)
                .on_hover_text(format!(
                    "打开 Gemini AI 自养与盲测校准（当前：{} · 供养金 ${:.2}）",
                    self.ledger.survival.state().label(),
                    self.ledger.survival.balance_usd,
                ));
            if cal_resp.clicked() {
                self.open_calibration_modal(Some(self.resonance_period_idx.min(4)));
            }
            let btn_lbl = if self.structure_layers.trade_plan {
                "隐藏计划线"
            } else {
                "画上K线"
            };
            let btn = if self.structure_layers.trade_plan {
                primary_action(btn_lbl)
            } else {
                action(btn_lbl)
            };
            let btn_resp = ui
                .put(toggle_rect, btn)
                .on_hover_text("在当前周期 K 线图上直接显示或隐藏现货分批挂单点位计划");
            let toggle_hovered = btn_resp.hovered() || cal_resp.hovered() || paper_resp.hovered();
            if btn_resp.clicked() {
                self.structure_layers.trade_plan = !self.structure_layers.trade_plan;
            }
            if !toggle_hovered {
                let info_rect = egui::Rect::from_min_max(
                    strip_rect.min,
                    egui::pos2(paper_btn_rect.left() - 2.0, strip_rect.bottom()),
                );
                ui.interact(
                    info_rect,
                    ui.id().with(("chart spot strategy strip", period.id())),
                    egui::Sense::hover(),
                )
                .on_hover_ui(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} · {} {}（{} · {}）",
                            self.chart_asset,
                            period.label(),
                            tp.horizon.label(),
                            tp.horizon.holding_span(),
                            tp.mode.label(),
                        ))
                        .strong()
                        .color(mode_color),
                    );
                    ui.label(RichText::new(&tp.strategy_note).small().color(INK));
                    ui.separator();
                    ui.label(format!(
                        "① 一档挂单({:.0}%)：{}（{} · 盈亏比 {:.2}:1）",
                        tp.probe_pct,
                        chart::price(tp.ambush_entry),
                        tp.ambush_basis,
                        tp.ambush_rr,
                    ));
                    ui.label(format!(
                        "② 二档补仓(+{:.0}%)：{}（{}）",
                        tp.add_pct,
                        chart::price(tp.defense_add),
                        tp.defense_basis,
                    ));
                    ui.label(format!(
                        "③ 右侧确认位：{}（{} · 盈亏比 {:.2}:1）",
                        chart::price(tp.confirm_entry),
                        tp.confirm_basis,
                        tp.confirm_rr,
                    ));
                    ui.label(format!(
                        "④ 防守/止损：{} · 止盈/减仓 T1 {} → T2 {}",
                        chart::price(tp.stop_loss),
                        chart::price(tp.take_profit_1),
                        chart::price(tp.take_profit_2),
                    ));
                    if self.unlocked {
                        if let Some(eq) = self.portfolio_usd() {
                            ui.label(
                                RichText::new(format!(
                                    "现货仓位参考：一档 {:.0}% ≈ ${:.0} · 二档 +{:.0}% ≈ ${:.0} · 单币上限 {:.0}% ≈ ${:.0}",
                                    tp.probe_pct,
                                    eq * (tp.probe_pct / 100.0),
                                    tp.add_pct,
                                    eq * (tp.add_pct / 100.0),
                                    tp.max_pct,
                                    eq * (tp.max_pct / 100.0),
                                ))
                                .small()
                                .color(ACCENT_AMBER),
                            );
                        }
                    }
                });
            }
        } else {
            let hz = resonance::StrategyHorizon::from_period(period);
            canvas.detail_at(
                egui::pos2(strip_rect.left() + 10.0, strip_rect.top() + 7.5),
                format!(
                    "{} · {}（{}）：等待 K 线数据同步以生成对应周期现货挂单计划…",
                    period.label(),
                    hz.label(),
                    hz.holding_span(),
                ),
                MUTED,
                (strip_rect.width() - 20.0).max(80.0),
            );
        }
    }

    fn account_toolbar(
        &mut self,
        ui: &mut egui::Ui,
        canvas: &Board,
        ctx: &egui::Context,
        best_opp: Option<&(usize, String, resonance::EntryOpportunity)>,
        content_right: f32,
    ) {
        let bar_top = canvas.pos(0.0, 12.0).y;
        let bar = egui::Rect::from_min_max(
            egui::pos2(canvas.origin.x + DASHBOARD_GUTTER, bar_top),
            egui::pos2(content_right, bar_top + ROW_HEIGHT),
        );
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
        let radar_avail = mini_x - 8.0 - lx;
        if radar_avail >= 86.0 {
            let show_bell = radar_avail >= 120.0;
            let bell_w = if show_bell { 28.0 } else { 0.0 };
            let gap = if show_bell { 6.0 } else { 0.0 };
            let radar_w = (radar_avail - bell_w - gap).min(126.0);
            let radar_x = mini_x - 8.0 - radar_w;
            let radar_rect = egui::Rect::from_min_size(
                egui::pos2(radar_x, y),
                Vec2::new(radar_w, ROW_HEIGHT),
            );
            self.toolbar_radar(ui, canvas, radar_rect, best_opp);
            if show_bell {
                let bell_rect = egui::Rect::from_min_size(
                    egui::pos2(radar_x - gap - bell_w, y),
                    Vec2::new(bell_w, ROW_HEIGHT),
                );
                let bell_btn = if self.alert_notify {
                    primary_action("🔔")
                } else {
                    action("🔕")
                };
                if ui
                    .put(bell_rect, bell_btn)
                    .on_hover_text(if self.alert_notify {
                        "桌面弹窗 + 提示音已开启（点击静音）"
                    } else {
                        "桌面弹窗提醒已关闭（点击开启）"
                    })
                    .clicked()
                {
                    self.alert_notify = !self.alert_notify;
                    self.save_chart_preferences();
                }
            }
        }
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
            self.unlocked = !self.unlocked;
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
                "已隐藏资产估值，点击右上角「查看」显示",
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
            BADGE_WELL,
            ICON_SUBCARD,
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
        let quote = self.quote_for(asset);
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
        let Some(quote) = self.quote_for(&self.chart_asset) else {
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
        let monthly_bias = effective_bias(4);
        let weekly_bias = effective_bias(3).or(monthly_bias);
        let daily_bias = effective_bias(2).or(weekly_bias);
        let h4_bias = effective_bias(1).or(daily_bias);
        let macro_for = [h4_bias, daily_bias, weekly_bias, monthly_bias, None];

        let monthly_ch = self.wyckoff[4]
            .as_ref()
            .filter(matches)
            .and_then(|s| resonance::macro_channel_levels(&s.bars, true));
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
            (weekly_ch.or(monthly_ch), if weekly_ch.is_some() { "周K" } else { "月K" }),
            (monthly_ch, "月K"),
            (None, ""),
        ];
        let now_ms = chrono::Utc::now().timestamp_millis();
        let deriv = self
            .derivatives
            .get(&self.chart_asset)
            .filter(|d| now_ms.saturating_sub(d.updated_stamp) <= 300_000)
            .cloned();
        let labels = ["1H", "4H", "日K", "周K", "月K"];
        let mut to_record: Vec<(String, String, f64, resonance::Report)> = Vec::new();
        for i in 0..5 {
            if let Some(item) = self.wyckoff[i].as_mut() {
                if item.asset == self.chart_asset && item.requested == market {
                    let cal = self.ledger.active_profile(&self.chart_asset, labels[i]);
                    let ctx = resonance::AnalysisContext {
                        macro_bias: macro_for[i],
                        macro_channel: macro_channels[i].0,
                        macro_period: macro_channels[i].1,
                        derivatives: deriv.as_ref(),
                        use_log: i >= 2 || self.chart_log_scale,
                        calibration: cal,
                        direction: self.trade_direction,
                    };
                    item.resonance = resonance::analyze_with_context(
                        &item.bars,
                        &item.reading,
                        &ctx,
                        labels[i],
                    );
                    if let Some(ref rep) = item.resonance {
                        if rep.opportunity.is_some() {
                            if let Some(px) = item.bars.last().map(|b| b.close) {
                                to_record.push((
                                    self.chart_asset.clone(),
                                    labels[i].to_owned(),
                                    px,
                                    rep.clone(),
                                ));
                            }
                        }
                    }
                }
            }
        }
        for (asset, period_lbl, px, rep) in to_record {
            self.ledger
                .record_report_opportunity(&asset, &period_lbl, px, &rep, now_ms);
        }
        self.chart_plan_cache_key = None;
        self.maybe_notify_opportunity();
    }

    fn active_chart_trade_plan(&mut self) -> Option<resonance::TradePlan> {
        let market = self.wyckoff_market().to_owned();
        let live = self.dashboard_tab == DashboardTab::Live;
        let exact_slot = match self.chart_period {
            Period::Hour => Some(0),
            Period::FourHours => Some(1),
            Period::Day => Some(2),
            Period::Week => Some(3),
            Period::Month => Some(4),
            _ => None,
        }
        .filter(|_| !live);
        if let Some(slot) = exact_slot {
            if let Some(tp) = self.wyckoff[slot]
                .as_ref()
                .filter(|s| s.asset == self.chart_asset && s.requested == market)
                .and_then(|s| s.resonance.as_ref())
                .and_then(|r| r.plan.trade_plan.as_ref())
            {
                return Some(tp.clone());
            }
        }

        // Compute directly from the active chart's OWN candles (covers 4D / 4M / 1Y / 30m / 5m
        // and short-history Monthly charts with 4–23 bars, cached per closed bar).
        let candles = self.chart.candles();
        if candles.len() >= 4 {
            let key = (
                self.chart_asset.clone(),
                self.chart_period,
                self.chart.closed_key(),
                self.chart_log_scale,
                self.trade_direction,
            );
            if self.chart_plan_cache_key.as_ref() == Some(&key) {
                return self.chart_plan_cache.clone();
            }
            let matches = |s: &&WyckoffSnapshot| {
                !live && s.asset == self.chart_asset && s.requested == market
            };
            let parent_slot = match self.chart_period {
                Period::Second | Period::Minute | Period::FiveMinutes | Period::HalfHour | Period::Hour => Some(1),
                Period::FourHours => Some(2),
                Period::Day | Period::FourDays => Some(3),
                Period::Week => Some(4),
                Period::Month | Period::FourMonths | Period::Year => None,
            };
            let macro_bias = parent_slot.and_then(|slot| {
                let s = self.wyckoff[slot].as_ref().filter(matches)?;
                if s.reading.bias != wyckoff::Bias::Neutral {
                    Some(s.reading.bias)
                } else {
                    let t = wyckoff::macro_trend_bias(&s.bars);
                    (t != wyckoff::Bias::Neutral).then_some(t)
                }
            });
            let (macro_channel, macro_period) = match parent_slot {
                Some(slot) => {
                    let lbl = ["1H", "4H", "日K", "周K", "月K"][slot];
                    let ch = self.wyckoff[slot]
                        .as_ref()
                        .filter(matches)
                        .and_then(|s| resonance::macro_channel_levels(&s.bars, slot >= 2 || self.chart_log_scale));
                    (ch, lbl)
                }
                None => (None, ""),
            };
            let now_ms = chrono::Utc::now().timestamp_millis();
            let deriv = self
                .derivatives
                .get(&self.chart_asset)
                .filter(|d| now_ms.saturating_sub(d.updated_stamp) <= 300_000)
                .cloned();
            let cal = self
                .ledger
                .active_profile(&self.chart_asset, calibration::period_slot_label(self.chart_period));
            let ctx = resonance::AnalysisContext {
                macro_bias,
                macro_channel,
                macro_period,
                derivatives: deriv.as_ref(),
                use_log: resonance::StrategyHorizon::from_period(self.chart_period).is_long_term()
                    || self.chart_log_scale,
                calibration: cal,
                direction: self.trade_direction,
            };
            let computed = resonance::chart_trade_plan(candles, self.chart_period, &ctx);
            self.chart_plan_cache_key = Some(key);
            self.chart_plan_cache = computed.clone();
            return computed;
        }

        // Fallback while chart candles are still loading: use matching Wyckoff slot or macro fallback.
        if let Some(slot) = exact_slot {
            if let Some(snap) = self.wyckoff[slot]
                .as_ref()
                .filter(|s| s.asset == self.chart_asset && s.requested == market)
            {
                let ctx = resonance::AnalysisContext {
                    use_log: slot >= 2 || self.chart_log_scale,
                    direction: self.trade_direction,
                    ..Default::default()
                };
                if let Some(tp) = resonance::chart_trade_plan(&snap.bars, snap.period, &ctx) {
                    return Some(tp);
                }
            }
        }
        None
    }

    fn maybe_notify_opportunity(&mut self) {
        if !self.alert_notify {
            return;
        }
        let Some((_, asset, opp)) = self.best_entry_opportunity() else {
            return;
        };
        let key = format!("{asset}:{}:{}:{:?}", opp.period, opp.bullish, opp.tier);
        let now = Instant::now();
        if self
            .notified_keys
            .get(&key)
            .is_some_and(|t| now.duration_since(*t) < Duration::from_secs(1800))
        {
            return;
        }
        self.notified_keys.insert(key, now);
        let tag = if opp.tier == resonance::OpportunityTier::Confirmed {
            "★ 全维 6/6 好机会"
        } else {
            "⚡ 准备试仓预警"
        };
        notify::send(
            &format!("虚拟日记 · {tag}"),
            &format!("[{asset}] {}", opp.headline),
            &opp.action_summary,
            true,
        );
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
        let live_price = self.quote_for(&self.chart_asset).map(|q| q.price);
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
        let mode_rect = egui::Rect::from_min_size(egui::pos2(hx, hy), Vec2::new(142.0, 24.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(mode_rect), |ui| {
            egui::ComboBox::from_id_salt("home analysis mode")
                .width(142.0)
                .selected_text(
                    RichText::new(self.home_analysis_mode.label())
                        .size(12.5)
                        .strong()
                        .color(ACCENT_LAVENDER),
                )
                .show_ui(ui, |ui| {
                    for option in HomeAnalysisMode::ALL {
                        ui.selectable_value(&mut self.home_analysis_mode, option, option.label());
                    }
                });
        });
        hx += 150.0;

        // Homepage Long / Short directional selector linked to ALL technical analysis data
        hx += self.direction_toggle_buttons(ui, hx, hy + 1.0, 22.0) + 8.0;

        if !instrument.is_empty() {
            icons::paint(
                &canvas.painter,
                egui::pos2(hx + 8.0, hy + 12.0),
                8.0,
                &self.chart_asset,
                BADGE_WELL,
                ICON_SUBCARD,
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
            hx += pill_w + 8.0;
        }

        if self.home_analysis_mode == HomeAnalysisMode::Resonance {
            for (idx, label) in ["1H", "4H", "日K", "周K", "月K"].into_iter().enumerate() {
                let active = self.resonance_period_idx == idx;
                let btn = egui::Button::new(
                    RichText::new(label)
                        .size(10.0)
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
                        egui::Rect::from_min_size(egui::pos2(hx, hy + 1.5), Vec2::new(28.0, 21.0)),
                        btn,
                    )
                    .clicked()
                {
                    self.resonance_period_idx = idx;
                }
                hx += 30.0;
            }
            hx += 4.0;
        }

        let overview_w = 72.0;
        let overview_x = panel.right() - 14.0 - overview_w;
        let cal_w = 78.0;
        let cal_x = overview_x - 6.0 - cal_w;
        // Compact live Crypto Microstructure + Liquidation Spike + News Minefield badge
        let intel_avail = cal_x - hx - 8.0;
        if intel_avail >= 74.0 {
            let intel_ref = self.intel.get(&self.chart_asset);
            let deriv_ref = self.derivatives.get(&self.chart_asset);
            let liq_spike_long = intel_ref
                .and_then(|it| it.liquidations.as_ref())
                .is_some_and(|l| l.long_spike);
            let liq_spike_short = intel_ref
                .and_then(|it| it.liquidations.as_ref())
                .is_some_and(|l| l.short_spike);
            let minefield = intel_ref.and_then(|it| it.minefield_warning.as_deref());
            let (badge_txt, badge_col) = if minefield.is_some() {
                ("⚠ 消息雷区", ALERT)
            } else if liq_spike_long {
                ("⚡ 多爆尖峰·SC", GAIN)
            } else if liq_spike_short {
                ("⚡ 轧空尖峰", ACCENT_AMBER)
            } else if let Some(d) = deriv_ref
                .filter(|d| d.orderbook_imbalance.is_some() || d.top_ls_ratio.is_some())
            {
                if d.orderbook_imbalance.is_some_and(|v| v >= 0.18) {
                    ("盘口买优·平稳", GAIN)
                } else if d.orderbook_imbalance.is_some_and(|v| v <= -0.18) {
                    ("盘口卖压·平稳", LOSS)
                } else {
                    ("情报·盘口平稳", ACCENT_CYAN)
                }
            } else if intel_ref.is_some() {
                ("消息面平稳", ACCENT_CYAN)
            } else {
                ("情报同步中", MUTED)
            };
            let badge_w = intel_avail.min(96.0);
            let badge_rect = egui::Rect::from_min_size(
                egui::pos2(cal_x - 6.0 - badge_w, hy + 1.5),
                Vec2::new(badge_w, 22.0),
            );
            let mut tip_lines = Vec::new();
            if let Some(d) = deriv_ref {
                if let Some(imb) = d.orderbook_imbalance {
                    tip_lines.push(format!(
                        "📊 前20档盘口失衡：{:+.1}%（正=买盘强，负=卖压重）",
                        imb * 100.0
                    ));
                }
                if let Some(top) = d.top_ls_ratio {
                    tip_lines.push(format!("🐋 大户多空持仓比：{top:.2}"));
                }
                if let Some(g) = d.global_ls_ratio {
                    tip_lines.push(format!("👥 全网账户多空比：{g:.2}"));
                }
            }
            if let Some(it) = intel_ref {
                if it.updated_ms > 0 {
                    tip_lines.push(format!("🕒 情报更新时间：{}", beijing(it.updated_ms, "%H:%M:%S")));
                }
                if let Some(ref liq) = it.liquidations {
                    tip_lines.push(format!(
                        "💥 1H 合约爆仓({})：多爆 ${:.1}k / 空爆 ${:.1}k（4H：多 ${:.1}k / 空 ${:.1}k）",
                        liq.source,
                        liq.long_liq_usd_1h / 1_000.0,
                        liq.short_liq_usd_1h / 1_000.0,
                        liq.long_liq_usd_4h / 1_000.0,
                        liq.short_liq_usd_4h / 1_000.0,
                    ));
                    if let Some(sc) = liq.sc_hint() {
                        tip_lines.push(sc);
                    }
                }
                if let Some(ref warn) = it.minefield_warning {
                    tip_lines.push(format!("⚠ 消息面雷区预警：{warn}"));
                }
                for item in it.items.iter().take(5) {
                    let imp = if item.high_impact { "[高影响]" } else { "" };
                    tip_lines.push(format!(
                        "• [{}·{}{imp}] {}",
                        item.source,
                        item.sentiment.label(),
                        item.title
                    ));
                }
            }
            if tip_lines.is_empty() {
                tip_lines.push("正在后台拉取盘口深度、大户多空比、爆仓单流与币圈快讯…".into());
            }
            let pill_btn = egui::Button::new(RichText::new(badge_txt).size(9.5).color(badge_col))
                .fill(with_alpha(badge_col, 24))
                .stroke(Stroke::new(1.0_f32, with_alpha(badge_col, 130)))
                .corner_radius(8.0);
            let _ = ui
                .put(badge_rect, pill_btn)
                .on_hover_text(tip_lines.join("\n"));
        }
        let active_slot_lbl = ["1H", "4H", "日K", "周K", "月K"][self.resonance_period_idx.min(4)];
        let has_cal = self
            .ledger
            .active_profile(&self.chart_asset, active_slot_lbl)
            .is_some();
        let cal_label = match self.ledger.survival.state() {
            calibration::SurvivalState::Terminated => "☠ AI断供",
            calibration::SurvivalState::Critical => "⚠ AI濒危",
            calibration::SurvivalState::Thriving => "🌱 AI自养",
            calibration::SurvivalState::Healthy if has_cal => "已校准 ✓",
            calibration::SurvivalState::Healthy => "AI自养校准",
        };
        let cal_btn = if has_cal || self.ledger.survival.state() == calibration::SurvivalState::Thriving {
            primary_action(cal_label)
        } else {
            action(cal_label)
        };
        if ui
            .put(
                egui::Rect::from_min_size(egui::pos2(cal_x, hy), Vec2::new(cal_w, 25.0)),
                cal_btn,
            )
            .on_hover_text(format!(
                "Gemini AI 自养与样本外盲测校准（状态：{} · 供养金 ${:.2} · 策略累计 {:+.1} USDT）",
                self.ledger.survival.state().label(),
                self.ledger.survival.balance_usd,
                self.ledger.survival.total_strategy_pnl_usd,
            ))
            .clicked()
        {
            self.open_calibration_modal(Some(self.resonance_period_idx.min(4)));
        }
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
        let snapshots_5 = [
            snap_at(0, 45),
            snap_at(1, 45),
            snap_at(2, 60),
            snap_at(3, 150),
            snap_at(4, 240),
        ];
        let snapshots = [snapshots_5[0], snapshots_5[1], snapshots_5[2]];
        let weekly_snap = snapshots_5[3];
        let latest_stamp = snapshots.iter().flatten().map(|s| s.updated_stamp).max();

        if self.home_analysis_mode == HomeAnalysisMode::Resonance {
            if self.resonance_panel_body(ui, canvas, panel, hx, hy + 2.5, &snapshots_5, waiting, live_price) {
                self.structure_layers.trade_plan = true;
                self.dashboard_tab = DashboardTab::Chart;
                let target_p = match self.resonance_period_idx.min(4) {
                    0 => Period::Hour,
                    1 => Period::FourHours,
                    2 => Period::Day,
                    3 => Period::Week,
                    _ => Period::Month,
                };
                self.set_chart_period(target_p);
            }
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
        let want_short = self.trade_direction.is_short();
        let (mtf_text, mtf_color) = match (want_short, biases) {
            (false, [Some(wyckoff::Bias::Up), Some(wyckoff::Bias::Up), Some(wyckoff::Bias::Up)]) => {
                ("三周期共振 · 符合做多", GAIN)
            }
            (true, [Some(wyckoff::Bias::Up), Some(wyckoff::Bias::Up), Some(wyckoff::Bias::Up)]) => {
                ("三周期偏多 · 逆势做空警戒", ACCENT_AMBER)
            }
            (true, [Some(wyckoff::Bias::Down), Some(wyckoff::Bias::Down), Some(wyckoff::Bias::Down)]) => {
                ("三周期共振 · 符合做空", LOSS)
            }
            (false, [Some(wyckoff::Bias::Down), Some(wyckoff::Bias::Down), Some(wyckoff::Bias::Down)]) => {
                ("三周期偏空 · 做多防守", ACCENT_AMBER)
            }
            (false, [_, Some(wyckoff::Bias::Up), Some(wyckoff::Bias::Up)]) => ("大中周期偏多 · 顺势低吸", GAIN),
            (true, [_, Some(wyckoff::Bias::Up), Some(wyckoff::Bias::Up)]) => ("大中周期偏多 · 慎防摸顶", ACCENT_AMBER),
            (true, [_, Some(wyckoff::Bias::Down), Some(wyckoff::Bias::Down)]) => ("大中周期偏空 · 顺势反抽做空", LOSS),
            (false, [_, Some(wyckoff::Bias::Down), Some(wyckoff::Bias::Down)]) => ("大中周期偏空 · 左侧防守", ACCENT_AMBER),
            (true, [Some(wyckoff::Bias::Up), _, Some(wyckoff::Bias::Down)])
            | (true, [_, Some(wyckoff::Bias::Up), Some(wyckoff::Bias::Down)]) => {
                ("大空小多 · 反弹挂空窗口", LOSS)
            }
            (false, [Some(wyckoff::Bias::Up), _, Some(wyckoff::Bias::Down)])
            | (false, [_, Some(wyckoff::Bias::Up), Some(wyckoff::Bias::Down)]) => {
                ("大空小多 · 反弹防诱多", ALERT)
            }
            (false, [Some(wyckoff::Bias::Down), _, Some(wyckoff::Bias::Up)])
            | (false, [_, Some(wyckoff::Bias::Down), Some(wyckoff::Bias::Up)]) => {
                ("大多小空 · 回调低吸窗口", GAIN)
            }
            (true, [Some(wyckoff::Bias::Down), _, Some(wyckoff::Bias::Up)])
            | (true, [_, Some(wyckoff::Bias::Down), Some(wyckoff::Bias::Up)]) => {
                ("大多小空 · 回调慎追空", ACCENT_AMBER)
            }
            (_, [Some(_), Some(_), Some(_)]) => ("多周期分歧 · 观察结构", ACCENT_LAVENDER),
            _ => ("", MUTED),
        };
        if !mtf_text.is_empty() && hx + 115.0 < cal_x {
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
        let bearish = want_short;
        let trend_matches_dir = daily.is_some_and(|r| {
            r.bias == if bearish { wyckoff::Bias::Down } else { wyckoff::Bias::Up }
        });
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
            let align_tag = if daily.is_none() {
                ""
            } else if trend_matches_dir {
                "（顺势）"
            } else {
                "（逆势/待转势）"
            };
            let pair = |levels: &[f64]| match levels {
                [a, b, ..] => format!("{} → {}", chart::price(*a), chart::price(*b)),
                [a] => chart::price(*a),
                [] => String::new(),
            };
            let primary = match &targets {
                Some(levels) => format!(
                    "{} 第一目标 {}{align_tag}",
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
                ("做空中期目标", "做空延伸目标", primary, ext)
            } else {
                ("做多中期目标", "做多延伸目标", primary, ext)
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
        let levels = if bearish {
            [
                (
                    "顶部防守",
                    snapshots[1].and_then(|s| s.reading.range.map(|(_, high)| high)),
                    LOSS,
                ),
                (
                    "短线转弱",
                    snapshots[0].and_then(|s| s.reading.range.map(|(low, _)| low)),
                    ACCENT_CYAN,
                ),
                (
                    "结构破位",
                    snapshots[2].and_then(|s| s.reading.range.map(|(low, _)| low)),
                    ACCENT_ROSE,
                ),
            ]
        } else {
            [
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
            ]
        };
        for (i, (label, level, accent)) in levels.into_iter().enumerate() {
            let bx = 146.0 + i as f32 * 230.0;
            let b = canvas.rect(bx, 249.0, 220.0, 48.0);
            canvas.recessed(bx, 249.0, 220.0, 48.0, 10.0);
            let delta = level.zip(live_price).filter(|(lv, _)| *lv > 0.0).map(|(lv, p)| {
                (p / lv - 1.0) * 100.0
            });
            let triggered = match (bearish, i, delta) {
                (false, 0, Some(d)) => d <= 0.0,
                (false, 1 | 2, Some(d)) => d >= 0.0,
                (true, 0, Some(d)) => d >= 0.0,
                (true, 1 | 2, Some(d)) => d <= 0.0,
                _ => false,
            };
            let dot_c = if triggered {
                if i == 0 {
                    ALERT
                } else if bearish {
                    LOSS
                } else {
                    GAIN
                }
            } else if level.is_some() {
                accent
            } else {
                MUTED
            };
            canvas.dot_at(egui::pos2(b.left() + 12.0, b.top() + 12.0), 2.2, dot_c);
            canvas.text_at(egui::pos2(b.left() + 21.0, b.top() + 5.0), label, 10.5, DIM);
            if let Some(d) = delta {
                let arrow = if d >= 0.0 { "↗" } else { "↘" };
                let tag = if triggered && i == 0 {
                    format!("{} {d:+.2}% {arrow}", if bearish { "已破顶" } else { "已失守" })
                } else if triggered {
                    format!("{} {d:+.2}% {arrow}", if bearish { "已下破" } else { "已突破" })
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
        snapshots: &[Option<&WyckoffSnapshot>; 5],
        waiting: &'static str,
        live_price: Option<f64>,
    ) -> bool {
        let mut draw_plan_on_chart = false;
        let idx = self.resonance_period_idx.min(4);
        let active = snapshots[idx];
        let report = active.and_then(|s| s.resonance.as_ref());
        let fallback_plan = if report.and_then(|r| r.plan.trade_plan.as_ref()).is_none() {
            active.and_then(|s| {
                let ctx = resonance::AnalysisContext {
                    use_log: idx >= 2 || self.chart_log_scale,
                    direction: self.trade_direction,
                    ..Default::default()
                };
                resonance::chart_trade_plan(&s.bars, s.period, &ctx)
            })
        } else {
            None
        };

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

        // Direction-linked confluence verdict badge (always shown cleanly on Row 2 after pillars!).
        let _ = (verdict_x, verdict_y);
        let (verdict_text, verdict_color) = match report {
            Some(r) => {
                let c = if (!r.direction_aligned && r.bias != wyckoff::Bias::Neutral)
                    || r.plan.live_break_pending
                    || r.plan.chase_warning
                    || r.macro_conflict
                {
                    ACCENT_AMBER
                } else if r.direction_aligned {
                    if r.direction.is_short() { LOSS } else { GAIN }
                } else {
                    ACCENT_LAVENDER
                };
                (r.dir_verdict_badge.as_str(), c)
            }
            None => ("等待共振数据", MUTED),
        };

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
            sx += 42.0;
            if i < 3 {
                canvas.text_at(egui::pos2(sx, sy - 0.5), "→", 10.5, MUTED);
                sx += 16.0;
            }
        }
        if sx + 110.0 < panel.right() - 180.0 {
            canvas.pill_at(
                egui::pos2(sx + 6.0, sy - 2.5),
                verdict_text,
                verdict_color,
                with_alpha(verdict_color, 26),
                with_alpha(verdict_color, 130),
            );
        }

        let right_meta = match (active, report) {
            (Some(snap), Some(r)) => {
                let bt = snap.backtest;
                let bt_s = if bt.closed_trades() > 0 {
                    format!(
                        " · 近90K自检{}次 胜率{:.0}%({:+.1}R)",
                        bt.closed_trades(),
                        bt.win_rate_pct,
                        bt.expectancy_r
                    )
                } else {
                    String::new()
                };
                let src = if snap.source.is_empty() {
                    String::new()
                } else {
                    format!(" · {}", snap.source)
                };
                format!(
                    "{}/{}一致 · 信号{}{bt_s} · {}{src}",
                    r.aligned,
                    r.total,
                    r.strength.label(),
                    beijing(snap.updated_stamp, "%H:%M:%S"),
                )
            }
            (Some(snap), None) => format!("更新 {} · 至少需 24 根 K 线", beijing(snap.updated_stamp, "%H:%M:%S")),
            (None, _) => waiting.into(),
        };
        let meta_color = active
            .filter(|s| s.backtest.closed_trades() >= 3)
            .map_or(MUTED, |s| {
                if s.backtest.win_rate_pct >= 60.0 {
                    GAIN
                } else if s.backtest.win_rate_pct < 45.0 {
                    ACCENT_AMBER
                } else {
                    DIM
                }
            });
        let meta_pos = egui::pos2(panel.right() - 16.0, sy);
        canvas.painter.text(
            meta_pos,
            egui::Align2::RIGHT_TOP,
            &right_meta,
            egui::FontId::proportional(10.0),
            meta_color,
        );
        if let Some(snap) = active {
            let meta_rect = egui::Rect::from_min_size(
                egui::pos2(panel.right() - 330.0, sy - 2.0),
                Vec2::new(316.0, 16.0),
            );
            ui.interact(
                meta_rect,
                ui.id().with(("resonance bt hover", idx)),
                egui::Sense::hover(),
            )
            .on_hover_ui(|ui| {
                let bt = snap.backtest;
                ui.label(RichText::new("近 90 根 K 线历史胜率自检回测").strong().color(ACCENT_LAVENDER));
                if bt.total_signals == 0 {
                    ui.label("近 90 根 K 线内暂无满足两级雷达条件的历史信号（过滤严格）");
                } else {
                    ui.label(format!(
                        "共触发 {} 次信号：命中 T1 {} 次 · 触发止损 {} 次 · 未结算 {} 次",
                        bt.total_signals, bt.wins_t1, bt.losses_sl, bt.open_or_scratch
                    ));
                    if bt.closed_trades() > 0 {
                        ui.label(format!(
                            "已结算胜率：{:.1}% · 平均获胜盈亏比：{:.2}:1 · 单笔数学期望：{:+.2}R",
                            bt.win_rate_pct, bt.avg_rr, bt.expectancy_r
                        ));
                        if bt.win_rate_pct < 45.0 && bt.closed_trades() >= 3 {
                            ui.label(RichText::new("⚠ 该币种近期走势杂乱、回测胜率偏低，建议降仓或观望").color(ACCENT_AMBER));
                        }
                    }
                }
            });
        }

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
                ui.label(
                    RichText::new(format!(
                        "方向评估（{}）：支持 {}/3 · 反对 {}/3 · 客观结论：{}",
                        r.direction.label(),
                        r.dir_support_count,
                        r.dir_oppose_count,
                        r.verdict_badge
                    ))
                    .small()
                    .color(ACCENT_CYAN),
                );
                ui.label(RichText::new(format!("逻辑链：{}", r.chain_note)).small().color(ACCENT_LAVENDER));
                ui.label(format!("{}：{}", r.plan.scenario_a_label, r.plan.scenario_a_text));
                ui.label(format!("{}：{}", r.plan.scenario_b_label, r.plan.scenario_b_text));
            });
        }

        // Bottom 4 actionable Spot Trade Plan cards tailored by horizon (1H / 4H / 日K / 周K / 月K).
        let trade_plan = report
            .and_then(|r| r.plan.trade_plan.as_ref())
            .or(fallback_plan.as_ref());
        let cards: [(String, Option<f64>, String, Color32); 4] = if let Some(tp) = trade_plan {
            use resonance::SpotMode;
            match tp.mode {
                SpotMode::TrendBuy => [
                    (
                        format!("一档低吸({:.0}%)", tp.probe_pct),
                        Some(tp.ambush_entry),
                        format!("{} · {:.1}R", tp.horizon.label(), tp.ambush_rr),
                        ACCENT_CYAN,
                    ),
                    (
                        format!("确认 / 补+{:.0}%", tp.add_pct),
                        Some(tp.confirm_entry),
                        format!("二档 {}", chart::price(tp.defense_add)),
                        ACCENT_AMBER,
                    ),
                    (
                        if tp.horizon.is_long_term() {
                            "宽防守止损".into()
                        } else {
                            "防守止损".into()
                        },
                        Some(tp.stop_loss),
                        format!("上限{:.0}% · {:.1}:1", tp.max_pct, tp.confirm_rr),
                        ALERT,
                    ),
                    (
                        "止盈 T1".into(),
                        Some(tp.take_profit_1),
                        format!("主升T2 {}", chart::price(tp.take_profit_2)),
                        GAIN,
                    ),
                ],
                SpotMode::RangeAccumulate => [
                    (
                        format!("箱底低吸({:.0}%)", tp.probe_pct),
                        Some(tp.ambush_entry),
                        format!("{} · {:.1}R", tp.horizon.label(), tp.ambush_rr),
                        ACCENT_CYAN,
                    ),
                    (
                        format!("破箱 / 补+{:.0}%", tp.add_pct),
                        Some(tp.confirm_entry),
                        format!("插针 {}", chart::price(tp.defense_add)),
                        ACCENT_AMBER,
                    ),
                    (
                        "破箱防守".into(),
                        Some(tp.stop_loss),
                        format!("上限{:.0}% · 震荡", tp.max_pct),
                        ALERT,
                    ),
                    (
                        "箱顶高抛 T1".into(),
                        Some(tp.take_profit_1),
                        format!("突破T2 {}", chart::price(tp.take_profit_2)),
                        GAIN,
                    ),
                ],
                SpotMode::BearDefense => [
                    (
                        format!("左侧接货({:.0}%)", tp.probe_pct),
                        Some(tp.ambush_entry),
                        format!("{} · {:.1}R", tp.horizon.label(), tp.ambush_rr),
                        ACCENT_CYAN,
                    ),
                    (
                        format!("转强 / 坑+{:.0}%", tp.add_pct),
                        Some(tp.confirm_entry),
                        format!("黄金坑 {}", chart::price(tp.defense_add)),
                        ACCENT_AMBER,
                    ),
                    (
                        "破位停买线".into(),
                        Some(tp.stop_loss),
                        format!("偏空防守 · ≤{:.0}%", tp.max_pct),
                        ALERT,
                    ),
                    (
                        "反抽减仓 T1".into(),
                        Some(tp.take_profit_1),
                        format!("反转T2 {}", chart::price(tp.take_profit_2)),
                        GAIN,
                    ),
                ],
                SpotMode::ShortTrend => [
                    (
                        format!("反弹挂空({:.0}%)", tp.probe_pct),
                        Some(tp.ambush_entry),
                        format!("{} · {:.1}R", tp.horizon.label(), tp.ambush_rr),
                        LOSS,
                    ),
                    (
                        format!("破位 / 加+{:.0}%", tp.add_pct),
                        Some(tp.confirm_entry),
                        format!("二档 {}", chart::price(tp.defense_add)),
                        ACCENT_AMBER,
                    ),
                    (
                        if tp.horizon.is_long_term() {
                            "宽防守止损".into()
                        } else {
                            "上方止损".into()
                        },
                        Some(tp.stop_loss),
                        format!("上限{:.0}% · {:.1}:1", tp.max_pct, tp.confirm_rr),
                        ALERT,
                    ),
                    (
                        "空单止盈 T1".into(),
                        Some(tp.take_profit_1),
                        format!("目标T2 {}", chart::price(tp.take_profit_2)),
                        GAIN,
                    ),
                ],
                SpotMode::ShortRange => [
                    (
                        format!("箱顶挂空({:.0}%)", tp.probe_pct),
                        Some(tp.ambush_entry),
                        format!("{} · {:.1}R", tp.horizon.label(), tp.ambush_rr),
                        LOSS,
                    ),
                    (
                        format!("破箱 / 加+{:.0}%", tp.add_pct),
                        Some(tp.confirm_entry),
                        format!("插针 {}", chart::price(tp.defense_add)),
                        ACCENT_AMBER,
                    ),
                    (
                        "破顶止损".into(),
                        Some(tp.stop_loss),
                        format!("上限{:.0}% · 震荡空", tp.max_pct),
                        ALERT,
                    ),
                    (
                        "箱底止盈 T1".into(),
                        Some(tp.take_profit_1),
                        format!("破位T2 {}", chart::price(tp.take_profit_2)),
                        GAIN,
                    ),
                ],
                SpotMode::ShortCounter => [
                    (
                        format!("逆势试空({:.0}%)", tp.probe_pct),
                        Some(tp.ambush_entry),
                        format!("⚠逆势 · {:.1}R", tp.ambush_rr),
                        ACCENT_AMBER,
                    ),
                    (
                        format!("破位 / 补+{:.0}%", tp.add_pct),
                        Some(tp.confirm_entry),
                        format!("扫高 {}", chart::price(tp.defense_add)),
                        ACCENT_AMBER,
                    ),
                    (
                        "严控止损".into(),
                        Some(tp.stop_loss),
                        format!("轻仓 ≤{:.0}%", tp.max_pct),
                        ALERT,
                    ),
                    (
                        "回踩止盈 T1".into(),
                        Some(tp.take_profit_1),
                        format!("深踩T2 {}", chart::price(tp.take_profit_2)),
                        GAIN,
                    ),
                ],
            }
        } else {
            [
                ("下方支撑".into(), report.and_then(|r| r.plan.support), "等待周期数据".into(), GAIN),
                ("当前区间位置".into(), live_price, report.and_then(|r| r.plan.range_position).map_or_else(|| "观望".into(), |p| format!("位置 {:.0}%", p * 100.0)), ACCENT_LAVENDER),
                ("防守 / 认错位".into(), report.and_then(|r| r.plan.invalidation), "未触发方向".into(), ALERT),
                ("上方阻力".into(), report.and_then(|r| r.plan.resistance), "等突破/跌破".into(), ACCENT_CYAN),
            ]
        };
        for (i, (label, level, sub, accent)) in cards.into_iter().enumerate() {
            let bx = 146.0 + i as f32 * 172.0;
            let b = canvas.rect(bx, 344.0, 164.0, 42.0);
            canvas.recessed(bx, 344.0, 164.0, 42.0, 10.0);
            let dot_c = if level.is_some() { accent } else { MUTED };
            canvas.dot_at(egui::pos2(b.left() + 10.0, b.top() + 11.5), 2.1, dot_c);
            canvas.text_at(egui::pos2(b.left() + 18.0, b.top() + 5.5), &label, 9.6, DIM);
            let mut btn_hovered = false;
            if i == 3 && trade_plan.is_some() {
                let btn_resp = ui
                    .put(
                        egui::Rect::from_min_size(
                            egui::pos2(b.right() - 48.0, b.top() + 4.0),
                            Vec2::new(42.0, 16.0),
                        ),
                        action("画K线"),
                    )
                    .on_hover_text("切换到对应周期 K 线图，并画出该周期现货分批低吸/防守/止盈线");
                btn_hovered = btn_resp.hovered();
                if btn_resp.clicked() {
                    draw_plan_on_chart = true;
                }
            } else if let Some(d) = level
                .zip(live_price)
                .filter(|(lv, _)| *lv > 0.0)
                .map(|(lv, p)| (lv / p - 1.0) * 100.0)
            {
                canvas.painter.text(
                    egui::pos2(b.right() - 8.0, b.top() + 5.5),
                    egui::Align2::RIGHT_TOP,
                    format!("{d:+.1}%"),
                    egui::FontId::proportional(9.2),
                    MUTED,
                );
            }
            canvas.text_at(
                egui::pos2(b.left() + 10.0, b.top() + 21.5),
                level.map_or_else(|| "—".into(), chart::price),
                12.2,
                if level.is_some() { INK } else { MUTED },
            );
            canvas.painter.text(
                egui::pos2(b.right() - 8.0, b.top() + 23.5),
                egui::Align2::RIGHT_TOP,
                sub,
                egui::FontId::proportional(9.0),
                if i == 2 && trade_plan.is_some_and(|t| t.confirm_rr >= 1.5) {
                    GAIN
                } else {
                    MUTED
                },
            );
            if !btn_hovered {
                if let Some(tp) = trade_plan {
                    let card_resp = ui.interact(
                        b,
                        ui.id().with(("trade_plan_card", idx, i)),
                        egui::Sense::hover(),
                    );
                    card_resp.on_hover_ui(|ui| {
                        ui.label(
                            RichText::new(format!(
                                "{} · {}（{} · {}）",
                                tp.period,
                                tp.horizon.label(),
                                tp.horizon.holding_span(),
                                tp.mode.label(),
                            ))
                            .strong()
                            .color(ACCENT_CYAN),
                        );
                        ui.label(RichText::new(&tp.strategy_note).small().color(INK));
                        ui.separator();
                        ui.label(format!(
                            "① 一档挂单({:.0}%)：{}（{} · 盈亏比 {:.2}:1）",
                            tp.probe_pct,
                            chart::price(tp.ambush_entry),
                            tp.ambush_basis,
                            tp.ambush_rr
                        ));
                        ui.label(format!(
                            "② 二档补仓(+{:.0}%)：{}（{}）",
                            tp.add_pct,
                            chart::price(tp.defense_add),
                            tp.defense_basis
                        ));
                        ui.label(format!(
                            "③ 右侧确认位：{}（{} · 盈亏比 {:.2}:1）",
                            chart::price(tp.confirm_entry),
                            tp.confirm_basis,
                            tp.confirm_rr
                        ));
                        ui.label(format!(
                            "④ 防守/止损：{} · 止盈/减仓 T1 {} / T2 {}",
                            chart::price(tp.stop_loss),
                            chart::price(tp.take_profit_1),
                            chart::price(tp.take_profit_2)
                        ));
                        if self.unlocked {
                            if let Some(eq) = self.portfolio_usd() {
                                ui.label(
                                    RichText::new(format!(
                                        "现货仓位参考：一档 {:.0}% ≈ ${:.0} · 二档 +{:.0}% ≈ ${:.0} · 建议上限 {:.0}% ≈ ${:.0}",
                                        tp.probe_pct,
                                        eq * (tp.probe_pct / 100.0),
                                        tp.add_pct,
                                        eq * (tp.add_pct / 100.0),
                                        tp.max_pct,
                                        eq * (tp.max_pct / 100.0),
                                    ))
                                    .small()
                                    .color(ACCENT_AMBER),
                                );
                            }
                        }
                    });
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
            if let Some(ref prz) = r.prz_note {
                let max_w = (strip_rect.right() - lx - 245.0).max(80.0);
                let col = if r.prz_in_zone {
                    Color32::from_rgb(239, 68, 68)
                } else {
                    ACCENT_AMBER
                };
                canvas.detail_at(egui::pos2(lx, ly + 1.0), prz, col, max_w);
            } else if let Some(ref conf) = r.macro_confluence {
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
                if let Some(ref prz) = r.prz_note {
                    ui.label(
                        RichText::new(format!("双菲波共振：{prz}"))
                            .color(Color32::from_rgb(239, 68, 68)),
                    );
                }
                if let Some(ref conf) = r.macro_confluence {
                    ui.label(RichText::new(format!("大周期对数共振：{conf}")).color(ACCENT_AMBER));
                }
                if let Some(add_px) = r.plan.sizing.add_trigger {
                    ui.label(format!(
                        "仓位纪律：本周期首档 {:.0}% 建仓，二档防扫/深跌至 {} 附近再补 {:.0}%，单币严控 ≤{:.0}%（解锁总资产可自动换算 USDT 金额）",
                        r.plan.sizing.probe_pct,
                        chart::price(add_px),
                        r.plan.sizing.add_pct,
                        r.plan.sizing.max_pct,
                    ));
                } else {
                    ui.label(format!(
                        "仓位纪律：本周期首档 {:.0}% 建仓，次级结构位补 {:.0}%，单币严控 ≤{:.0}%",
                        r.plan.sizing.probe_pct,
                        r.plan.sizing.add_pct,
                        r.plan.sizing.max_pct,
                    ));
                }
            });
        }
        draw_plan_on_chart
    }

    fn best_entry_opportunity(&self) -> Option<(usize, String, resonance::EntryOpportunity)> {
        let market = self.wyckoff_market();
        let want_bullish = !self.trade_direction.is_short();
        let mut best: Option<(bool, u8, bool, f64, usize, String, resonance::EntryOpportunity)> = None;
        let mut consider = |slot: usize, asset: String, is_active: bool, opp: resonance::EntryOpportunity| {
            let dir_match = opp.bullish == want_bullish;
            let tier_rank = match opp.tier {
                resonance::OpportunityTier::Confirmed => 2,
                resonance::OpportunityTier::Prepare => 1,
            };
            let better = best.as_ref().is_none_or(|cur| {
                (dir_match, tier_rank, is_active, opp.rr_ratio > cur.3)
                    > (cur.0, cur.1, cur.2, false)
            });
            if better {
                best = Some((dir_match, tier_rank, is_active, opp.rr_ratio, slot, asset, opp));
            }
        };
        // 1) Active chart asset across 月K -> 周K -> 日K -> 4H -> 1H
        for (idx, max_age) in [(4usize, 240u64), (3, 150), (2, 75), (1, 60), (0, 60)] {
            if let Some(snap) = self.wyckoff[idx].as_ref().filter(|item| {
                item.asset == self.chart_asset
                    && item.requested == market
                    && item.received.elapsed() <= Duration::from_secs(max_age)
            }) {
                if let Some(opp) = snap.resonance.as_ref().and_then(|r| r.opportunity.as_ref()) {
                    consider(idx, snap.asset.clone(), true, opp.clone());
                }
            }
        }
        // 2) Multi-asset background scanner across all portfolio/watched coins (4H)
        let now_ms = chrono::Utc::now().timestamp_millis();
        for snap in self.scan_results.values() {
            if snap.asset == self.chart_asset || now_ms.saturating_sub(snap.updated_stamp) > 240_000 {
                continue;
            }
            if let Some(ref opp) = snap.opportunity {
                let slot = match snap.period {
                    Period::Day => 2,
                    Period::FourHours => 1,
                    _ => 0,
                };
                consider(slot, snap.asset.clone(), false, opp.clone());
            }
        }
        best.map(|(_, _, _, _, slot, asset, opp)| (slot, asset, opp))
    }

    fn toolbar_radar(
        &mut self,
        ui: &mut egui::Ui,
        canvas: &Board,
        rect: egui::Rect,
        best_opp: Option<&(usize, String, resonance::EntryOpportunity)>,
    ) {
        let market = self.wyckoff_market();
        let labels = [
            ("1H", 60u64),
            ("4H", 60),
            ("日K", 75),
            ("周K", 150),
            ("月K", 240),
        ];
        let mut statuses: Vec<(usize, &'static str, resonance::OpportunityChecklist, bool)> = Vec::new();
        for (idx, (lbl, max_age)) in labels.into_iter().enumerate() {
            if let Some(snap) = self.wyckoff[idx].as_ref().filter(|item| {
                item.asset == self.chart_asset
                    && item.requested == market
                    && item.received.elapsed() <= Duration::from_secs(max_age)
            }) {
                if let Some(rep) = snap.resonance.as_ref() {
                    statuses.push((idx, lbl, rep.checklist, rep.opportunity.is_some()));
                }
            }
        }

        let (accent, text) = if let Some((_, opp_asset, opp)) = best_opp {
            let coin_tag = if opp_asset != &self.chart_asset {
                format!("{opp_asset} ")
            } else {
                String::new()
            };
            let dir_tag = if opp.bullish { "多" } else { "空" };
            match opp.tier {
                resonance::OpportunityTier::Confirmed => {
                    let c = if opp.bullish { GAIN } else { LOSS };
                    (c, format!("★ {coin_tag}{dir_tag}机会 {}", opp.period))
                }
                resonance::OpportunityTier::Prepare => {
                    (ACCENT_AMBER, format!("⚡ {coin_tag}{dir_tag}试仓 {}", opp.period))
                }
            }
        } else if let Some((_, lbl, cl, _)) = statuses
            .iter()
            .max_by_key(|(idx, _, cl, _)| (cl.passed_count(), *idx == self.resonance_period_idx, *idx))
        {
            (
                if cl.passed_count() >= 5 { ACCENT_AMBER } else { ACCENT_LAVENDER },
                format!("雷达 {lbl} {}/6", cl.passed_count()),
            )
        } else {
            (MUTED, "进场雷达".to_owned())
        };

        let border = if best_opp.is_some() {
            with_alpha(accent, 195)
        } else {
            BORDER_SUBTLE
        };
        let resp = ui.interact(
            rect,
            ui.id().with("toolbar entry radar"),
            egui::Sense::click(),
        );
        let bg = if resp.hovered() && best_opp.is_none() {
            ELEVATED
        } else {
            BUTTON_FILL
        };
        let stroke_c = if resp.hovered() && best_opp.is_none() {
            with_alpha(ACCENT_VIOLET, 165)
        } else {
            border
        };
        canvas.painter.rect(
            rect,
            9.0,
            bg,
            Stroke::new(1.0_f32, stroke_c),
            egui::StrokeKind::Inside,
        );
        if best_opp.is_some() {
            canvas.painter.rect_filled(rect, 9.0, with_alpha(accent, 30));
        }
        canvas.dot_at(
            egui::pos2(rect.left() + 11.0, rect.center().y),
            if best_opp.is_some() { 3.0 } else { 2.4 },
            accent,
        );
        let text_color = if best_opp.is_some() {
            accent
        } else if resp.hovered() {
            INK
        } else {
            BUTTON_TEXT
        };
        canvas.painter.text(
            egui::pos2(rect.left() + 20.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            &text,
            egui::FontId::proportional(11.5),
            text_color,
        );

        if resp.clicked() {
            self.home_analysis_mode = HomeAnalysisMode::Resonance;
            if let Some((idx, opp_asset, _)) = best_opp {
                if opp_asset != &self.chart_asset {
                    self.select_chart_asset(opp_asset);
                }
                self.resonance_period_idx = *idx;
                self.dismissed_opportunity_key = None;
            }
        }
        resp.on_hover_ui(|ui| {
            ui.label(
                RichText::new(format!("{} 两级进场雷达（⚡5/6准备试仓 · ★6/6最佳进场）", self.chart_asset))
                    .strong()
                    .color(accent),
            );
            if let Some((_, opp_asset, opp)) = best_opp {
                ui.label(
                    RichText::new(format!("[{opp_asset}] {}", opp.headline))
                        .small()
                        .strong()
                        .color(accent),
                );
                ui.label(RichText::new(&opp.action_summary).small().color(INK));
            }
            if statuses.is_empty() {
                ui.label(RichText::new("正在同步 1H / 4H / 日K / 周K / 月K 实时数据…").small().color(MUTED));
            } else {
                for (_, lbl, cl, all_ok) in &statuses {
                    let mark = |ok: bool| if ok { "✓" } else { "✗" };
                    let line = format!(
                        "{lbl} ({}/6)：{}共振 {}大周期 {}右侧 {}闸门 {}费率 {}盈亏比",
                        cl.passed_count(),
                        mark(cl.pillars_aligned),
                        mark(cl.macro_aligned),
                        mark(cl.right_side_confirmed),
                        mark(cl.risk_gate_clear),
                        mark(cl.funding_healthy),
                        mark(cl.rr_qualified),
                    );
                    ui.label(
                        RichText::new(line)
                            .small()
                            .color(if *all_ok { accent } else { DIM }),
                    );
                }
            }
            let now_ms = chrono::Utc::now().timestamp_millis();
            let mut watched: Vec<&market::ScanSnapshot> = self
                .scan_results
                .values()
                .filter(|s| s.asset != self.chart_asset && now_ms.saturating_sub(s.updated_stamp) <= 240_000)
                .collect();
            if !watched.is_empty() {
                watched.sort_by(|a, b| {
                    b.opportunity
                        .is_some()
                        .cmp(&a.opportunity.is_some())
                        .then_with(|| b.checklist.passed_count().cmp(&a.checklist.passed_count()))
                        .then_with(|| a.asset.cmp(&b.asset))
                });
                ui.separator();
                ui.label(RichText::new("全持仓/自选 4H 自动巡检雷达：").small().color(ACCENT_LAVENDER));
                for s in watched.into_iter().take(6) {
                    let badge = match s.opportunity.as_ref().map(|o| o.tier) {
                        Some(resonance::OpportunityTier::Confirmed) => "★ 6/6 好机会",
                        Some(resonance::OpportunityTier::Prepare) => "⚡ 5/6 准备试仓",
                        None => "监控中",
                    };
                    let col = if s.opportunity.is_some() { ACCENT_AMBER } else { MUTED };
                    ui.label(
                        RichText::new(format!(
                            "{} ({}) · {}/6 · {badge}",
                            s.asset,
                            chart::price(s.price),
                            s.checklist.passed_count()
                        ))
                        .small()
                        .color(col),
                    );
                }
            }
            ui.label(
                RichText::new("点击快速切换至机会币种共振详情；左侧铃铛开关系统弹窗提醒")
                    .small()
                    .color(MUTED),
            );
        });
    }

    fn entry_opportunity_banner(
        &mut self,
        ui: &mut egui::Ui,
        canvas: &Board,
        slot_idx: usize,
        asset: &str,
        opp: &resonance::EntryOpportunity,
        opp_key: &str,
    ) {
        let is_confirmed = opp.tier == resonance::OpportunityTier::Confirmed;
        let accent = if is_confirmed {
            if opp.bullish { GAIN } else { LOSS }
        } else {
            ACCENT_AMBER
        };
        let banner = canvas.rect(132.0, 50.0, 708.0, 50.0);
        canvas.panel_styled(132.0, 50.0, 708.0, 50.0, with_alpha(accent, 195), Some(accent));
        // Subtle tinted glow wash + crisp left accent bar
        canvas.painter.rect_filled(
            banner.shrink(1.0),
            8.0,
            with_alpha(accent, if is_confirmed { 18 } else { 14 }),
        );
        canvas.painter.rect_filled(
            egui::Rect::from_min_size(
                egui::pos2(banner.left() + 5.0, banner.top() + 9.0),
                Vec2::new(3.2, 32.0),
            ),
            2.0,
            accent,
        );

        // Row 1: glowing badge + asset + headline + right-side quick actions
        let mut x = banner.left() + 16.0;
        let y1 = banner.top() + 7.5;
        canvas.dot_at(egui::pos2(x + 4.0, y1 + 7.5), 4.5, with_alpha(accent, 55));
        canvas.dot_at(egui::pos2(x + 4.0, y1 + 7.5), 2.5, accent);
        x += 14.0;
        let pill_label = if is_confirmed {
            format!("★ {asset} 好机会")
        } else {
            format!("⚡ {asset} 准备试仓")
        };
        let pill_w = canvas.pill_at(
            egui::pos2(x, y1 - 1.0),
            &pill_label,
            accent,
            with_alpha(accent, 34),
            with_alpha(accent, 175),
        );
        x += pill_w + 8.0;

        let actions_w = 152.0;
        let title_max_w = (banner.right() - x - actions_w - 10.0).max(160.0);
        canvas.detail_at(egui::pos2(x, y1 + 0.5), &opp.headline, INK, title_max_w);

        let btn_y = banner.top() + 6.5;
        if ui
            .put(
                egui::Rect::from_min_size(
                    egui::pos2(banner.right() - 152.0, btn_y),
                    Vec2::new(62.0, 20.0),
                ),
                primary_action("看共振"),
            )
            .clicked()
        {
            if asset != self.chart_asset {
                self.select_chart_asset(asset);
            }
            self.home_analysis_mode = HomeAnalysisMode::Resonance;
            self.resonance_period_idx = slot_idx;
        }
        if ui
            .put(
                egui::Rect::from_min_size(
                    egui::pos2(banner.right() - 86.0, btn_y),
                    Vec2::new(54.0, 20.0),
                ),
                action("看K线"),
            )
            .clicked()
        {
            if asset != self.chart_asset {
                self.select_chart_asset(asset);
            }
            self.structure_layers.trade_plan = true;
            self.dashboard_tab = DashboardTab::Chart;
            let target_period = match slot_idx {
                0 => Period::Hour,
                1 => Period::FourHours,
                2 => Period::Day,
                3 => Period::Week,
                _ => Period::Month,
            };
            self.set_chart_period(target_period);
        }
        if ui
            .put(
                egui::Rect::from_min_size(
                    egui::pos2(banner.right() - 28.0, btn_y),
                    Vec2::new(20.0, 20.0),
                ),
                action("×"),
            )
            .on_hover_text("暂时收起本条提示（点击顶部「进场雷达」可随时重新展开）")
            .clicked()
        {
            self.dismissed_opportunity_key = Some(opp_key.to_owned());
        }

        // Row 2: tier-specific execution summary + exact sizing/target/stop line
        let probe_amt = self
            .portfolio_usd()
            .map(|usd| format!("(≈${:.0})", usd * 0.05))
            .unwrap_or_default();
        let line2 = if is_confirmed {
            format!(
                "✓ 6项全通（{}）｜ 正式进场 / 5%{probe_amt}→10% 加仓 · 目标 {} → {} · 止损 {} · 盈亏比 {:.1}:1 · 总仓 ≤30%",
                opp.trigger_reason,
                chart::price(opp.target_1),
                chart::price(opp.target_2),
                chart::price(opp.invalidation),
                opp.rr_ratio,
            )
        } else {
            let trig_s = opp
                .trigger_price
                .map_or_else(String::new, |lv| format!(" · 触发 {}", chart::price(lv)));
            format!(
                "⚡ 硬底线全通（{}）｜ 提前盯盘 / 首仓 5%{probe_amt} 试探{trig_s} · 目标 {} → {} · 止损 {} · 总仓 ≤30%",
                opp.trigger_reason,
                chart::price(opp.target_1),
                chart::price(opp.target_2),
                chart::price(opp.invalidation),
            )
        };
        let max_line2_w = (banner.width() - 28.0).max(200.0);
        canvas.detail_at(
            egui::pos2(banner.left() + 16.0, banner.top() + 29.5),
            &line2,
            DIM,
            max_line2_w,
        );
    }

    fn dashboard(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let window = ui.max_rect();
        let base_content = DASHBOARD_SIZE[0] - DASHBOARD_GUTTER;
        let content_scale_x = ((window.width() - DASHBOARD_GUTTER) / base_content).max(1.0);
        let layout_width = DASHBOARD_GUTTER + base_content * content_scale_x;
        let origin = window.min
            + Vec2::new(
                ((window.width() - layout_width) / 2.0).max(0.0),
                TITLE_HEIGHT,
            );
        let content_right = origin.x + layout_width - 10.0;
        self.titlebar(ui, ctx, window, origin.x + 10.0, content_right);
        let canvas = Board {
            painter: ui.painter().clone(),
            origin,
            content_scale_x,
        };
        let sidebar_height = (window.bottom() - origin.y - 20.0).max(205.0);
        canvas.panel_styled(10.0, 10.0, 112.0, sidebar_height, BORDER_SUBTLE, Some(ACCENT_VIOLET));
        canvas.text(22.0, 24.0, "虚拟", 16.5, ACCENT_LAVENDER);
        canvas.text(56.0, 24.0, "日记", 16.5, INK);
        canvas.text(22.0, 45.0, "SPOT LEDGER", 8.5, MUTED);
        canvas.line(&[(20.0, 61.0), (110.0, 61.0)], GRID_LINE, 1.0);
        let paper_status = self.paper_ui.sidebar_status();
        let live_configured = self.paper_ui.has_live_api_configured();
        for (index, (tab, label)) in [
            (DashboardTab::Holdings, "现货持仓"),
            (DashboardTab::Chart, "K 线行情"),
            (DashboardTab::Rebuy, "回买测算"),
            (DashboardTab::Paper, "模拟交易"),
            (DashboardTab::Live, "实盘交易"),
        ]
        .into_iter()
        .enumerate()
        {
            let active = self.dashboard_tab == tab;
            let note_height = if index == 0 { 0.0 } else { 16.0 };
            let y = 71.0 + index as f32 * (ROW_HEIGHT + 8.0) + note_height;
            let btn_rect = canvas.rect(18.0, y, 94.0, ROW_HEIGHT);
            if tab == DashboardTab::Holdings {
                canvas.painter.text(
                    btn_rect.center_bottom() + Vec2::new(0.0, 9.0),
                    egui::Align2::CENTER_CENTER,
                    "现货暂时手动记录填写",
                    egui::FontId::proportional(9.5),
                    ACCENT_LAVENDER,
                );
            }
            let mut resp = ui.put(btn_rect, seg_button(label, active));
            if tab == DashboardTab::Paper {
                let status_tip = format!(
                    "模拟持仓 {} · 挂单 {} · 哨兵{}",
                    paper_status.open_positions,
                    paper_status.open_orders,
                    if paper_status.breaker_tripped {
                        "已熔断"
                    } else if paper_status.sentinel_running {
                        "24/7 运行中"
                    } else if paper_status.sentinel_busy {
                        "执行中"
                    } else {
                        "待机"
                    }
                );
                resp = resp.on_hover_text(status_tip);
            } else if tab == DashboardTab::Live {
                let tip = if live_configured {
                    "实盘交易（Binance / OKX / Gate.io）· 已配置 API 密钥，下单前需二次确认"
                } else {
                    "实盘交易（Binance / OKX / Gate.io）· 点此填入 API 密钥对接真实账户"
                };
                resp = resp.on_hover_text(tip);
            }
            if resp.clicked() {
                if tab == DashboardTab::Live && !self.live_unlocked {
                    self.password = Some(String::new());
                    self.password_needs_focus = true;
                    self.bad_password = false;
                    self.live_change_pw_mode = false;
                    self.live_pw_msg = None;
                } else {
                    self.dashboard_tab = tab;
                    self.sync_chart_route();
                }
            }
            if active {
                let bar = egui::Rect::from_min_size(
                    canvas.pos(19.5, y + 7.5),
                    Vec2::new(2.8, ROW_HEIGHT - 15.0),
                );
                canvas.painter.rect_filled(bar, 2.0, ACCENT_LAVENDER);
            }
            if tab == DashboardTab::Paper {
                let dot_color = if paper_status.breaker_tripped {
                    Some(ALERT)
                } else if paper_status.sentinel_running {
                    Some(GAIN)
                } else if paper_status.sentinel_busy {
                    Some(ACCENT_AMBER)
                } else if paper_status.open_positions > 0 || paper_status.open_orders > 0 {
                    Some(ACCENT_CYAN)
                } else {
                    None
                };
                if let Some(col) = dot_color {
                    canvas.painter.circle_filled(
                        egui::pos2(btn_rect.right() - 8.5, btn_rect.center().y),
                        3.0,
                        col,
                    );
                }
            } else if tab == DashboardTab::Live && live_configured {
                canvas.painter.circle_filled(
                    egui::pos2(btn_rect.right() - 8.5, btn_rect.center().y),
                    3.0,
                    ACCENT_LAVENDER,
                );
            }
        }
        let best_opp = self.best_entry_opportunity();
        let opp_key = best_opp
            .as_ref()
            .map(|(_, asset, opp)| format!("{asset}:{}:{}:{:?}", opp.period, opp.bullish, opp.tier));
        if opp_key != self.dismissed_opportunity_key && opp_key.is_none() {
            self.dismissed_opportunity_key = None;
        }
        let show_opp_banner = match (&best_opp, &opp_key) {
            (Some(_), Some(key)) => self.dismissed_opportunity_key.as_deref() != Some(key.as_str()),
            _ => false,
        };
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
        self.account_toolbar(ui, &canvas, ctx, best_opp.as_ref(), content_right);
        let area = egui::Rect::from_min_max(
            egui::pos2(origin.x + DASHBOARD_GUTTER, origin.y + DASHBOARD_BODY_TOP),
            egui::pos2(
                content_right,
                (window.bottom() - 6.0).max(origin.y + DASHBOARD_BODY_TOP),
            ),
        );
        let banner_h = if show_opp_banner { 60.0 } else { 0.0 };
        let extra_h = banner_h
            + if self.home_analysis_mode == HomeAnalysisMode::Resonance {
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
                .show_dark(ui, |ui| {
                    if matches!(self.dashboard_tab, DashboardTab::Paper | DashboardTab::Live) {
                        let is_live_tab = self.dashboard_tab == DashboardTab::Live;
                        let mut ai_creds = virtual_diary::sentinel::AiCredentials::load_default();
                        if !self.analysis.key_for(analysis::Provider::Gemini).trim().is_empty() {
                            ai_creds.gemini_key =
                                self.analysis.key_for(analysis::Provider::Gemini).trim().to_owned();
                        }
                        if !self.analysis.key_for(analysis::Provider::DeepSeek).trim().is_empty() {
                            ai_creds.deepseek_key = self
                                .analysis
                                .key_for(analysis::Provider::DeepSeek)
                                .trim()
                                .to_owned();
                        }
                        if !self.analysis.key_for(analysis::Provider::OpenAI).trim().is_empty() {
                            ai_creds.openai_key =
                                self.analysis.key_for(analysis::Provider::OpenAI).trim().to_owned();
                        }
                        let proxy = analysis::detected_proxy_url(&self.ai_proxy_override);
                        self.paper_ui.set_live_mode(is_live_tab, proxy.clone());
                        let panel_w = ui.available_width().floor().max(708.0);
                        let merged_quotes = self.merged_quotes();
                        let mut paper_action = None;
                        ui.spacing_mut().item_spacing.y = 0.0;

                        // In Live Trading tab, embed the full "K 线与技术分析" chart_panel directly above
                        // with an isolated child UI so its internal scope_builder calls never reset the
                        // outer ScrollArea cursor, followed by an 8px interactive drag-resize handle.
                        if is_live_tab
                            && self.paper_ui.show_chart_enabled()
                            && !self.paper_ui.alt_scanner_fullscreen()
                        {
                            let proj_extra = if self.projection.enabled { 28.0 } else { 0.0 };
                            let chart_h = (self.live_chart_height + proj_extra).clamp(260.0, 820.0);
                            let (chart_rect, _) = ui.allocate_exact_size(
                                Vec2::new(panel_w, chart_h),
                                egui::Sense::hover(),
                            );
                            let mut chart_ui =
                                ui.new_child(egui::UiBuilder::new().max_rect(chart_rect));
                            self.chart_panel(&mut chart_ui, chart_rect);

                            // Interactive bottom drag handle (strictly 8px visual gap, generous hit target)
                            let (handle_rect, _) = ui.allocate_exact_size(
                                Vec2::new(panel_w, 8.0),
                                egui::Sense::hover(),
                            );
                            let hit_rect = handle_rect.expand2(Vec2::new(0.0, 3.0));
                            let handle_resp = ui.interact(
                                hit_rect,
                                ui.id().with("live_chart_resize_handle"),
                                egui::Sense::click_and_drag(),
                            );
                            let active = handle_resp.hovered() || handle_resp.dragged();
                            if active {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
                            }
                            if handle_resp.dragged() {
                                self.live_chart_height = (self.live_chart_height
                                    + handle_resp.drag_delta().y)
                                    .clamp(260.0, 780.0);
                            }
                            if handle_resp.drag_stopped() {
                                self.save_chart_preferences();
                            }
                            if handle_resp.double_clicked() {
                                self.live_chart_height = 340.0;
                                self.save_chart_preferences();
                            }
                            let painter = ui.painter();
                            let center = handle_rect.center();
                            if active {
                                let bg_rect = egui::Rect::from_center_size(
                                    center,
                                    Vec2::new((panel_w - 24.0).max(320.0), 8.0),
                                );
                                painter.rect_filled(
                                    bg_rect,
                                    4.0,
                                    with_alpha(ACCENT_VIOLET, if handle_resp.dragged() { 56 } else { 30 }),
                                );
                            }
                            let grip_w = if active { 88.0 } else { 58.0 };
                            let grip_rect = egui::Rect::from_center_size(
                                center,
                                Vec2::new(grip_w, 3.5),
                            );
                            painter.rect_filled(
                                grip_rect,
                                2.0,
                                if active {
                                    ACCENT_VIOLET
                                } else {
                                    with_alpha(ACCENT_LAVENDER, 95)
                                },
                            );
                            if active {
                                let hint = if handle_resp.dragged() {
                                    format!("高度 {:.0}px", self.live_chart_height)
                                } else {
                                    "上下拖拽调整 K 线高度 · 双击恢复".to_owned()
                                };
                                painter.text(
                                    egui::pos2(grip_rect.right() + 8.0, center.y),
                                    egui::Align2::LEFT_CENTER,
                                    hint,
                                    egui::FontId::proportional(10.0),
                                    ACCENT_LAVENDER,
                                );
                            }
                            let _ = handle_resp
                                .on_hover_text("按住上下拖拽放大或缩小实盘 K 线卡片高度（下方卡片自动随动，双击恢复默认高度）");
                        }

                        let chart_asset_ref = self.chart_asset.clone();
                        ui.allocate_ui_with_layout(
                            Vec2::new(panel_w, 0.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_width(panel_w);
                                ui.spacing_mut().item_spacing.y = 8.0;
                                paper_action = self.paper_ui.show(
                                    ui,
                                    ctx,
                                    &merged_quotes,
                                    &chart_asset_ref,
                                    ai_creds,
                                    proxy,
                                );
                            },
                        );
                        if is_live_tab {
                            self.sync_chart_route();
                        }
                        match paper_action {
                            Some(paper_ui::PaperUiAction::OpenChart(sym)) => {
                                self.select_chart_asset(&sym);
                                self.dashboard_tab = DashboardTab::Chart;
                            }
                            Some(paper_ui::PaperUiAction::SyncLiveChart(sym, route)) => {
                                self.scanner_preview = (route != self.paper_ui.live_chart_route()).then_some(route);
                                self.select_chart_asset(&sym);
                                self.sync_market_assets();
                                if !self.chart_fullscreen {
                                    self.toggle_chart_fullscreen(ctx);
                                }
                                self.sync_chart_route();
                            }
                            Some(paper_ui::PaperUiAction::OpenChangeLivePassword) => {
                                self.password = Some(String::new());
                                self.live_change_pw_mode = true;
                                self.live_pw_old.clear();
                                self.live_pw_new.clear();
                                self.live_pw_confirm.clear();
                                self.live_pw_msg = None;
                                self.bad_password = false;
                                self.password_needs_focus = true;
                            }
                            None => {}
                        }
                        return;
                    }
                    let content_height = match self.dashboard_tab {
                        DashboardTab::Chart => chart_start + chart_height + 10.0,
                        DashboardTab::Holdings => {
                            sections_y - DASHBOARD_BODY_TOP
                                + holding_cards_bottom(holding_page.len())
                                + if pages > 1 { 40.0 } else { SECTION_GAP }
                        }
                        DashboardTab::Rebuy => DASHBOARD_BODY_HEIGHT + extra_h,
                        DashboardTab::Paper | DashboardTab::Live => 0.0,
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
                    if show_opp_banner {
                        if let (Some((slot_idx, asset, opp)), Some(key)) = (&best_opp, &opp_key) {
                            self.entry_opportunity_banner(ui, &canvas, *slot_idx, asset, opp, key);
                        }
                    }
                    let wyckoff_canvas = Board {
                        painter: canvas.painter.clone(),
                        origin: canvas.pos(0.0, banner_h),
                        content_scale_x,
                    };
                    self.wyckoff_panel(ui, &wyckoff_canvas);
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
        // Segmented tab track.
        let tab_track = canvas.rect(132.0, 264.0, 708.0, 38.0);
        canvas.painter.rect_stroke(
            tab_track,
            12.0,
            Stroke::new(1.0_f32, Color32::from_black_alpha(52)),
            egui::StrokeKind::Outside,
        );
        canvas.painter.rect(
            tab_track,
            12.0,
            CARD,
            Stroke::new(1.0_f32, BORDER_SUBTLE),
            egui::StrokeKind::Inside,
        );
        if tab_track.width() > 32.0 {
            canvas.painter.line_segment(
                [
                    egui::pos2(tab_track.left() + 14.0, tab_track.top() + 1.0),
                    egui::pos2(tab_track.right() - 14.0, tab_track.top() + 1.0),
                ],
                Stroke::new(1.0_f32, SPECULAR),
            );
        }
        let tab_count = DashboardTab::ALL.len() as f32;
        let tab_step = 700.0 / tab_count;
        let tab_w = tab_step - 2.0;
        for (index, tab) in DashboardTab::ALL.into_iter().enumerate() {
            let x = 136.0 + index as f32 * tab_step;
            let selected = self.dashboard_tab == tab;
            if ui
                .put(
                    canvas.rect(x, 268.0, tab_w, 30.0),
                    seg_button(tab.label(), selected),
                )
                .clicked()
            {
                if tab == DashboardTab::Live && !self.live_unlocked {
                    self.password = Some(String::new());
                    self.password_needs_focus = true;
                    self.bad_password = false;
                    self.live_change_pw_mode = false;
                    self.live_pw_msg = None;
                } else {
                    self.dashboard_tab = tab;
                    self.sync_chart_route();
                }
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
            DashboardTab::Paper | DashboardTab::Live => {}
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
            .corner_radius(8)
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

    fn strip(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> Option<MiniPopover> {
        let monitor = ctx
            .input(|input| input.viewport().monitor_size)
            .unwrap_or(Vec2::new(1280.0, 800.0));
        let (_, pages) = self.mini_page_assets(monitor.x);
        if pages > 1 {
            let wheel_y = ctx.input(|input| input.raw_scroll_delta.y);
            if wheel_y.abs() >= 10.0 {
                if wheel_y < 0.0 {
                    self.page = (self.page + 1) % pages;
                } else {
                    self.page = (self.page + pages - 1) % pages;
                }
                self.compact_popover_rect = None;
                self.popover_blur_applied = false;
                self.mini_geometry(ctx, false);
            }
        }
        let (assets, pages) = self.mini_page_assets(monitor.x);
        let strip_origin = ctx
            .input(|input| input.viewport().inner_rect.or(input.viewport().outer_rect))
            .map(|r| r.min)
            .unwrap_or(egui::Pos2::ZERO);
        let size = self.mini_layout(&assets, pages, monitor.x);
        let bounds = ui.max_rect();
        if (bounds.width() - size.width).abs() > 4.0 && bounds.width() > 60.0 {
            self.mini_geometry(ctx, false);
        }
        let bar_inset = if cfg!(windows) { 0.0 } else { 1.0 };
        let bar_radius = 8.0_f32;
        let bar_rect = egui::Rect::from_min_max(
            bounds.min + Vec2::splat(bar_inset),
            egui::pos2(
                bounds.min.x + size.width.min(bounds.width()) - bar_inset,
                bounds.min.y + TITLE_HEIGHT - bar_inset,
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
            return None;
        }
        if drag_response.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        // Unified frosted-glass top toolbar capsule matching main titlebar() height (TITLE_HEIGHT).
        if !cfg!(windows) {
            ui.painter().rect_stroke(
                bar_rect,
                bar_radius,
                Stroke::new(1.0_f32, Color32::from_black_alpha(48)),
                egui::StrokeKind::Outside,
            );
        }
        ui.painter().rect(
            bar_rect,
            bar_radius,
            CARD,
            Stroke::new(1.0_f32, BORDER_SUBTLE),
            egui::StrokeKind::Inside,
        );
        let spec_inset = bar_radius + 2.0;
        if bar_rect.width() > spec_inset * 2.0 + 4.0 {
            ui.painter().line_segment(
                [
                    egui::pos2(bar_rect.left() + spec_inset, bar_rect.top() + 1.0),
                    egui::pos2(bar_rect.right() - spec_inset, bar_rect.top() + 1.0),
                ],
                Stroke::new(1.0_f32, SPECULAR),
            );
        }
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

        let stamp = self
            .quotes
            .values()
            .chain(self.supplemental.values())
            .map(|q| q.stamp)
            .max();
        let status_tip = stamp
            .map(|s| format!("更新 {}", beijing(s, "%H:%M:%S")))
            .unwrap_or_else(|| "连接中…".into());

        let mut hovered_popover: Option<MiniPopover> = None;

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
                let hovered_tile = !drag_response.dragged() && ui.rect_contains_pointer(tile_rect);
                if hovered_tile {
                    ui.painter().rect(
                        tile_rect,
                        8.0,
                        with_alpha(ELEVATED, 195),
                        Stroke::new(1.0_f32, with_alpha(ACCENT_VIOLET, 165)),
                        egui::StrokeKind::Inside,
                    );
                }
                let quote = self.quote_for(asset);
                let price = quote.map(|q| q.price);
                let row = self.record(asset);
                let clipped = ui.painter().with_clip_rect(tile_rect);

                // Crisp mini coin logo scaled to fit inside the 34px toolbar.
                let icon_center = canvas.pos(x + 13.0, cy);
                icons::paint(&clipped, icon_center, 7.6, asset, BADGE_WELL, ICON_SUBCARD, INK);

                // Inline ticker + live price + compact delta/PnL badge (auto-fit so data never truncates).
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
                let p_text = price_text(asset, price);
                let avail_text_w = (tile_w - 26.0).max(40.0);
                let mut sym_pt = 10.0_f32;
                let mut price_pt = 11.5_f32;
                let mut badge_pt = 9.5_f32;
                let mut gap_x = 4.5_f32;

                type MeasuredTile = (
                    Arc<egui::Galley>,
                    Arc<egui::Galley>,
                    Option<(Arc<egui::Galley>, Color32)>,
                    f32,
                );
                let measure = |sp: f32, pp: f32, bp: f32, g: f32| -> MeasuredTile {
                    let sg = clipped.layout_no_wrap(
                        asset.clone(),
                        egui::FontId::proportional(sp),
                        if hovered_tile { INK } else { DIM },
                    );
                    let pg = clipped.layout_no_wrap(
                        p_text.clone(),
                        egui::FontId::proportional(pp),
                        INK,
                    );
                    let bg = metric.as_ref().map(|(txt, col)| {
                        (
                            clipped.layout_no_wrap(txt.clone(), egui::FontId::proportional(bp), *col),
                            *col,
                        )
                    });
                    let total = sg.size().x
                        + g
                        + pg.size().x
                        + bg.as_ref().map(|(b, _)| g + b.size().x).unwrap_or(0.0);
                    (sg, pg, bg, total)
                };

                let (mut sym_galley, mut price_galley, mut badge_galley, mut total_w) =
                    measure(sym_pt, price_pt, badge_pt, gap_x);
                if total_w > avail_text_w {
                    sym_pt = 9.2;
                    price_pt = 10.2;
                    badge_pt = 8.8;
                    gap_x = 3.0;
                    let (sg, pg, bg, tw) = measure(sym_pt, price_pt, badge_pt, gap_x);
                    sym_galley = sg;
                    price_galley = pg;
                    badge_galley = bg;
                    total_w = tw;
                }
                if total_w > avail_text_w {
                    sym_pt = 8.5;
                    price_pt = 9.5;
                    badge_pt = 8.2;
                    gap_x = 2.0;
                    let (sg, pg, bg, _) = measure(sym_pt, price_pt, badge_pt, gap_x);
                    sym_galley = sg;
                    price_galley = pg;
                    badge_galley = bg;
                }

                let mut cursor_x = x + 23.0;
                clipped.galley(
                    canvas.pos(cursor_x, cy - sym_galley.size().y * 0.5),
                    sym_galley.clone(),
                    if hovered_tile { INK } else { DIM },
                );
                cursor_x += sym_galley.size().x + gap_x;

                clipped.galley(
                    canvas.pos(cursor_x, cy - price_galley.size().y * 0.5),
                    price_galley.clone(),
                    INK,
                );
                cursor_x += price_galley.size().x + gap_x;

                if let Some((bg, badge_color)) = badge_galley {
                    if cursor_x + bg.size().x <= x + tile_w - 2.0 {
                        clipped.galley(
                            canvas.pos(cursor_x, cy - bg.size().y * 0.5),
                            bg,
                            badge_color,
                        );
                    }
                }

                // Collect hover info for the independent floating overlay (zero resize, zero occlusion).
                if hovered_tile {
                    let head = format!(
                        "{asset}/{}  {}",
                        currency(asset),
                        price_text(asset, price)
                    );
                    let chg_seg = quote
                        .filter(|q| asset != "USDT" && q.change.is_finite())
                        .map(|q| {
                            (
                                format!("24h {:+.2}%", q.change),
                                if q.change >= 0.0 { GAIN } else { ALERT },
                            )
                        });
                    let pnl_seg = if let Some((pnl, pct)) = row.pnl(price) {
                        Some((format!("浮盈亏 {pnl:+.2} ({pct:+.2}%)"), money_color(pnl)))
                    } else if let Some((qty, p)) = row.quantity.zip(price) {
                        Some((format!("市值 {:.2}", qty * p), ACCENT_CYAN))
                    } else {
                        None
                    };
                    hovered_popover = Some(MiniPopover {
                        anchor_x: strip_origin.x + tile_rect.center().x,
                        head,
                        chg_seg,
                        pnl_seg,
                        time_txt: status_tip.clone(),
                    });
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
                self.compact_popover_rect = None;
                self.popover_blur_applied = false;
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
            let control = ui.interact(
                rect,
                ui.id().with(("compact window button", index)),
                egui::Sense::click(),
            );
            if control.hovered() {
                ui.painter().rect_filled(
                    rect.shrink2(Vec2::new(4.0, 3.0)),
                    8.0,
                    ELEVATED,
                );
                if !drag_response.dragged() {
                    hovered_popover = Some(MiniPopover {
                        anchor_x: strip_origin.x + rect.center().x,
                        head: (*tip).to_owned(),
                        chg_seg: None,
                        pnl_seg: None,
                        time_txt: String::new(),
                    });
                }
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
                    0 => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        return None;
                    }
                    1 => {
                        self.restore(ctx);
                        return None;
                    }
                    _ => unreachable!(),
                }
            }
        }
        let close = egui::Rect::from_min_max(
            egui::pos2(controls_right - WINDOW_BUTTON_WIDTH, bar_rect.top()),
            egui::pos2(controls_right, bar_rect.bottom()),
        );
        let close_resp = ui.interact(close, ui.id().with("compact close button"), egui::Sense::click());
        if close_resp.hovered() {
            ui.painter().rect_filled(close.shrink2(Vec2::new(4.0, 3.0)), 8.0, ALERT);
            if !drag_response.dragged() {
                hovered_popover = Some(MiniPopover {
                    anchor_x: strip_origin.x + close.center().x,
                    head: "关闭应用".into(),
                    chg_seg: None,
                    pnl_seg: None,
                    time_txt: String::new(),
                });
            }
        }
        ui.painter().text(
            close.center(),
            egui::Align2::CENTER_CENTER,
            "×",
            egui::FontId::proportional(15.5),
            if close_resp.hovered() { INK } else { DIM },
        );
        if close_resp.clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return None;
        }
        if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
            self.restore(ctx);
            return None;
        }
        if !self.compact {
            return None;
        }
        hovered_popover
    }

    fn mini_hover_popover_rect(
        strip_rect: egui::Rect,
        anchor_x: f32,
        pop_size: Vec2,
        monitor: Vec2,
    ) -> egui::Rect {
        let on_primary = strip_rect.min.x >= -strip_rect.width() * 0.25
            && strip_rect.min.x < monitor.x
            && strip_rect.min.y >= -strip_rect.height() * 0.25
            && strip_rect.min.y < monitor.y;
        let below_y = strip_rect.bottom() + MINI_POPOVER_GAP;
        let above_y = strip_rect.top() - MINI_POPOVER_GAP - pop_size.y;
        let y = if on_primary && below_y + pop_size.y > monitor.y - 6.0 && above_y >= 0.0 {
            above_y
        } else {
            below_y
        };
        let raw_x = anchor_x - pop_size.x * 0.5;
        let x = if on_primary {
            let max_x = (monitor.x - pop_size.x - 8.0).max(8.0);
            raw_x.clamp(8.0, max_x)
        } else {
            raw_x
        };
        egui::Rect::from_min_size(egui::pos2(x.round(), y.round()), pop_size)
    }

    fn show_mini_popover(&mut self, ctx: &egui::Context, popover: Option<MiniPopover>) {
        let Some(pop) = popover.filter(|_| self.compact) else {
            self.compact_popover_rect = None;
            self.popover_blur_applied = false;
            return;
        };
        let Some(strip_rect) =
            ctx.input(|input| input.viewport().inner_rect.or(input.viewport().outer_rect))
        else {
            return;
        };
        let monitor = ctx
            .input(|input| input.viewport().monitor_size)
            .unwrap_or(Vec2::new(1280.0, 800.0));
        let (head_w, sep_w, chg_w, pnl_w, time_w) = ctx.fonts(|fonts| {
            let measure = |txt: &str, size: f32| {
                if txt.is_empty() {
                    0.0
                } else {
                    fonts
                        .layout_no_wrap(txt.to_owned(), egui::FontId::proportional(size), INK)
                        .size()
                        .x
                }
            };
            (
                measure(&pop.head, 11.0),
                measure("·", 10.5),
                pop.chg_seg
                    .as_ref()
                    .map(|(t, _)| measure(t, 10.5))
                    .unwrap_or(0.0),
                pop.pnl_seg
                    .as_ref()
                    .map(|(t, _)| measure(t, 10.5))
                    .unwrap_or(0.0),
                measure(&pop.time_txt, 9.8),
            )
        });
        let mut content_w = 24.0 + head_w;
        if pop.chg_seg.is_some() {
            content_w += 14.0 + sep_w + chg_w;
        }
        if pop.pnl_seg.is_some() {
            content_w += 14.0 + sep_w + pnl_w;
        }
        if !pop.time_txt.is_empty() {
            content_w += 14.0 + time_w;
        }
        let max_w = (monitor.x - 16.0).max(160.0);
        let pop_size = Vec2::new(content_w.ceil().clamp(96.0, max_w), MINI_POPOVER_HEIGHT);
        let pop_rect = Self::mini_hover_popover_rect(strip_rect, pop.anchor_x, pop_size, monitor);
        let moved_or_resized = self.compact_popover_rect != Some(pop_rect);

        let popover_id = egui::ViewportId::from_hash_of("mini_strip_hover_popover");
        let builder = egui::ViewportBuilder::default()
            .with_title(MINI_POPOVER_TITLE)
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_active(false)
            .with_taskbar(false)
            .with_mouse_passthrough(true)
            .with_resizable(false)
            .with_position(pop_rect.min)
            .with_inner_size(pop_rect.size());

        ctx.show_viewport_immediate(popover_id, builder, |vctx, _class| {
            vctx.set_zoom_factor(1.0);
            if moved_or_resized {
                vctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pop_rect.min));
                vctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(pop_rect.size()));
            }
            egui::CentralPanel::default()
                .frame(Frame::new().fill(Color32::TRANSPARENT).inner_margin(0))
                .show(vctx, |ui| {
                    let card_rect = ui.max_rect().shrink(0.5);
                    let radius = 8.0;
                    ui.painter().rect(
                        card_rect,
                        radius,
                        STRIP_DRAWER_BG,
                        Stroke::new(1.0_f32, with_alpha(ACCENT_VIOLET, 165)),
                        egui::StrokeKind::Inside,
                    );
                    let spec_inset = radius + 2.0;
                    if card_rect.width() > spec_inset * 2.0 + 4.0 {
                        ui.painter().line_segment(
                            [
                                egui::pos2(card_rect.left() + spec_inset, card_rect.top() + 1.0),
                                egui::pos2(card_rect.right() - spec_inset, card_rect.top() + 1.0),
                            ],
                            Stroke::new(1.0_f32, SPECULAR),
                        );
                    }
                    let dy = card_rect.center().y;
                    let mut dx = card_rect.left() + 12.0;
                    let max_x = card_rect.right() - 10.0;
                    let dclip =
                        ui.painter().with_clip_rect(card_rect.shrink2(Vec2::new(6.0, 1.0)));

                    let draw_seg =
                        |p: &egui::Painter, cx: &mut f32, txt: &str, col: Color32, size: f32, gap: f32| {
                            if *cx >= max_x {
                                return;
                            }
                            let g = p.layout_no_wrap(
                                txt.to_owned(),
                                egui::FontId::proportional(size),
                                col,
                            );
                            let w = g.size().x;
                            p.galley(egui::pos2(*cx, dy - g.size().y * 0.5), g, col);
                            *cx += w + gap;
                        };

                    draw_seg(&dclip, &mut dx, &pop.head, INK, 11.0, 7.0);
                    if let Some((txt, col)) = &pop.chg_seg {
                        draw_seg(&dclip, &mut dx, "·", MUTED, 10.5, 7.0);
                        draw_seg(&dclip, &mut dx, txt, *col, 10.5, 7.0);
                    }
                    if let Some((txt, col)) = &pop.pnl_seg {
                        draw_seg(&dclip, &mut dx, "·", MUTED, 10.5, 7.0);
                        draw_seg(&dclip, &mut dx, txt, *col, 10.5, 7.0);
                    }
                    if !pop.time_txt.is_empty() {
                        let time_g = dclip.layout_no_wrap(
                            pop.time_txt.clone(),
                            egui::FontId::proportional(9.8),
                            DIM,
                        );
                        if dx + time_g.size().x <= max_x + 4.0 {
                            dclip.galley(
                                egui::pos2(max_x - time_g.size().x, dy - time_g.size().y * 0.5),
                                time_g,
                                DIM,
                            );
                        }
                    }
                });
        });

        self.compact_popover_rect = Some(pop_rect);
        if !self.popover_blur_applied {
            #[cfg(target_os = "macos")]
            {
                self.popover_blur_applied = glass::enable_window_blur(42);
            }
            #[cfg(not(target_os = "macos"))]
            {
                self.popover_blur_applied = true;
            }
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
                    .show_dark(ui, body);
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

    fn cached_system_proxy(&mut self, force: bool) -> Option<String> {
        let stale = self
            .detected_sys_proxy_at
            .is_none_or(|t| t.elapsed() >= Duration::from_secs(5));
        if force || stale {
            self.detected_sys_proxy = market::system_proxy_url();
            self.detected_sys_proxy_at = Some(Instant::now());
        }
        self.detected_sys_proxy.clone()
    }

    fn analysis_dialog(&mut self, ctx: &egui::Context) {
        if let Some(receiver) = &self.analysis.pending {
            match receiver.try_recv() {
                Ok(result) => {
                    self.analysis.result = Some(result);
                    self.analysis.pending = None;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.analysis.result = Some(Err("AI 请求已中断。".into()));
                    self.analysis.pending = None;
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        if !self.analysis.open {
            return;
        }
        let sys_proxy_cached = self.cached_system_proxy(false);
        let mut proxy_changed = false;
        let mut keys_changed = false;
        let mut want_clear_key = false;
        let mut want_refresh_proxy = false;
        let mut want_test_conn = false;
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
                        Err(error) => ui.colored_label(ALERT, error),
                    };
                }
                ui.add_space(10.0);
                Frame::new()
                    .fill(WELL)
                    .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                    .corner_radius(8)
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("AI 引擎").color(DIM));
                            let prev_provider = self.analysis.provider;
                            let mut provider = self.analysis.provider;
                            for option in analysis::Provider::ALL {
                                ui.selectable_value(&mut provider, option, option.label());
                            }
                            self.analysis.set_provider(provider);
                            if self.analysis.provider != prev_provider {
                                keys_changed = true;
                            }
                            ui.add_space(6.0);
                            ui.label(RichText::new("模型").color(DIM));
                            let prev_model = self.analysis.model.clone();
                            egui::ComboBox::from_id_salt("ai model picker")
                                .width(154.0)
                                .selected_text(&self.analysis.model)
                                .show_ui(ui, |ui| {
                                    for &m in self.analysis.provider.models() {
                                        ui.selectable_value(&mut self.analysis.model, m.into(), m);
                                    }
                                });
                            if self.analysis.model != prev_model {
                                keys_changed = true;
                            }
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
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(self.analysis.active_key_mut())
                                            .password(true)
                                            .desired_width(250.0)
                                            .hint_text(hint),
                                    )
                                    .changed()
                                {
                                    keys_changed = true;
                                }
                                if !self.analysis.active_key().trim().is_empty() {
                                    ui.label(RichText::new("✓ 已记住本机").small().color(GAIN));
                                    if ui
                                        .small_button("清除")
                                        .on_hover_text("清除本机保存的当前 AI 密钥")
                                        .clicked()
                                    {
                                        want_clear_key = true;
                                    }
                                }
                                ui.hyperlink_to("获取密钥", url);
                            });
                        }
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            let manual_trimmed = self.ai_proxy_override.trim();
                            let (status_txt, status_col) = if !manual_trimmed.is_empty() {
                                match analysis::normalize_proxy_url(manual_trimmed) {
                                    Some(url) => (format!("代理：手动 {url}"), ACCENT_CYAN),
                                    None => ("代理格式无效（需 HTTP，如 127.0.0.1:7890）".into(), LOSS),
                                }
                            } else if let Some(ref p) = sys_proxy_cached {
                                (format!("代理：自动识别 {p}"), GAIN)
                            } else {
                                ("代理：未检测到系统 HTTP 代理（直连）".into(), ACCENT_AMBER)
                            };
                            ui.label(RichText::new(status_txt).small().color(status_col));
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.ai_proxy_override)
                                        .desired_width(160.0)
                                        .hint_text("手动代理(留空自动)"),
                                )
                                .changed()
                            {
                                proxy_changed = true;
                            }
                            if ui.add(action("重检代理")).clicked() {
                                want_refresh_proxy = true;
                            }
                            let test_busy = self.ai_conn_test_pending.is_some();
                            let has_k_now = self.analysis.provider.env_key().is_some()
                                || !self.analysis.active_key().trim().is_empty();
                            if ui
                                .add_enabled(
                                    !test_busy && has_k_now,
                                    action(if test_busy { "测试中…" } else { "测试连接" }),
                                )
                                .on_hover_text("零消耗检测当前 API 密钥、网络代理与模型接口是否畅通")
                                .clicked()
                            {
                                want_test_conn = true;
                            }
                        });
                        if let Some(ref res) = self.ai_conn_test_status {
                            match res {
                                Ok(msg) => ui.label(RichText::new(msg).small().color(GAIN)),
                                Err(err) => ui.label(RichText::new(err).small().color(LOSS)),
                            };
                        }
                        ui.add_space(3.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.checkbox(
                                &mut self.analysis.critic_enabled,
                                "🛡 启用正反方辩论审校（Critic 强制列 3 条反方风险点，防确认偏差）",
                            );
                            let backup_cnt = self
                                .analysis
                                .failover_candidates(self.analysis.provider, &self.analysis.model)
                                .len();
                            if backup_cnt > 1 {
                                ui.label(
                                    RichText::new(format!("⚡ 故障转移池：{backup_cnt} 家就绪"))
                                        .small()
                                        .color(ACCENT_CYAN),
                                );
                            }
                        });
                        ui.label(
                            RichText::new(
                                "AI 解读可选。点击后发送公开 K 线、盘口微结构、爆仓流与快讯摘要，可能产生 API 费用。",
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
        if want_clear_key {
            let p = self.analysis.provider;
            let m = self.analysis.model.clone();
            self.analysis.clear_key(p, p, &m);
        } else if keys_changed {
            let p = self.analysis.provider;
            let m = self.analysis.model.clone();
            self.analysis.save_keys(p, &m);
        }
        if want_refresh_proxy {
            self.cached_system_proxy(true);
        }
        if want_test_conn {
            let prov = self.analysis.provider;
            let mdl = self.analysis.model.clone();
            let k = prov
                .env_key()
                .map(|(_, v)| v)
                .unwrap_or_else(|| self.analysis.active_key().trim().into());
            self.launch_ai_conn_test(ctx, prov, mdl, k);
        }
        if proxy_changed {
            self.save_chart_preferences();
        }
        if action == PopupAction::Dismiss {
            self.analysis.open = false;
        } else if action == PopupAction::Primary {
            let provider = self.analysis.provider;
            let model = self.analysis.model.clone();
            let candidates = self.analysis.failover_candidates(provider, &model);
            let enable_critic = self.analysis.critic_enabled;
            let manual_proxy = self.ai_proxy_override.clone();
            let method = self.analysis.method;
            let mut facts = self.chart.analysis_facts(method);
            if let Some(d) = self.derivatives.get(&self.chart_asset) {
                let mut mline = format!(
                    "永续微结构({}): 资金费率 {:+.4}%",
                    d.source,
                    d.funding_rate * 100.0
                );
                if let Some(imb) = d.orderbook_imbalance {
                    mline.push_str(&format!(" · 前20档盘口失衡 {:+.1}%", imb * 100.0));
                }
                if let Some(top) = d.top_ls_ratio {
                    mline.push_str(&format!(" · 大户多空比 {top:.2}"));
                }
                if let Some(g) = d.global_ls_ratio {
                    mline.push_str(&format!(" · 全网多空比 {g:.2}"));
                }
                facts.push(mline);
            }
            if let Some(it) = self.intel.get(&self.chart_asset) {
                facts.extend(it.fact_lines());
            }
            if let Ok(eng) =
                virtual_diary::paper::PaperEngine::open(&virtual_diary::default_paper_db_path())
            {
                if let Ok(digest) = eng.ai_learning_digest(Some(&self.chart_asset)) {
                    facts.extend(digest.to_fact_lines());
                }
            }
            let market_label = label.clone();
            let closed = self.chart.closed_candles();
            let data = closed[closed.len().saturating_sub(48)..].to_vec();
            let (send, receive) = mpsc::channel();
            let ctx = ctx.clone();
            self.analysis.request_label = format!(
                "{} ({model}){} · {} · {label}",
                provider.label(),
                if enable_critic { " + 🛡Critic" } else { "" },
                method.label()
            );
            self.analysis.result = None;
            self.analysis.pending = Some(receive);
            std::thread::spawn(move || {
                let _ = send.send(analysis::analyze_with_debate_and_failover(
                    &candidates,
                    &market_label,
                    method,
                    &facts,
                    &data,
                    &manual_proxy,
                    enable_critic,
                ));
                ctx.request_repaint();
            });
        }
    }

    fn open_calibration_modal(&mut self, slot: Option<usize>) {
        if self.editor.is_some()
            || self.purchase.is_some()
            || self.password.is_some()
            || self.analysis.open
            || self.config_error.is_some()
        {
            return;
        }
        if let Some(idx) = slot {
            self.calibration_period_idx = idx.min(4);
        }
        self.calibration_open = true;
        self.calibration_status = None;
        self.run_calibration_for_slot(self.calibration_period_idx);
    }

    fn gemini_api_key(&self) -> Option<String> {
        let provider = self.evolve_provider;
        provider.env_key().map(|(_, v)| v).or_else(|| {
            let k = self.analysis.key_for(provider).trim();
            (!k.is_empty()).then(|| k.to_owned())
        })
    }

    fn slot_to_period(idx: usize) -> Period {
        match idx.min(4) {
            0 => Period::Hour,
            1 => Period::FourHours,
            2 => Period::Day,
            3 => Period::Week,
            _ => Period::Month,
        }
    }

    /// Picks the deepest valid historical candle series for `slot` (`1H/4H/日K/周K/月K`)
    /// across live K-line chart (up to 1000 bars), persistent in-memory K-line history cache,
    /// and multi-period Wyckoff snapshots — never drops valid candles on transient exchange failover.
    fn best_bars_for_slot(&self, idx: usize) -> Vec<market::Candle> {
        let idx = idx.min(4);
        let period = Self::slot_to_period(idx);
        let mut best: &[market::Candle] = &[];
        if self.chart_period == period && self.chart.candles().len() > best.len() {
            best = self.chart.candles();
        }
        if let Some((_, cached)) = self
            .chart_history_cache
            .get(&(self.chart_asset.clone(), period.id()))
        {
            if cached.len() > best.len() {
                best = cached.as_slice();
            }
        }
        if let Some(snap) = self.wyckoff[idx]
            .as_ref()
            .filter(|s| s.asset == self.chart_asset && s.bars.len() > best.len())
        {
            best = snap.bars.as_slice();
        }
        best.to_vec()
    }

    fn store_deep_bars(&mut self, slot: usize, asset: &str, period: Period, source: String, bars: Vec<market::Candle>) {
        if bars.len() < 2 {
            return;
        }
        let cache_key = (asset.to_owned(), period.id());
        let replace_cache = self
            .chart_history_cache
            .get(&cache_key)
            .is_none_or(|(_, old)| bars.len() >= old.len());
        if replace_cache {
            self.chart_history_cache
                .insert(cache_key, (source.clone(), bars.clone()));
        }
        if self.dashboard_tab != DashboardTab::Live
            && asset == self.chart_asset
            && self.chart_period == period
            && bars.len() > self.chart.candles().len()
        {
            self.chart.update(source.clone(), bars.clone());
        }
        if asset == self.chart_asset && slot < self.wyckoff.len() {
            let need_update = self.wyckoff[slot]
                .as_ref()
                .is_none_or(|s| s.asset != asset || bars.len() > s.bars.len());
            if need_update {
                let now_ms = chrono::Utc::now().timestamp_millis();
                let reading = wyckoff::read_live(&bars, period.duration_ms(), now_ms);
                let closed_len = bars.len().saturating_sub(1);
                let closed_stamp = closed_len
                    .checked_sub(1)
                    .and_then(|i| bars.get(i))
                    .map_or(0, |b| b.stamp);
                let bt_key = (closed_len, closed_stamp);
                let lbl = ["1H", "4H", "日K", "周K", "月K"][slot];
                let backtest = resonance::backtest_recent(&bars, slot >= 2 || self.chart_log_scale, lbl);
                self.wyckoff[slot] = Some(WyckoffSnapshot {
                    asset: asset.to_owned(),
                    requested: self.wyckoff_market().to_owned(),
                    period,
                    source,
                    bars,
                    reading,
                    resonance: None,
                    backtest,
                    backtest_key: bt_key,
                    received: Instant::now(),
                    updated_stamp: now_ms,
                });
                self.recompute_resonance();
            }
        }
    }

    fn launch_deep_history_fetch(&mut self, ctx: &egui::Context, idx: usize) {
        let idx = idx.min(4);
        if self.chart_asset.is_empty() || self.chart_asset == "USDT" {
            return;
        }
        if self
            .deep_fetch_pending
            .as_ref()
            .is_some_and(|j| j.slot == idx && j.asset == self.chart_asset)
        {
            return;
        }
        let period = Self::slot_to_period(idx);
        let asset = self.chart_asset.clone();
        self.deep_fetch_attempted
            .insert((asset.clone(), period.id()), Instant::now());
        let preferred = self.wyckoff_market().to_owned();
        let (tx, rx) = mpsc::channel();
        let ctx_bg = ctx.clone();
        self.deep_fetch_pending = Some(DeepHistoryJob {
            slot: idx,
            asset: asset.clone(),
            period,
            rx,
        });
        std::thread::spawn(move || {
            let res = market::fetch_deep_history(&preferred, &asset, period);
            let _ = tx.send(res);
            ctx_bg.request_repaint();
        });
    }

    fn launch_ai_conn_test(
        &mut self,
        ctx: &egui::Context,
        provider: analysis::Provider,
        model: String,
        key: String,
    ) {
        if self.ai_conn_test_pending.is_some() {
            return;
        }
        let manual_proxy = self.ai_proxy_override.clone();
        let (tx, rx) = mpsc::channel();
        let ctx_bg = ctx.clone();
        self.ai_conn_test_status = None;
        self.ai_conn_test_pending = Some(rx);
        std::thread::spawn(move || {
            let res = analysis::test_connection(provider, &model, &key, &manual_proxy);
            let _ = tx.send(res);
            ctx_bg.request_repaint();
        });
    }

    fn poll_ai_conn_test(&mut self) {
        let Some(ref rx) = self.ai_conn_test_pending else {
            return;
        };
        let done = match rx.try_recv() {
            Ok(res) => Some(res),
            Err(mpsc::TryRecvError::Disconnected) => Some(Err("连接测试中断。".into())),
            Err(mpsc::TryRecvError::Empty) => None,
        };
        if let Some(res) = done {
            self.ai_conn_test_pending = None;
            if self.calibration_open {
                self.calibration_status = Some(match &res {
                    Ok(m) => m.clone(),
                    Err(e) => format!("连接测试失败：{e}"),
                });
            }
            self.ai_conn_test_status = Some(res);
        }
    }

    fn launch_batch_blind_test(&mut self, ctx: &egui::Context) {
        if self.batch_blind_pending.is_some() {
            return;
        }
        let mut assets = Vec::new();
        if !self.chart_asset.is_empty() && self.chart_asset != "USDT" {
            assets.push(self.chart_asset.clone());
        }
        for a in &self.cache.assets {
            if a != "USDT" && !assets.contains(a) && assets.len() < 3 {
                assets.push(a.clone());
            }
        }
        if assets.is_empty() {
            self.calibration_status = Some("请先选择或添加现货币种后再运行加速盲测。".into());
            return;
        }
        let preferred = self.wyckoff_market().to_owned();
        let ledger_snap = self.ledger.clone();
        let use_log_pref = self.chart_log_scale;
        let (tx, rx) = mpsc::channel();
        let ctx_bg = ctx.clone();
        self.batch_blind_pending = Some(BatchBlindJob { rx });
        self.calibration_status = Some(format!(
            "⚡ 正在拉取 {} 等 {} 个币种的深度历史 K 线（最多 3000 根/周期）并并行执行多周期样本外盲测…",
            assets[0],
            assets.len()
        ));
        std::thread::spawn(move || {
            let mut results: Vec<BatchBlindEntry> = Vec::new();
            let slots: [(usize, Period, &str); 3] = [
                (0, Period::Hour, "1H"),
                (1, Period::FourHours, "4H"),
                (2, Period::Day, "日K"),
            ];
            for (a_idx, asset) in assets.into_iter().enumerate() {
                // Active asset runs 1H + 4H + 日K; extra portfolio assets run 1H + 4H to stay fast (<8s).
                let count = if a_idx == 0 { 3 } else { 2 };
                for &(slot, period, lbl) in &slots[..count] {
                    if let Some((source, bars)) = market::fetch_deep_history(&preferred, &asset, period) {
                        if bars.len() >= 56 {
                            let use_log = slot >= 2 || use_log_pref;
                            let prop = calibration::run_walk_forward_calibration(
                                &asset,
                                lbl,
                                &bars,
                                use_log,
                                &ledger_snap,
                            );
                            results.push((slot, asset.clone(), period, source, bars, prop));
                        }
                    }
                }
            }
            let _ = tx.send(results);
            ctx_bg.request_repaint();
        });
    }

    fn poll_batch_blind_test(&mut self) {
        let Some(ref job) = self.batch_blind_pending else {
            return;
        };
        let done = match job.rx.try_recv() {
            Ok(res) => Some(res),
            Err(mpsc::TryRecvError::Disconnected) => Some(Vec::new()),
            Err(mpsc::TryRecvError::Empty) => None,
        };
        let Some(results) = done else {
            return;
        };
        self.batch_blind_pending = None;
        if results.is_empty() {
            self.calibration_status =
                Some("深度加速盲测未获取到足够历史 K 线，请检查网络连接或代理。".into());
            return;
        }
        let mut total_bars = 0usize;
        let mut total_samples = 0u32;
        let groups = results.len();
        for (slot, asset, period, source, bars, prop) in results {
            total_bars += bars.len();
            total_samples += prop.sample_in as u32 + prop.sample_oos as u32;
            self.ledger.record_blind_test_snapshot(&prop);
            self.store_deep_bars(slot, &asset, period, source, bars);
            if asset == self.chart_asset && self.calibration_period_idx.min(4) == slot {
                self.calibration_proposal = Some(prop);
            }
        }
        let ready = self
            .ledger
            .readiness_assessment(self.calibration_proposal.as_ref());
        self.calibration_status = Some(format!(
            "✓ 深度加速盲测完成：覆盖 {groups} 组币种×周期（共 {total_bars} 根 K 线 · 本轮检验 {total_samples} 笔独立样本）｜总体完成度 {:.0}% [{}]",
            ready.progress_pct, ready.grade_label
        ));
    }

    fn poll_deep_history_fetch(&mut self) {
        let Some(ref job) = self.deep_fetch_pending else {
            return;
        };
        let done = match job.rx.try_recv() {
            Ok(res) => Some(res),
            Err(mpsc::TryRecvError::Disconnected) => Some(None),
            Err(mpsc::TryRecvError::Empty) => None,
        };
        let Some(result) = done else {
            return;
        };
        let Some(job) = self.deep_fetch_pending.take() else {
            return;
        };
        if let Some((source, bars)) = result {
            let count = bars.len();
            self.store_deep_bars(job.slot, &job.asset, job.period, source, bars);
            if self.calibration_open
                && self.calibration_period_idx.min(4) == job.slot
                && self.chart_asset == job.asset
            {
                self.run_calibration_for_slot(job.slot);
                let lbl = ["1H", "4H", "日K", "周K", "月K"][job.slot];
                self.calibration_status = Some(format!(
                    "✓ 已拉取 {} {lbl} 深度历史 K 线（共 {count} 根），已刷新样本外盲测数据",
                    job.asset
                ));
            }
        }
    }

    fn launch_gemini_evolution(&mut self, ctx: &egui::Context, idx: usize, auto_apply: bool) {
        if !self.ledger.survival.can_fund_gemini() {
            self.calibration_status = Some(
                "☠ Gemini 供养金已耗尽（$0.00），系统已硬性终止供养！需策略在实盘验证中重新赚回正盈利，或手动注入种子金复活。".into(),
            );
            return;
        }
        if self.gemini_evolve_pending.is_some() {
            return;
        }
        let provider = self.evolve_provider;
        let p_name = provider.short_label();
        let model = self.gemini_model.clone();
        let candidates = self.analysis.failover_candidates(provider, &model);
        if candidates.is_empty() {
            self.calibration_status = Some(format!(
                "请先在下方输入 {p_name}（或任意备用供应商）API 密钥。"
            ));
            return;
        }
        if self.chart_asset.is_empty() || self.chart_asset == "USDT" {
            self.calibration_status = Some("请先选择一个现货币种（如 BTC / ETH / SOL）。".into());
            return;
        }
        let idx = idx.min(4);
        let lbl = ["1H", "4H", "日K", "周K", "月K"][idx];
        let period_enum = Self::slot_to_period(idx);
        let local_bars = self.best_bars_for_slot(idx);
        let need_deep_fetch = local_bars.len() < 800;
        let use_log = idx >= 2 || self.chart_log_scale;
        let active_prof = self.ledger.active_profile(&self.chart_asset, lbl);
        let ledger_snapshot = self.ledger.clone();
        let preferred_market = self.wyckoff_market().to_owned();
        let manual_proxy = self.ai_proxy_override.clone();
        let (tx, rx) = mpsc::channel();
        let ctx_bg = ctx.clone();
        let asset_name = self.chart_asset.clone();
        let period_name = lbl.to_owned();

        self.gemini_evolve_pending = Some(GeminiEvolveJob {
            slot: idx,
            provider,
            asset: asset_name.clone(),
            period: period_name.clone(),
            period_enum,
            use_log,
            auto_apply,
            rx,
        });
        self.calibration_status = Some(if need_deep_fetch {
            format!(
                "📡 本地 {period_name} 仅 {} 根，正在自动拉取深度历史 K 线（最多3000根）并唤醒 {p_name} ({model}) 对 {asset_name} 进行自我鞭策与盲测进化…",
                local_bars.len()
            )
        } else {
            format!(
                "🧠 正在基于 {} 根有效 {period_name} K 线唤醒 {p_name} ({model})，对 {asset_name} 进行自我鞭策与策略进化…",
                local_bars.len()
            )
        });

        std::thread::spawn(move || {
            let outcome: GeminiBgOutput = (|| {
                let (bars, source) = if need_deep_fetch {
                    if let Some((src, deep)) =
                        market::fetch_deep_history(&preferred_market, &asset_name, period_enum)
                    {
                        if deep.len() > local_bars.len() {
                            (deep, src)
                        } else {
                            (local_bars, preferred_market.clone())
                        }
                    } else {
                        (local_bars, preferred_market.clone())
                    }
                } else {
                    (local_bars, preferred_market.clone())
                };
                if bars.len() < 56 {
                    return Err(format!(
                        "交易所当前仅返回 {} 根 {period_name} 历史 K 线（需 ≥ 56 根才能拆分样本外法庭，请检查网络或切换其他周期）。",
                        bars.len()
                    ));
                }
                let prop = calibration::run_walk_forward_calibration(
                    &asset_name,
                    &period_name,
                    &bars,
                    use_log,
                    &ledger_snapshot,
                );
                let mut dossier = calibration::build_gemini_dossier(
                    &asset_name,
                    &period_name,
                    &prop,
                    active_prof,
                    &ledger_snapshot,
                );
                if let Ok(eng) =
                    virtual_diary::paper::PaperEngine::open(&virtual_diary::default_paper_db_path())
                {
                    if let Ok(digest) = eng.ai_learning_digest(Some(&asset_name)) {
                        let block = digest.to_prompt_block();
                        if !block.is_empty() {
                            dossier.push_str(&block);
                        }
                    }
                }
                let reply = analysis::evolve_strategy_with_failover(
                    &candidates,
                    &dossier,
                    &manual_proxy,
                )?;
                Ok((bars, source, prop, reply))
            })();
            let _ = tx.send(outcome);
            ctx_bg.request_repaint();
        });
    }

    fn poll_gemini_evolution(&mut self) {
        let Some(ref job) = self.gemini_evolve_pending else {
            return;
        };
        let p_label = job.provider.short_label();
        let done = match job.rx.try_recv() {
            Ok(res) => Some(res),
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err(format!("{p_label} 进化请求已中断。")))
            }
            Err(mpsc::TryRecvError::Empty) => None,
        };
        let Some(result) = done else {
            return;
        };
        let Some(job) = self.gemini_evolve_pending.take() else {
            return;
        };
        match result {
            Ok((bars, source, prop, reply)) => {
                let bar_count = bars.len();
                self.store_deep_bars(job.slot, &job.asset, job.period_enum, source, bars.clone());
                if self.calibration_period_idx.min(4) == job.slot && self.chart_asset == job.asset {
                    self.calibration_proposal = Some(prop);
                }
                match calibration::parse_and_judge_gemini_reply(
                    &job.asset,
                    &job.period,
                    &bars,
                    job.use_log,
                    &reply,
                    &mut self.ledger,
                    job.auto_apply,
                ) {
                    Ok(ev) => {
                        if ev.applied {
                            self.recompute_resonance();
                        }
                        let terminated_now = !self.ledger.survival.can_fund_gemini();
                        let failover_tag = reply
                            .failover_from
                            .as_deref()
                            .map(|from| format!("（⚡ 已从 {from} 自动故障转移至 {}）", reply.model))
                            .unwrap_or_default();
                        self.calibration_status = Some(if terminated_now {
                            format!(
                                "☠ Gen #{} 完成{failover_tag}（基于 {bar_count} 根K线）：{}｜供养金已耗尽（$0.00），系统已终止 AI 供养！",
                                ev.generation, ev.verdict_note
                            )
                        } else if ev.applied {
                            format!(
                                "✓ Gen #{} 盲测胜出并自动上线{failover_tag}（基于 {bar_count} 根K线）：{}｜剩余供养金 ${:.2}",
                                ev.generation, ev.verdict_note, ev.balance_after_usd
                            )
                        } else if ev.verdict_passed {
                            format!(
                                "✓ Gen #{} 通过样本外法庭验证（基于 {bar_count} 根K线）：{}｜点「采纳此代提案」立即生效（剩余 ${:.2}）",
                                ev.generation, ev.verdict_note, ev.balance_after_usd
                            )
                        } else {
                            format!(
                                "⚖ Gen #{} 已被样本外法庭打回（基于 {bar_count} 根K线）：{}｜扣代谢费后剩余 ${:.2}",
                                ev.generation, ev.verdict_note, ev.balance_after_usd
                            )
                        });
                        if self.alert_notify && (terminated_now || ev.verdict_passed) {
                            let title = if terminated_now {
                                "虚拟日记 · Gemini 供养已终止"
                            } else {
                                "虚拟日记 · Gemini 策略进化通过盲测"
                            };
                            notify::send(
                                title,
                                &format!("Gen #{} [{} {}]", ev.generation, ev.asset, ev.period),
                                &ev.verdict_note,
                                true,
                            );
                        }
                    }
                    Err(err) => {
                        self.calibration_status =
                            Some(format!("{} 提案校验失败：{err}", job.provider.short_label()));
                    }
                }
            }
            Err(err) => {
                self.calibration_status =
                    Some(format!("{} 唤醒失败：{err}", job.provider.short_label()));
            }
        }
    }

    fn run_calibration_for_slot(&mut self, idx: usize) {
        let idx = idx.min(4);
        let lbl = ["1H", "4H", "日K", "周K", "月K"][idx];
        let bars = self.best_bars_for_slot(idx);
        if bars.is_empty() || self.chart_asset.is_empty() || self.chart_asset == "USDT" {
            self.calibration_proposal = None;
            return;
        }
        let use_log = idx >= 2 || self.chart_log_scale;
        let prop = calibration::run_walk_forward_calibration(
            &self.chart_asset,
            lbl,
            &bars,
            use_log,
            &self.ledger,
        );
        self.ledger.record_blind_test_snapshot(&prop);
        self.calibration_proposal = Some(prop);
    }

    fn calibration_dialog(&mut self, ctx: &egui::Context) {
        if !self.calibration_open {
            return;
        }
        let labels = ["1H", "4H", "日K", "周K", "月K"];
        let mut selected_idx = self.calibration_period_idx.min(4);
        let active_lbl = labels[selected_idx];
        let asset = self.chart_asset.clone();
        let active_profile = self.ledger.active_profile(&asset, active_lbl);
        let (total_rec, open_rec, settled_rec, live_wr, live_exp) =
            self.ledger.overall_live_summary();

        let mut want_apply = false;
        let mut want_reset = false;
        let mut want_track_now = false;
        let mut want_export = false;
        let mut want_clear_settled = false;
        let mut want_gemini_evolve = false;
        let mut want_revive = false;
        let mut want_deep_fetch = false;
        let mut want_batch_blind = false;
        let mut want_test_conn = false;
        let mut want_rollback = false;
        let mut want_export_archive = false;
        let mut want_import_archive = false;
        let mut want_adopt_gen: Option<usize> = None;
        let mut want_refresh_proxy = false;
        let mut proxy_changed = false;
        let mut keys_changed = false;
        let mut want_clear_key = false;
        let sys_proxy_cached = self.cached_system_proxy(false);
        let batch_busy = self.batch_blind_pending.is_some();
        let conn_test_busy = self.ai_conn_test_pending.is_some();
        let can_rollback = self.ledger.can_rollback(&asset, active_lbl);
        let readiness = self
            .ledger
            .readiness_assessment(self.calibration_proposal.as_ref());
        let mut auto_cal = self.ledger.auto_calibrate;
        let mut auto_gemini = self.ledger.survival.auto_gemini_evolve;
        let avail_bars = self.best_bars_for_slot(selected_idx).len();
        let fetching_deep = self.deep_fetch_pending.is_some();
        let period_id = Self::slot_to_period(selected_idx).id();
        let auto_fetch_cool = self
            .deep_fetch_attempted
            .get(&(asset.clone(), period_id))
            .is_some_and(|t| t.elapsed() < Duration::from_secs(120));
        if avail_bars < 200
            && !fetching_deep
            && !auto_fetch_cool
            && !asset.is_empty()
            && asset != "USDT"
        {
            self.launch_deep_history_fetch(ctx, selected_idx);
        }
        let survival = self.ledger.survival;
        let surv_state = survival.state();
        let can_fund = survival.can_fund_gemini();
        let gemini_busy = self.gemini_evolve_pending.is_some();

        let popup_act = Self::popup(
            &self.glass,
            ctx,
            "strategy calibration modal",
            "多 AI 自养与策略盲测校准（Gemini / DeepSeek / GPT）",
            "关闭",
            "运行本地盲测",
            |ui| {
                // Top-Level Card: Overall Self-Test Completion & Readiness Progress Bar
                let ready_col = if readiness.reached_excellent {
                    GAIN
                } else if readiness.progress_pct >= 65.0 {
                    ACCENT_CYAN
                } else if readiness.progress_pct >= 30.0 {
                    ACCENT_AMBER
                } else {
                    LOSS
                };
                Frame::new()
                    .fill(WELL)
                    .stroke(Stroke::new(1.2_f32, with_alpha(ready_col, 175)))
                    .corner_radius(8.0)
                    .inner_margin(10.0)
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "📊 技术分析总体自测完成度：{:.0}% · [{}]",
                                    readiness.progress_pct, readiness.grade_label
                                ))
                                .strong()
                                .color(ready_col),
                            );
                            ui.label(
                                RichText::new(format!(
                                    "成熟度：{} · 独立样本 {}/{} 笔（盲测 {} · 覆盖 {} 组）· 实盘已结算 {}/{} 笔",
                                    readiness.maturity.label(),
                                    readiness.total_independent_samples,
                                    readiness.target_samples,
                                    readiness.total_oos_samples,
                                    readiness.pairs_tested,
                                    readiness.live_settled,
                                    readiness.target_live,
                                ))
                                .small()
                                .color(INK),
                            );
                            if ui
                                .add_enabled(
                                    !batch_busy && !asset.is_empty() && asset != "USDT",
                                    primary_action(if batch_busy {
                                        "⚡ 加速盲测中…"
                                    } else {
                                        "⚡ 深度全周期加速盲测"
                                    }),
                                )
                                .on_hover_text("一键拉取最多 3000 根历史 K 线并跨 1H/4H/日K 与多币种并行盲测，快速扩充独立验证样本")
                                .clicked()
                            {
                                want_batch_blind = true;
                            }
                            if batch_busy {
                                ui.spinner();
                            }
                        });
                        ui.add_space(3.0);
                        ui.add(
                            egui::ProgressBar::new((readiness.progress_pct / 100.0).clamp(0.0, 1.0))
                                .desired_height(14.0)
                                .fill(ready_col)
                                .text(format!(
                                    "{:.0}% · 样本 {}/{} · 扣费后OOS期望 {:+.2}R · PF {:.2}",
                                    readiness.progress_pct,
                                    readiness.total_independent_samples,
                                    readiness.target_samples,
                                    readiness.weighted_oos_exp_r,
                                    readiness.weighted_oos_pf,
                                )),
                        );
                        ui.add_space(2.0);
                        ui.label(
                            RichText::new(format!(
                                "分项进度：历史样本量 {}/40 · 样本外净期望与风控 {}/30 · 实盘前向验证 {}/20 · 多周期与AI进化 {}/10",
                                readiness.samples_score,
                                readiness.oos_quality_score,
                                readiness.live_score,
                                readiness.ai_evolve_score,
                            ))
                            .small()
                            .color(DIM),
                        );
                        ui.label(
                            RichText::new(&readiness.gap_hint)
                                .small()
                                .color(if readiness.reached_excellent { GAIN } else { ACCENT_AMBER }),
                        );
                    });
                ui.add_space(6.0);

                // Featured Card: Multi-AI Self-Funding Survival Console
                let surv_color = match surv_state {
                    calibration::SurvivalState::Thriving => GAIN,
                    calibration::SurvivalState::Healthy => ACCENT_CYAN,
                    calibration::SurvivalState::Critical => ACCENT_AMBER,
                    calibration::SurvivalState::Terminated => LOSS,
                };
                Frame::new()
                    .fill(WELL)
                    .stroke(Stroke::new(1.0_f32, with_alpha(surv_color, 150)))
                    .corner_radius(8.0)
                    .inner_margin(10.0)
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(format!(
                                    "AI 自养生存池 · [{}]",
                                    surv_state.label()
                                ))
                                .strong()
                                .color(surv_color),
                            );
                            ui.label(
                                RichText::new(format!(
                                    "供养金余额：${:.2}（约剩 {} 次反思）· 进化第 {} 代（采纳 {} / 打回 {}）",
                                    survival.balance_usd,
                                    survival.remaining_thoughts(),
                                    survival.generation,
                                    survival.accepted_evolutions,
                                    survival.rejected_evolutions,
                                ))
                                .small()
                                .color(INK),
                            );
                        });
                        let life_ratio = (survival.balance_usd / 15.0).clamp(0.0, 1.0) as f32;
                        ui.add(
                            egui::ProgressBar::new(life_ratio)
                                .desired_height(8.0)
                                .fill(surv_color),
                        );
                        ui.label(
                            RichText::new(format!(
                                "自养账本（单笔模拟1R=${:.0}）：策略累计盈亏 {:+.2} USDT · 盈利反哺AI({:.0}%) +${:.2} · 亏损问责({:.1}%) -${:.2} · 代谢 -${:.2} · 真实API约 ${:.4} ({} tokens)",
                                survival.unit_risk_usd,
                                survival.total_strategy_pnl_usd,
                                survival.profit_share_pct,
                                survival.total_fed_to_ai_usd,
                                survival.loss_penalty_pct,
                                survival.total_penalties_usd,
                                survival.total_metabolic_burn_usd,
                                survival.total_real_api_cost_usd,
                                survival.total_tokens,
                            ))
                            .small()
                            .color(DIM),
                        );
                        if !can_fund {
                            ui.label(
                                RichText::new(
                                    "☠ 供养已终止：余额归零，软件已硬性锁死禁止继续消耗 AI 算力！需本地策略在实盘验证中重新赚回正盈利自动复活，或由你手动注入种子金。",
                                )
                                .small()
                                .strong()
                                .color(LOSS),
                            );
                        }
                        ui.add_space(4.0);
                        ui.horizontal_wrapped(|ui| {
                            let mut chosen_provider = self.evolve_provider;
                            for p in analysis::Provider::ALL {
                                if ui
                                    .selectable_label(chosen_provider == p, p.label())
                                    .clicked()
                                {
                                    chosen_provider = p;
                                }
                            }
                            if chosen_provider != self.evolve_provider {
                                self.evolve_provider = chosen_provider;
                                self.gemini_model = chosen_provider.default_model().into();
                                keys_changed = true;
                            }
                            ui.separator();
                            let cur_provider = self.evolve_provider;
                            let prev_evolve_model = self.gemini_model.clone();
                            egui::ComboBox::from_id_salt("ai evolve model")
                                .width(140.0)
                                .selected_text(&self.gemini_model)
                                .show_ui(ui, |ui| {
                                    for &m in cur_provider.models() {
                                        ui.selectable_value(&mut self.gemini_model, m.into(), m);
                                    }
                                });
                            if self.gemini_model != prev_evolve_model {
                                keys_changed = true;
                            }
                            let env_cur = cur_provider.env_key().map(|(n, _)| n);
                            if let Some(env_name) = env_cur {
                                ui.label(
                                    RichText::new(format!("✓ 环境变量 {env_name}"))
                                        .small()
                                        .color(GAIN),
                                );
                            } else {
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(
                                            self.analysis.key_for_mut(cur_provider),
                                        )
                                        .password(true)
                                        .desired_width(168.0)
                                        .hint_text(cur_provider.key_hint()),
                                    )
                                    .changed()
                                {
                                    keys_changed = true;
                                }
                                if !self.analysis.key_for(cur_provider).trim().is_empty() {
                                    ui.label(RichText::new("✓ 已记住本机").small().color(GAIN));
                                    if ui
                                        .small_button("清除")
                                        .on_hover_text("清除本机保存的当前 AI 密钥")
                                        .clicked()
                                    {
                                        want_clear_key = true;
                                    }
                                }
                            }
                        });
                        ui.add_space(3.0);
                        ui.horizontal_wrapped(|ui| {
                            let cur_provider = self.evolve_provider;
                            let cur_has_key = cur_provider.env_key().is_some()
                                || !self.analysis.key_for(cur_provider).trim().is_empty();
                            let p_short = cur_provider.short_label();
                            let evolve_enabled = can_fund
                                && !gemini_busy
                                && cur_has_key
                                && !asset.is_empty()
                                && asset != "USDT";
                            let evolve_label = if gemini_busy {
                                format!("{p_short} 反思进化中…")
                            } else if !can_fund {
                                "☠ 已断供（锁定）".to_owned()
                            } else {
                                format!("🧠 唤醒 {p_short} 自我诊断并优化")
                            };
                            let evolve_btn = ui
                                .add_enabled(evolve_enabled, primary_action(&evolve_label))
                                .on_hover_text(if !can_fund {
                                    "供养金已归零，已终止供养！需策略赚回正盈利或点击右侧注资复活".to_owned()
                                } else if !cur_has_key {
                                    format!("请先输入 {p_short} API 密钥或设置对应环境变量")
                                } else {
                                    format!("将本地验证账本、MAE/MFE、错题与历代进化记忆发给 {p_short}，令其自我鞭策并提出参数提案，由后35%样本外盲测法庭裁决（消耗 $0.25 代谢供养金）")
                                });
                            if evolve_btn.clicked() {
                                want_gemini_evolve = true;
                            }
                            if gemini_busy {
                                ui.spinner();
                            }
                            if matches!(
                                surv_state,
                                calibration::SurvivalState::Critical | calibration::SurvivalState::Terminated
                            ) && ui
                                .add(action("注资复活 (+$5)"))
                                .on_hover_text("人工向 AI 生存池注入 $5.00 种子算力金（复活次数将被记录）")
                                .clicked()
                            {
                                want_revive = true;
                            }
                        });
                        ui.checkbox(&mut auto_gemini, "实盘结算后自动唤醒当前 AI 反思进化（每30分钟限频 · 断供自动停用）");
                        ui.add_space(2.0);
                        ui.horizontal_wrapped(|ui| {
                            let manual_trimmed = self.ai_proxy_override.trim();
                            let (p_text, p_col) = if !manual_trimmed.is_empty() {
                                match analysis::normalize_proxy_url(manual_trimmed) {
                                    Some(url) => (format!("🌐 网络代理：手动 {url}"), ACCENT_CYAN),
                                    None => (
                                        "🌐 代理格式无效（需 HTTP，如 127.0.0.1:7890）".into(),
                                        LOSS,
                                    ),
                                }
                            } else if let Some(ref p) = sys_proxy_cached {
                                (format!("🌐 网络代理：已自动识别 {p}"), GAIN)
                            } else {
                                (
                                    "🌐 网络代理：未检测到系统 HTTP 代理（当前直连）".into(),
                                    ACCENT_AMBER,
                                )
                            };
                            ui.label(RichText::new(p_text).small().color(p_col));
                            if ui
                                .add(
                                    egui::TextEdit::singleline(&mut self.ai_proxy_override)
                                        .desired_width(168.0)
                                        .hint_text("手动HTTP代理(留空自动)"),
                                )
                                .changed()
                            {
                                proxy_changed = true;
                            }
                            if ui
                                .add(action("重检代理"))
                                .on_hover_text("重新读取系统网络代理设置（开启/切换 Clash、Surge、v2ray 等代理后点此立即刷新）")
                                .clicked()
                            {
                                want_refresh_proxy = true;
                            }
                            let cur_p = self.evolve_provider;
                            let cur_k_ok = cur_p.env_key().is_some()
                                || !self.analysis.key_for(cur_p).trim().is_empty();
                            if ui
                                .add_enabled(
                                    !conn_test_busy && cur_k_ok,
                                    action(if conn_test_busy { "测试中…" } else { "测试连接" }),
                                )
                                .on_hover_text("零消耗测试当前 Gemini / GPT / DeepSeek 密钥、代理与接口连通性（不扣供养金）")
                                .clicked()
                            {
                                want_test_conn = true;
                            }
                            if conn_test_busy {
                                ui.spinner();
                            }
                        });

                        // Latest Gemini Self-Critique & OOS Courtroom Verdict
                        if let Some(ev) = self.ledger.evolutions.first() {
                            ui.separator();
                            let v_col = if ev.verdict_passed { GAIN } else { ACCENT_AMBER };
                            ui.horizontal_wrapped(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "最新一代 Gen #{} [{} {} · {}] · {}",
                                        ev.generation, ev.asset, ev.period, ev.model, ev.verdict_note
                                    ))
                                    .small()
                                    .strong()
                                    .color(v_col),
                                );
                                if ev.verdict_passed && !ev.applied {
                                    if ui.add(primary_action("采纳此代提案")).clicked() {
                                        want_adopt_gen = Some(0);
                                    }
                                } else if ev.applied {
                                    ui.label(RichText::new("（已上线生效）").small().color(GAIN));
                                }
                            });
                            ui.label(
                                RichText::new(format!("🔍 策略诊断：{}", ev.diagnosis))
                                    .small()
                                    .color(INK),
                            );
                            ui.label(
                                RichText::new(format!("🔥 自我鞭策：{}", ev.self_critique))
                                    .small()
                                    .color(ACCENT_LAVENDER),
                            );
                            if !ev.expected_improvement.is_empty() {
                                ui.label(
                                    RichText::new(format!("🎯 预期改进：{}", ev.expected_improvement))
                                        .small()
                                        .color(DIM),
                                );
                            }
                            if !ev.next_rule_hint.is_empty() {
                                ui.label(
                                    RichText::new(format!("📌 现货纪律提示：{}", ev.next_rule_hint))
                                        .small()
                                        .color(ACCENT_CYAN),
                                );
                            }
                            if self.ledger.evolutions.len() > 1 {
                                ui.add_space(3.0);
                                ui.label(
                                    RichText::new("历代进化记忆（供 Gemini 下次反思对照）：")
                                        .small()
                                        .color(MUTED),
                                );
                                for (idx_ev, item) in self.ledger.evolutions.iter().take(5).enumerate() {
                                    ui.horizontal_wrapped(|ui| {
                                        let tag = if item.applied {
                                            "✓已上线"
                                        } else if item.verdict_passed {
                                            "✓通过"
                                        } else {
                                            "✗打回"
                                        };
                                        ui.label(
                                            RichText::new(format!(
                                                "Gen #{} [{} {}] {tag} · 盲测 {:+.2}R→{:+.2}R · 止损{:.2}x/T1 {:.2}x · 余额${:.2}",
                                                item.generation,
                                                item.asset,
                                                item.period,
                                                item.baseline_oos.expectancy_r,
                                                item.gemini_oos.expectancy_r,
                                                item.proposed.sl_buffer_mult,
                                                item.proposed.t1_mult,
                                                item.balance_after_usd,
                                            ))
                                            .small()
                                            .color(if item.verdict_passed { GAIN } else { MUTED }),
                                        );
                                        if idx_ev > 0
                                            && item.verdict_passed
                                            && !item.applied
                                            && ui.small_button("采纳").clicked()
                                        {
                                            want_adopt_gen = Some(idx_ev);
                                        }
                                    });
                                }
                            }
                        }
                    });
                ui.add_space(6.0);

                // Row 1: Asset + Period Tabs + Auto-Calibrate Toggle
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("当前币种：{asset}"))
                            .strong()
                            .color(ACCENT_CYAN),
                    );
                    ui.separator();
                    for (i, lbl) in labels.into_iter().enumerate() {
                        if ui.selectable_label(selected_idx == i, lbl).clicked() {
                            selected_idx = i;
                        }
                    }
                    ui.separator();
                    let depth_col = if avail_bars >= 300 {
                        GAIN
                    } else if avail_bars >= 56 {
                        ACCENT_AMBER
                    } else {
                        ACCENT_CYAN
                    };
                    ui.label(
                        RichText::new(if fetching_deep {
                            format!("正在拉取 {active_lbl} 深度K线…")
                        } else {
                            format!("有效K线：{avail_bars}根")
                        })
                        .small()
                        .color(depth_col),
                    );
                    if !fetching_deep
                        && avail_bars < 2600
                        && ui
                            .add(action("拉取深度K线(3000根)"))
                            .on_hover_text("分页从交易所拉取最多 3000 根历史 K 线并缓存，大幅扩充样本外盲测数据量")
                            .clicked()
                    {
                        want_deep_fetch = true;
                    }
                    ui.separator();
                    ui.checkbox(&mut auto_cal, "达标后自动温和校准")
                        .on_hover_text(
                            "严格防过拟合保护：仅在独立有效样本 ≥30 笔、盲测 ≥12 笔、扣费后样本外期望跑赢基准 >+0.05R 且 PF≥1.05 时才允许自动升级",
                        );
                });

                ui.add_space(4.0);
                // Row 2: Active calibration status + quick buttons
                ui.horizontal_wrapped(|ui| {
                    if let Some(prof) = active_profile {
                        ui.label(
                            RichText::new(format!(
                                "当前生效 [{}]：止损缓冲 {:.2}x · T1 {:.2}x · 权重 [{:.2}/{:.2}/{:.2}] · 最小RR {:.2}",
                                prof.confidence_tier.label(),
                                prof.sl_buffer_mult,
                                prof.t1_mult,
                                prof.pillar_weights[0],
                                prof.pillar_weights[1],
                                prof.pillar_weights[2],
                                prof.min_rr,
                            ))
                            .small()
                            .color(GAIN),
                        );
                        if ui.add(action("恢复默认基准")).clicked() {
                            want_reset = true;
                        }
                        if can_rollback
                            && ui
                                .add(action("回退上一版"))
                                .on_hover_text("立即回退至上一次升级前的已保存参数版本")
                                .clicked()
                        {
                            want_rollback = true;
                        }
                    } else {
                        ui.label(
                            RichText::new("当前生效：默认基准参数（未修改 · 严格防过拟合保护）")
                                .small()
                                .color(DIM),
                        );
                    }
                    if ui
                        .add(action("追踪当前计划"))
                        .on_hover_text("立即把当前币种/周期的现货挂单计划录入本地验证账本，后续自动跟踪结算 MAE/MFE 与 T1/T2")
                        .clicked()
                    {
                        want_track_now = true;
                    }
                    if ui
                        .add(action("导出复盘摘要"))
                        .on_hover_text("导出脱敏 Markdown 复盘摘要（含记录/验证时间，不含资金与私钥），自动保存本地并复制到剪贴板")
                        .clicked()
                    {
                        want_export = true;
                    }
                    if ui
                        .add(action("导出策略档案"))
                        .on_hover_text("导出含完整性校验值的版本化策略档案（不含密钥与持仓），支持跨机器复现导入")
                        .clicked()
                    {
                        want_export_archive = true;
                    }
                    if ui
                        .add(action("导入策略档案"))
                        .on_hover_text("从剪贴板 JSON 或本地档案路径导入并校验策略参数")
                        .clicked()
                    {
                        self.archive_import_open = !self.archive_import_open;
                    }
                });
                if self.archive_import_open {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.archive_import_input)
                                .desired_width(360.0)
                                .hint_text("粘贴导出的策略档案 JSON 或本地 .json 文件路径"),
                        );
                        if ui.add(primary_action("校验并导入")).clicked() {
                            want_import_archive = true;
                        }
                        if ui.add(action("取消")).clicked() {
                            self.archive_import_open = false;
                            self.archive_import_input.clear();
                        }
                    });
                }

                if let Some(ref msg) = self.calibration_status {
                    ui.add_space(4.0);
                    let status_col = if msg.starts_with('✓') {
                        GAIN
                    } else if msg.contains("失败") || msg.contains('☠') {
                        LOSS
                    } else {
                        ACCENT_AMBER
                    };
                    ui.label(RichText::new(msg).small().color(status_col));
                }

                ui.separator();
                // Section 1: Walk-Forward Out-of-Sample Blind Test Results
                ui.label(
                    RichText::new(format!(
                        "一、Walk-Forward 样本外盲测对比（前 65% 诊断训练 → 后 35% 最新行情盲测 · {asset} {active_lbl}）"
                    ))
                    .strong(),
                );
                if let Some(ref prop) = self.calibration_proposal {
                    let sum_color = if prop.approved_by_oos
                        && prop.candidate.confidence_tier != calibration::ConfidenceTier::LowCaution
                    {
                        GAIN
                    } else if prop.candidate.confidence_tier == calibration::ConfidenceTier::LowCaution {
                        ACCENT_AMBER
                    } else {
                        DIM
                    };
                    ui.label(RichText::new(&prop.summary).color(sum_color));
                    ui.label(
                        RichText::new(format!(
                            "分析深度：{} 根有效 K 线（前 62% 训练 {} 笔 → 28 根防泄露禁区 → 后 35% 盲测 {} 笔 · 实盘已结算 {} 笔 · 成熟度：{}）· 已扣双边成本 {:.2}%/往返",
                            prop.bars_analyzed,
                            prop.sample_in,
                            prop.sample_oos,
                            prop.live_settled,
                            prop.maturity.label(),
                            prop.cost_model.round_trip_rate() * 100.0,
                        ))
                        .small()
                        .color(MUTED),
                    );
                    ui.add_space(4.0);
                    egui::Grid::new("oos compare grid")
                        .striped(true)
                        .spacing([12.0, 4.0])
                        .show(ui, |ui| {
                            for hdr in ["方案", "盲测结算(到期/未完)", "扣费胜率", "净期望R", "PF / 最大回撤", "MAE / MFE"] {
                                ui.label(RichText::new(hdr).small().color(DIM));
                            }
                            ui.end_row();
                            let b = prop.baseline_oos;
                            ui.label(RichText::new("默认基准").small().color(INK));
                            ui.label(
                                RichText::new(format!(
                                    "{}笔({}胜/{}负 · 到期{}/未完{})",
                                    b.total, b.wins, b.losses, b.expired, b.incomplete
                                ))
                                .small(),
                            );
                            ui.label(RichText::new(format!("{:.1}%", b.win_rate_pct)).small());
                            ui.label(RichText::new(format!("{:+.2}R", b.expectancy_r)).small());
                            ui.label(
                                RichText::new(format!("{:.2} / -{:.2}R", b.profit_factor, b.max_drawdown_r))
                                    .small(),
                            );
                            ui.label(RichText::new(format!("{:.2}R / {:.2}R", b.avg_mae_r, b.avg_mfe_r)).small());
                            ui.end_row();

                            let c = prop.candidate_oos;
                            ui.label(
                                RichText::new(format!("校准候选 ({})", prop.candidate.confidence_tier.label()))
                                    .small()
                                    .color(if prop.approved_by_oos { GAIN } else { DIM }),
                            );
                            ui.label(
                                RichText::new(format!(
                                    "{}笔({}胜/{}负 · 到期{}/未完{})",
                                    c.total, c.wins, c.losses, c.expired, c.incomplete
                                ))
                                .small(),
                            );
                            ui.label(
                                RichText::new(format!("{:.1}%", c.win_rate_pct))
                                    .small()
                                    .color(if c.win_rate_pct > b.win_rate_pct { GAIN } else { INK }),
                            );
                            ui.label(
                                RichText::new(format!("{:+.2}R", c.expectancy_r))
                                    .small()
                                    .color(if c.expectancy_r > b.expectancy_r { GAIN } else { INK }),
                            );
                            ui.label(
                                RichText::new(format!("{:.2} / -{:.2}R", c.profit_factor, c.max_drawdown_r))
                                    .small()
                                    .color(if c.profit_factor > b.profit_factor { GAIN } else { INK }),
                            );
                            ui.label(RichText::new(format!("{:.2}R / {:.2}R", c.avg_mae_r, c.avg_mfe_r)).small());
                            ui.end_row();
                        });

                    ui.add_space(4.0);
                    for ch in &prop.changes {
                        ui.label(RichText::new(format!("• {ch}")).small().color(DIM));
                    }
                    ui.add_space(6.0);
                    // OOS Strategy Equity Curve vs Buy-and-Hold Benchmark
                    if prop.oos_equity_curve.len() >= 2 {
                        let alpha_col = if prop.oos_alpha_pct >= 0.0 { GAIN } else { ALERT };
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new("📈 样本外策略收益 vs 买入持有（Buy & Hold）基准：")
                                    .small()
                                    .strong()
                                    .color(INK),
                            );
                            ui.label(
                                RichText::new(format!(
                                    "策略(2%风险/R) {:+.2}%",
                                    prop.oos_strategy_return_pct
                                ))
                                .small()
                                .color(ACCENT_LAVENDER),
                            );
                            ui.label(
                                RichText::new(format!(
                                    "· 买入持有 {:+.2}%",
                                    prop.oos_buy_and_hold_pct
                                ))
                                .small()
                                .color(DIM),
                            );
                            ui.label(
                                RichText::new(format!(
                                    "· 超额 Alpha {:+.2}%",
                                    prop.oos_alpha_pct
                                ))
                                .small()
                                .strong()
                                .color(alpha_col),
                            );
                        });
                        paint_equity_vs_hold_chart(ui, &prop.oos_equity_curve);
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let apply_resp = ui.add_enabled(
                            prop.approved_by_oos,
                            primary_action("应用本次校准"),
                        );
                        if apply_resp.clicked() {
                            want_apply = true;
                        }
                        if !prop.approved_by_oos {
                            ui.label(
                                RichText::new("（盲测未显著跑赢或样本不足 6 笔，已自动锁定禁止盲目改参）")
                                    .small()
                                    .color(MUTED),
                            );
                        }
                    });

                    ui.add_space(8.0);
                    ui.label(RichText::new("二、三大共振支柱条件胜率与贝叶斯权重").strong());
                    ui.horizontal_wrapped(|ui| {
                        for f in &prop.factor_report {
                            ui.label(
                                RichText::new(format!(
                                    "{}：{}/{}胜 胜率{:.0}% (权重 {:.2}x)   ",
                                    f.label, f.wins, f.count, f.win_rate_pct, f.weight
                                ))
                                .small()
                                .color(if f.win_rate_pct >= 55.0 { GAIN } else { DIM }),
                            );
                        }
                    });
                } else {
                    ui.label(
                        RichText::new("等待当前币种与周期的 K 线数据就绪后即可运行 Walk-Forward 盲测校准。")
                            .small()
                            .color(MUTED),
                    );
                }

                ui.separator();
                // Section 3: Radar Hit-Rate Dashboard + Permanent Distilled Lessons + Live Verification Ledger
                let radar_stats = self.ledger.radar_hit_stats();
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "三、雷达命中率与实盘验证账本（总 {total_rec} · 跟踪中 {open_rec} · 已结算 {settled_rec} · 胜率 {live_wr:.1}% · 期望 {live_exp:+.2}R）"
                        ))
                        .strong(),
                    );
                    if settled_rec > 0 && ui.add(action("清空已结算")).clicked() {
                        want_clear_settled = true;
                    }
                });
                ui.label(
                    RichText::new(format!(
                        "🎯 雷达历史统计：累计触发 {} 次（已结算 {} · 命中率 {:.1}% · 均R {:+.2}R · Confirmed {}/{}胜 · Prepare {}/{}胜）｜离场后4h复盘：卖飞 {} 次 · 躲过大跌/精准逃顶 {} 次 · 止损过紧 {} 次",
                        radar_stats.total,
                        radar_stats.settled,
                        radar_stats.win_rate_pct,
                        radar_stats.avg_r,
                        radar_stats.confirmed_wins,
                        radar_stats.confirmed_total,
                        radar_stats.prepare_wins,
                        radar_stats.prepare_total,
                        radar_stats.sold_early_count,
                        radar_stats.dodged_dump_count,
                        radar_stats.tight_stop_count,
                    ))
                    .small()
                    .color(ACCENT_CYAN),
                );
                if !self.ledger.distilled_lessons.is_empty() {
                    ui.label(
                        RichText::new(format!(
                            "📚 永久经验沉淀（已自动注入 AI 进化记忆）：{}",
                            self.ledger
                                .distilled_lessons
                                .iter()
                                .take(3)
                                .cloned()
                                .collect::<Vec<_>>()
                                .join(" ｜ ")
                        ))
                        .small()
                        .color(ACCENT_LAVENDER),
                    );
                }
                ui.label(
                    RichText::new(format!(
                        "本地保存路径：{}",
                        calibration::StrategyLedger::file_path().display()
                    ))
                    .small()
                    .color(MUTED),
                );
                if self.ledger.records.is_empty() {
                    ui.label(
                        RichText::new("暂无已记录的实盘信号。雷达触发 5/6 或 6/6 机会时会自动入账，也可点上方「追踪当前计划」立即记入。")
                            .small()
                            .color(MUTED),
                    );
                } else {
                    ui.add_space(4.0);
                    egui::Grid::new("signal ledger table")
                        .striped(true)
                        .spacing([9.0, 3.0])
                        .show(ui, |ui| {
                            for hdr in [
                                "币种/周期",
                                "记录时间",
                                "验证/结算时间",
                                "模式",
                                "进场参考",
                                "T1 / 防守",
                                "状态",
                                "盈亏R",
                                "MAE/MFE",
                                "离场后1h/4h",
                            ] {
                                ui.label(RichText::new(hdr).small().color(DIM));
                            }
                            ui.end_row();
                            for rec in self.ledger.records.iter().take(20) {
                                ui.label(
                                    RichText::new(format!("{} {}", rec.asset, rec.period))
                                        .small()
                                        .color(INK),
                                );
                                let rec_short = if rec.created_stamp > 0 {
                                    beijing(rec.created_stamp, "%m-%d %H:%M")
                                } else {
                                    "—".into()
                                };
                                let rec_full = if rec.created_stamp > 0 {
                                    beijing(rec.created_stamp, "%Y-%m-%d %H:%M:%S 北京时间")
                                } else {
                                    "未知时间".into()
                                };
                                ui.label(RichText::new(rec_short).small().color(DIM))
                                    .on_hover_text(format!("信号录入时间：{rec_full}"));
                                let (set_short, set_hover) = match rec.settled_stamp.filter(|&s| s > 0) {
                                    Some(ts) => {
                                        let px_note = rec
                                            .settled_price
                                            .map(|p| format!(" · 结算价 {}", chart::price(p)))
                                            .unwrap_or_default();
                                        (
                                            beijing(ts, "%m-%d %H:%M"),
                                            format!(
                                                "验证结算时间：{}{px_note}",
                                                beijing(ts, "%Y-%m-%d %H:%M:%S 北京时间")
                                            ),
                                        )
                                    }
                                    None => (
                                        "验证中…".into(),
                                        "实时跟踪中，待触发 T1/T2/止损或到期后自动记录结算时间".into(),
                                    ),
                                };
                                ui.label(
                                    RichText::new(set_short)
                                        .small()
                                        .color(if rec.outcome.is_settled() { INK } else { MUTED }),
                                )
                                .on_hover_text(set_hover);
                                ui.label(RichText::new(&rec.tier).small().color(DIM));
                                ui.label(RichText::new(chart::price(rec.entry_price)).small());
                                ui.label(
                                    RichText::new(format!(
                                        "{} / {}",
                                        chart::price(rec.target_1),
                                        chart::price(rec.stop_loss)
                                    ))
                                    .small()
                                    .color(DIM),
                                );
                                let sc = match rec.outcome {
                                    calibration::Outcome::WinT1 | calibration::Outcome::WinT2 => GAIN,
                                    calibration::Outcome::LossSl => LOSS,
                                    calibration::Outcome::Open => ACCENT_CYAN,
                                    calibration::Outcome::Expired => ACCENT_AMBER,
                                };
                                ui.label(RichText::new(rec.outcome.label()).small().color(sc));
                                ui.label(
                                    RichText::new(if rec.outcome.is_settled() {
                                        format!("{:+.2}R", rec.realized_r)
                                    } else {
                                        "—".into()
                                    })
                                    .small()
                                    .color(sc),
                                );
                                ui.label(
                                    RichText::new(format!("{:.2} / {:.2}", rec.mae_r, rec.mfe_r))
                                        .small()
                                        .color(MUTED),
                                );
                                let post_txt = match (rec.post_exit_1h_pct, rec.post_exit_4h_pct) {
                                    (Some(p1), Some(p4)) => format!("{p1:+.1}%/{p4:+.1}% {}", rec.exit_verdict),
                                    (Some(p1), None) => format!("{p1:+.1}%/待4h {}", rec.exit_verdict),
                                    (None, Some(p4)) => format!("—/{p4:+.1}% {}", rec.exit_verdict),
                                    (None, None) => "—".into(),
                                };
                                let post_col = if rec.exit_verdict.contains("卖飞") || rec.exit_verdict.contains("止损过紧") {
                                    ACCENT_AMBER
                                } else if rec.exit_verdict.contains("躲过大跌") || rec.exit_verdict.contains("精准逃顶") {
                                    GAIN
                                } else {
                                    MUTED
                                };
                                ui.label(RichText::new(post_txt).small().color(post_col));
                                ui.end_row();
                            }
                        });
                }
                !asset.is_empty() && asset != "USDT"
            },
        );

        if want_clear_key {
            let p = self.evolve_provider;
            let m = self.gemini_model.clone();
            self.analysis.clear_key(p, p, &m);
            self.calibration_status = Some(format!("已清除本机保存的 {} API 密钥", p.short_label()));
        } else if keys_changed {
            self.analysis
                .save_keys(self.evolve_provider, &self.gemini_model);
        }
        if want_refresh_proxy {
            let fresh = self.cached_system_proxy(true);
            self.calibration_status = Some(match fresh {
                Some(p) => format!("✓ 已重新检测到系统代理：{p}"),
                None => match market::socks_only_proxy_detected() {
                    Some(socks) => format!(
                        "⚠ 检测到系统仅开启了 SOCKS 代理({socks})，请在代理软件中开启 HTTP 代理或在上方填入 HTTP 端口"
                    ),
                    None => "未检测到系统 HTTP/HTTPS 代理（若已开代理，请在上方手动填入 HTTP 代理端口，如 127.0.0.1:7890）".into(),
                },
            });
        }
        if want_test_conn {
            let prov = self.evolve_provider;
            let mdl = self.gemini_model.clone();
            if let Some(key) = self.gemini_api_key() {
                self.calibration_status = Some(format!("正在零消耗测试 {} 连接与密钥有效性…", prov.short_label()));
                self.launch_ai_conn_test(ctx, prov, mdl, key);
            }
        }
        if want_batch_blind {
            self.launch_batch_blind_test(ctx);
        }
        if proxy_changed {
            self.save_chart_preferences();
        }
        if auto_cal != self.ledger.auto_calibrate {
            self.ledger.auto_calibrate = auto_cal;
            let _ = self.ledger.save();
            self.calibration_status = Some(if auto_cal {
                "✓ 已开启严格防过拟合自动校准（需独立样本 ≥30 笔、盲测 ≥12 笔且扣费后跑赢基准才自动生效）".into()
            } else {
                "已关闭自动温和校准（改为手动一键校准模式）".into()
            });
        }
        if auto_gemini != self.ledger.survival.auto_gemini_evolve {
            self.ledger.survival.auto_gemini_evolve = auto_gemini;
            let _ = self.ledger.save();
            self.calibration_status = Some(if auto_gemini {
                "✓ 已开启「实盘结算后自动唤醒 Gemini 反思」（受供养金余额与30分钟限频保护）".into()
            } else {
                "已关闭自动唤醒 Gemini 反思（改为手动唤醒模式）".into()
            });
        }
        if want_revive {
            self.ledger.survival.revive_grant(5.0);
            let _ = self.ledger.save();
            self.calibration_status = Some(format!(
                "✓ 已向 Gemini 生存池注入 +$5.00 种子算力金（当前余额 ${:.2} · 第 {} 次复活）",
                self.ledger.survival.balance_usd, self.ledger.survival.revive_count
            ));
        }
        if want_deep_fetch {
            self.launch_deep_history_fetch(ctx, selected_idx);
            self.calibration_status = Some(format!(
                "📡 正在分页拉取 {asset} {active_lbl} 深度历史 K 线（最多 3000 根）…"
            ));
        }
        if want_gemini_evolve {
            self.launch_gemini_evolution(ctx, selected_idx, false);
        }
        if let Some(ev_idx) = want_adopt_gen {
            if let Some(ev) = self.ledger.evolutions.get_mut(ev_idx) {
                if ev.verdict_passed {
                    ev.applied = true;
                    let (a, p, prof, gen_num) = (
                        ev.asset.clone(),
                        ev.period.clone(),
                        ev.proposed,
                        ev.generation,
                    );
                    self.ledger.apply_profile(&a, &p, prof);
                    self.recompute_resonance();
                    self.calibration_status = Some(format!(
                        "✓ 已采纳 Gemini Gen #{gen_num} 进化提案并上线至 {a} {p}！"
                    ));
                }
            }
        }
        if selected_idx != self.calibration_period_idx {
            self.calibration_period_idx = selected_idx;
            self.run_calibration_for_slot(selected_idx);
        }
        if want_apply {
            if let Some(prop) = self.calibration_proposal.clone() {
                if prop.approved_by_oos {
                    self.ledger
                        .apply_profile(&prop.asset, &prop.period, prop.candidate);
                    self.recompute_resonance();
                    self.calibration_status = Some(format!(
                        "✓ 已应用 {} {} 盲测校准参数（实时生效于雷达、挂单计划与K线投影线）",
                        prop.asset, prop.period
                    ));
                }
            }
        }
        if want_reset {
            self.ledger.reset_profile(&asset, active_lbl);
            self.recompute_resonance();
            self.run_calibration_for_slot(self.calibration_period_idx);
            self.calibration_status = Some(format!("已将 {asset} {active_lbl} 恢复为默认基准参数"));
        }
        if want_rollback {
            if let Some(restored) = self.ledger.rollback_profile(&asset, active_lbl) {
                self.recompute_resonance();
                self.run_calibration_for_slot(self.calibration_period_idx);
                self.calibration_status = Some(format!(
                    "✓ 已将 {asset} {active_lbl} 回退至上一版参数（止损 {:.2}x · T1 {:.2}x · 最小RR {:.2}）",
                    restored.sl_buffer_mult, restored.t1_mult, restored.min_rr
                ));
            } else {
                self.calibration_status = Some("暂无可回退的历史参数版本。".into());
            }
        }
        if want_export_archive {
            match self.ledger.export_strategy_archive(
                &asset,
                active_lbl,
                self.calibration_proposal.as_ref(),
            ) {
                Ok((json_text, path)) => {
                    ctx.copy_text(json_text);
                    self.calibration_status = Some(format!(
                        "✓ 已导出含校验值的策略档案（已复制剪贴板并保存至 {}）",
                        path.display()
                    ));
                }
                Err(err) => {
                    self.calibration_status = Some(format!("策略档案导出失败：{err}"));
                }
            }
        }
        if want_import_archive {
            let input = self.archive_import_input.trim().to_owned();
            let raw = if input.starts_with('{') {
                Ok(input)
            } else if !input.is_empty() {
                std::fs::read_to_string(&input).map_err(|e| format!("读取档案文件失败：{e}"))
            } else {
                Err("请先粘贴导出的策略档案 JSON 或输入本地 .json 文件路径。".into())
            };
            match raw.and_then(|txt| self.ledger.import_strategy_archive_str(&txt)) {
                Ok((a, p, prof)) => {
                    self.recompute_resonance();
                    self.archive_import_open = false;
                    self.archive_import_input.clear();
                    self.calibration_status = Some(format!(
                        "✓ 档案校验通过并已导入 {a} {p}（止损 {:.2}x · T1 {:.2}x · 最小RR {:.2}）",
                        prof.sl_buffer_mult, prof.t1_mult, prof.min_rr
                    ));
                }
                Err(err) => {
                    self.calibration_status = Some(format!("导入失败：{err}"));
                }
            }
        }
        if want_track_now {
            let slot_idx = self.calibration_period_idx.min(4);
            let live_px = self
                .quotes
                .get(&asset)
                .map(|q| q.price)
                .or_else(|| {
                    self.wyckoff[slot_idx]
                        .as_ref()
                        .and_then(|s| s.bars.last())
                        .map(|b| b.close)
                })
                .unwrap_or(0.0);
            let (tp_opt, pillars) = if let Some(snap) = self.wyckoff[slot_idx]
                .as_ref()
                .filter(|s| s.asset == asset)
            {
                let expected_b = self.trade_direction.expected_bias();
                let pillars = snap.resonance.as_ref().map_or([false; 3], |r| {
                    [
                        r.dimensions[0].bias == expected_b,
                        r.dimensions[1].bias == expected_b,
                        r.dimensions[2].bias == expected_b,
                    ]
                });
                let tp = snap
                    .resonance
                    .as_ref()
                    .and_then(|r| r.plan.trade_plan.clone())
                    .or_else(|| {
                        let ctx = resonance::AnalysisContext {
                            use_log: slot_idx >= 2 || self.chart_log_scale,
                            calibration: self.ledger.active_profile(&asset, active_lbl),
                            direction: self.trade_direction,
                            ..Default::default()
                        };
                        resonance::chart_trade_plan(&snap.bars, snap.period, &ctx)
                    });
                (tp, pillars)
            } else {
                (self.active_chart_trade_plan(), [false; 3])
            };
            let now_ms = chrono::Utc::now().timestamp_millis();
            if let Some(tp) = tp_opt {
                if self
                    .ledger
                    .record_manual_trade_plan(&asset, live_px, &tp, pillars, now_ms)
                {
                    self.calibration_status = Some(format!(
                        "✓ 已将 {asset} {} 现货挂单计划记入本地验证账本，后续自动结算",
                        tp.period
                    ));
                } else {
                    self.calibration_status =
                        Some("当前周期计划刚已入账（1分钟内防重复记录）".into());
                }
            } else {
                self.calibration_status = Some("当前周期尚未生成有效挂单计划，请稍候行情同步".into());
            }
        }
        if want_export {
            let (md, save_res) = self
                .ledger
                .export_review_markdown(self.calibration_proposal.as_ref());
            ctx.copy_text(md);
            self.calibration_status = Some(match save_res {
                Ok(path) => format!(
                    "✓ 复盘摘要已复制到剪贴板，并已保存至：{}",
                    path.display()
                ),
                Err(err) => format!("✓ 复盘摘要已复制到剪贴板（本地文件保存失败：{err}）"),
            });
        }
        if want_clear_settled {
            self.ledger.clear_settled();
            self.calibration_status = Some("已清空账本中已结算的历史记录".into());
        }

        if popup_act == PopupAction::Dismiss {
            self.calibration_open = false;
        } else if popup_act == PopupAction::Primary {
            self.run_calibration_for_slot(self.calibration_period_idx);
            self.calibration_status = Some(format!(
                "已完成 {asset} {} Walk-Forward 样本外盲测",
                labels[self.calibration_period_idx.min(4)]
            ));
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
            || self.calibration_open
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
                    self.sync_market_assets();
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
                .corner_radius(8)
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
                    if self.chart_asset.is_empty() {
                        if let Some(first) = self.cache.assets.first().cloned() {
                            self.select_chart_asset(&first);
                        }
                    }
                    self.sync_market_assets();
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
        let is_change_mode = self.live_change_pw_mode;
        let title = if is_change_mode {
            "修改实盘交易密码"
        } else {
            "进入实盘交易"
        };
        let primary_label = if is_change_mode { "保存新密码" } else { "解锁进入" };
        let is_default_pw = self.live_password == "sponge";
        let live_already_unlocked = self.live_unlocked;
        let mut switch_to_change = false;
        let mut switch_to_unlock = false;

        let action = Self::popup(
            &self.glass,
            ctx,
            "password modal",
            title,
            "取消",
            primary_label,
            |ui| {
                if !is_change_mode {
                    let hint = if is_default_pw {
                        "请输入实盘交易密码（默认：sponge）"
                    } else {
                        "请输入实盘交易密码"
                    };
                    ui.label(hint);
                    let input = ui.add(
                        egui::TextEdit::singleline(&mut password)
                            .id(egui::Id::new("live password input"))
                            .password(true)
                            .desired_width(210.0),
                    );
                    if needs_focus {
                        input.request_focus();
                    }
                    if self.bad_password {
                        ui.colored_label(ALERT, "密码错误");
                    }
                    if let Some((ok, ref msg)) = self.live_pw_msg {
                        ui.colored_label(if ok { GAIN } else { ALERT }, msg);
                    }
                    ui.add_space(4.0);
                    if ui
                        .small_button(RichText::new("修改密码").color(ACCENT_LAVENDER))
                        .clicked()
                    {
                        switch_to_change = true;
                    }
                    enter = (input.has_focus() || input.lost_focus())
                        && ui.input(|input| input.key_pressed(egui::Key::Enter));
                } else {
                    ui.label(if is_default_pw {
                        "当前密码（默认：sponge）"
                    } else {
                        "当前密码"
                    });
                    let old_in = ui.add(
                        egui::TextEdit::singleline(&mut self.live_pw_old)
                            .id(egui::Id::new("live pw old"))
                            .password(true)
                            .desired_width(210.0),
                    );
                    if needs_focus {
                        old_in.request_focus();
                    }
                    ui.label("新密码");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.live_pw_new)
                            .id(egui::Id::new("live pw new"))
                            .password(true)
                            .desired_width(210.0),
                    );
                    ui.label("确认新密码");
                    let cfm_in = ui.add(
                        egui::TextEdit::singleline(&mut self.live_pw_confirm)
                            .id(egui::Id::new("live pw confirm"))
                            .password(true)
                            .desired_width(210.0),
                    );
                    if let Some((ok, ref msg)) = self.live_pw_msg {
                        ui.colored_label(if ok { GAIN } else { ALERT }, msg);
                    }
                    if !live_already_unlocked {
                        ui.add_space(4.0);
                        if ui
                            .small_button(RichText::new("返回输入密码").color(ACCENT_LAVENDER))
                            .clicked()
                        {
                            switch_to_unlock = true;
                        }
                    }
                    enter = (cfm_in.has_focus() || cfm_in.lost_focus())
                        && ui.input(|input| input.key_pressed(egui::Key::Enter));
                }
                true
            },
        );
        if action == PopupAction::Dismiss {
            self.live_change_pw_mode = false;
            self.live_pw_old.clear();
            self.live_pw_new.clear();
            self.live_pw_confirm.clear();
            self.live_pw_msg = None;
            return;
        }
        if switch_to_change {
            self.live_change_pw_mode = true;
            self.live_pw_old.clear();
            self.live_pw_new.clear();
            self.live_pw_confirm.clear();
            self.live_pw_msg = None;
            self.bad_password = false;
            self.password_needs_focus = true;
            self.password = Some(password);
            return;
        }
        if switch_to_unlock {
            self.live_change_pw_mode = false;
            self.live_pw_msg = None;
            self.bad_password = false;
            self.password_needs_focus = true;
            self.password = Some(String::new());
            return;
        }
        let submit = action == PopupAction::Primary || enter;
        if !is_change_mode {
            if submit && password == self.live_password {
                self.live_unlocked = true;
                self.dashboard_tab = DashboardTab::Live;
                self.sync_chart_route();
                self.live_pw_msg = None;
                return;
            }
            if submit {
                self.bad_password = true;
                self.password_needs_focus = true;
                password.clear();
            }
            self.password = Some(password);
        } else {
            if submit {
                if self.live_pw_old != self.live_password {
                    self.live_pw_msg = Some((false, "当前密码错误".into()));
                    self.live_pw_old.clear();
                    self.password_needs_focus = true;
                } else if self.live_pw_new.trim().is_empty() {
                    self.live_pw_msg = Some((false, "新密码不能为空".into()));
                } else if self.live_pw_new != self.live_pw_confirm {
                    self.live_pw_msg = Some((false, "两次输入的新密码不一致".into()));
                    self.live_pw_confirm.clear();
                } else {
                    self.live_password = self.live_pw_new.clone();
                    self.save_chart_preferences();
                    self.live_pw_old.clear();
                    self.live_pw_new.clear();
                    self.live_pw_confirm.clear();
                    self.live_change_pw_mode = false;
                    self.live_pw_msg = None;
                    self.notice = Some("实盘交易密码已更新".into());
                    if !self.live_unlocked {
                        self.live_unlocked = true;
                        self.dashboard_tab = DashboardTab::Live;
                        self.sync_chart_route();
                    }
                    return;
                }
            }
            self.password = Some(password);
        }
    }
}

impl Drop for Diary {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.paper_ui.stop_background();
        self.analysis.scrub_key();
    }
}

impl eframe::App for Diary {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.stop.store(true, Ordering::Relaxed);
        self.paper_ui.stop_background();
        self.analysis.scrub_key();
        if let Some(gl) = gl {
            lock_mut(&self.glass).release(gl);
        }
    }
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let merged_quotes = self.merged_quotes();
        let paper_notes = self.paper_ui.poll_background(&merged_quotes);
        for note in paper_notes {
            if self.alert_notify {
                notify::send(&note.title, &note.subtitle, &note.body, note.sound);
            }
        }
        if self.paper_ui.take_tracked_symbols_dirty() {
            self.sync_market_assets();
        }
        if !self.window_blur_applied {
            self.window_blur_applied = glass::enable_window_blur(42);
        }
        if !self.windows_blur_applied {
            self.windows_blur_applied = glass::set_windows_blur(NAME, true);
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
        self.sync_chart_route();
        while let Ok(event) = self.rx.try_recv() {
            self.event(event);
        }
        if self.chart_fullscreen
            && !self.analysis.open
            && !self.calibration_open
            && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
        {
            self.toggle_chart_fullscreen(ctx);
        }
        let mut mini_popover = None;
        egui::CentralPanel::default()
            .frame(Frame::new().fill(Color32::TRANSPARENT).inner_margin(0))
            .show(ctx, |ui| {
                if !self.compact {
                    paint_window_glass(ui, self.zoomed || self.chart_fullscreen);
                }
                if self.compact {
                    mini_popover = self.strip(ui, ctx);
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
        self.show_mini_popover(ctx, mini_popover);
        self.poll_deep_history_fetch();
        self.poll_batch_blind_test();
        self.poll_ai_conn_test();
        self.poll_gemini_evolution();
        if let Some(slot) = self.pending_auto_gemini_slot.take() {
            if self.ledger.survival.auto_gemini_evolve
                && self.ledger.survival.can_fund_gemini()
                && self.gemini_evolve_pending.is_none()
                && self.gemini_api_key().is_some()
            {
                self.last_auto_gemini_stamp = chrono::Utc::now().timestamp_millis();
                self.launch_gemini_evolution(ctx, slot, true);
            }
        }
        if !self.compact {
            self.analysis_dialog(ctx);
            self.calibration_dialog(ctx);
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

    #[test]
    fn glass_and_card_opacity_preserve_panel_contrast() {
        assert_eq!(BG, Color32::TRANSPARENT);
        assert_eq!(WINDOW_GLASS.a(), 218);
        assert_eq!(CARD.a(), 224);
        assert_eq!(BUTTON_FILL.a(), 224);
        assert_eq!(ELEVATED.a(), 224);
        assert_eq!(PRIMARY_FILL.a(), 224);

        // Verify Porter-Duff SOURCE_OVER compositing keeps recessed wells over `CARD`
        // cleanly translucent near 91% rather than solid black.
        let over = |dst: f32, src: f32| 1.0 - (1.0 - dst) * (1.0 - src);
        let card_a = CARD.a() as f32 / 255.0;
        let panel_a = over(WINDOW_GLASS.a() as f32 / 255.0, card_a);
        assert!((0.97..0.99).contains(&panel_a));
        let well_a = over(card_a, WELL.a() as f32 / 255.0);
        assert!((card_a - 0.88).abs() < 0.005, "card_a={card_a:.3}");
        assert!(
            (0.89..=0.92).contains(&well_a),
            "well composite opacity should stay crisply translucent, got {well_a:.3}"
        );
    }

    #[test]
    fn restored_window_rect_enforces_full_dashboard_size_and_visibility() {
        let monitor = Vec2::new(1440.0, 900.0);
        let safe_top = if cfg!(target_os = "macos") { 28.0 } else { 0.0 };

        // 1) Missing saved geometry still restores at least DASHBOARD_MIN_SIZE centered on screen.
        let (pos, size) = Diary::restored_window_rect(None, monitor);
        assert_eq!(size, Vec2::from(DASHBOARD_MIN_SIZE));
        assert!(pos.x >= 0.0 && pos.x + size.x <= monitor.x);
        assert!(pos.y >= safe_top && pos.y + size.y <= monitor.y);

        // 2) Undersized / edge-clipped saved geometry expands to full dashboard and clamps onscreen.
        let (pos2, size2) = Diary::restored_window_rect(
            Some((egui::pos2(950.0, 600.0), Vec2::new(520.0, 64.0))),
            monitor,
        );
        assert_eq!(size2, Vec2::from(DASHBOARD_MIN_SIZE));
        assert!(pos2.x + size2.x <= monitor.x);
        assert!(pos2.y + size2.y <= monitor.y);

        // 3) External secondary display coordinates are preserved intact.
        let (pos3, size3) = Diary::restored_window_rect(
            Some((egui::pos2(-1200.0, 120.0), Vec2::new(1120.0, 740.0))),
            monitor,
        );
        assert_eq!(pos3, egui::pos2(-1200.0, 120.0));
        assert_eq!(size3, Vec2::new(1120.0, 740.0));
    }

    #[test]
    fn mini_hover_popover_never_occludes_strip_and_flips_near_bottom() {
        let monitor = Vec2::new(1440.0, 900.0);
        let pop_size = Vec2::new(260.0, MINI_POPOVER_HEIGHT);

        // 1) Top-docked strip: popover renders strictly below strip with gap, centered on tile.
        let top_strip = egui::Rect::from_min_size(egui::pos2(400.0, 16.0), Vec2::new(560.0, 34.0));
        let pop_top = Diary::mini_hover_popover_rect(top_strip, 520.0, pop_size, monitor);
        assert!(!pop_top.intersects(top_strip));
        assert_eq!(pop_top.top(), top_strip.bottom() + MINI_POPOVER_GAP);
        assert_eq!(pop_top.left(), 390.0);

        // 2) Bottom-docked strip: popover flips strictly above strip, still never overlapping.
        let bot_strip = egui::Rect::from_min_size(egui::pos2(400.0, 860.0), Vec2::new(560.0, 34.0));
        let pop_bot = Diary::mini_hover_popover_rect(bot_strip, 520.0, pop_size, monitor);
        assert!(!pop_bot.intersects(bot_strip));
        assert_eq!(pop_bot.bottom(), bot_strip.top() - MINI_POPOVER_GAP);

        // 3) Right-edge hover clamps horizontally within monitor bounds.
        let right_strip =
            egui::Rect::from_min_size(egui::pos2(1080.0, 20.0), Vec2::new(350.0, 34.0));
        let pop_right = Diary::mini_hover_popover_rect(right_strip, 1410.0, pop_size, monitor);
        assert!(!pop_right.intersects(right_strip));
        assert!(pop_right.right() <= monitor.x - 8.0);
    }

    #[test]
    fn mini_page_capacity_preserves_min_tile_width_across_monitors() {
        let controls_w = 3.0 * WINDOW_BUTTON_WIDTH + 6.0;
        let lead_w = 24.0;

        // 1) Wide monitor (1440px) with 8 coins (> 1 page): fits 6 per page with pager and >= 154px/tile.
        let (cap_wide, max_wide) = Diary::mini_page_capacity(8, 1440.0);
        assert_eq!(cap_wide, PAGE);
        let avail_wide = max_wide - lead_w - 48.0 - controls_w;
        assert!(
            avail_wide / cap_wide as f32 >= 154.0,
            "wide tile width should be >= 154px, got {}",
            avail_wide / cap_wide as f32
        );

        // 2) Narrower monitor (900px) with 7 coins: dynamically shrinks per-page count so tiles never truncate.
        let (cap_narrow, max_narrow) = Diary::mini_page_capacity(7, 900.0);
        assert!((3..PAGE).contains(&cap_narrow), "cap_narrow={cap_narrow}");
        let avail_narrow = max_narrow - lead_w - 48.0 - controls_w;
        assert!(
            avail_narrow / cap_narrow as f32 >= 154.0,
            "narrow tile width should be >= 154px, got {}",
            avail_narrow / cap_narrow as f32
        );
        assert!(7usize.div_ceil(cap_narrow) >= 2);

        // 3) Small portfolio (3 coins) fits on 1 page without pager even on 800px screen.
        let (cap_small, max_small) = Diary::mini_page_capacity(3, 800.0);
        assert!(cap_small >= 3);
        let avail_small = max_small - lead_w - controls_w;
        assert!(avail_small / 3.0 >= 154.0);
    }
}
