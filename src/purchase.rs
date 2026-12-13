use crate::{
    account_label, action, beijing, chart, currency, model, ALERT, DIM, INK, ROW_HEIGHT,
    SECTION_GAP,
};
use chrono::{NaiveDateTime, Utc};
use eframe::egui::{self, RichText};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap},
    sync::mpsc,
};

const FIELD_WIDTH: f32 = 224.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Add,
    History,
    Edit(usize),
    Delete(usize),
}

struct TradeInput<'a> {
    asset: &'a str,
    account: &'a str,
    side: model::Side,
    original_stamp: Option<i64>,
    date: &'a str,
    quantity: &'a str,
    price: &'a str,
    fee: &'a str,
    fee_in_base: Option<bool>,
    unknown_fee_currency: bool,
    cost: &'a str,
    cost_per_coin: bool,
}

impl TradeInput<'_> {
    fn estimates_fee(&self) -> bool {
        self.account == "OKX" && self.side == model::Side::Buy && !self.unknown_fee_currency
    }

    fn build(&self) -> Result<model::Purchase, &'static str> {
        let date = NaiveDateTime::parse_from_str(self.date.trim(), "%Y-%m-%d %H:%M:%S")
            .or_else(|_| NaiveDateTime::parse_from_str(self.date.trim(), "%Y-%m-%d %H:%M"))
            .map_err(|_| "请输入北京时间，格式为 YYYY-MM-DD HH:MM，可附秒数")?;
        let stamp = self
            .original_stamp
            .filter(|stamp| beijing(*stamp, "%Y-%m-%d %H:%M:%S") == self.date.trim())
            .unwrap_or_else(|| date.and_utc().timestamp_millis() - 28_800_000);
        let quantity = amount(self.quantity)
            .filter(|v| *v > 0.0)
            .ok_or("请输入有效的成交数量")?;
        let price = amount(self.price)
            .filter(|v| *v > 0.0)
            .ok_or("请输入有效的成交单价")?;
        let estimates = self.estimates_fee();
        let fee_in_base = self.fee_in_base.unwrap_or(estimates);
        let fee_estimated = estimates && self.fee.trim().is_empty();
        let fee = if fee_estimated {
            let coin_fee = quantity * crate::rebuy::default_fee(self.account, self.side) / 100.0;
            if !fee_in_base {
                coin_fee * price
            } else if self.asset == "BTC" {
                (coin_fee * 1e8).floor() / 1e8
            } else {
                coin_fee
            }
        } else if self.fee.trim().is_empty() {
            if self.unknown_fee_currency {
                return Err("请核对手续费币种并填写金额，确认无手续费时可填 0");
            }
            0.0
        } else {
            amount(self.fee).ok_or("请输入有效的手续费")?
        };
        let cost_override = if self.cost.trim().is_empty() {
            None
        } else {
            let cost = amount(self.cost)
                .filter(|v| *v > 0.0)
                .ok_or("请输入有效的买入成本或净卖出收入")?;
            Some(if self.cost_per_coin {
                cost * if self.side == model::Side::Buy && fee_in_base {
                    quantity - fee
                } else {
                    quantity
                }
            } else {
                cost
            })
        };
        let entry = model::Purchase {
            side: self.side,
            account: self.account.to_owned(),
            stamp,
            quantity,
            price,
            fee,
            fee_in_base,
            fee_estimated,
            cost_override,
        };
        if entry.total() < 0.0
            || entry.total().max(entry.amount()) > 1e15
            || (entry.side == model::Side::Buy && entry.position_delta() <= 0.0)
        {
            return Err("成交金额或手续费超出可记录范围");
        }
        Ok(entry)
    }
}

pub struct Dialog {
    pub asset: String,
    pub account: String,
    pub mode: Mode,
    pub transfer_plan: Option<crate::trade_transfer::Plan>,
    pub transfer_action: Option<bool>,
    side: model::Side,
    pub history_account: Option<String>,
    original_stamp: Option<i64>,
    date: String,
    quantity: String,
    price: String,
    fee: String,
    fee_in_base: Option<bool>,
    unknown_fee_currency: bool,
    cost: String,
    cost_per_coin: bool,
    pending_image: Option<(bool, u8)>,
    image_job: Option<mpsc::Receiver<Result<Option<crate::purchase_ocr::Import>, &'static str>>>,
    image_note: String,
    imported: bool,
    image_rows: Vec<ImportRow>,
    card_import: bool,
    confirmed_spot: bool,
    pub error: String,
}

struct ImportRow {
    selected: bool,
    receipt: crate::purchase_ocr::Receipt,
    fee: String,
    fee_in_base: Option<bool>,
}

impl ImportRow {
    fn trade(&self, account: &str) -> Result<model::Purchase, String> {
        let r = &self.receipt;
        let date = r.date.as_deref().unwrap_or_default();
        TradeInput {
            asset: &r.asset,
            account,
            side: r.side,
            original_stamp: None,
            date,
            quantity: r.quantity.as_deref().unwrap_or_default(),
            price: r.price.as_deref().unwrap_or_default(),
            fee: &self.fee,
            fee_in_base: self.fee_in_base,
            unknown_fee_currency: r.other_fee_currency,
            cost: r.total.as_deref().unwrap_or_default(),
            cost_per_coin: false,
        }
        .build()
        .map_err(|error| format!("{} {date}  {error}", r.asset))
    }
}

#[derive(Default)]
struct TradeTotals {
    bought: f64,
    buy_amount: f64,
    paid: f64,
    sold: f64,
    received: f64,
    position_delta: f64,
}

impl TradeTotals {
    fn include(&mut self, trade: &model::Purchase) {
        self.position_delta += trade.position_delta();
        match trade.side {
            model::Side::Buy => {
                self.bought += trade.quantity;
                self.buy_amount += trade.amount();
                self.paid += trade.total();
            }
            model::Side::Sell => {
                self.sold += trade.quantity;
                self.received += trade.total();
            }
        }
    }

    fn lines(&self, asset: &str, unit: &str) -> (String, String, String, Option<String>) {
        let delta = self.position_delta;
        (
            format!(
                "买入 {} {asset} · 支出 {} {unit}",
                display_amount(self.bought),
                display_amount(self.paid)
            ),
            format!(
                "卖出 {} {asset} · 净收入 {} {unit}",
                display_amount(self.sold),
                display_amount(self.received)
            ),
            format!(
                "持仓净变动 {}{} {asset}",
                if delta > 0.0 { "+" } else { "" },
                display_amount(delta)
            ),
            (self.bought > 0.0).then(|| {
                format!(
                    "成交加权买价 {} {unit}",
                    chart::price(self.buy_amount / self.bought)
                )
            }),
        )
    }

    fn show(&self, ui: &mut egui::Ui, asset: &str, unit: &str) {
        let (b, s, d, w) = self.lines(asset, unit);
        ui.label(b);
        ui.label(s);
        ui.label(d);
        if let Some(w) = w {
            ui.label(w);
        }
    }
}

fn scoped_trades(row: &Value, account: Option<&str>) -> Vec<(usize, model::Purchase)> {
    let mut trades: Vec<_> = model::purchase_rows(row)
        .filter(|(_, trade)| account.is_none_or(|account| trade.account == account))
        .collect();
    trades.sort_by_key(|(index, trade)| std::cmp::Reverse((trade.stamp, *index)));
    trades
}

pub fn holding_line_pos(asset: &str, position: &model::Position) -> String {
    let quantity = position
        .quantity
        .map_or_else(|| "—".into(), display_amount);
    let average = position.average.map_or_else(|| "—".into(), chart::price);
    format!(
        "当前持有 {quantity} {asset}  ·  持仓均价 {average} {}",
        currency(asset)
    )
}

pub fn holding_trades(ui: &mut egui::Ui, asset: &str, row: &Value, account: Option<&str>) {
    let trades = scoped_trades(row, account);
    if trades.is_empty() {
        ui.label(RichText::new("当前范围暂无录入的现货成交。").color(DIM));
        return;
    }
    let mut totals = TradeTotals::default();
    for (_, trade) in &trades {
        totals.include(trade);
    }
    let unit = currency(asset);
    let (bought_line, sold_line, delta_line, weighted_line) = totals.lines(asset, unit);
    ui.add_space(SECTION_GAP / 2.0);
    egui::Frame::new()
        .fill(crate::WELL)
        .stroke(egui::Stroke::new(1.0_f32, crate::BORDER_SUBTLE))
        .corner_radius(10)
        .inner_margin(10)
        .show(ui, |ui| {
            ui.columns(2, |columns| {
                columns[0].label(RichText::new(bought_line).color(INK));
                columns[1].label(RichText::new(sold_line).color(INK));
                columns[0].label(RichText::new(delta_line).color(DIM));
                if let Some(w) = weighted_line {
                    columns[1].label(RichText::new(w).color(DIM));
                }
            });
        });
    ui.add_space(SECTION_GAP / 2.0);
    let caption = if trades.len() > 8 {
        format!("最近 8 笔 · 共 {} 笔 · 北京时间", trades.len())
    } else {
        format!("{} 笔 · 北京时间", trades.len())
    };
    ui.label(RichText::new(caption).color(DIM));
    ui.add_space(SECTION_GAP / 2.0);
    egui::ScrollArea::horizontal()
        .id_salt("holding trade list")
        .show(ui, |ui| {
            egui::Grid::new("holding trade rows")
                .striped(true)
                .spacing([SECTION_GAP, 6.0])
                .show(ui, |ui| {
                    let cells = |ui: &mut egui::Ui, row: [String; 6], header: bool| {
                        for (col, (value, width)) in row
                            .into_iter()
                            .zip([136.0, 66.0, 48.0, 90.0, 94.0, 130.0])
                            .enumerate()
                        {
                            ui.add_sized(
                                [width, ROW_HEIGHT - 6.0],
                                egui::Label::new(
                                    RichText::new(value).color(if header { DIM } else { INK }),
                                )
                                .extend()
                                .halign(if col < 3 {
                                    egui::Align::LEFT
                                } else {
                                    egui::Align::RIGHT
                                }),
                            );
                        }
                        ui.end_row();
                    };
                    cells(
                        ui,
                        [
                            "成交时间",
                            "账户",
                            "方向",
                            "持仓变动",
                            "成交单价",
                            "买入成本 / 净收入",
                        ]
                        .map(str::to_owned),
                        true,
                    );
                    for (_, trade) in trades.iter().take(8) {
                        let sign = if trade.side == model::Side::Buy {
                            "+"
                        } else {
                            "−"
                        };
                        cells(
                            ui,
                            [
                                beijing(trade.stamp, "%Y-%m-%d %H:%M:%S"),
                                ledger_account(&trade.account).to_owned(),
                                trade.side.label().to_owned(),
                                format!("{sign}{}", display_amount(trade.position_delta().abs())),
                                display_amount(trade.price),
                                format!("{} {unit}", display_amount(trade.total())),
                            ],
                            false,
                        );
                    }
                });
        });
}

impl Dialog {
    pub fn set_history_notice(&mut self, message:String) { self.image_note=message; }

    pub fn history(asset: String, account: String, notice: String) -> Self {
        let mut dialog = Self::new(asset, account, Mode::History);
        dialog.image_note = notice;
        dialog
    }

    pub fn new(asset: String, account: String, mode: Mode) -> Self {
        Self {
            asset,
            account,
            mode,
            transfer_plan: None,
            transfer_action: None,
            side: model::Side::Buy,
            history_account: None,
            original_stamp: None,
            date: beijing(Utc::now().timestamp_millis(), "%Y-%m-%d %H:%M"),
            quantity: String::new(),
            price: String::new(),
            fee: String::new(),
            fee_in_base: None,
            unknown_fee_currency: false,
            cost: String::new(),
            cost_per_coin: false,
            pending_image: None,
            image_job: None,
            image_note: String::new(),
            imported: false,
            image_rows: Vec::new(),
            card_import: false,
            confirmed_spot: false,
            error: String::new(),
        }
    }

    pub fn image_busy(&self) -> bool {
        self.image_job.is_some() || self.pending_image.is_some()
    }

    pub fn from_record(
        asset: String,
        history_account: String,
        mode: Mode,
        trade: model::Purchase,
    ) -> Self {
        let mut dialog = Self::new(asset, trade.account, mode);
        dialog.history_account = Some(history_account);
        dialog.original_stamp = Some(trade.stamp);
        dialog.side = trade.side;
        dialog.date = beijing(trade.stamp, "%Y-%m-%d %H:%M:%S");
        dialog.quantity = trade.quantity.to_string();
        dialog.price = trade.price.to_string();
        if !trade.fee_estimated {
            dialog.fee = trade.fee.to_string();
        }
        dialog.fee_in_base = Some(trade.fee_in_base);
        dialog.cost = trade
            .cost_override
            .map(|cost| cost.to_string())
            .unwrap_or_default();
        dialog
    }

    fn as_input(&self) -> TradeInput<'_> {
        TradeInput {
            asset: &self.asset,
            account: &self.account,
            side: self.side,
            original_stamp: self.original_stamp,
            date: &self.date,
            quantity: &self.quantity,
            price: &self.price,
            fee: &self.fee,
            fee_in_base: self.fee_in_base,
            unknown_fee_currency: self.unknown_fee_currency,
            cost: &self.cost,
            cost_per_coin: self.cost_per_coin,
        }
    }

    pub fn entry(&self) -> Result<model::Purchase, &'static str> {
        self.as_input().build()
    }

    fn estimates_fee(&self) -> bool {
        self.as_input().estimates_fee()
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        config: &Value,
        cache: &model::PortfolioCache,
        requested: &mut Option<Mode>,
    ) -> bool {
        self.poll_image();
        if self.mode == Mode::History {
            ui.horizontal_wrapped(|ui| {
                if ui.add(action("导出全部成交")).clicked() { self.transfer_action = Some(true); }
                if ui.add(action("导入成交文件")).clicked() { self.transfer_action = Some(false); }
            });

        }

        if let Mode::Delete(index) = self.mode {
            let Some(trade) = model::purchase_at(&config[&self.asset], index) else {
                ui.label("这笔成交记录不存在。");
                return false;
            };
            let unit = currency(&self.asset);
            ui.label(format!(
                "{}  ·  {}  ·  {}",
                self.asset,
                ledger_account(&trade.account),
                trade.side.label()
            ));
            ui.label(format!(
                "{} · 北京时间",
                beijing(trade.stamp, "%Y-%m-%d %H:%M")
            ));
            ui.label(format!(
                "数量 {}  ·  成交单价 {} {unit}",
                trade.quantity, trade.price
            ));
            ui.label(format!(
                "{} {} {unit}",
                cash_label(trade.side),
                display_amount(trade.total())
            ));
            ui.label(RichText::new("删除后将按剩余记录重算持仓。").color(DIM));
            if !self.error.is_empty() {
                ui.colored_label(ALERT, &self.error);
            }
            return true;
        }
        if self.mode == Mode::Add {
            self.image_controls(ui);
            ui.add_space(SECTION_GAP / 2.0);
            if !self.image_rows.is_empty() {
                self.show_import(ui);
                return !self.image_busy()
                    && (!self.card_import || self.confirmed_spot)
                    && self.image_rows.iter().any(|row| row.selected);
            }
        }
        let mut assets = cache.assets.clone();
        if self.imported && model::valid_asset(&self.asset) && !assets.contains(&self.asset) {
            assets.push(self.asset.clone());
        }
        if assets.is_empty() {
            if !self.error.is_empty() { ui.colored_label(ALERT, &self.error); }
            ui.label("可在持仓设置添加币种，或识别现货成交截图。");
            return false;
        }
        egui::Grid::new("purchase filters")
            .spacing([16.0, 8.0])
            .show(ui, |ui| {
                ui.label("币种");
                ui.label("账户");
                ui.end_row();
                if matches!(self.mode, Mode::Edit(_)) {
                    ui.label(format!("{}/{}", self.asset, currency(&self.asset)));
                } else {
                    egui::ComboBox::from_id_salt("purchase asset")
                        .width(FIELD_WIDTH)
                        .selected_text(&self.asset)
                        .show_ui(ui, |ui| {
                            for asset in assets {
                                let label = format!("{asset}/{}", currency(&asset));
                                ui.selectable_value(&mut self.asset, asset, label);
                            }
                        });
                }
                account_picker(ui, &mut self.account, self.mode == Mode::History);
                ui.end_row();
            });
        let row = &config[&self.asset];
        let position = if self.account == "*" {
            cache.record(&self.asset, "")
        } else {
            cache.record(&self.asset, &self.account)
        };
        let qty = position
            .quantity
            .map_or_else(|| "—".into(), display_amount);
        let avg = position.average.map_or_else(|| "—".into(), chart::price);
        let cost = position.cost.map_or_else(|| "—".into(), chart::price);
        let unit = currency(&self.asset);
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!(
                "持有 {qty} {}  ·  均价 {avg} {unit}  ·  成本 {cost} {unit}",
                self.asset
            ))
            .color(DIM),
        );
        ui.add_space(SECTION_GAP);
        if self.mode == Mode::History {
            if !self.image_note.is_empty() {
                ui.label(RichText::new(&self.image_note).color(DIM));
            }
            *requested = self.show_entries(ui, row, &position, unit);
        } else {
            self.show_form(ui, unit);
        }
        if !self.error.is_empty() {
            ui.colored_label(ALERT, &self.error);
        }
        !self.image_busy()
    }

    fn show_form(&mut self, ui: &mut egui::Ui, unit: &str) {
        ui.horizontal(|ui| {
            ui.label("成交方向");
            let previous = self.side;
            ui.selectable_value(&mut self.side, model::Side::Buy, "买入");
            ui.selectable_value(&mut self.side, model::Side::Sell, "卖出");
            if self.side != previous {
                self.cost.clear();
                self.cost_per_coin = false;
                self.fee.clear();
                self.fee_in_base = None;
                self.unknown_fee_currency = false;
            }
        });
        ui.add_space(SECTION_GAP / 2.0);
        let base_fee = self.fee_in_base.unwrap_or(self.estimates_fee());
        let fee_unit = if base_fee { self.asset.as_str() } else { unit };
        let fee_hint = if self.estimates_fee() {
            "留空按 0.08% 估算"
        } else {
            "实际支付的手续费"
        };
        egui::Grid::new("purchase fields")
            .spacing([16.0, 12.0])
            .show(ui, |ui| {
                input(ui, "成交时间 · 北京时间", &mut self.date, "YYYY-MM-DD HH:MM");
                input(
                    ui,
                    &format!("成交数量 · {}", self.asset),
                    &mut self.quantity,
                    "实际成交的币种数量",
                );
                ui.end_row();
                input(
                    ui,
                    &format!("成交单价 · {unit}/{}", self.asset),
                    &mut self.price,
                    "每枚币的实际成交价格",
                );
                input(ui, &format!("手续费 · {fee_unit}"), &mut self.fee, fee_hint);
                ui.end_row();
                input(
                    ui,
                    &format!("{} · {unit}（选填）", cash_label(self.side)),
                    &mut self.cost,
                    "扣除或包含手续费后的金额",
                );
                if self.side == model::Side::Buy {
                    ui.vertical(|ui| {
                        ui.label("成本填写方式");
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut self.cost_per_coin, false, "整笔总成本");
                            ui.selectable_value(&mut self.cost_per_coin, true, "每枚成本价");
                        });
                    });
                }
                ui.end_row();
            });
        ui.horizontal(|ui| {
            ui.label("手续费币种");
            fee_currency_picker(
                ui,
                "manual fee currency",
                &self.asset,
                base_fee,
                &mut self.fee_in_base,
            );
        });
        ui.add_space(SECTION_GAP / 2.0);
        if let Ok(trade) = self.entry() {
            ui.label(format!(
                "成交金额 {} {unit}  ·  {} {} {unit}",
                display_amount(trade.amount()),
                cash_label(trade.side),
                display_amount(trade.total())
            ));
            if trade.fee > 0.0 {
                ui.label(format!(
                    "{} {} {fee_unit} · 持仓变动 {} {}",
                    if trade.fee_estimated {
                        "预计手续费"
                    } else {
                        "实际手续费"
                    },
                    display_amount(trade.fee),
                    display_amount(trade.position_delta()),
                    self.asset
                ));
            }
        }
        ui.label(
            RichText::new(if base_fee {
                "手续费从持币数量扣除，计价币成交金额不另加这笔手续费。"
            } else if self.side == model::Side::Buy {
                "留空时，买入成本按数量 × 成交单价 + 手续费计算。"
            } else {
                "留空时，净卖出收入按数量 × 成交单价 − 手续费计算。"
            })
            .color(DIM),
        );
    }

    fn image_controls(&mut self, ui: &mut egui::Ui) {
        if let Some((from_screen, delay)) = self.pending_image {
            if delay > 0 {
                self.pending_image = Some((from_screen, delay - 1));
                ui.ctx().request_repaint();
            } else {
                self.pending_image = None;
                let task = crate::purchase_ocr::prepare_capture(from_screen);
                let (send, receive) = mpsc::channel();
                let ctx = ui.ctx().clone();
                self.image_job = Some(receive);
                std::thread::spawn(move || {
                    let _ = send.send(crate::purchase_ocr::run_capture(task));
                    ctx.request_repaint();
                });
            }
        }
        ui.horizontal_wrapped(|ui| {
            let ready = !self.image_busy();
            let from_file = ui.add_enabled(ready, action("导入图片")).clicked();
            let from_screen = ui.add_enabled(ready, action("截图识别")).clicked();
            if from_file || from_screen {
                self.error.clear();
                self.image_note.clear();
                // Wait 2 frames so main.rs can lower AlwaysOnTop before opening the OS file picker / screenshot tool.
                self.pending_image = Some((from_screen, 2));
                ui.ctx().request_repaint();
            }
            if self.image_busy() {
                ui.spinner();
                ui.label("等待图片或正在识别…");
            } else {
                ui.label(RichText::new("可识别现货成交详情或成交列表。").color(DIM));
            }
        });
        if !self.image_note.is_empty() {
            ui.label(RichText::new(&self.image_note).color(DIM));
        }
    }

    fn poll_image(&mut self) {
        let Some(job) = &self.image_job else { return };
        let result = match job.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("图片识别中断，请重试。"),
        };
        self.image_job = None;
        let mut import = match result {
            Ok(Some(import)) => import,
            Ok(None) => return,
            Err(error) => {
                self.error = error.into();
                return;
            }
        };
        self.error.clear();
        self.image_rows.clear();
        self.card_import = import.card_layout;
        self.confirmed_spot = false;
        if import.is_list {
            self.image_note = format!(
                "识别到 {} 笔成交，跳过 {} 笔。各项均可在下表直接修改补全后保存。",
                import.receipts.len(),
                import.skipped
            );
            if let Some(account) = import.receipts.first().and_then(|r| r.account) {
                self.account = account.into();
            }
            self.image_rows = import
                .receipts
                .into_iter()
                .map(|receipt| ImportRow {
                    selected: true,
                    fee: receipt.fee.clone().unwrap_or_default(),
                    fee_in_base: receipt.fee.as_ref().map(|_| receipt.fee_in_base),
                    receipt,
                })
                .collect();
            return;
        }
        let Some(receipt) = import.receipts.pop() else {
            return;
        };
        self.imported = true;
        self.side = receipt.side;
        self.asset = receipt.asset;
        if let Some(account) = receipt.account {
            self.account = account.into();
        }
        self.date = receipt.date.unwrap_or_default();
        self.quantity = receipt.quantity.unwrap_or_default();
        self.price = receipt.price.unwrap_or_default();
        self.fee = receipt.fee.unwrap_or_default();
        self.fee_in_base = (!self.fee.is_empty()).then_some(receipt.fee_in_base);
        self.unknown_fee_currency = receipt.other_fee_currency;
        self.cost = receipt.total.unwrap_or_default();
        self.original_stamp = None;
        self.cost_per_coin = false;
        let mut missing = Vec::new();
        if self.date.is_empty() {
            missing.push("成交时间");
        }
        if self.quantity.is_empty() {
            missing.push("成交数量");
        }
        if self.price.is_empty() {
            missing.push("成交单价");
        }
        self.image_note = if missing.is_empty() {
            "已填写识别项，请核对后保存。".into()
        } else {
            format!("已填写部分识别项，未识别到：{}，请手动补全。", missing.join("、"))
        };
        if receipt.account.is_none() {
            self.image_note.push_str(" 请核对账户。");
        }
        if receipt.assumed_beijing {
            self.image_note
                .push_str(" 截图未标时区，时间暂按北京时间。");
        }
        if receipt.other_fee_currency {
            self.image_note
                .push_str(" 手续费币种不明或与计价币不同，请手动核对。");
        }
    }

    fn show_import(&mut self, ui: &mut egui::Ui) {
        let previous_account = self.account.clone();
        ui.horizontal(|ui| {
            ui.label("入账账户");
            account_picker(ui, &mut self.account, false);
        });
        if self.account != previous_account {
            self.confirmed_spot = false;
        }
        if self.card_import {
            ui.checkbox(
                &mut self.confirmed_spot,
                "我已核对，所选记录属于此账户的现货成交",
            );
            ui.label(
                RichText::new("截图仅显示月日时，年份按最近日期推算。各项均可在下表直接编辑核对。")
                    .color(DIM),
            );
        }
        ui.add_space(SECTION_GAP / 2.0);
        if self.image_rows.iter().any(|r| r.receipt.assumed_beijing) {
            ui.label(RichText::new("请核对成交时间。截图未标时区时采用北京时间。").color(DIM));
        }
        ui.label(
            RichText::new(if self.account == "OKX" {
                "OKX 买入手续费留空按 0.08% 估算。可填写实扣金额及币种。"
            } else {
                "请核对手续费金额和币种。"
            })
            .color(DIM),
        );
        let show_total = self.image_rows.iter().any(|r| r.receipt.total.is_some());
        if show_total {
            ui.label(RichText::new("截图中的实付或到账金额会直接用于统计。").color(DIM));
        }
        egui::ScrollArea::both().max_height(315.0).show(ui, |ui| {
            egui::Grid::new("spot import rows")
                .striped(true)
                .spacing([10.0, 8.0])
                .show(ui, |ui| {
                    for heading in [
                        "导入",
                        "成交时间",
                        "币种",
                        "方向",
                        "成交数量",
                        "成交单价",
                        "手续费",
                    ] {
                        ui.strong(heading);
                    }
                    if show_total {
                        ui.strong("实付 / 到账");
                    }
                    ui.end_row();
                    for (index, row) in self.image_rows.iter_mut().enumerate() {
                        let r = &mut row.receipt;
                        ui.push_id((index, "sel"), |ui| ui.checkbox(&mut row.selected, ""));
                        ui.push_id((index, "date"), |ui| {
                            ui.add_sized(
                                [148.0, ROW_HEIGHT - 8.0],
                                egui::TextEdit::singleline(r.date.get_or_insert_with(String::new))
                                    .hint_text("YYYY-MM-DD HH:MM"),
                            );
                        });
                        ui.label(format!("{}/{}", r.asset, currency(&r.asset)));
                        ui.push_id((index, "side"), |ui| {
                            let color = if r.side == model::Side::Buy {
                                crate::GAIN
                            } else {
                                crate::LOSS
                            };
                            if ui
                                .add_sized(
                                    [46.0, ROW_HEIGHT - 8.0],
                                    egui::Button::new(RichText::new(r.side.label()).color(color)),
                                )
                                .on_hover_text("点击切换买入 / 卖出")
                                .clicked()
                            {
                                r.side = match r.side {
                                    model::Side::Buy => model::Side::Sell,
                                    model::Side::Sell => model::Side::Buy,
                                };
                            }
                        });
                        ui.push_id((index, "qty"), |ui| {
                            ui.add_sized(
                                [92.0, ROW_HEIGHT - 8.0],
                                egui::TextEdit::singleline(
                                    r.quantity.get_or_insert_with(String::new),
                                )
                                .hint_text("必填"),
                            );
                        });
                        ui.push_id((index, "price"), |ui| {
                            ui.add_sized(
                                [96.0, ROW_HEIGHT - 8.0],
                                egui::TextEdit::singleline(
                                    r.price.get_or_insert_with(String::new),
                                )
                                .hint_text("必填"),
                            );
                        });
                        let auto_base = self.account == "OKX"
                            && r.side == model::Side::Buy
                            && !r.other_fee_currency;
                        ui.push_id((index, "fee"), |ui| {
                            ui.horizontal(|ui| {
                                ui.add_sized(
                                    [84.0, ROW_HEIGHT - 8.0],
                                    egui::TextEdit::singleline(&mut row.fee).hint_text(
                                        if r.other_fee_currency {
                                            "核对"
                                        } else if auto_base {
                                            "0.08%"
                                        } else {
                                            "选填"
                                        },
                                    ),
                                );
                                fee_currency_picker(
                                    ui,
                                    "image fee currency",
                                    &r.asset,
                                    row.fee_in_base.unwrap_or(auto_base),
                                    &mut row.fee_in_base,
                                );
                            })
                        });
                        if show_total {
                            ui.push_id((index, "total"), |ui| {
                                ui.add_sized(
                                    [92.0, ROW_HEIGHT - 8.0],
                                    egui::TextEdit::singleline(
                                        r.total.get_or_insert_with(String::new),
                                    )
                                    .hint_text("选填"),
                                );
                            });
                        }
                        ui.end_row();
                    }
                });
        });
        let mut totals: BTreeMap<&str, TradeTotals> = BTreeMap::new();
        let mut first_error: Option<String> = None;
        for row in self.image_rows.iter().filter(|row| row.selected) {
            match row.trade(&self.account) {
                Ok(trade) => totals
                    .entry(&row.receipt.asset)
                    .or_default()
                    .include(&trade),
                Err(err) => {
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
            }
        }
        if let Some(err) = first_error {
            ui.colored_label(ALERT, format!("核对提示：{err}"));
        } else if !totals.is_empty() {
            ui.add_space(SECTION_GAP / 2.0);
            let height = totals.len() as f32 * (ROW_HEIGHT + 10.0);
            egui::ScrollArea::vertical()
                .id_salt("spot import totals")
                .max_height(height.min(96.0))
                .show(ui, |ui| {
                    for (asset, total) in totals {
                        ui.horizontal_wrapped(|ui| total.show(ui, asset, currency(asset)));
                    }
                });
        }
        if !self.error.is_empty() {
            ui.colored_label(ALERT, &self.error);
        }
    }

    pub fn apply_add(&self, config: &mut Value) -> Result<(String, String), String> {
        if self.image_rows.is_empty() {
            let entry = self.entry()?;
            if self.imported && model::has_trade(&config[&self.asset], &entry) {
                return Err("这笔截图成交已经录入。".into());
            }
            model::ensure_trade_asset(config, &self.asset, entry.side)?;
            model::add_purchase(config, &self.asset, entry)?;
            return Ok((self.asset.clone(), String::new()));
        }
        if self.card_import && !self.confirmed_spot {
            return Err("请核对现货成交和入账账户。".into());
        }
        let mut entries = Vec::new();
        for row in self.image_rows.iter().filter(|row| row.selected) {
            entries.push((row.receipt.asset.as_str(), row.trade(&self.account)?));
        }
        entries.sort_by_key(|(_, entry)| (entry.stamp, entry.side == model::Side::Sell));
        let mut first = None;
        let mut count = 0;
        let mut duplicates = 0;
        let mut next = config.clone();
        let mut seen = HashMap::new();
        for (asset, entry) in &entries {
            let key = entry.fill_key();
            let remaining = seen.entry((*asset, key)).or_insert_with(|| {
                model::purchases(&config[*asset])
                    .filter(|saved| saved.fill_key() == key)
                    .count()
            });
            if *remaining > 0 {
                *remaining -= 1;
                duplicates += 1;
                continue;
            }
            let result = model::ensure_trade_asset(&mut next, asset, entry.side)
                .and_then(|()| model::add_purchase(&mut next, asset, entry.clone()));
            result.map_err(|error| format!("{asset}  {error}"))?;
            first.get_or_insert(*asset);
            count += 1;
        }
        let asset = first.ok_or_else(|| {
            if duplicates > 0 {
                "选中的成交已经录入。"
            } else {
                "请勾选要保存的现货成交。"
            }
            .to_owned()
        })?;
        *config = next;
        Ok((
            asset.to_owned(),
            format!("已录入 {count} 笔现货成交，跳过 {duplicates} 笔重复。"),
        ))
    }

    fn show_entries(
        &self,
        ui: &mut egui::Ui,
        row: &Value,
        position: &model::Position,
        unit: &str,
    ) -> Option<Mode> {
        let mut requested = None;
        let trades = scoped_trades(row, (self.account != "*").then_some(self.account.as_str()));
        let mut totals = TradeTotals::default();
        for (_, trade) in &trades {
            totals.include(trade);
        }
        ui.label(
            RichText::new(format!(
                "{} 笔现货成交 · 北京时间 · 金额单位 {unit}",
                trades.len()
            ))
            .color(DIM),
        );
        if !trades.is_empty() {
            ui.horizontal_wrapped(|ui| totals.show(ui, &self.asset, unit));
            if totals.sold > 0.0 {
                if let Some(profit) = position.realized {
                    let suffix = if position.realized_incomplete {
                        "（部分账户原始持仓成本缺失）"
                    } else {
                        ""
                    };
                    ui.colored_label(
                        crate::money_color(profit),
                        format!("已实现盈亏 {} {unit}{suffix}", display_amount(profit)),
                    );
                } else {
                    ui.label(RichText::new("原始持仓成本缺失，已实现盈亏待核算。").color(DIM));
                }
            }
            ui.add_space(SECTION_GAP / 2.0);
            egui::ScrollArea::both().max_height(340.0).show(ui, |ui| {
                egui::Grid::new("purchase entries")
                    .striped(true)
                    .spacing([12.0, 9.0])
                    .show(ui, |ui| {
                        for heading in [
                            "成交时间",
                            "账户",
                            "方向",
                            "数量",
                            "成交单价",
                            "成交金额",
                            "手续费",
                            "买入成本 / 净收入",
                            "操作",
                        ] {
                            ui.strong(heading);
                        }
                        ui.end_row();
                        for (index, trade) in trades {
                            ui.label(beijing(trade.stamp, "%Y-%m-%d %H:%M:%S"));
                            ui.label(ledger_account(&trade.account));
                            ui.colored_label(
                                if trade.side == model::Side::Buy {
                                    crate::GAIN
                                } else {
                                    crate::LOSS
                                },
                                trade.side.label(),
                            );
                            for value in [trade.quantity, trade.price] {
                                ui.label(value.to_string());
                            }
                            ui.label(display_amount(trade.amount()));
                            ui.label(format!(
                                "{}{} {}",
                                if trade.fee_estimated { "约 " } else { "" },
                                display_amount(trade.fee),
                                if trade.fee_in_base {
                                    self.asset.as_str()
                                } else {
                                    unit
                                }
                            ));
                            ui.label(display_amount(trade.total())).on_hover_text(
                                if trade.cost_override.is_some() {
                                    "按记录金额"
                                } else if trade.fee_in_base {
                                    "手续费从持币数量扣除"
                                } else if trade.side == model::Side::Buy {
                                    "成交金额 + 手续费"
                                } else {
                                    "成交金额 − 手续费"
                                },
                            );
                            ui.push_id(index, |ui| {
                                ui.horizontal(|ui| {
                                    if ui.add(action("修改").small()).clicked() {
                                        requested = Some(Mode::Edit(index));
                                    }
                                    if ui.add(action("删除").small()).clicked() {
                                        requested = Some(Mode::Delete(index));
                                    }
                                });
                            });
                            ui.end_row();
                        }
                    });
            });
        }
        ui.label(RichText::new("当前持仓由原始持仓与本表成交合并计算。").color(DIM));
        requested
    }
}

fn fee_currency_picker(
    ui: &mut egui::Ui,
    id: &str,
    asset: &str,
    base: bool,
    selected: &mut Option<bool>,
) {
    let quote = currency(asset);
    egui::ComboBox::from_id_salt(id)
        .width(58.0)
        .selected_text(if base { asset } else { quote })
        .show_ui(ui, |ui| {
            ui.selectable_value(selected, Some(true), asset);
            ui.selectable_value(selected, Some(false), quote);
        });
}

fn account_picker(ui: &mut egui::Ui, account: &mut String, allow_all: bool) {
    egui::ComboBox::from_id_salt("purchase account")
        .width(FIELD_WIDTH)
        .selected_text(ledger_account(account))
        .show_ui(ui, |ui| {
            if allow_all {
                ui.selectable_value(account, "*".into(), "全部账户");
            }
            ui.selectable_value(account, String::new(), "未分账户");
            for name in model::ACCOUNTS {
                ui.selectable_value(account, name.into(), account_label(name));
            }
        });
}

fn cash_label(side: model::Side) -> &'static str {
    match side {
        model::Side::Buy => "买入成本",
        model::Side::Sell => "净卖出收入",
    }
}

fn input(ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str) {
    ui.vertical(|ui| {
        ui.label(label);
        ui.add_sized(
            [FIELD_WIDTH, ROW_HEIGHT],
            egui::TextEdit::singleline(value).hint_text(hint),
        );
    });
}

fn ledger_account(account: &str) -> &str {
    if account.is_empty() {
        "未分账户"
    } else if account == "*" {
        "全部账户"
    } else {
        account_label(account)
    }
}

fn amount(value: &str) -> Option<f64> {
    value
        .trim()
        .replace(',', "")
        .parse::<f64>()
        .ok()
        .filter(|v| (0.0..=1e15).contains(v))
}

fn display_amount(value: f64) -> String {
    if value != 0.0 && value.abs() < 0.00000001 {
        return value.to_string();
    }
    format!("{value:.8}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holdings_details_follow_the_same_account_records_as_current_inventory() {
        let mut config = serde_json::json!({
            "BTC": {
                "accounts": {"OKX": {"quantity": 1, "average": 50}},
                "purchases": [
                    {"account": "OKX", "side": "buy", "quantity": 1, "price": 60, "fee": 0, "stamp": 1},
                    {"account": "OKX", "side": "sell", "quantity": 0.5, "price": 70, "fee": 1, "stamp": 2},
                    {"account": "Gate", "side": "buy", "quantity": 2, "price": 80, "fee": 0, "stamp": 3}
                ]
            }
        });
        let records = scoped_trades(&config["BTC"], Some("OKX"));
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].1.side, model::Side::Sell);
        let mut totals = TradeTotals::default();
        for (_, record) in &records {
            totals.include(record);
        }
        let position = model::tracked_position(&config["BTC"], "OKX");
        assert_eq!(
            model::base_quantity(&position),
            Some(1.0 + totals.bought - totals.sold)
        );
        assert_eq!(model::number(&position, "average"), Some(55.0));
        assert_eq!((totals.paid, totals.received), (60.0, 34.0));
        assert_eq!(scoped_trades(&config["BTC"], None).len(), 3);
        model::remove_purchase(&mut config, "BTC", records[0].0).unwrap();
        assert_eq!(scoped_trades(&config["BTC"], Some("OKX")).len(), 1);
        assert_eq!(
            model::base_quantity(&model::tracked_position(&config["BTC"], "OKX")),
            Some(2.0)
        );
    }

    #[test]
    fn edits_prefill_original_values_without_rounding() {
        let trade = model::Purchase {
            side: model::Side::Buy,
            account: "Gate".into(),
            stamp: 1_700_000_001_000,
            quantity: 0.123456789,
            price: 58000.123456,
            fee: 0.25,
            fee_in_base: false,
            fee_estimated: false,
            cost_override: Some(7200.12),
        };
        let mut draft = Dialog::from_record("BTC".into(), "*".into(), Mode::Edit(2), trade.clone());
        assert_eq!(draft.history_account.as_deref(), Some("*"));
        let parsed = draft.entry().unwrap();
        assert_eq!(parsed.stamp, trade.stamp);
        assert_eq!(parsed.quantity, trade.quantity);
        assert_eq!(parsed.price, trade.price);
        assert_eq!(parsed.cost_override, trade.cost_override);
        draft.date = "2026-12-03 05:14".into();
        draft.cost.clear();
        assert_ne!(draft.entry().unwrap().stamp, trade.stamp);
        assert_eq!(draft.entry().unwrap().cost_override, None);
    }

    #[test]
    fn accepts_total_or_per_coin_cost_without_adding_fee_twice() {
        let mut dialog = Dialog::new("BTC".into(), "Gate".into(), Mode::Add);
        dialog.quantity = "2".into();
        dialog.price = "60,000".into();
        dialog.fee = "100".into();
        assert_eq!(dialog.entry().unwrap().total(), 120100.0);
        dialog.cost = "120,300".into();
        assert_eq!(dialog.entry().unwrap().total(), 120300.0);
        dialog.cost_per_coin = true;
        dialog.cost = "60,200".into();
        let entry = dialog.entry().unwrap();
        assert_eq!(entry.amount(), 120000.0);
        assert_eq!(entry.total(), 120400.0);
    }

    #[test]
    fn okx_buy_fee_reduces_received_btc_without_double_charging_cash() {
        let mut draft = Dialog::new("BTC".into(), "OKX".into(), Mode::Add);
        draft.quantity = "0.01785714".into();
        draft.price = "56000".into();
        let estimated = draft.entry().unwrap();
        assert_eq!(estimated.fee, 0.00001428);
        assert!(estimated.fee_in_base && estimated.fee_estimated);
        assert_eq!(estimated.amount(), estimated.total());
        assert!((estimated.position_delta() - 0.01784286).abs() < 1e-12);
        draft.fee = "0.00001427".into();
        let actual = draft.entry().unwrap();
        assert_eq!(actual.fee, 0.00001427);
        assert!(!actual.fee_estimated);
        let mut config = serde_json::json!({"BTC":{}});
        model::add_purchase(&mut config, "BTC", actual.clone()).unwrap();
        let position = model::tracked_position(&config["BTC"], "OKX");
        assert_eq!(
            model::base_quantity(&position),
            Some(actual.position_delta())
        );
        assert_eq!(model::number(&position, "cost"), Some(actual.amount()));
        draft.fee_in_base = Some(false);
        draft.fee = "0.80".into();
        let quote = draft.entry().unwrap();
        assert_eq!(quote.position_delta(), quote.quantity);
        assert_eq!(quote.total(), quote.amount() + 0.80);
    }

    #[test]
    fn importing_mixed_rows_updates_account_once_and_rejects_partial_batches() {
        let mut draft = Dialog::new("BTC".into(), "OKX".into(), Mode::Add);
        let row = |asset: &str, side, date, quantity: &str| ImportRow {
            selected: true,
            fee_in_base: None,
            receipt: crate::purchase_ocr::Receipt {
                asset: asset.into(),
                side,
                account: Some("OKX"),
                quantity: Some(quantity.into()),
                price: Some("60000".into()),
                fee: None,
                fee_in_base: false,
                total: None,
                date: Some(format!("2026-12-03 09:30:{date}")),
                assumed_beijing: false,
                other_fee_currency: false,
            },
            fee: String::new(),
        };
        draft.image_rows = vec![
            row("BTC", model::Side::Sell, "02", "0.3"),
            row("BTC", model::Side::Buy, "01", "1"),
            row("ETH", model::Side::Sell, "03", "2"),
        ];
        let mut config = serde_json::json!({});
        assert!(draft.apply_add(&mut config).is_err());
        assert_eq!(config, serde_json::json!({}));
        draft.image_rows[2].selected = false;
        assert!(draft.apply_add(&mut config).is_ok());
        assert!((model::quantity(&config["BTC"]).unwrap() - 0.6992).abs() < 1e-12);
        let before = config.clone();
        assert!(draft.apply_add(&mut config).is_err());
        assert_eq!(config, before);
    }
}
