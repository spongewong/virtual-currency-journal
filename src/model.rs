use serde_json::{json, Map, Value};
use std::{fs, io::Write, path::PathBuf};

pub const EXCHANGES: [&str; 3] = ["Binance", "OKX", "Gate"];
pub const ACCOUNTS: [&str; 4] = ["Binance", "OKX", "Gate", "钱包"];
pub const FIELDS: [(&str, &str); 4] = [
    ("average", "买入均价"),
    ("cost", "投入成本"),
    ("quantity", "持币数量"),
    ("watch", "观察价"),
];

pub fn account_label(key: &str) -> &str {
    match key {
        "" => "全部账户",
        "钱包" => "硬件钱包",
        _ => key,
    }
}

pub fn path() -> PathBuf {
    let base = if cfg!(target_os = "macos") {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
            .join("Library/Application Support")
    } else {
        PathBuf::from(
            std::env::var_os("LOCALAPPDATA")
                .or_else(|| std::env::var_os("HOME"))
                .unwrap_or_default(),
        )
    };
    base.join("BTC Desktop").join("positions.json")
}

pub fn load() -> Result<Value, String> {
    let mut config = match fs::read_to_string(path()) {
        Ok(data) => serde_json::from_str::<Value>(data.trim_start_matches('\u{feff}'))
            .map_err(|e| e.to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => json!({}),
        Err(e) => return Err(e.to_string()),
    };
    if !config.is_object() {
        return Err("配置文件格式不正确".into());
    }
    let cash = config["_balances"].as_object().cloned().unwrap_or_default();
    if !cash.is_empty() && config.get("USDT").is_none() {
        config["USDT"] = json!({"quote_currency":"CNY"});
    }
    if let Some(usdt) = config.get_mut("USDT").filter(|v| v.is_object()) {
        if usdt["quote_currency"] != "CNY" {
            for field in ["average", "cost", "watch"] {
                if let Some(value) = usdt.as_object_mut().and_then(|row| row.remove(field)) {
                    usdt["legacy_usdc"][field] = value;
                }
            }
            usdt["quote_currency"] = json!("CNY");
        }
        if !cash.is_empty()
            && (base_quantity(usdt).is_none() || account_quantities(usdt).next().is_some())
        {
            for (account, amount) in cash {
                if ACCOUNTS.contains(&account.as_str())
                    && amount.as_f64().is_some_and(|v| v >= 0.0)
                    && base_quantity(&account_record(usdt, &account)).is_none()
                {
                    usdt["accounts"][account]["quantity"] = amount;
                }
            }
            config["_balances"] = json!({});
        }
    }
    Ok(config)
}

pub fn save(config: &Value) -> Result<(), String> {
    let path = path();
    let dir = path.parent().expect("configuration directory");
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    serde_json::to_writer_pretty(&mut file, config).map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())?;
    file.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn valid_asset(asset: &str) -> bool {
    !asset.is_empty()
        && asset.chars().count() <= 20
        && asset.chars().all(char::is_alphanumeric)
        && asset == asset.to_uppercase()
}

pub fn assets(config: &Value) -> Vec<String> {
    config
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, value)| valid_asset(name) && value.is_object())
        .map(|(name, _)| name.clone())
        .collect()
}

pub fn preferred(config: &Value) -> &str {
    config["_exchange"]
        .as_str()
        .filter(|v| EXCHANGES.contains(v))
        .unwrap_or("Binance")
}

pub fn number(row: &Value, field: &str) -> Option<f64> {
    row[field].as_f64().filter(|v| v.is_finite() && *v >= 0.0)
}

pub fn account_record(row: &Value, account: &str) -> Value {
    let value = &row["accounts"][account];
    if value.is_number() {
        json!({"quantity":value})
    } else if value.is_object() {
        value.clone()
    } else {
        json!({})
    }
}

pub fn base_quantity(row: &Value) -> Option<f64> {
    number(row, "quantity")
        .or_else(|| Some(number(row, "cost")? / number(row, "average").filter(|v| *v > 0.0)?))
}

pub fn account_quantities(row: &Value) -> impl Iterator<Item = (&'static str, Value, f64)> + '_ {
    ACCOUNTS.into_iter().filter_map(move |account| {
        let record = account_record(row, account);
        Some((account, record.clone(), base_quantity(&record)?))
    })
}

pub fn quantity(row: &Value) -> Option<f64> {
    let mut split = account_quantities(row).peekable();
    if split.peek().is_some() {
        Some(split.map(|(_, _, qty)| qty).sum())
    } else {
        base_quantity(row)
    }
}

pub fn shown_position(row: &Value, account: &str) -> Value {
    if !account.is_empty() {
        return account_record(row, account);
    }
    let split: Vec<_> = account_quantities(row).collect();
    if split.is_empty() {
        return row.clone();
    }
    let sum: f64 = split.iter().map(|(_, _, quantity)| quantity).sum();
    let mut result = json!({"quantity":sum, "watch":row["watch"]});
    let basis = split
        .iter()
        .filter(|(_, _, quantity)| *quantity > 0.0)
        .try_fold(0.0, |acc, (_, record, quantity)| {
            Some(acc + number(record, "average")? * quantity)
        });
    if let Some(basis) = basis.filter(|_| sum > 0.0) {
        result["average"] = json!(basis / sum);
    }
    result
}

pub fn pnl(row: &Value, price: Option<f64>) -> Option<(f64, f64)> {
    let (price, average, quantity) = (
        price?,
        number(row, "average").filter(|v| *v > 0.0)?,
        quantity(row)?,
    );
    Some(((price - average) * quantity, price / average - 1.0))
}

pub fn portfolio(
    config: &Value,
    prices: &std::collections::HashMap<String, f64>,
    rate: Option<f64>,
) -> (Option<f64>, usize, usize) {
    let mut quantities = Map::new();
    for asset in assets(config) {
        if let Some(qty) = quantity(&config[&asset]) {
            quantities.insert(asset, json!(qty));
        }
    }
    if let Some(balances) = config["_balances"].as_object() {
        let covered: Vec<_> = account_quantities(&config["USDT"])
            .map(|(name, _, _)| name)
            .collect();
        if !quantities.contains_key("USDT") || !covered.is_empty() {
            let extra: f64 = balances
                .iter()
                .filter(|(name, _)| {
                    ACCOUNTS.contains(&name.as_str()) && !covered.contains(&name.as_str())
                })
                .filter_map(|(_, value)| value.as_f64())
                .sum();
            if extra > 0.0 {
                quantities.insert(
                    "USDT".into(),
                    json!(
                        quantities
                            .get("USDT")
                            .and_then(Value::as_f64)
                            .unwrap_or_default()
                            + extra
                    ),
                );
            }
        }
    }
    let rate = rate.or_else(|| prices.get("USDT").copied());
    let (mut total, mut valued, mut missing) = (0.0, 0, 0);
    for (asset, value) in quantities {
        let qty = value.as_f64().unwrap_or_default();
        let unit = if qty == 0.0 {
            Some(0.0)
        } else if asset == "USDT" {
            prices.get(&asset).copied().or(rate)
        } else {
            prices
                .get(&asset)
                .zip(rate)
                .map(|(price, rate)| price * rate)
        };
        if let Some(unit) = unit {
            total += qty * unit;
            valued += 1;
        } else {
            missing += 1;
        }
    }
    ((valued != 0).then_some(total), valued, missing)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accounts_and_legacy_balance_are_counted_once() {
        let value = json!({"BTC":{"quantity":99,"accounts":{"Binance":1,"OKX":2,"Gate":3,"钱包":{"quantity":4,"average":10}}},
                         "USDT":{"accounts":{"钱包":20}},"_balances":{"钱包":30,"Gate":10}});
        assert_eq!(quantity(&value["BTC"]), Some(10.0));
        assert_eq!(
            pnl(&shown_position(&value["BTC"], "钱包"), Some(15.0)),
            Some((20.0, 0.5))
        );
        assert_eq!(
            portfolio(&value, &[("BTC".into(), 100.0)].into(), Some(7.0)),
            (Some(7210.0), 2, 0)
        );
    }
}
