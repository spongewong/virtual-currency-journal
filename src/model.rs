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

#[derive(Clone, Copy, Debug, Default, Hash, PartialEq, Eq)]
pub enum Side {
    #[default]
    Buy,
    Sell,
}

impl Side {
    pub fn label(self) -> &'static str {
        match self {
            Self::Buy => "买入",
            Self::Sell => "卖出",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Purchase {
    pub side: Side,
    pub account: String,
    pub stamp: i64,
    pub quantity: f64,
    pub price: f64,
    pub fee: f64,
    pub fee_in_base: bool,
    pub fee_estimated: bool,
    pub cost_override: Option<f64>,
}

impl Purchase {
    pub fn fill_key(&self) -> (&str, Side, i64, u64, u64) {
        (
            &self.account,
            self.side,
            self.stamp,
            self.quantity.to_bits(),
            self.price.to_bits(),
        )
    }

    pub fn amount(&self) -> f64 {
        self.quantity * self.price
    }

    pub fn total(&self) -> f64 {
        let quote_fee = if self.fee_in_base { 0.0 } else { self.fee };
        self.cost_override.unwrap_or_else(|| match self.side {
            Side::Buy => self.amount() + quote_fee,
            Side::Sell => self.amount() - quote_fee,
        })
    }

    pub fn position_delta(&self) -> f64 {
        let traded = if self.side == Side::Buy {
            self.quantity
        } else {
            -self.quantity
        };
        traded - if self.fee_in_base { self.fee } else { 0.0 }
    }
}

pub fn purchases(row: &Value) -> impl Iterator<Item = Purchase> + '_ {
    purchase_rows(row).map(|(_, purchase)| purchase)
}

pub fn purchase_rows(row: &Value) -> impl Iterator<Item = (usize, Purchase)> + '_ {
    row["purchases"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(index, entry)| Some((index, decode_purchase(entry)?)))
}

pub fn purchase_at(row: &Value, index: usize) -> Option<Purchase> {
    decode_purchase(row["purchases"].as_array()?.get(index)?)
}

fn decode_purchase(entry: &Value) -> Option<Purchase> {
    let purchase = Purchase {
        side: match entry.get("side").and_then(Value::as_str) {
            None | Some("buy") => Side::Buy,
            Some("sell") => Side::Sell,
            _ => return None,
        },
        account: entry["account"].as_str()?.into(),
        stamp: entry["stamp"].as_i64()?,
        quantity: number(entry, "quantity")?,
        price: number(entry, "price")?,
        fee: number(entry, "fee")?,
        fee_in_base: entry["fee_in_base"].as_bool().unwrap_or(false),
        fee_estimated: entry["fee_estimated"].as_bool().unwrap_or(false),
        cost_override: number(entry, "cost_override").filter(|value| *value > 0.0),
    };
    (valid_account(&purchase) && valid_purchase_values(&purchase)).then_some(purchase)
}

fn valid_account(purchase: &Purchase) -> bool {
    purchase.account.is_empty() || ACCOUNTS.contains(&purchase.account.as_str())
}

fn valid_purchase_values(purchase: &Purchase) -> bool {
    purchase.quantity > 0.0
        && purchase.price > 0.0
        && purchase.fee.is_finite()
        && purchase.fee >= 0.0
        && purchase.position_delta().is_finite()
        && (purchase.side == Side::Sell || purchase.position_delta() > 0.0)
        && purchase.amount().is_finite()
        && purchase.total().is_finite()
        && purchase.total() >= 0.0
        && purchase.cost_override.is_none_or(|value| value > 0.0)
}

fn purchase_value(purchase: Purchase) -> Value {
    json!({
        "account": purchase.account,
        "side": if purchase.side == Side::Buy { "buy" } else { "sell" },
        "stamp": purchase.stamp,
        "quantity": purchase.quantity,
        "price": purchase.price,
        "fee": purchase.fee,
        "fee_in_base": purchase.fee_in_base,
        "fee_estimated": purchase.fee_estimated,
        "cost_override": purchase.cost_override,
    })
}

fn validate_purchase(row: &Value, purchase: &Purchase) -> Result<(), &'static str> {
    if !valid_account(purchase) {
        return Err("请选择实际成交账户");
    }
    if !valid_purchase_values(purchase) {
        return Err("成交数值无效");
    }
    let current = tracked_position(row, &purchase.account);
    if number(&current, "cost").is_some_and(|cost| cost > 0.0) && base_quantity(&current).is_none()
    {
        return Err("请先在持仓设置补齐原始数量或均价，以便累计买入");
    }
    Ok(())
}

pub fn add_purchase(
    config: &mut Value,
    asset: &str,
    purchase: Purchase,
) -> Result<(), &'static str> {
    validate_purchase(&config[asset], &purchase)?;
    let row = config
        .get(asset)
        .filter(|row| row.is_object())
        .ok_or("请先在持仓设置添加币种")?;
    let mut next = row.clone();
    let trades = next
        .as_object_mut()
        .unwrap()
        .entry("purchases")
        .or_insert_with(|| json!([]));
    trades
        .as_array_mut()
        .ok_or("成交记录格式异常")?
        .push(purchase_value(purchase));
    ensure_inventory(&next)?;
    config[asset] = next;
    Ok(())
}

fn purchase_list_mut<'a>(
    config: &'a mut Value,
    index: usize,
) -> Result<&'a mut Vec<Value>, &'static str> {
    let entries = config
        .get_mut("purchases")
        .and_then(Value::as_array_mut)
        .ok_or("这笔成交记录不存在")?;
    if entries.get(index).and_then(decode_purchase).is_none() {
        return Err("这笔成交记录不存在");
    }
    Ok(entries)
}

pub fn update_purchase(
    config: &mut Value,
    asset: &str,
    index: usize,
    purchase: Purchase,
) -> Result<(), &'static str> {
    validate_purchase(&config[asset], &purchase)?;
    let mut next = config[asset].clone();
    let fields = purchase_value(purchase);
    let entry = &mut purchase_list_mut(&mut next, index)?[index];
    if let (Some(record), Some(changes)) = (entry.as_object_mut(), fields.as_object()) {
        record.extend(
            changes
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
    }
    ensure_inventory(&next)?;
    config[asset] = next;
    Ok(())
}

pub fn remove_purchase(config: &mut Value, asset: &str, index: usize) -> Result<(), &'static str> {
    let mut next = config[asset].clone();
    purchase_list_mut(&mut next, index)?.remove(index);
    ensure_inventory(&next)?;
    config[asset] = next;
    Ok(())
}

fn starting_position(row: &Value, account: &str) -> Value {
    if !account.is_empty() {
        account_record(row, account)
    } else if account_quantities(row).next().is_some() {
        json!({"watch":row["watch"]})
    } else {
        json!({"quantity":row["quantity"], "average":row["average"], "cost":row["cost"], "watch":row["watch"]})
    }
}

fn inventory(mut snapshot: Value, mut entries: Vec<Purchase>) -> Result<Value, &'static str> {
    if entries.is_empty() {
        return Ok(snapshot);
    }
    entries.sort_by_key(|entry| entry.stamp);
    let mut qty = base_quantity(&snapshot).unwrap_or_default();
    let mut basis = if qty > 0.0 {
        number(&snapshot, "cost")
            .filter(|cost| *cost > 0.0)
            .or_else(|| number(&snapshot, "average").map(|average| average * qty))
    } else {
        Some(0.0)
    };
    let mut realized = Some(0.0);
    for trade in entries {
        let change = trade.position_delta();
        if trade.side == Side::Buy {
            qty += change;
            basis = basis.map(|cost| cost + trade.total());
        } else {
            let tolerance = qty.max(-change) * 4.0 * f64::EPSILON;
            if qty <= 0.0 || -change - qty > tolerance {
                return Err("卖出时的账户持币数量不足，请核对原始持仓、账户或成交时间");
            }
            let remaining = (qty + change).max(0.0);
            let consumed = basis.map(|total| total * (1.0 - remaining / qty));
            realized = realized
                .zip(consumed)
                .map(|(profit, cost)| profit + trade.total() - cost);
            basis = if remaining > 0.0 {
                basis.map(|total| total * (remaining / qty))
            } else {
                Some(0.0)
            };
            qty = remaining;
        }
    }
    snapshot["quantity"] = json!(qty);
    snapshot["cost"] = json!(basis);
    snapshot["average"] = json!(basis.filter(|_| qty > 0.0).map(|cost| cost / qty));
    snapshot["realized"] = json!(realized);
    Ok(snapshot)
}

pub fn ensure_inventory(row: &Value) -> Result<(), &'static str> {
    let entries: Vec<_> = purchases(row).collect();
    if entries.iter().all(|entry| entry.side == Side::Buy) {
        return Ok(());
    }
    for account in std::iter::once("").chain(ACCOUNTS) {
        let scoped = entries
            .iter()
            .filter(|entry| entry.account == account)
            .cloned()
            .collect();
        inventory(starting_position(row, account), scoped)?;
    }
    Ok(())
}

pub fn has_trade(row: &Value, target: &Purchase) -> bool {
    purchases(row).any(|trade| trade.fill_key() == target.fill_key())
}

pub fn ensure_trade_asset(config: &mut Value, asset: &str, side: Side) -> Result<(), &'static str> {
    if config.get(asset).is_none() && side == Side::Buy && valid_asset(asset) {
        config[asset] = if asset == "USDT" {
            json!({"quote_currency":"CNY"})
        } else {
            json!({})
        };
    }
    if config.get(asset).is_some_and(Value::is_object) {
        Ok(())
    } else {
        Err("没有该币种的现货持仓")
    }
}

pub fn tracked_position(row: &Value, account: &str) -> Value {
    let base = starting_position(row, account);
    let entries = purchases(row)
        .filter(|entry| entry.account == account)
        .collect();
    inventory(base.clone(), entries).unwrap_or(base)
}

pub fn account_quantities(row: &Value) -> impl Iterator<Item = (&'static str, Value, f64)> + '_ {
    ACCOUNTS.into_iter().filter_map(move |account| {
        let record = account_record(row, account);
        Some((account, record.clone(), base_quantity(&record)?))
    })
}

pub fn quantity(row: &Value) -> Option<f64> {
    base_quantity(&shown_position(row, ""))
}

pub fn shown_position(row: &Value, account: &str) -> Value {
    if !account.is_empty() {
        return tracked_position(row, account);
    }
    let has_trades = purchases(row).next().is_some();
    if !has_trades && account_quantities(row).next().is_none() {
        return row.clone();
    }
    let positions: Vec<_> = std::iter::once("")
        .chain(ACCOUNTS)
        .map(|account| tracked_position(row, account))
        .collect();
    let total: f64 = positions.iter().filter_map(base_quantity).sum();
    let basis = positions
        .iter()
        .filter_map(|position| Some((position, base_quantity(position)?)))
        .filter(|(_, qty)| *qty > 0.0)
        .try_fold(0.0, |sum, (position, qty)| {
            Some(
                sum + number(position, "cost")
                    .filter(|cost| *cost > 0.0)
                    .or_else(|| number(position, "average").map(|average| average * qty))?,
            )
        });
    let realized = positions
        .iter()
        .filter(|position| position.get("realized").is_some())
        .try_fold(0.0, |sum, position| {
            Some(sum + position["realized"].as_f64()?)
        });
    json!({
        "quantity":total, "watch":row["watch"],
        "cost":basis, "average":basis.filter(|_| total > 0.0).map(|cost| cost / total),
        "realized":realized,
    })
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
    fn edits_and_deletes_only_the_selected_purchase() {
        let mut config = json!({
            "BTC": {
                "quantity": 1, "average": 58000,
                "purchases": [
                    {"account":"Gate","stamp":200,"quantity":1,"price":62000,"fee":0},
                    {"import_note":"keep"},
                    {"account":"OKX","stamp":100,"quantity":1,"price":60000,"fee":0,"note":"keep"},
                ],
            },
        });
        let rows: Vec<_> = purchase_rows(&config["BTC"])
            .map(|(index, _)| index)
            .collect();
        assert_eq!(rows, [0, 2]);
        let mut trade = purchase_at(&config["BTC"], 2).unwrap();
        trade.price = 64000.0;
        trade.quantity = 2.0;
        trade.cost_override = Some(130000.0);
        update_purchase(&mut config, "BTC", 2, trade).unwrap();
        assert_eq!(config["BTC"]["purchases"][2]["note"], "keep");
        assert_eq!(quantity(&config["BTC"]), Some(4.0));
        assert_eq!(
            number(&shown_position(&config["BTC"], "OKX"), "average"),
            Some(65000.0)
        );
        assert_eq!(
            number(&shown_position(&config["BTC"], ""), "cost"),
            Some(250000.0)
        );
        let before = config.clone();
        assert!(remove_purchase(&mut config, "BTC", 1).is_err());
        assert_eq!(config, before);
        remove_purchase(&mut config, "BTC", 0).unwrap();
        assert_eq!(quantity(&config["BTC"]), Some(3.0));
        assert_eq!(
            number(&shown_position(&config["BTC"], ""), "cost"),
            Some(188000.0)
        );
        assert_eq!(config["BTC"]["purchases"][0]["import_note"], "keep");
        remove_purchase(&mut config, "BTC", 1).unwrap();
        assert_eq!(quantity(&config["BTC"]), Some(1.0));
        assert_eq!(
            number(&shown_position(&config["BTC"], ""), "average"),
            Some(58000.0)
        );
    }
    #[test]
    fn purchases_add_to_existing_positions_once_without_faking_history() {
        let mut config = json!({"BTC":{"quantity":1,"average":58000},"ETH":{"accounts":{"Gate":{"quantity":2}}}});
        let trade = |account: &str, stamp, price, fee| Purchase {
            side: Side::Buy,
            stamp,
            price,
            fee,
            fee_in_base: false,
            fee_estimated: false,
            account: account.into(),
            quantity: 1.0,
            cost_override: None,
        };
        add_purchase(&mut config, "BTC", trade("Gate", 1, 62000.0, 100.0)).unwrap();
        assert_eq!(quantity(&config["BTC"]), Some(2.0));
        assert_eq!(
            number(&shown_position(&config["BTC"], ""), "average"),
            Some(60050.0)
        );
        assert_eq!(
            number(&shown_position(&config["BTC"], "Gate"), "cost"),
            Some(62100.0)
        );
        assert_eq!(purchases(&config["BTC"]).count(), 1);
        add_purchase(&mut config, "BTC", trade("", 2, 60000.0, 0.0)).unwrap();
        assert_eq!(quantity(&config["BTC"]), Some(3.0));
        assert_eq!(
            number(&shown_position(&config["BTC"], ""), "cost"),
            Some(180100.0)
        );
        add_purchase(&mut config, "ETH", trade("Gate", 3, 1900.0, 0.0)).unwrap();
        let position = shown_position(&config["ETH"], "Gate");
        assert_eq!(quantity(&position), Some(3.0));
        assert_eq!(number(&position, "average"), None);
        let saved: Value = serde_json::from_str(&config.to_string()).unwrap();
        assert_eq!(quantity(&saved["BTC"]), Some(3.0));
        let mut next = trade("Gate", 4, 61000.0, 40.0);
        next.cost_override = Some(61200.0);
        add_purchase(&mut config, "BTC", next).unwrap();
        let rollup = shown_position(&config["BTC"], "");
        assert_eq!(number(&rollup, "cost"), Some(241300.0));
        assert_eq!(number(&rollup, "average"), Some(60325.0));
        let last = purchases(&config["BTC"]).last().unwrap();
        assert_eq!(last.amount(), 61000.0);
        assert_eq!(last.total(), 61200.0);
    }
    #[test]
    fn spot_sales_reduce_inventory_and_replay_edits_without_changing_other_accounts() {
        let mut config = json!({"BTC":{"accounts":{"Binance":{"quantity":1,"average":40},"OKX":{"quantity":2,"average":30}}}});
        let buy = Purchase {
            side: Side::Buy,
            account: "Binance".into(),
            stamp: 1,
            quantity: 1.0,
            price: 60.0,
            fee: 0.0,
            fee_in_base: false,
            fee_estimated: false,
            cost_override: None,
        };
        let sell = Purchase {
            side: Side::Sell,
            account: "Binance".into(),
            stamp: 2,
            quantity: 0.5,
            price: 70.0,
            fee: 1.0,
            fee_in_base: false,
            fee_estimated: false,
            cost_override: None,
        };
        add_purchase(&mut config, "BTC", buy).unwrap();
        add_purchase(&mut config, "BTC", sell.clone()).unwrap();
        let binance = tracked_position(&config["BTC"], "Binance");
        assert_eq!(quantity(&binance), Some(1.5));
        assert_eq!(number(&binance, "cost"), Some(75.0));
        assert_eq!(number(&binance, "average"), Some(50.0));
        assert_eq!(binance["realized"], 9.0);
        assert_eq!(quantity(&shown_position(&config["BTC"], "OKX")), Some(2.0));
        assert_eq!(
            portfolio(&config, &[("BTC".into(), 100.0)].into(), Some(7.0)),
            (Some(2450.0), 1, 0)
        );
        let mut edited = sell.clone();
        edited.quantity = 1.5;
        edited.price = 45.0;
        update_purchase(&mut config, "BTC", 1, edited).unwrap();
        assert_eq!(
            tracked_position(&config["BTC"], "Binance")["realized"],
            -8.5
        );
        assert_eq!(quantity(&config["BTC"]), Some(2.5));
        let before = config.clone();
        assert!(remove_purchase(&mut config, "BTC", 0).is_err());
        assert_eq!(config, before);
        let mut oversell = sell;
        oversell.stamp = 3;
        oversell.quantity = 0.6;
        assert!(add_purchase(&mut config, "BTC", oversell).is_err());
        assert_eq!(config, before);
        remove_purchase(&mut config, "BTC", 1).unwrap();
        assert_eq!(quantity(&config["BTC"]), Some(4.0));
    }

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
