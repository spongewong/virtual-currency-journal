use serde_json::{json, Value};

pub const FIELDS: [(&str, &str, &str); 5] = [
    ("proceeds", "卖出金额", "200"),
    ("sell_price", "卖出成交价", "60000"),
    ("sell_fee", "卖出费率 %", "0.1"),
    ("buy_fee", "买回费率 %", "0.1"),
    ("target", "目标净收益", "可留空"),
];

pub struct Draft {
    pub asset: String,
    pub inputs: [String; 5],
    pub fee_in_coin: bool,
}

impl Draft {
    pub fn new(value: &Value) -> Self {
        Self {
            asset: value["asset"].as_str().unwrap_or_default().into(),
            inputs: FIELDS.map(|(key, _, _)| {
                value[key]
                    .as_f64()
                    .map(|v| v.to_string())
                    .unwrap_or_default()
            }),
            fee_in_coin: value["fee_in_coin"].as_bool().unwrap_or(true),
        }
    }

    pub fn save(&self, config: &mut Value) -> Result<(), String> {
        if self.inputs.iter().all(|value| value.trim().is_empty()) {
            config
                .as_object_mut()
                .expect("settings object")
                .remove("_rebuy");
            return Ok(());
        }
        if self.asset == "USDT" || !crate::model::assets(config).contains(&self.asset) {
            return Err("请选择测算币种。".into());
        }
        let mut value = json!({"asset": self.asset, "fee_in_coin": self.fee_in_coin});
        for ((key, label, _), input) in FIELDS.into_iter().zip(&self.inputs) {
            let parsed = if key == "target" && input.trim().is_empty() {
                Some(0.0)
            } else {
                input
                    .trim()
                    .parse::<f64>()
                    .ok()
                    .filter(|number| number.is_finite())
            };
            value[key] = json!(parsed.ok_or_else(|| format!("请填写有效的{label}。"))?);
        }
        if Estimate::new(&value).is_none() {
            return Err(
                "金额和成交价须大于 0，费率须大于等于 0% 且小于 100%，目标净收益须小于卖出净到账。"
                    .into(),
            );
        }
        config["_rebuy"] = value;
        Ok(())
    }
}

pub struct Estimate {
    pub quantity: f64,
    pub received: f64,
    cost_per_price: f64,
    pub target: f64,
}

impl Estimate {
    pub fn new(value: &Value) -> Option<Self> {
        let proceeds = value["proceeds"]
            .as_f64()
            .filter(|n| (1e-12..=1e15).contains(n))?;
        let sell_price = value["sell_price"]
            .as_f64()
            .filter(|n| (1e-12..=1e15).contains(n))?;
        let fee = |key: &str| {
            value[key]
                .as_f64()
                .filter(|n| (0.0..100.0).contains(n))
                .map(|n| n / 100.0)
        };
        let buy_fee = fee("buy_fee")?;
        let received = proceeds * (1.0 - fee("sell_fee")?);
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
