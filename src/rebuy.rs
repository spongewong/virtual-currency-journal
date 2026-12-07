use serde_json::{json, Value};

pub fn default_fee(exchange: &str, side: crate::model::Side) -> f64 {
    // Gate's later fee guide quotes 0.20% for VIP 0. Use that estimate when account fees are unknown.
    match exchange {
        "Gate" => 0.20,
        "OKX" if side == crate::model::Side::Buy => 0.08,
        _ => 0.10,
    }
}

pub const FIELDS: [(&str, &str, &str); 5] = [
    ("proceeds", "卖出金额", "200"),
    ("sell_price", "卖出成交价", "60000"),
    ("sell_fee", "卖出费率 %", "0.1"),
    ("buy_fee", "买回费率 %", "0.1"),
    ("target", "目标净收益", "可留空"),
];

const VALID_AMOUNT: std::ops::RangeInclusive<f64> = 1e-12..=1e15;

pub struct Draft {
    pub asset: String,
    pub exchange: String,
    pub inputs: [String; 5],
    pub fee_in_coin: bool,
    pub custom_fees: bool,
    pub fixed_budget: bool,
    pub buy_budget: String,
    pub buy_price: String,
}

impl Draft {
    pub fn new(value: &Value) -> Self {
        let custom_fees = value["custom_fees"]
            .as_bool()
            .unwrap_or(value["sell_fee"].is_number());
        let num_str = |key: &str| {
            value[key]
                .as_f64()
                .map(|n| n.to_string())
                .unwrap_or_default()
        };
        Self {
            asset: value["asset"].as_str().unwrap_or_default().into(),
            exchange: value["exchange"].as_str().unwrap_or_default().into(),
            inputs: FIELDS.map(|(key, _, _)| {
                if !custom_fees && matches!(key, "sell_fee" | "buy_fee") {
                    return String::new();
                }
                value[key]
                    .as_f64()
                    .filter(|number| key != "target" || *number > 0.0)
                    .map(|v| v.to_string())
                    .unwrap_or_default()
            }),
            fee_in_coin: value["fee_in_coin"].as_bool().unwrap_or(true),
            custom_fees,
            fixed_budget: value["fixed_budget"].as_bool().unwrap_or(false),
            buy_budget: num_str("buy_budget"),
            buy_price: num_str("buy_price"),
        }
    }

    pub fn save(&self, config: &mut Value, reference: Option<(f64, &str)>) -> Result<(), String> {
        let all_empty = self.inputs.iter().all(|value| value.trim().is_empty())
            && (!self.fixed_budget
                || (self.buy_budget.trim().is_empty() && self.buy_price.trim().is_empty()));
        if all_empty {
            if let Some(obj) = config.as_object_mut() {
                obj.remove("_rebuy");
            }
            return Ok(());
        }
        if self.asset == "USDT" || !crate::model::assets(config).contains(&self.asset) {
            return Err("请选择测算币种。".into());
        }
        let exchange = if crate::model::EXCHANGES.contains(&self.exchange.as_str()) {
            self.exchange.as_str()
        } else {
            crate::model::preferred(config)
        };
        let previous = &config["_rebuy"];
        let mut value = json!({
            "asset": self.asset, "exchange": exchange,
            "fee_in_coin": !self.custom_fees || self.fee_in_coin,
            "custom_fees": self.custom_fees
        });
        for ((key, label, _), input) in FIELDS.into_iter().zip(&self.inputs) {
            let input = input.trim();
            let parsed = match key {
                "sell_fee" | "buy_fee" if !self.custom_fees || input.is_empty() => {
                    Some(default_fee(
                        exchange,
                        if key == "buy_fee" {
                            crate::model::Side::Buy
                        } else {
                            crate::model::Side::Sell
                        },
                    ))
                }
                "target" if input.is_empty() => Some(0.0),
                "sell_price" if input.is_empty() => {
                    let (price, source) =
                        reference.ok_or("暂时没有实时行情，请填写卖出成交价。")?;
                    value["reference_source"] = json!(source);
                    Some(price)
                }
                _ => input.parse::<f64>().ok().filter(|n| n.is_finite()),
            };
            value[key] = json!(parsed.ok_or_else(|| format!("请填写有效的{label}。"))?);
        }
        if value["asset"] == previous["asset"]
            && value["sell_price"] == previous["sell_price"]
            && value["reference_source"].is_null()
            && previous["reference_source"].is_string()
        {
            value["reference_source"] = previous["reference_source"].clone();
        }
        if Estimate::new(&value).is_none() {
            return Err(
                "金额和成交价须大于 0，费率须大于等于 0% 且小于 100%，目标净收益须小于卖出净到账。"
                    .into(),
            );
        }
        if self.fixed_budget {
            value["fixed_budget"] = json!(true);
            for (key, label, input) in [
                ("buy_budget", "回买投入", &self.buy_budget),
                ("buy_price", "回买价", &self.buy_price),
            ] {
                if !input.trim().is_empty() {
                    let number = input
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|n| VALID_AMOUNT.contains(n))
                        .ok_or_else(|| format!("{label}须大于 0。"))?;
                    value[key] = json!(number);
                }
            }
        }
        config["_rebuy"] = value;
        Ok(())
    }
}

pub struct Estimate {
    pub quantity: f64,
    pub received: f64,
    gross_proceeds: f64,
    sell_price: f64,
    cost_per_price: f64,
    pub target: f64,
}

impl Estimate {
    pub fn new(value: &Value) -> Option<Self> {
        let proceeds = value["proceeds"]
            .as_f64()
            .filter(|n| VALID_AMOUNT.contains(n))?;
        let sell_price = value["sell_price"]
            .as_f64()
            .filter(|n| VALID_AMOUNT.contains(n))?;
        let fee = |key: &str, side| {
            let default = value["exchange"]
                .as_str()
                .filter(|_| value["custom_fees"].as_bool() == Some(false));
            default
                .map(|exchange| default_fee(exchange, side))
                .or_else(|| value[key].as_f64())
                .filter(|n| (0.0..100.0).contains(n))
                .map(|n| n / 100.0)
        };
        let buy_fee = fee("buy_fee", crate::model::Side::Buy)?;
        let received = proceeds * (1.0 - fee("sell_fee", crate::model::Side::Sell)?);
        let quantity = proceeds / sell_price;
        let cost_per_price = if value["fee_in_coin"].as_bool().unwrap_or(true) {
            quantity / (1.0 - buy_fee)
        } else {
            quantity * (1.0 + buy_fee)
        };
        let target = value["target"]
            .as_f64()
            .filter(|n| (0.0..received).contains(n))?;
        Some(Self {
            quantity,
            received,
            gross_proceeds: proceeds,
            sell_price,
            cost_per_price,
            target,
        })
    }

    pub fn target_price(&self) -> f64 {
        (self.received - self.target) / self.cost_per_price
    }

    pub fn break_even(&self) -> f64 {
        self.received / self.cost_per_price
    }

    pub fn surplus(&self, price: f64) -> f64 {
        self.received - price * self.cost_per_price
    }

    pub fn fixed_budget(&self, plan: &Value, live_price: Option<f64>) -> Option<BudgetComparison> {
        let price = plan["buy_price"]
            .as_f64()
            .or(live_price)
            .filter(|n| VALID_AMOUNT.contains(n))?;
        let budget = match plan.get("buy_budget") {
            None | Some(Value::Null) => self.gross_proceeds,
            Some(v) => v.as_f64().filter(|n| VALID_AMOUNT.contains(n))?,
        };
        let bought = budget / (price * (self.cost_per_price / self.quantity));
        let extra_coins = bought - self.quantity;
        // Compare against holding the original coins and keeping any additional cash.
        let cash_difference = self.received - budget;
        Some(BudgetComparison {
            price,
            extra_coins,
            net_at_buy: cash_difference + extra_coins * price,
            net_at_sell: cash_difference + extra_coins * self.sell_price,
        })
    }
}

pub struct BudgetComparison {
    pub price: f64,
    pub extra_coins: f64,
    pub net_at_buy: f64,
    pub net_at_sell: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn okx_saved_default_plans_use_observed_buy_fee_and_keep_manual_fees() {
        let mut plan = json!({"exchange":"OKX","proceeds":1000,"sell_price":56000,
            "sell_fee":0.10,"buy_fee":0.10,"custom_fees":false,"fee_in_coin":true,"target":0});
        let estimate = Estimate::new(&plan).unwrap();
        assert_eq!(estimate.received, 999.0);
        assert!((estimate.break_even() - 56000.0 * 0.999 * 0.9992).abs() < 1e-8);
        plan["custom_fees"] = json!(true);
        let custom = Estimate::new(&plan).unwrap();
        assert!((custom.break_even() - 56000.0 * 0.999 * 0.999).abs() < 1e-8);
    }

    #[test]
    fn fixed_budget_counts_coin_and_cash_differences_after_fees() {
        let input = json!({"proceeds":200,"sell_price":60000,"sell_fee":0.1,"buy_fee":0.1,"target":0,"buy_price":50000});
        let estimate = Estimate::new(&input).unwrap();
        let result = estimate.fixed_budget(&input, None).unwrap();
        assert!((result.extra_coins - 0.0006626666667).abs() < 1e-12);
        assert!((result.net_at_buy - 32.9333333333).abs() < 1e-8);
        assert!((result.net_at_sell - 39.56).abs() < 1e-8);
        let bigger_budget = json!({"buy_budget":250});
        let result = estimate
            .fixed_budget(&bigger_budget, Some(50000.0))
            .unwrap();
        assert!((result.net_at_buy - 32.8833333333).abs() < 1e-8);
        assert!((result.net_at_sell - 49.5).abs() < 1e-8);
        assert!(estimate
            .fixed_budget(&json!({"buy_budget": -50}), Some(50000.0))
            .is_none());
    }

    #[test]
    fn amount_only_uses_exchange_fee_and_snapshots_the_reference_price() {
        let mut config = json!({"BTC":{}});
        let mut draft = Draft::new(&Value::Null);
        draft.asset = "BTC".into();
        draft.exchange = "Gate".into();
        draft.inputs[0] = "200".into();
        assert!(draft.save(&mut config, None).is_err());
        draft.save(&mut config, Some((60000.0, "Binance"))).unwrap();
        let saved = config["_rebuy"].clone();
        assert_eq!(saved["sell_fee"], 0.20);
        assert_eq!(saved["buy_fee"], 0.20);
        assert_eq!(saved["reference_source"], "Binance");
        assert_eq!(saved["target"], 0.0);
        Draft::new(&saved)
            .save(&mut config, Some((61000.0, "Gate")))
            .unwrap();
        assert_eq!(config["_rebuy"], saved);
        draft.custom_fees = true;
        draft.inputs[2] = "0".into();
        draft.save(&mut config, Some((60000.0, "Gate"))).unwrap();
        assert_eq!(config["_rebuy"]["sell_fee"], 0.0);
        assert_eq!(config["_rebuy"]["buy_fee"], 0.20);
    }

    #[test]
    fn target_restores_the_same_coin_quantity_after_fees() {
        let input =
            json!({"proceeds":200,"sell_price":60000,"sell_fee":0.1,"buy_fee":0.1,"target":5});
        let quote = Estimate::new(&input).unwrap();
        assert!((quote.quantity - 200.0 / 60000.0).abs() < 1e-12);
        assert!((quote.break_even() - 59880.06).abs() < 1e-8);
        assert!((quote.surplus(quote.target_price()) - 5.0).abs() < 1e-8);
        assert!(quote.surplus(60000.0) < 0.0);
        let mut input = input;
        input["fee_in_coin"] = json!(false);
        let quote_fee = Estimate::new(&input).unwrap();
        assert!((quote_fee.surplus(quote_fee.target_price()) - 5.0).abs() < 1e-8);
        input["target"] = json!(200);
        assert!(Estimate::new(&input).is_none());
    }
}
