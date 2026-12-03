use crate::{account_label, beijing, chart, currency, model, ALERT, DIM, ROW_HEIGHT, SECTION_GAP};
use chrono::{NaiveDateTime, Utc};
use eframe::egui::{self, RichText};
use serde_json::Value;

const FIELD_WIDTH: f32 = 224.0;

pub struct Dialog {
    pub asset: String,
    pub account: String,
    pub details: bool,
    date: String,
    quantity: String,
    price: String,
    fee: String,
    cost: String,
    cost_per_coin: bool,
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
            cost: String::new(),
            cost_per_coin: false,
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
        let cost_override = if self.cost.trim().is_empty() {
            None
        } else {
            let cost = amount(&self.cost)
                .filter(|v| *v > 0.0)
                .ok_or("请输入有效的买入成本")?;
            Some(if self.cost_per_coin {
                cost * quantity
            } else {
                cost
            })
        };
        let entry = model::Purchase {
            account: self.account.clone(),
            stamp,
            quantity,
            price,
            fee,
            cost_override,
        };
        if entry.total().max(entry.amount()) > 1e15 {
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
        egui::Grid::new("purchase filters")
            .spacing([16.0, 8.0])
            .show(ui, |ui| {
                ui.label("币种");
                ui.label("账户");
                ui.end_row();
                egui::ComboBox::from_id_salt("purchase asset")
                    .width(FIELD_WIDTH)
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
                egui::ComboBox::from_id_salt("purchase account")
                    .width(FIELD_WIDTH)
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
                ui.end_row();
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
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!(
                "持有 {qty} {}  ·  均价 {} {unit}  ·  成本 {} {unit}",
                self.asset,
                format("average"),
                format("cost")
            ))
            .color(DIM),
        );
        ui.add_space(SECTION_GAP);
        if self.details {
            self.show_entries(ui, row, unit);
        } else {
            egui::Grid::new("purchase fields")
                .spacing([16.0, 12.0])
                .show(ui, |ui| {
                    input(
                        ui,
                        "买入时间 · 北京时间",
                        &mut self.date,
                        "YYYY-MM-DD HH:MM",
                    );
                    input(
                        ui,
                        &format!("买入数量 · {}", self.asset),
                        &mut self.quantity,
                        "实际买到的币种数量",
                    );
                    ui.end_row();
                    input(
                        ui,
                        &format!("成交单价 · {unit}/{}", self.asset),
                        &mut self.price,
                        "每枚币的实际成交价格",
                    );
                    input(
                        ui,
                        &format!("手续费 · {unit}（选填）"),
                        &mut self.fee,
                        "实际支付的手续费",
                    );
                    ui.end_row();
                    input(
                        ui,
                        &format!("买入成本 · {unit}（选填）"),
                        &mut self.cost,
                        "含手续费，留空自动计算",
                    );
                    ui.vertical(|ui| {
                        ui.label("成本填写方式");
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut self.cost_per_coin, false, "整笔总成本");
                            ui.selectable_value(&mut self.cost_per_coin, true, "每枚成本价");
                        });
                    });
                    ui.end_row();
                });
            ui.add_space(SECTION_GAP / 2.0);
            if let Ok(trade) = self.entry() {
                ui.label(format!(
                    "成交金额 {} {unit}  ·  计入持仓成本 {} {unit}",
                    display_amount(trade.amount()),
                    display_amount(trade.total())
                ));
            }
            ui.label(
                RichText::new("手填成本用于计算加权均价。留空时按数量 × 成交单价 + 手续费计算。")
                    .color(DIM),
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
                            "计入成本",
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
                            for value in [trade.amount(), trade.fee] {
                                ui.label(display_amount(value));
                            }
                            ui.label(display_amount(trade.total())).on_hover_text(
                                if trade.cost_override.is_some() {
                                    "手填成本"
                                } else {
                                    "成交金额加手续费"
                                },
                            );
                            ui.end_row();
                        }
                    });
            });
        }
        ui.label(RichText::new("原始持仓参与汇总。明细从录入的追加买入开始。").color(DIM));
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
    if value > 0.0 && value < 0.00000001 {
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
    fn accepts_total_or_per_coin_cost_without_adding_fee_twice() {
        let mut dialog = Dialog::new("BTC".into(), "Gate".into(), false);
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
}
