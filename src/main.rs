#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod analysis;
mod chart;
mod glass;
mod market;
mod model;
mod patterns;
mod purchase;
mod purchase_ocr;
mod rebuy;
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
    sync::{mpsc, Arc, Mutex},
    time::{Duration, Instant},
};

const NAME: &str = "虚拟日记";
const PAGE: usize = 6;
const ROW_HEIGHT: f32 = 32.0;
const DIALOG_HEADER_HEIGHT: f32 = 38.0;
const DIALOG_TITLE_SIZE: f32 = 16.0;
const SECTION_GAP: f32 = 12.0;
const DASHBOARD_SIZE: [f32; 2] = [856.0, 680.0];
const DASHBOARD_GUTTER: f32 = 130.0;
const DASHBOARD_BODY_TOP: f32 = 47.0;
const DASHBOARD_BODY_HEIGHT: f32 = 745.0;
const HOLDING_TOP: f32 = 270.0;
const HOLDING_CARD_HEIGHT: f32 = 130.0;
const TITLE_HEIGHT: f32 = 34.0;
const DASHBOARD_SCALE_HEIGHT: f32 = 730.0;
const BG: Color32 = Color32::from_rgb(40, 41, 45);
const CARD: Color32 = Color32::from_rgb(34, 34, 34);
const DIM: Color32 = Color32::from_rgb(181, 181, 181);
const INK: Color32 = Color32::from_gray(247);
const PANEL_BORDER: Color32 = Color32::from_rgb(73, 76, 83);
const PRIMARY_FILL: Color32 = Color32::from_rgb(51, 72, 68);
const BUTTON_TEXT: Color32 = Color32::from_gray(219);
const WINDOW_BUTTON_WIDTH: f32 = 46.0;
const GAIN: Color32 = Color32::from_rgb(100, 220, 155);
const LOSS: Color32 = Color32::from_rgb(120, 186, 255);
const ALERT: Color32 = Color32::from_rgb(255, 136, 136);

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
            .with_inner_size(DASHBOARD_SIZE)
            .with_min_inner_size(DASHBOARD_SIZE)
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

fn currency(asset: &str) -> &str {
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

fn action(label: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(RichText::new(label.into()).color(BUTTON_TEXT)).fill(Color32::from_gray(21))
}

fn fit_zoom(window: Vec2, chart_fullscreen: bool) -> f32 {
    let by_width = window.x / DASHBOARD_SIZE[0];
    let base_height = if chart_fullscreen {
        DASHBOARD_SIZE[1]
    } else {
        DASHBOARD_SCALE_HEIGHT
    };
    let by_height = (window.y / base_height).max(1.0);
    let factor = by_width.min(by_height).clamp(0.7, 2.0);
    // Quantize subpixel changes so resizing doesn't repeatedly rebuild fonts.
    ((factor * 100.0 + 0.001).floor() / 100.0).max(0.7)
}

fn close_control(ui: &mut egui::Ui, rect: egui::Rect) -> bool {
    let response = ui.interact(rect, ui.id().with("close control"), egui::Sense::click());
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, 0, Color32::from_rgb(196, 43, 28));
    }
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "×",
        egui::FontId::proportional(17.0),
        BUTTON_TEXT,
    );
    response.on_hover_text("关闭").clicked()
}

fn popup_frame() -> Frame {
    Frame::new()
        .fill(BG)
        .corner_radius(10)
        .inner_margin(16)
        .stroke(Stroke::new(1.0_f32, PANEL_BORDER))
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
    ui.strong("成交量热力图");
    let Some(heat) = summary.heat else {
        ui.label("成交量历史不足或价格区间过窄。");
        return;
    };
    let (buy_label, sell_label, source) = if heat.exact_side {
        (
            "主动买入",
            "主动卖出",
            "按交易所主动成交量拆分，再按 K 线收盘价分区。",
        )
    } else {
        (
            "多方参考 · 上涨 K",
            "空方参考 · 下跌 K",
            "交易所未提供主动买卖拆分。按每根 K 线涨跌归类，开收相同归入平盘。",
        )
    };
    ui.label(
        RichText::new(format!("最近最多 40 根已收盘 K 线。{source}"))
            .small()
            .color(DIM),
    );
    let peak = heat
        .bands
        .iter()
        .map(|band| band.buy.max(band.sell))
        .fold(0.0_f64, f64::max);
    egui::Grid::new("volume heat by price")
        .striped(true)
        .spacing([14.0, 9.0])
        .show(ui, |ui| {
            ui.strong("收盘价区间");
            ui.colored_label(GAIN, buy_label);
            ui.colored_label(LOSS, sell_label);
            if !heat.exact_side {
                ui.label("平盘量");
            }
            ui.end_row();
            for band in heat.bands {
                ui.label(format!(
                    "{}–{}",
                    chart::price(band.low),
                    chart::price(band.high)
                ));
                for (value, color) in [(band.buy, GAIN), (band.sell, LOSS)] {
                    ui.horizontal(|ui| {
                        let intensity = if peak > 0.0 {
                            (value / peak) as f32
                        } else {
                            0.0
                        };
                        ui.add(
                            egui::ProgressBar::new(intensity)
                                .desired_width(82.0)
                                .desired_height(10.0)
                                .fill(color),
                        );
                        ui.label(
                            RichText::new(format!("{:.1}%", 100.0 * value / heat.total))
                                .color(color),
                        );
                    })
                    .response
                    .on_hover_text(format!("币种成交量 {}", chart::price(value)));
                }
                if !heat.exact_side {
                    ui.label(format!("{:.1}%", 100.0 * band.flat / heat.total));
                }
                ui.end_row();
            }
        });
    ui.label(
        RichText::new("百分比以整个窗口的成交量为基数。")
            .small()
            .color(DIM),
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
        self.painter.rect(
            self.rect(x, y, width, height),
            10,
            CARD,
            Stroke::new(1.0_f32, Color32::from_gray(55)),
            egui::StrokeKind::Inside,
        );
    }

    fn text(&self, x: f32, y: f32, text: impl ToString, size: f32, color: Color32) {
        self.painter.text(
            self.pos(x, y),
            egui::Align2::LEFT_TOP,
            text,
            egui::FontId::proportional(size),
            color,
        );
    }

    fn detail(&self, x: f32, y: f32, mut value: String, color: Color32) {
        for size in [12.0, 11.0, 10.0] {
            let galley =
                self.painter
                    .layout_no_wrap(value.clone(), egui::FontId::proportional(size), color);
            if galley.size().x <= 204.0 {
                self.painter.galley(self.pos(x, y), galley, color);
                return;
            }
        }
        while !value.is_empty() {
            value.pop();
            let shortened = format!("{value}…");
            let galley =
                self.painter
                    .layout_no_wrap(shortened, egui::FontId::proportional(10.0), color);
            if galley.size().x <= 204.0 {
                self.painter.galley(self.pos(x, y), galley, color);
                return;
            }
        }
    }

    fn line(&self, points: &[(f32, f32)], color: Color32, width: f32) {
        let points = points.iter().map(|&(x, y)| self.pos(x, y)).collect();
        self.painter
            .add(egui::Shape::line(points, Stroke::new(width, color)));
    }

    fn coin(&self, asset: &str, x: f32, y: f32) {
        let p = self.pos(x, y);
        let point = |dx: f32, dy: f32| p + Vec2::new(dx, dy);
        self.painter.circle_filled(p, 12.0, INK);
        let polygon = |coords: &[(f32, f32)]| {
            self.painter.add(egui::Shape::convex_polygon(
                coords.iter().map(|&(a, b)| point(a, b)).collect(),
                CARD,
                Stroke::NONE,
            ));
        };
        let line = |coords: &[(f32, f32)], width| {
            self.painter.add(egui::Shape::line(
                coords.iter().map(|&(a, b)| point(a, b)).collect(),
                Stroke::new(width, CARD),
            ));
        };
        match asset {
            "ETH" => {
                polygon(&[(0.0, -9.0), (5.0, 0.0), (0.0, 3.0), (-5.0, 0.0)]);
                polygon(&[(-5.0, 2.0), (0.0, 5.0), (5.0, 2.0), (0.0, 9.0)]);
            }
            "BNB" => {
                for dx in [-6.0, 0.0, 6.0] {
                    polygon(&[(dx, -2.0), (dx + 2.0, 0.0), (dx, 2.0), (dx - 2.0, 0.0)]);
                }
                line(&[(-4.0, -2.0), (0.0, -6.0), (4.0, -2.0)], 2.0_f32);
                line(&[(-4.0, 2.0), (0.0, 6.0), (4.0, 2.0)], 2.0_f32);
            }
            "NEAR" => line(
                &[
                    (-6.0, 5.0),
                    (-6.0, -6.0),
                    (6.0, 6.0),
                    (6.0, -6.0),
                    (2.0, -2.0),
                ],
                2.0_f32,
            ),
            "WLD" => {
                self.painter
                    .circle_stroke(p, 7.0, Stroke::new(1.5_f32, CARD));
                line(&[(-7.0, 0.0), (7.0, 0.0)], 1.3_f32);
                line(&[(-3.0, -6.0), (-3.0, 6.0)], 1.2_f32);
                line(&[(3.0, -6.0), (3.0, 6.0)], 1.2_f32);
            }
            "USDT" => {
                line(&[(-6.0, -5.0), (6.0, -5.0)], 2.0_f32);
                line(&[(0.0, -5.0), (0.0, 7.0)], 2.0_f32);
                line(&[(-7.0, 0.0), (7.0, 0.0)], 1.2_f32);
            }
            _ => {
                let symbol = if asset == "BTC" {
                    "₿".into()
                } else {
                    asset.chars().take(1).collect::<String>()
                };
                self.painter.text(
                    p,
                    egui::Align2::CENTER_CENTER,
                    symbol,
                    egui::FontId::proportional(if asset == "BTC" { 19.0 } else { 13.0 }),
                    CARD,
                );
            }
        }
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
            row.remove("accounts");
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
    columns: usize,
    tile_width: f32,
    tile_height: f32,
    width: f32,
    height: f32,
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

struct WyckoffSnapshot {
    asset: String,
    requested: String,
    source: String,
    reading: wyckoff::Reading,
    received: Instant,
}

struct Diary {
    purchase: Option<purchase::Dialog>,
    wyckoff: [Option<WyckoffSnapshot>; 3],
    dashboard_tab: DashboardTab,
    holding_asset: Option<String>,
    holding_notice: String,
    scroll_to_holding: bool,
    config: Value,
    config_error: Option<String>,
    notice: Option<String>,
    selection: Arc<Mutex<Selection>>,
    rx: mpsc::Receiver<Event>,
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
    zoomed: bool,
    normal: Option<(egui::Pos2, Vec2)>,
    compact_position: Option<egui::Pos2>,
    glass: Arc<Mutex<glass::Glass>>,
    zoom_before_compact: bool,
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
            fonts
                .font_data
                .insert("system-cjk".into(), Arc::new(FontData::from_owned(data)));
            fonts
                .families
                .entry(FontFamily::Proportional)
                .or_default()
                .push("system-cjk".into());
        }
        ctx.set_fonts(fonts);
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = BG;
        visuals.window_fill = BG;
        visuals.extreme_bg_color = Color32::from_rgb(28, 29, 32);
        visuals.widgets.inactive.bg_fill = Color32::from_gray(21);
        visuals.widgets.hovered.bg_fill = Color32::from_rgb(48, 49, 54);
        visuals.widgets.inactive.fg_stroke.color = BUTTON_TEXT;
        visuals.widgets.hovered.fg_stroke.color = BUTTON_TEXT;
        visuals.widgets.active.fg_stroke.color = BUTTON_TEXT;
        visuals.selection.stroke.color = BUTTON_TEXT;
        ctx.set_theme(egui::Theme::Dark);
        ctx.set_visuals(visuals);
        let (config, config_error) = match model::load() {
            Ok(value) => (value, None),
            Err(e) => (json!({}), Some(format!("本机配置读取失败：{e}"))),
        };
        let preferred = model::preferred(&config).to_owned();
        let assets = model::assets(&config);
        let chart_asset = config["_chart_asset"]
            .as_str()
            .filter(|asset| model::valid_asset(asset))
            .map(str::to_owned)
            .or_else(|| assets.first().cloned())
            .unwrap_or_default();
        let chart_period = Period::ALL
            .into_iter()
            .find(|period| config["_chart_period"].as_str() == Some(period.id()))
            .unwrap_or_default();
        let selection = Arc::new(Mutex::new(Selection {
            preferred: preferred.clone(),
            actual: String::new(),
            assets,
            chart_asset: chart_asset.clone(),
            chart_revision: 0,
            chart_period,
        }));
        let rx = market::start(selection.clone(), ctx.clone());
        Self {
            purchase: None,
            wyckoff: [None, None, None],
            dashboard_tab: DashboardTab::Holdings,
            holding_asset: None,
            holding_notice: String::new(),
            scroll_to_holding: false,
            config,
            config_error,
            notice: None,
            selection,
            rx,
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
            zoomed: false,
            normal: None,
            compact_position: None,
            glass: Arc::new(Mutex::new(glass::Glass::default())),
            zoom_before_compact: false,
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
                let mut selection = self.selection.lock().unwrap();
                selection.actual = self.actual.clone();
                selection.chart_revision += u64::from(source_changed);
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
                source,
                reading,
            } if asset == self.chart_asset && requested == self.wyckoff_market() => {
                self.wyckoff[index] = Some(WyckoffSnapshot {
                    asset,
                    requested,
                    source,
                    reading,
                    received: Instant::now(),
                });
            }
            Event::Chart {
                revision,
                requested,
                source,
                asset,
                candles,
            } if asset == self.chart_asset
                && revision == self.selection.lock().unwrap().chart_revision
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
            self.config = next;
            self.preferred = view.clone();
            self.actual.clear();
            self.quotes.clear();
            self.supplemental.clear();
            self.chart.clear();
            self.status = format!("正在连接 {}…", self.preferred);
            let mut selection = self.selection.lock().unwrap();
            selection.preferred = self.preferred.clone();
            selection.actual.clear();
            selection.chart_revision += 1;
        }
        self.view = view;
        self.page = 0;
        self.collapse_holding();
    }

    fn scoped_assets(&self) -> Vec<String> {
        model::assets(&self.config)
            .into_iter()
            .filter(|asset| {
                let row = &self.config[asset];
                self.view.is_empty()
                    || !model::account_record(row, &self.view)
                        .as_object()
                        .unwrap()
                        .is_empty()
                    || model::purchases(row).any(|trade| trade.account == self.view)
                    || (asset == "USDT"
                        && model::number(&self.config["_balances"], &self.view).is_some())
            })
            .collect()
    }

    fn record(&self, asset: &str) -> Value {
        let mut record = model::shown_position(&self.config[asset], &self.view);
        if asset == "USDT" && !self.view.is_empty() && model::quantity(&record).is_none() {
            if let Some(qty) = model::number(&self.config["_balances"], &self.view) {
                record["quantity"] = json!(qty);
            }
        }
        record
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

    fn mini_layout(&self, assets: &[String], monitor_width: f32) -> MiniLayout {
        let available = (monitor_width.min(916.0) - 110.0).max(1.0);
        let columns = assets
            .len()
            .min((available / 134.0).floor() as usize)
            .max(1);
        let tile_width = (available / columns as f32).min(134.0).floor();
        let has_value = assets.iter().any(|asset| {
            let record = self.record(asset);
            model::number(&record, "cost").is_none() && model::quantity(&record).is_some()
        });
        let tile_height = if has_value { 76.0 } else { 61.0 };
        MiniLayout {
            columns,
            tile_width,
            tile_height,
            width: tile_width * assets.len().min(columns) as f32 + 94.0,
            height: tile_height * assets.len().div_ceil(columns).max(1) as f32,
        }
    }

    fn mini_geometry(&mut self, ctx: &egui::Context, place: bool) {
        let (assets, _) = self.page_assets();
        let scale = ctx.zoom_factor();
        let monitor = ctx
            .input(|input| input.viewport().monitor_size)
            .map(|size| size * scale)
            .unwrap_or(Vec2::new(1280.0, 800.0));
        let layout = self.mini_layout(&assets, monitor.x);
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(
            Vec2::new(layout.width, layout.height) / scale,
        ));
        if place {
            let position = self.compact_position.unwrap_or_else(|| {
                egui::pos2(
                    (monitor.x - layout.width) / 2.0,
                    (monitor.y - layout.height - 54.0).max(0.0),
                )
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
            Vec2::new(90.0, 60.0) / ctx.zoom_factor(),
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
            Vec2::from(DASHBOARD_SIZE) / scale,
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
        let drag = egui::Rect::from_min_max(
            window.min,
            egui::pos2(
                window.right() - 3.0 * WINDOW_BUTTON_WIDTH,
                window.top() + TITLE_HEIGHT,
            ),
        );
        ui.painter().text(
            window.min + Vec2::new(14.0, 17.0),
            egui::Align2::LEFT_CENTER,
            format!("{NAME} · {source} 现货行情{fallback}"),
            egui::FontId::proportional(12.0),
            DIM,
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
                    window.right() - 3.0 * WINDOW_BUTTON_WIDTH + WINDOW_BUTTON_WIDTH * index as f32,
                    window.top(),
                ),
                Vec2::new(WINDOW_BUTTON_WIDTH, TITLE_HEIGHT),
            );
            let control = ui.interact(
                rect,
                ui.id().with(("window button", index)),
                egui::Sense::click(),
            );
            if control.hovered() {
                ui.painter().rect_filled(rect, 0, Color32::from_gray(70));
            }
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                glyph,
                egui::FontId::proportional(17.0),
                BUTTON_TEXT,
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
            egui::pos2(window.right() - WINDOW_BUTTON_WIDTH, window.top()),
            egui::pos2(window.right(), window.top() + TITLE_HEIGHT),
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
            let mut selection = self.selection.lock().unwrap();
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
            let mut selection = self.selection.lock().unwrap();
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
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(canvas.rect(16.0, 12.0, 118.0, 24.0)),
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
                        for asset in model::assets(&self.config) {
                            let label = format!("{asset}/{}", currency(&asset));
                            if ui
                                .selectable_label(asset == self.chart_asset, label)
                                .clicked()
                            {
                                selected = Some(asset);
                            }
                        }
                    });
            },
        );
        let edit = ui.put(
            canvas.rect(141.0, 12.0, 123.0, 22.0),
            egui::TextEdit::singleline(&mut self.chart_input)
                .hint_text("输入币种")
                .char_limit(25),
        );
        if ui
            .put(canvas.rect(271.0, 12.0, 47.0, 22.0), action("切换"))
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
        let area = ui.interact(plot, ui.id().with("candlestick plot"), egui::Sense::hover());
        if area.hovered() {
            let scroll = ui.input(|input| input.raw_scroll_delta.y);
            if scroll != 0.0 {
                self.chart.zoom(scroll > 0.0);
            }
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
                .with_clip_rect(canvas.rect(17.0, 38.0, bounds.width() - 202.0, 20.0));
        status_painter.text(
            canvas.pos(17.0, 41.0),
            egui::Align2::LEFT_TOP,
            status,
            egui::FontId::proportional(11.0),
            DIM,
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
        );
    }

    fn account_toolbar(&mut self, ui: &mut egui::Ui, canvas: &Board, ctx: &egui::Context) {
        let mut view = self.view.clone();
        ui.scope_builder(
            egui::UiBuilder::new().max_rect(canvas.rect(132.0, 12.0, 100.0, ROW_HEIGHT)),
            |ui| {
                ui.spacing_mut().interact_size.y = ROW_HEIGHT;
                egui::ComboBox::from_id_salt("accounts")
                    .width(100.0)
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
        if ui
            .put(
                canvas.rect(244.0, 12.0, 108.0, ROW_HEIGHT),
                action("编辑 / 添加持仓"),
            )
            .clicked()
        {
            self.open_editor();
        }
        for (x, label, details) in [(364.0, "录入成交", false), (456.0, "成交明细", true)] {
            if ui
                .put(canvas.rect(x, 12.0, 80.0, ROW_HEIGHT), action(label))
                .clicked()
            {
                self.open_purchase(details);
            }
        }
        if ui
            .put(
                canvas.rect(650.0, 12.0, 104.0, ROW_HEIGHT),
                action("迷你行情条"),
            )
            .clicked()
        {
            self.minimize(ctx);
        }
        let pin = if self.topmost {
            "取消置顶"
        } else {
            "置顶"
        };
        if ui
            .put(canvas.rect(762.0, 12.0, 78.0, ROW_HEIGHT), action(pin))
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
        for x in [132.0, 370.0, 608.0] {
            canvas.panel(x, 129.0, 232.0, 72.0);
        }
        canvas.text(146.0, 138.0, "人民币估值 · 四账户合计", 12.0, DIM);
        if self.unlocked {
            let now = chrono::Utc::now().timestamp_millis();
            let mut prices: HashMap<_, _> = self
                .supplemental
                .iter()
                .filter(|(_, q)| now - q.stamp <= 60_000)
                .map(|(asset, q)| (asset.clone(), q.price))
                .collect();
            prices.extend(
                self.quotes
                    .iter()
                    .filter(|(_, q)| now - q.stamp <= 60_000)
                    .map(|(asset, q)| (asset.clone(), q.price)),
            );
            let (value, count, missing) = model::portfolio(&self.config, &prices, self.rate);
            let amount = match value {
                Some(value) if value < 100.0 => format!("≈ ¥ {:.4} 万", value / 10_000.0),
                Some(value) => format!("≈ ¥ {:.2} 万", value / 10_000.0),
                None => "≈ ¥ — 万".into(),
            };
            canvas.text(146.0, 156.0, amount, 19.0, INK);
            canvas.text(
                146.0,
                183.0,
                if missing > 0 && count == 0 {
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
                },
                11.0,
                DIM,
            );
        } else {
            canvas.text(146.0, 156.0, "****", 19.0, INK);
            canvas.text(146.0, 183.0, "输入密码后查看", 11.0, DIM);
        }
        let now = chrono::Utc::now().timestamp_millis();
        let usdt = self
            .quotes
            .get("USDT")
            .into_iter()
            .chain(self.supplemental.get("USDT"))
            .find(|quote| now - quote.stamp <= 60_000)
            .map(|quote| quote.price)
            .or(self.rate);
        canvas.text(384.0, 138.0, "USDT/CNY", 12.0, DIM);
        canvas.text(384.0, 156.0, price_text("USDT", usdt), 19.0, INK);
        canvas.text(384.0, 183.0, "人民币参考折算", 11.0, DIM);

        let (fear, date) = if let Some((score, caption, stamp)) = &self.fear {
            let label = match caption.as_str() {
                "Extreme Fear" => "极度恐慌",
                "Fear" => "恐慌",
                "Neutral" => "中性",
                "Greed" => "贪婪",
                "Extreme Greed" => "极度贪婪",
                _ => "未知",
            };
            (
                format!("{score}/100  {label}"),
                format!("Alternative.me · {}", beijing(*stamp * 1000, "%m-%d")),
            )
        } else {
            ("读取中…".into(), "Alternative.me · 每日".into())
        };
        canvas.text(622.0, 138.0, "恐慌贪婪指数", 12.0, DIM);
        canvas.text(622.0, 156.0, fear, 19.0, INK);
        canvas.text(622.0, 183.0, date, 11.0, DIM);
        let label = if self.unlocked { "隐藏" } else { "查看" };
        if ui
            .put(canvas.rect(298.0, 154.0, 55.0, 22.0), action(label))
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
    }

    fn card(&self, canvas: &Board, asset: &str, x: f32, y: f32) {
        canvas.panel(x, y, 232.0, 130.0);
        canvas.coin(asset, x + 25.0, y + 24.0);
        canvas
            .painter
            .with_clip_rect(canvas.rect(x + 45.0, y + 12.0, 128.0, 22.0))
            .text(
                canvas.pos(x + 45.0, y + 14.0),
                egui::Align2::LEFT_TOP,
                format!(
                    "{asset}/{}{}",
                    currency(asset),
                    if asset == "USDT" { " 参考" } else { "" }
                ),
                egui::FontId::proportional(13.0),
                INK,
            );
        let position = self.record(asset);
        let price = self.quotes.get(asset).map(|q| q.price);
        canvas.text(x + 13.0, y + 42.0, price_text(asset, price), 21.0, INK);
        let average = model::number(&position, "average")
            .map(|v| format!("均价 {v:.4}"))
            .unwrap_or_else(|| "均价 —".into());
        let value = model::quantity(&position).zip(price).map(|(q, p)| q * p);
        let info = if model::number(&position, "cost").is_none() {
            value
                .map(|v| format!("市值 {v:.2} · {average}"))
                .unwrap_or(average)
        } else {
            average
        };
        canvas.detail(x + 13.0, y + 71.0, info, DIM);
        let (profit, color) = model::pnl(&position, price)
            .map(|(value, ratio)| {
                (
                    format!(
                        "浮盈浮亏 {value:+.2} {}（{:+.2}%）",
                        currency(asset),
                        ratio * 100.0
                    ),
                    money_color(value),
                )
            })
            .unwrap_or_else(|| ("浮盈浮亏 —".into(), DIM));
        canvas.detail(x + 13.0, y + 88.0, profit, color);
        let watch = model::number(&position, "watch");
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
        canvas.detail(
            x + 13.0,
            y + 105.0,
            label,
            if reached { ALERT } else { DIM },
        );
    }

    fn wyckoff_market(&self) -> &str {
        if self.actual.is_empty() {
            &self.preferred
        } else {
            &self.actual
        }
    }

    fn wyckoff_panel(&mut self, ui: &mut egui::Ui, canvas: &Board) {
        let snapshots = self.wyckoff.each_ref().map(|item| {
            item.as_ref().filter(|item| {
                item.asset == self.chart_asset
                    && item.requested == self.wyckoff_market()
                    && item.received.elapsed() <= Duration::from_secs(100)
            })
        });
        let waiting = match self.chart_asset.as_str() {
            "" => "请在 K 线中选择币种",
            "USDT" => "折算行情缺少对应现货成交量",
            _ => "等待已收盘量价数据",
        };
        let instrument = if self.chart_asset.is_empty() {
            String::new()
        } else {
            format!("{} / {}", self.chart_asset, currency(&self.chart_asset))
        };
        canvas.panel(132.0, 50.0, 708.0, 264.0);
        canvas.text(146.0, 55.0, "威科夫走势", 16.0, INK);
        canvas.text(411.0, 57.0, instrument, 13.0, DIM);
        if ui
            .put(
                canvas.rect(718.0, 55.0, 108.0, ROW_HEIGHT),
                action("趋势总览"),
            )
            .clicked()
        {
            self.analysis.method = analysis::Method::Synthesis;
            self.analysis.open = true;
        }
        canvas.text(146.0, 82.0, "时间周期", 12.0, DIM);
        canvas.text(333.0, 82.0, "方向判断", 12.0, DIM);

        let rule = |y| canvas.line(&[(146.0, y), (826.0, y)], BG, 1.0);
        for (i, (title, period)) in [
            ("未来 24 小时", "1小时K"),
            ("未来 3–7 天", "4小时K"),
            ("未来 1–4 周", "日K"),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 112.0 + i as f32 * 27.0;
            rule(y - 4.0);
            canvas.text(146.0, y, title, 13.0, INK);
            let (text, color) = if let Some(item) = snapshots[i] {
                let reading = &item.reading;
                let color = match reading.bias {
                    wyckoff::Bias::Up => GAIN,
                    wyckoff::Bias::Down => LOSS,
                    wyckoff::Bias::Neutral => INK,
                };
                let range = if i == 1 && reading.volume_ratio.is_some() {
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
                    let detail = if range.is_empty() {
                        format!(" · {}", reading.evidence)
                    } else {
                        range
                    };
                    format!("{} · {}{detail}", reading.bias.label(), reading.phase)
                } else if item.source.is_empty() {
                    "行情暂不可用".into()
                } else {
                    reading.evidence.into()
                };
                if !item.source.is_empty() {
                    canvas.text(
                        694.0,
                        y + 1.0,
                        format!("{period} · {}", item.source),
                        11.0,
                        DIM,
                    );
                }
                (direction, color)
            } else {
                (waiting.into(), DIM)
            };
            canvas.text(333.0, y, text, 13.0, color);
        }
        let daily = snapshots[2].map(|item| &item.reading);
        let targets = daily.and_then(wyckoff::Reading::targets);
        let confirmed =
            daily.is_some_and(|reading| reading.breakout && reading.bias == wyckoff::Bias::Up);
        let upside = targets.map_or_else(
            || "等待日线放量收于区间上沿之外".into(),
            |(low, high, _)| {
                format!(
                    "{} {}–{}",
                    if confirmed {
                        "日线已放量上破，观察"
                    } else {
                        "日线放量上破后观察"
                    },
                    chart::price(low),
                    chart::price(high)
                )
            },
        );
        let reversal = targets.map_or_else(
            || "等待中期上涨区间".into(),
            |(_, upper, extension)| {
                if confirmed
                    && daily
                        .and_then(|reading| reading.last_close)
                        .is_some_and(|close| close > upper)
                {
                    format!("已越过目标区上沿，观察 {} 附近", chart::price(extension))
                } else {
                    format!(
                        "站上 {} 后观察 {} 附近",
                        chart::price(upper),
                        chart::price(extension)
                    )
                }
            },
        );
        for (y, label, value) in [
            (193.0, "中期上涨目标", upside),
            (220.0, "中期强势反转目标", reversal),
        ] {
            rule(y - 4.0);
            canvas.text(146.0, y, label, 13.0, INK);
            canvas.text(
                333.0,
                y,
                value,
                13.0,
                if targets.is_some() { INK } else { DIM },
            );
        }
        rule(243.0);
        canvas.text(146.0, 250.0, "关键观察位", 12.0, DIM);
        let levels = [
            (
                "底部防守",
                snapshots[1].and_then(|s| s.reading.range.map(|(low, _)| low)),
            ),
            (
                "短线转强",
                snapshots[0].and_then(|s| s.reading.range.map(|(_, high)| high)),
            ),
            (
                "结构突破",
                snapshots[2].and_then(|s| s.reading.range.map(|(_, high)| high)),
            ),
        ];
        for (i, (label, level)) in levels.into_iter().enumerate() {
            canvas.text(
                146.0 + i as f32 * 225.0,
                270.0,
                format!(
                    "{label}  {}",
                    level.map_or_else(|| "—".into(), chart::price)
                ),
                13.0,
                INK,
            );
        }
        canvas.text(
            146.0,
            292.0,
            "吸筹与底部有待量价确认 · 目标为满足条件后的量度参考",
            10.0,
            DIM,
        );
    }

    fn dashboard(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let window = ui.max_rect();
        self.titlebar(ui, ctx, window);
        let base_content = DASHBOARD_SIZE[0] - DASHBOARD_GUTTER;
        let content_scale_x = ((window.width() - DASHBOARD_GUTTER) / base_content).clamp(1.0, 2.0);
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
        canvas.panel(10.0, 10.0, 110.0, sidebar_height);
        canvas.text(22.0, 27.0, "虚拟日记", 17.0, INK);
        for (index, (tab, label)) in [
            (DashboardTab::Holdings, "持仓"),
            (DashboardTab::Chart, "K 线行情"),
            (DashboardTab::Rebuy, "回买测算"),
        ]
        .into_iter()
        .enumerate()
        {
            let button = action(label).selected(self.dashboard_tab == tab);
            if ui
                .put(
                    canvas.rect(
                        18.0,
                        64.0 + index as f32 * (ROW_HEIGHT + 8.0),
                        94.0,
                        ROW_HEIGHT,
                    ),
                    button,
                )
                .clicked()
            {
                self.dashboard_tab = tab;
            }
        }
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
        let sections_y = 197.0;
        let chart_start = sections_y + 268.0 - DASHBOARD_BODY_TOP;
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
                        DashboardTab::Rebuy => DASHBOARD_BODY_HEIGHT,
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
        canvas.detail(134.0, 207.0, self.status.clone(), DIM);
        for (index, tab) in DashboardTab::ALL.into_iter().enumerate() {
            let x = 132.0 + index as f32 * 238.0;
            let selected = self.dashboard_tab == tab;
            if ui
                .put(
                    canvas.rect(x, 228.0, 232.0, ROW_HEIGHT),
                    action(tab.label()).selected(selected),
                )
                .clicked()
            {
                self.dashboard_tab = tab;
            }
            if self.dashboard_tab == tab {
                canvas.line(&[(x, 260.0), (x + 232.0, 260.0)], DIM, 1.0);
            }
        }
        match self.dashboard_tab {
            DashboardTab::Holdings => self.holdings(ui, canvas, assets, pages),
            DashboardTab::Rebuy => {
                canvas.panel(132.0, 268.0, 708.0, 101.0);
                self.rebuy_summary(ui, canvas);
            }
            DashboardTab::Chart => {
                self.chart_panel(ui, canvas.rect(132.0, 268.0, 708.0, chart_height))
            }
        }
    }

    fn holdings(&mut self, ui: &mut egui::Ui, canvas: &Board, assets: &[String], pages: usize) {
        if assets.is_empty() {
            canvas.text(145.0, 281.0, "当前账户暂无持仓", 20.0, INK);
            canvas.text(
                145.0,
                312.0,
                "打开设置添加币种，或切换到其他账户。",
                13.0,
                DIM,
            );
        }
        for (index, asset) in assets.iter().enumerate() {
            let x = 132.0 + (index % 3) as f32 * 238.0;
            let y = HOLDING_TOP + (index / 3) as f32 * (HOLDING_CARD_HEIGHT + SECTION_GAP);
            self.card(canvas, asset, x, y);
            if ui
                .interact(
                    canvas.rect(x, y + 39.0, 232.0, HOLDING_CARD_HEIGHT - 39.0),
                    ui.id().with(("holding chart", asset)),
                    egui::Sense::click(),
                )
                .on_hover_text("查看 K 线与威科夫走势")
                .clicked()
            {
                self.chart_input.clone_from(asset);
                self.select_chart_asset(asset);
                self.dashboard_tab = DashboardTab::Chart;
            }
            let expanded = self.holding_asset.as_ref() == Some(asset);
            if ui
                .put(
                    canvas.rect(x + 178.0, y + 10.0, 45.0, 23.0),
                    action(if expanded { "收起" } else { "持仓" })
                        .small()
                        .selected(expanded),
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
            .stroke(Stroke::new(1.0_f32, PANEL_BORDER))
            .corner_radius(10)
            .inner_margin(12)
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
                ui.strong(purchase::holding_line(asset, &self.record(asset)));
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
        let now = chrono::Utc::now().timestamp_millis();
        let source = self.actual.as_str();
        if source.is_empty() {
            return None;
        }
        self.quotes
            .get(asset)
            .filter(|quote| (-2000..=10_000).contains(&(now - quote.stamp)))
            .map(|quote| (quote, source))
    }

    fn rebuy_summary(&mut self, ui: &mut egui::Ui, canvas: &Board) {
        let plan = &self.config["_rebuy"];
        if let (Some(asset), Some(estimate)) = (plan["asset"].as_str(), rebuy::Estimate::new(plan))
        {
            let unit = currency(asset);
            let kind = if plan["reference_source"].is_string() {
                "模拟回买"
            } else {
                "回买"
            };
            let target = if estimate.target > 0.0 {
                format!(
                    "  ·  目标价 ≈ {} {unit}",
                    chart::price(estimate.target_price())
                )
            } else {
                String::new()
            };
            canvas.text(
                146.0,
                285.0,
                format!(
                    "{asset} {kind}  ·  保本价 ≈ {} {unit}{target}",
                    chart::price(estimate.break_even())
                ),
                11.0,
                INK,
            );
            let live_quote = self.rebuy_quote(asset);
            let (line, color) = if plan["fixed_budget"].as_bool() == Some(true) {
                if let Some(result) =
                    estimate.fixed_budget(plan, live_quote.map(|(quote, _)| quote.price))
                {
                    let price = chart::price(result.price);
                    (
                        format!(
                            "{price} 回买  ·  币数差 {:+.8}  ·  净差 {:+.2} U  ·  回原价 {:+.2} U",
                            result.extra_coins, result.net_at_buy, result.net_at_sell
                        ),
                        if result.net_at_buy >= 0.0 { GAIN } else { LOSS },
                    )
                } else {
                    ("固定金额回买  ·  等待实时行情".into(), DIM)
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
                    format!(
                        "回买 {:.8} {asset}  ·  {source} 现价测算 {surplus:+.2} {unit}  ·  {state}",
                        estimate.quantity
                    ),
                    if surplus >= 0.0 { GAIN } else { LOSS },
                )
            } else {
                (
                    format!("回买 {:.8} {asset}  ·  等待实时行情", estimate.quantity),
                    DIM,
                )
            };
            canvas.text(146.0, 305.0, line, 11.0, color);
        }
        if ui
            .put(canvas.rect(719.0, 285.0, 104.0, 23.0), action("回买测算"))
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
        let size = self.mini_layout(&assets, monitor.x);
        let canvas = Board {
            painter: ui.painter().clone(),
            origin: ui.max_rect().min,
            content_scale_x: 1.0,
        };
        let drag_width = (size.width - 94.0).max(1.0);
        let drag = if assets.is_empty() {
            canvas.rect(0.0, 0.0, size.width, 16.0)
        } else {
            canvas.rect(0.0, 0.0, drag_width, size.height)
        };
        if ui
            .interact(drag, ui.id().with("compact drag"), egui::Sense::drag())
            .drag_started()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        canvas.painter.rect_filled(
            canvas.rect(0.0, 0.0, size.width, size.height),
            0,
            Color32::from_rgba_unmultiplied(34, 34, 34, 204),
        );
        for (index, asset) in assets.iter().enumerate() {
            let x = (index % size.columns) as f32 * size.tile_width;
            let y = (index / size.columns) as f32 * size.tile_height;
            canvas.painter.rect_stroke(
                canvas.rect(x, y, size.tile_width, size.tile_height),
                0,
                Stroke::new(1.0_f32, Color32::from_gray(72)),
                egui::StrokeKind::Inside,
            );
            let price = self.quotes.get(asset).map(|q| q.price);
            let row = self.record(asset);
            canvas.text(
                x + 7.0,
                y + 2.0,
                format!("{asset}/{}", currency(asset)),
                11.0,
                DIM,
            );
            canvas.text(x + 7.0, y + 17.0, price_text(asset, price), 15.0, INK);
            if let Some((pnl, _)) = model::pnl(&row, price) {
                canvas.text(
                    x + 7.0,
                    y + 39.0,
                    format!("浮盈亏 {pnl:+.2}"),
                    11.0,
                    money_color(pnl),
                );
            } else {
                canvas.text(x + 7.0, y + 39.0, "浮盈亏 —", 11.0, DIM);
            }
            if model::number(&row, "cost").is_none() {
                if let Some((qty, price)) = model::quantity(&row).zip(price) {
                    canvas.text(
                        x + 7.0,
                        y + 56.0,
                        format!("市值 {:.2}", qty * price),
                        11.0,
                        DIM,
                    );
                }
            }
        }
        let x = size.width - 94.0;
        let provider = if self.actual.is_empty() {
            &self.preferred
        } else {
            &self.actual
        };
        let stamp = self.quotes.values().map(|q| q.stamp).max();
        let status = stamp
            .map(|stamp| {
                format!(
                    "{} {}",
                    if self.actual != self.preferred {
                        "备用"
                    } else {
                        "更新"
                    },
                    beijing(stamp, "%H:%M:%S")
                )
            })
            .unwrap_or_else(|| "连接中…".into());
        canvas.text(x + 7.0, 1.0, status, 11.0, DIM);
        if ui
            .put(
                canvas.rect(x + 7.0, 17.0, 80.0, 22.0),
                action(format!("展开 · {provider}")),
            )
            .clicked()
        {
            self.restore(ctx);
        }
        if pages > 1
            && ui
                .put(
                    canvas.rect(x + 7.0, 41.0, 80.0, 18.0),
                    action(format!("{}/{} 下一页", self.page + 1, pages)),
                )
                .clicked()
        {
            self.page = (self.page + 1) % pages;
            self.mini_geometry(ctx, false);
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
                        ui.put(button_rect(right), action(primary).fill(PRIMARY_FILL))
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
        let closed = self.chart.closed_candles();
        let ready = self.chart.analysis_ready() && !closed.is_empty();
        let period = self.chart_period.label();
        let latest = closed
            .last()
            .map(|bar| beijing(bar.stamp, "%Y-%m-%d %H:%M:%S"))
            .unwrap_or_default();
        let label = format!(
            "{}/{} · {} · {period} · K线起始 {latest} 北京时间",
            self.chart_asset,
            currency(&self.chart_asset),
            self.chart.source()
        );
        let env_key = std::env::var("OPENAI_API_KEY")
            .ok()
            .filter(|key| !key.trim().is_empty());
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
                ui.add_space(9.0);
                if env_key.is_none() {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.analysis.key)
                                .password(true)
                                .desired_width(250.0)
                                .hint_text("OpenAI API 密钥（仅本次运行）"),
                        );
                        ui.hyperlink_to("获取密钥", "https://platform.openai.com/api-keys");
                    });
                }
                ui.label(
                    RichText::new("AI 解读可选。点击后发送公开 K 线和指标，可能产生 API 费用。")
                        .small()
                        .color(DIM),
                );
                if self.analysis.pending.is_some() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("正在生成解读…");
                    });
                }
                self.analysis.pending.is_none()
                    && ready
                    && (env_key.is_some() || !self.analysis.key.trim().is_empty())
            },
        );
        if action == PopupAction::Dismiss {
            self.analysis.open = false;
        } else if action == PopupAction::Primary {
            let key = env_key.unwrap_or_else(|| self.analysis.key.trim().into());
            let method = self.analysis.method;
            let facts = self.chart.analysis_facts(method);
            let market_label = label.clone();
            let data = closed[closed.len().saturating_sub(48)..].to_vec();
            let (send, receive) = mpsc::channel();
            let ctx = ctx.clone();
            self.analysis.request_label = format!("{} · {}", method.label(), label);
            self.analysis.result = None;
            self.analysis.pending = Some(receive);
            std::thread::spawn(move || {
                let _ = send.send(analysis::analyze(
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
            draft.show(ui, &self.config, &mut requested)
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
                    self.config = next;
                    self.selection.lock().unwrap().assets = model::assets(&self.config);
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

    fn settings(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.editor.take() else {
            return;
        };
        let card = || Frame::new().fill(CARD).corner_radius(10).inner_margin(12);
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
                    let with_trades: Vec<_> = model::assets(&draft.data)
                        .into_iter()
                        .filter(|asset| {
                            model::purchases(&self.config[asset])
                                .any(|trade| trade.account == draft.profile)
                        })
                        .collect();
                    if !with_trades.is_empty() {
                        ui.add_space(8.0);
                        card().show(ui, |ui| {
                            ui.strong("已保存持仓");
                            for asset in with_trades {
                                let position =
                                    model::tracked_position(&self.config[&asset], &draft.profile);
                                ui.label(purchase::holding_line(&asset, &position));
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
                    self.config = value;
                    let assets = model::assets(&self.config);
                    if self.chart_asset.is_empty() {
                        if let Some(first) = assets.first() {
                            self.select_chart_asset(first);
                        }
                    }
                    self.selection.lock().unwrap().assets = assets;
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

impl eframe::App for Diary {
    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        [0.0; 4]
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        if let (Some(gl), Ok(mut glass)) = (gl, self.glass.lock()) {
            glass.release(gl);
        }
    }
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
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
            .frame(
                Frame::new()
                    .fill(if self.compact {
                        Color32::TRANSPARENT
                    } else {
                        BG
                    })
                    .inner_margin(0),
            )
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
        let dashboard = fit_zoom(wide, false);
        let chart = fit_zoom(wide, true);
        assert!(chart > dashboard && dashboard > 1.0);
        assert!(fit_zoom(Vec2::new(800.0, 1000.0), true) < 1.0);
        assert!(wide.x / chart >= DASHBOARD_SIZE[0]);
        assert_eq!(fit_zoom((wide / dashboard) * dashboard, false), dashboard);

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
}
