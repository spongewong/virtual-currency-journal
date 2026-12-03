use crate::{account_label, beijing, chart, currency, model, ALERT, DIM};
use chrono::{NaiveDateTime, Utc};
use eframe::egui::{self, RichText};
use serde_json::Value;

pub struct Dialog {
    pub asset: String,
    pub account: String,
    pub details: bool,
    date: String,
    quantity: String,
    price: String,
    fee: String,
    pub error: String,
}

impl Dialog {
    pub fn new(asset: String, account: String, details: bool) -> Self {
        Self {
            asset,
            account,
            details,
            date: beijing(Utc::now().timestamp_millis(), "%Y-%m-%d %H:%M"),
            quantity: String::new(),
            price: String::new(),
            fee: String::new(),
            error: String::new(),
        }
    }

    pub fn entry(&self) -> Result<model::Purchase, &'static str> {
        let date = NaiveDateTime::parse_from_str(self.date.trim(), "%Y-%m-%d %H:%M")
            .map_err(|_| "日期格式为 YYYY-MM-DD HH:MM（北京时间）")?;
        let stamp = date.and_utc().timestamp_millis() - 28_800_000;
        let quantity = amount(&self.quantity)
            .filter(|v| *v > 0.0)
            .ok_or("请输入有效的买入数量")?;
        let price = amount(&self.price)
            .filter(|v| *v > 0.0)
            .ok_or("请输入有效的成交单价")?;
        let fee = if self.fee.trim().is_empty() {
            0.0
        } else {
            amount(&self.fee).ok_or("请输入有效的手续费")?
        };
        let entry = model::Purchase {
            account: self.account.clone(),
            stamp,
            quantity,
            price,
            fee,
        };
        if entry.total() > 1e15 {
            return Err("买入总支出超出可记录范围");
        }
        Ok(entry)
    }

    pub fn show(&mut self, ui: &mut egui::Ui, config: &Value) -> bool {
        let assets = model::assets(config);
        if assets.is_empty() {
            ui.label("请先在持仓设置添加币种。");
            return false;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label("币种");
            egui::ComboBox::from_id_salt("purchase asset")
                .width(100.0)
                .selected_text(&self.asset)
                .show_ui(ui, |ui| {
                    for asset in assets {
                        ui.selectable_value(
                            &mut self.asset,
                            asset.clone(),
                            format!("{asset}/{}", currency(&asset)),
                        );
                    }
                });
            ui.label("账户");
            egui::ComboBox::from_id_salt("purchase account")
                .width(105.0)
                .selected_text(ledger_account(&self.account))
                .show_ui(ui, |ui| {
                    if self.details {
                        ui.selectable_value(&mut self.account, "*".into(), "全部账户");
                    }
                    ui.selectable_value(&mut self.account, String::new(), "未分账户");
                    for account in model::ACCOUNTS {
                        ui.selectable_value(
                            &mut self.account,
                            account.into(),
                            account_label(account),
                        );
                    }
                });
        });
        let row = &config[&self.asset];
        let position = if self.account == "*" {
            model::shown_position(row, "")
        } else {
            model::tracked_position(row, &self.account)
        };
        let format =
            |field| model::number(&position, field).map_or_else(|| "—".into(), chart::price);
        let qty = model::base_quantity(&position).map_or_else(|| "—".into(), display_amount);
        let unit = currency(&self.asset);
        ui.label(format!(
            "持有 {qty} {}  ·  均价 {} {unit}  ·  成本 {} {unit}",
            self.asset,
            format("average"),
            format("cost")
        ));
        if self.details {
            self.show_entries(ui, row, unit);
        } else {
            egui::Grid::new("purchase fields")
                .spacing([12.0, 9.0])
                .show(ui, |ui| {
                    for (label, field, width) in [
                        ("买入时间", &mut self.date, 155.0),
                        ("买入数量", &mut self.quantity, 124.0),
                        ("成交单价", &mut self.price, 124.0),
                        ("手续费（选填）", &mut self.fee, 124.0),
                    ] {
                        ui.label(label);
                        ui.add(egui::TextEdit::singleline(field).desired_width(width));
                        ui.end_row();
                    }
                });
            if let Ok(trade) = self.entry() {
                ui.label(format!(
                    "成交金额 {} {unit}  ·  总支出 {} {unit}",
                    display_amount(trade.amount()),
                    display_amount(trade.total())
                ));
            }
            ui.label(
                RichText::new(format!("时间为北京时间。单价和手续费按 {unit} 填写。")).color(DIM),
            );
        }
        if !self.error.is_empty() {
            ui.colored_label(ALERT, &self.error);
        }
        true
    }

    fn show_entries(&self, ui: &mut egui::Ui, row: &Value, unit: &str) {
        let mut trades: Vec<_> = model::purchases(row)
            .filter(|trade| self.account == "*" || trade.account == self.account)
            .collect();
        trades.sort_by_key(|trade| std::cmp::Reverse(trade.stamp));
        ui.label(
            RichText::new(format!(
                "{} 笔追加买入 · 北京时间 · 金额单位 {unit}",
                trades.len()
            ))
            .color(DIM),
        );
        if !trades.is_empty() {
            egui::ScrollArea::horizontal().show(ui, |ui| {
                egui::Grid::new("purchase entries")
                    .striped(true)
                    .spacing([12.0, 9.0])
                    .show(ui, |ui| {
                        for heading in [
                            "买入时间",
                            "账户",
                            "数量",
                            "成交单价",
                            "成交金额",
                            "手续费",
                            "总支出",
                        ] {
                            ui.strong(heading);
                        }
                        ui.end_row();
                        for trade in trades {
                            ui.label(beijing(trade.stamp, "%Y-%m-%d %H:%M"));
                            ui.label(ledger_account(&trade.account));
                            for value in [trade.quantity, trade.price] {
                                ui.label(value.to_string());
                            }
                            for value in [trade.amount(), trade.fee, trade.total()] {
                                ui.label(display_amount(value));
                            }
                            ui.end_row();
                        }
                    });
            });
        }
        ui.label(RichText::new("原始持仓参与汇总。明细从录入的追加买入开始。").color(DIM));
    }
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
    if value > 0.0 && value < 0.00000001 {
        return value.to_string();
    }
    format!("{value:.8}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .into()
}
