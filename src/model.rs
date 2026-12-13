use serde_json::{json, Value};
use std::{collections::HashMap, fs, io::Write, path::PathBuf};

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

pub fn account_index(account: &str) -> Option<usize> {
    if account.is_empty() {
        Some(0)
    } else {
        ACCOUNTS.iter().position(|&a| a == account).map(|i| i + 1)
    }
}

pub fn path() -> PathBuf {
    let base = if cfg!(target_os = "macos") {
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|h| PathBuf::from(h).join("Library/Application Support"))
            .unwrap_or_else(std::env::temp_dir)
    } else {
        std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("HOME"))
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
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
        config["USDT"] = json!({"quote_currency": "CNY"});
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
                    && amount.as_f64().is_some_and(|v| v.is_finite() && v >= 0.0)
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
    let dir = path.parent().ok_or("无效的配置目录")?;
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
    row.get(field)?
        .as_f64()
        .filter(|v| v.is_finite() && *v >= 0.0)
}

pub fn account_record(row: &Value, account: &str) -> Value {
    let value = &row["accounts"][account];
    if value.is_number() {
        json!({"quantity": value})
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

#[inline]
fn canonical_bits(v: f64) -> u64 {
    if v == 0.0 {
        0.0_f64.to_bits()
    } else {
        v.to_bits()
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
            canonical_bits(self.quantity),
            canonical_bits(self.price),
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

/// Pure stack representation of a computed position; avoids allocating/cloning `serde_json::Value` per frame.
#[derive(Clone, Copy, Debug, Default)]
pub struct Position {
    pub quantity: Option<f64>,
    pub cost: Option<f64>,
    pub average: Option<f64>,
    pub watch: Option<f64>,
    pub realized: Option<f64>,
    pub realized_incomplete: bool,
}

impl Position {
    fn from_value(row: &Value) -> Self {
        let quantity = base_quantity(row);
        Self {
            quantity,
            cost: number(row, "cost"),
            average: number(row, "average"),
            watch: number(row, "watch"),
            realized: row
                .get("realized")
                .and_then(Value::as_f64)
                .filter(|v| v.is_finite()),
            realized_incomplete: false,
        }
    }

    fn from_account_ref(row: &Value, account: &str) -> Self {
        let Some(value) = row.get("accounts").and_then(|a| a.get(account)) else {
            return Self::default();
        };
        if let Some(qty) = value.as_f64().filter(|v| v.is_finite() && *v >= 0.0) {
            Self {
                quantity: Some(qty),
                ..Self::default()
            }
        } else if value.is_object() {
            Self::from_value(value)
        } else {
            Self::default()
        }
    }

    pub fn pnl(&self, price: Option<f64>) -> Option<(f64, f64)> {
        let price = price?;
        let average = self.average.filter(|v| *v > 0.0)?;
        let qty = self.quantity?;
        Some(((price - average) * qty, price / average - 1.0))
    }

    #[cfg(test)]
    pub fn to_value(self) -> Value {
        let mut map = serde_json::Map::new();
        if let Some(q) = self.quantity {
            map.insert("quantity".into(), json!(q));
        }
        if let Some(c) = self.cost {
            map.insert("cost".into(), json!(c));
        }
        if let Some(a) = self.average {
            map.insert("average".into(), json!(a));
        }
        if let Some(w) = self.watch {
            map.insert("watch".into(), json!(w));
        }
        if let Some(r) = self.realized {
            map.insert("realized".into(), json!(r));
        }
        Value::Object(map)
    }
}

pub fn purchases(row: &Value) -> impl Iterator<Item = Purchase> + '_ {
    purchase_rows(row).map(|(_, purchase)| purchase)
}

pub fn purchase_rows(row: &Value) -> impl Iterator<Item = (usize, Purchase)> + '_ {
    row.get("purchases")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
        .filter_map(|(index, entry)| Some((index, decode_purchase(entry)?)))
}

pub fn purchase_at(row: &Value, index: usize) -> Option<Purchase> {
    decode_purchase(row.get("purchases")?.as_array()?.get(index)?)
}

pub(crate) fn decode_purchase(entry: &Value) -> Option<Purchase> {
    let purchase = Purchase {
        side: match entry.get("side").and_then(Value::as_str) {
            None | Some("buy") => Side::Buy,
            Some("sell") => Side::Sell,
            _ => return None,
        },
        account: entry.get("account")?.as_str()?.into(),
        stamp: entry.get("stamp")?.as_i64()?,
        quantity: number(entry, "quantity")?,
        price: number(entry, "price")?,
        fee: number(entry, "fee")?,
        fee_in_base: entry
            .get("fee_in_base")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        fee_estimated: entry
            .get("fee_estimated")
            .and_then(Value::as_bool)
            .unwrap_or(false),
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

pub(crate) fn purchase_value(purchase: Purchase) -> Value {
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
    let current = tracked_position_typed(row, &purchase.account);
    if current.cost.is_some_and(|cost| cost > 0.0) && current.quantity.is_none() {
        return Err("请先在持仓设置补齐原始数量或均价，以便累计买入");
    }
    Ok(())
}

pub fn add_purchase(
    config: &mut Value,
    asset: &str,
    purchase: Purchase,
) -> Result<(), &'static str> {
    let row = config
        .get(asset)
        .filter(|row| row.is_object())
        .ok_or("请先在持仓设置添加币种")?;
    validate_purchase(row, &purchase)?;
    let mut next = row.clone();
    let trades = next
        .as_object_mut()
        .unwrap()
        .entry("purchases")
        .or_insert_with(|| json!([]));
    let mut id = [0u8; 16];
    getrandom::getrandom(&mut id).map_err(|_| "无法创建成交编号")?;
    let mut record = purchase_value(purchase);
    record["trade_id"] = json!(format!("{:032x}", u128::from_be_bytes(id)));
    trades
        .as_array_mut()
        .ok_or("成交记录格式异常")?
        .push(record);
    ensure_inventory(&next)?;
    config[asset] = next;
    Ok(())
}

fn purchase_list_mut(
    config: &mut Value,
    index: usize,
) -> Result<&mut Vec<Value>, &'static str> {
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
    let row = config
        .get(asset)
        .filter(|r| r.is_object())
        .ok_or("这笔成交记录不存在")?;
    validate_purchase(row, &purchase)?;
    let mut next = row.clone();
    let fields = purchase_value(purchase);
    let entry = &mut purchase_list_mut(&mut next, index)?[index];
    if entry["trade_id"].as_str().is_none() {
        let original = decode_purchase(entry).ok_or("无效的成交记录")?;
        entry["trade_id"] = json!(crate::trade_transfer::legacy_id(index, &original));
    }
    if let (Some(record), Some(changes)) = (entry.as_object_mut(), fields.as_object()) {
        record.extend(changes.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    ensure_inventory(&next)?;
    config[asset] = next;
    Ok(())
}

pub fn remove_purchase(config: &mut Value, asset: &str, index: usize) -> Result<(), &'static str> {
    let row = config
        .get(asset)
        .filter(|r| r.is_object())
        .ok_or("这笔成交记录不存在")?;
    let mut next = row.clone();
    purchase_list_mut(&mut next, index)?.remove(index);
    ensure_inventory(&next)?;
    config[asset] = next;
    Ok(())
}

fn has_any_account_quantity(row: &Value) -> bool {
    ACCOUNTS
        .into_iter()
        .any(|account| Position::from_account_ref(row, account).quantity.is_some())
}

fn starting_position_typed(row: &Value, account: &str) -> Position {
    if !account.is_empty() {
        Position::from_account_ref(row, account)
    } else if has_any_account_quantity(row) {
        Position {
            watch: number(row, "watch"),
            ..Position::default()
        }
    } else {
        Position::from_value(row)
    }
}

fn replay_inventory(
    mut snapshot: Position,
    entries: &mut [(usize, Purchase)],
) -> Result<Position, &'static str> {
    if entries.is_empty() {
        return Ok(snapshot);
    }
    // Same timestamp: process buys before sells so intra-second/minute buy-then-sell never falsely oversells.
    entries.sort_by_key(|(idx, e)| (e.stamp, e.side == Side::Sell, *idx));
    let mut qty = snapshot.quantity.unwrap_or_default();
    let mut basis = if qty > 0.0 {
        snapshot
            .cost
            .filter(|cost| *cost > 0.0)
            .or_else(|| snapshot.average.map(|avg| avg * qty))
    } else {
        Some(0.0)
    };
    let mut realized = Some(0.0);
    let mut realized_incomplete = false;
    for (_, trade) in entries.iter() {
        let change = trade.position_delta();
        if trade.side == Side::Buy {
            qty += change;
            basis = basis.map(|cost| cost + trade.total());
        } else {
            let sold = -change;
            let tolerance = qty.max(sold) * 16.0 * f64::EPSILON;
            if qty <= 0.0 || sold - qty > tolerance {
                return Err("卖出时的账户持币数量不足，请核对原始持仓、账户或成交时间");
            }
            let remaining = if sold >= qty || qty - sold <= tolerance {
                0.0
            } else {
                qty - sold
            };
            // Avoid catastrophic cancellation (1.0 - remaining / qty) on small partial sells.
            let ratio = if remaining == 0.0 {
                1.0
            } else {
                (sold / qty).clamp(0.0, 1.0)
            };
            if let Some(total) = basis {
                let consumed = total * ratio;
                realized = realized.map(|profit| profit + trade.total() - consumed);
                basis = Some(if remaining > 0.0 {
                    (total - consumed).max(0.0)
                } else {
                    0.0
                });
            } else {
                realized = None;
                realized_incomplete = true;
            }
            qty = remaining;
        }
    }
    snapshot.quantity = Some(qty);
    snapshot.cost = basis;
    snapshot.average = basis.filter(|_| qty > 0.0).map(|cost| cost / qty);
    snapshot.realized = realized;
    snapshot.realized_incomplete = realized_incomplete;
    Ok(snapshot)
}

pub fn ensure_inventory(row: &Value) -> Result<(), &'static str> {
    let entries: Vec<_> = purchase_rows(row).collect();
    if entries.iter().all(|(_, entry)| entry.side == Side::Buy) {
        return Ok(());
    }
    let mut buckets: [Vec<(usize, Purchase)>; 5] = Default::default();
    for item in entries {
        if let Some(slot) = account_index(&item.1.account) {
            buckets[slot].push(item);
        }
    }
    for (slot, account) in std::iter::once("").chain(ACCOUNTS).enumerate() {
        if !buckets[slot].is_empty() {
            replay_inventory(starting_position_typed(row, account), &mut buckets[slot])?;
        }
    }
    Ok(())
}

pub fn has_trade(row: &Value, target: &Purchase) -> bool {
    purchases(row).any(|trade| trade.fill_key() == target.fill_key())
}

pub fn ensure_trade_asset(config: &mut Value, asset: &str, side: Side) -> Result<(), &'static str> {
    if config.get(asset).is_none() && side == Side::Buy && valid_asset(asset) {
        config[asset] = if asset == "USDT" {
            json!({"quote_currency": "CNY"})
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

pub fn tracked_position_typed(row: &Value, account: &str) -> Position {
    let base = starting_position_typed(row, account);
    let mut entries: Vec<_> = purchase_rows(row)
        .filter(|(_, entry)| entry.account == account)
        .collect();
    replay_inventory(base, &mut entries).unwrap_or(base)
}

#[cfg(test)]
pub fn tracked_position(row: &Value, account: &str) -> Value {
    tracked_position_typed(row, account).to_value()
}

pub fn account_quantities(row: &Value) -> impl Iterator<Item = (&'static str, Value, f64)> + '_ {
    ACCOUNTS.into_iter().filter_map(move |account| {
        let record = account_record(row, account);
        Some((account, record.clone(), base_quantity(&record)?))
    })
}

#[cfg(test)]
pub fn quantity(row: &Value) -> Option<f64> {
    shown_position_typed(row, "").quantity
}

fn aggregate_all_accounts(row: &Value, per_account: &[Position; 5]) -> Position {
    let total: f64 = per_account.iter().filter_map(|p| p.quantity).sum();
    let basis = per_account
        .iter()
        .filter_map(|p| Some((p, p.quantity?)))
        .filter(|(_, qty)| *qty > 0.0)
        .try_fold(0.0, |sum, (p, qty)| {
            Some(
                sum + p
                    .cost
                    .filter(|cost| *cost > 0.0)
                    .or_else(|| p.average.map(|avg| avg * qty))?,
            )
        });
    let mut realized_sum = 0.0;
    let mut has_realized = false;
    let mut realized_incomplete = false;
    for p in per_account {
        if let Some(r) = p.realized {
            realized_sum += r;
            has_realized = true;
        }
        realized_incomplete |= p.realized_incomplete;
    }
    Position {
        quantity: Some(total),
        watch: number(row, "watch"),
        cost: basis,
        average: basis.filter(|_| total > 0.0).map(|cost| cost / total),
        realized: has_realized.then_some(realized_sum),
        realized_incomplete,
    }
}

#[cfg(test)]
pub fn shown_position_typed(row: &Value, account: &str) -> Position {
    if !account.is_empty() {
        return tracked_position_typed(row, account);
    }
    let all_trades: Vec<_> = purchase_rows(row).collect();
    if all_trades.is_empty() && !has_any_account_quantity(row) {
        return Position::from_value(row);
    }
    let mut buckets: [Vec<(usize, Purchase)>; 5] = Default::default();
    for item in all_trades {
        if let Some(slot) = account_index(&item.1.account) {
            buckets[slot].push(item);
        }
    }
    let mut per_account = [Position::default(); 5];
    for (slot, acc) in std::iter::once("").chain(ACCOUNTS).enumerate() {
        let base = starting_position_typed(row, acc);
        per_account[slot] = replay_inventory(base, &mut buckets[slot]).unwrap_or(base);
    }
    aggregate_all_accounts(row, &per_account)
}

#[cfg(test)]
pub fn shown_position(row: &Value, account: &str) -> Value {
    shown_position_typed(row, account).to_value()
}

#[cfg(test)]
pub fn pnl(row: &Value, price: Option<f64>) -> Option<(f64, f64)> {
    let (price, average, qty) = (
        price?,
        number(row, "average").filter(|v| *v > 0.0)?,
        quantity(row)?,
    );
    Some(((price - average) * qty, price / average - 1.0))
}

/// Precomputed read-model cache rebuilt only when `config` changes.
/// Makes per-frame UI rendering O(1) with zero JSON cloning/sorting.
#[derive(Clone, Debug, Default)]
pub struct AssetCache {
    pub all: Position,
    pub per_account: [Position; 5],
    pub has_in_account: [bool; 4],
    pub has_account_qty: [bool; 4],
    pub has_trades_in_account: [bool; 5],
}

#[derive(Clone, Debug, Default)]
pub struct PortfolioCache {
    pub assets: Vec<String>,
    pub entries: HashMap<String, AssetCache>,
    pub legacy_balances: [Option<f64>; 4],
}

impl PortfolioCache {
    pub fn rebuild(&mut self, config: &Value) {
        self.assets = assets(config);
        self.entries.clear();
        self.legacy_balances = ACCOUNTS.map(|acc| number(&config["_balances"], acc));

        for asset in &self.assets {
            let row = &config[asset];
            let mut buckets: [Vec<(usize, Purchase)>; 5] = Default::default();
            let mut has_trades = false;
            for item in purchase_rows(row) {
                has_trades = true;
                if let Some(slot) = account_index(&item.1.account) {
                    buckets[slot].push(item);
                }
            }
            let has_trades_in_account = std::array::from_fn(|i| !buckets[i].is_empty());
            let has_account_qty =
                ACCOUNTS.map(|acc| Position::from_account_ref(row, acc).quantity.is_some());
            let has_in_account = std::array::from_fn(|i| {
                let acc = ACCOUNTS[i];
                let non_empty_record = row
                    .get("accounts")
                    .and_then(|a| a.get(acc))
                    .is_some_and(|v| {
                        v.is_number() || v.as_object().is_some_and(|o| !o.is_empty())
                    });
                non_empty_record
                    || has_trades_in_account[i + 1]
                    || (asset == "USDT" && self.legacy_balances[i].is_some())
            });

            let mut per_account = [Position::default(); 5];
            for (slot, acc) in std::iter::once("").chain(ACCOUNTS).enumerate() {
                let base = starting_position_typed(row, acc);
                per_account[slot] = replay_inventory(base, &mut buckets[slot]).unwrap_or(base);
            }
            let all = if !has_trades && !has_account_qty.iter().any(|&v| v) {
                Position::from_value(row)
            } else {
                aggregate_all_accounts(row, &per_account)
            };

            self.entries.insert(
                asset.clone(),
                AssetCache {
                    all,
                    per_account,
                    has_in_account,
                    has_account_qty,
                    has_trades_in_account,
                },
            );
        }
    }

    pub fn scoped_assets(&self, view: &str) -> Vec<String> {
        if view.is_empty() {
            return self.assets.clone();
        }
        let Some(acc_idx) = ACCOUNTS.iter().position(|&a| a == view) else {
            return Vec::new();
        };
        self.assets
            .iter()
            .filter(|asset| {
                self.entries
                    .get(*asset)
                    .is_some_and(|entry| entry.has_in_account[acc_idx])
            })
            .cloned()
            .collect()
    }

    pub fn record(&self, asset: &str, view: &str) -> Position {
        let Some(entry) = self.entries.get(asset) else {
            return Position::default();
        };
        if view.is_empty() {
            return entry.all;
        }
        let Some(slot) = account_index(view) else {
            return Position::default();
        };
        let mut pos = entry.per_account[slot];
        if asset == "USDT" && pos.quantity.is_none() && slot >= 1 {
            pos.quantity = self.legacy_balances[slot - 1];
        }
        pos
    }

    pub fn portfolio(
        &self,
        prices: &HashMap<String, f64>,
        rate: Option<f64>,
    ) -> (Option<f64>, usize, usize) {
        let rate = rate.or_else(|| prices.get("USDT").copied());
        let (mut total, mut valued, mut missing) = (0.0, 0, 0);
        let mut usdt_counted = false;

        let usdt_entry = self.entries.get("USDT");
        let covered = usdt_entry.map(|e| e.has_account_qty).unwrap_or([false; 4]);
        let has_covered = covered.iter().any(|&v| v);
        let extra_usdt: f64 = if usdt_entry.and_then(|e| e.all.quantity).is_none() || has_covered {
            self.legacy_balances
                .iter()
                .enumerate()
                .filter(|(i, _)| !covered[*i])
                .filter_map(|(_, v)| *v)
                .sum()
        } else {
            0.0
        };

        let mut account_for = |asset: &str, qty: f64| {
            let unit = if qty == 0.0 {
                Some(0.0)
            } else if asset == "USDT" {
                prices.get("USDT").copied().or(rate)
            } else {
                prices.get(asset).zip(rate).map(|(p, r)| p * r)
            };
            if let Some(unit) = unit {
                total += qty * unit;
                valued += 1;
            } else {
                missing += 1;
            }
        };

        for asset in &self.assets {
            let Some(entry) = self.entries.get(asset) else {
                continue;
            };
            if asset == "USDT" {
                if let Some(qty) = entry.all.quantity {
                    account_for("USDT", qty + extra_usdt);
                    usdt_counted = true;
                }
            } else if let Some(qty) = entry.all.quantity {
                account_for(asset, qty);
            }
        }
        if !usdt_counted && extra_usdt > 0.0 {
            account_for("USDT", extra_usdt);
        }
        ((valued != 0).then_some(total), valued, missing)
    }

    /// Returns `(asset, cny_value)` pairs for priced holdings with positive value, sorted descending.
    pub fn portfolio_breakdown(
        &self,
        prices: &HashMap<String, f64>,
        rate: Option<f64>,
    ) -> Vec<(String, f64)> {
        let rate = rate.or_else(|| prices.get("USDT").copied());
        let usdt_entry = self.entries.get("USDT");
        let covered = usdt_entry.map(|e| e.has_account_qty).unwrap_or([false; 4]);
        let has_covered = covered.iter().any(|&v| v);
        let extra_usdt: f64 = if usdt_entry.and_then(|e| e.all.quantity).is_none() || has_covered {
            self.legacy_balances
                .iter()
                .enumerate()
                .filter(|(i, _)| !covered[*i])
                .filter_map(|(_, v)| *v)
                .sum()
        } else {
            0.0
        };
        let mut items = Vec::with_capacity(self.assets.len() + 1);
        let mut usdt_counted = false;
        let mut push_asset = |asset: &str, qty: f64| {
            if qty <= 0.0 {
                return;
            }
            let unit = if asset == "USDT" {
                prices.get("USDT").copied().or(rate)
            } else {
                prices.get(asset).zip(rate).map(|(p, r)| p * r)
            };
            if let Some(val) = unit.map(|u| qty * u).filter(|v| v.is_finite() && *v > 0.0) {
                items.push((asset.to_owned(), val));
            }
        };
        for asset in &self.assets {
            let Some(entry) = self.entries.get(asset) else {
                continue;
            };
            if asset == "USDT" {
                if let Some(qty) = entry.all.quantity {
                    push_asset("USDT", qty + extra_usdt);
                    usdt_counted = true;
                }
            } else if let Some(qty) = entry.all.quantity {
                push_asset(asset, qty);
            }
        }
        if !usdt_counted && extra_usdt > 0.0 {
            push_asset("USDT", extra_usdt);
        }
        items.sort_by(|a, b| b.1.total_cmp(&a.1));
        items
    }
}

#[cfg(test)]
pub fn portfolio(
    config: &Value,
    prices: &HashMap<String, f64>,
    rate: Option<f64>,
) -> (Option<f64>, usize, usize) {
    let mut cache = PortfolioCache::default();
    cache.rebuild(config);
    cache.portfolio(prices, rate)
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
        let rows: Vec<_> = purchase_rows(&config["BTC"]).map(|(i, _)| i).collect();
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
        let mut config =
            json!({"BTC":{"quantity":1,"average":58000},"ETH":{"accounts":{"Gate":{"quantity":2}}}});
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

    #[test]
    fn same_timestamp_buy_precedes_sell_and_missing_cost_does_not_wipe_other_accounts_realized() {
        let config = json!({
            "BTC": {
                "accounts": {
                    "Binance": {"quantity": 1, "average": 50},
                    "OKX": {"quantity": 1}
                },
                "purchases": [
                    {"account": "Gate", "side": "sell", "stamp": 100, "quantity": 1, "price": 70, "fee": 0},
                    {"account": "Gate", "side": "buy", "stamp": 100, "quantity": 1, "price": 60, "fee": 0},
                    {"account": "Binance", "side": "sell", "stamp": 200, "quantity": 1, "price": 80, "fee": 0},
                    {"account": "OKX", "side": "sell", "stamp": 200, "quantity": 0.5, "price": 80, "fee": 0}
                ]
            },
            "_balances": {"Gate": -999}
        });
        assert!(ensure_inventory(&config["BTC"]).is_ok());
        let all = shown_position_typed(&config["BTC"], "");
        // Gate realized = +10, Binance realized = +30 => +40 preserved even though OKX lacks cost basis.
        assert_eq!(all.realized, Some(40.0));
        assert!(all.realized_incomplete);
        // Negative legacy balance must be ignored.
        let (val, count, _) = portfolio(&config, &[("BTC".into(), 100.0)].into(), Some(7.0));
        assert_eq!(count, 1);
        assert!((val.unwrap() - 350.0).abs() < 1e-9);
    }
}
