use crate::model::{self, Purchase};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::Write,
    path::Path,
};

const FORMAT: &str = "virtual-diary/trades/1";

pub fn legacy_id(index: usize, p: &Purchase) -> String {
    format!(
        "old:{index}:{}:{}:{}:{:x}:{:x}",
        p.account,
        p.side.label(),
        p.stamp,
        p.quantity.to_bits(),
        p.price.to_bits()
    )
}

fn identity(raw: &Value, index: usize, p: &Purchase) -> String {
    raw["trade_id"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| legacy_id(index, p))
}

fn archive(config: &Value) -> Value {
    let mut records = Vec::new();
    for asset in model::assets(config) {
        let row = &config[&asset];
        for (i, p) in model::purchase_rows(row) {
            let id = identity(&row["purchases"][i], i, &p);
            records.push(json!({"asset":asset,"id":id,"trade":model::purchase_value(p)}));
        }
    }
    json!({"format":FORMAT,"records":records})
}

pub fn export(config: &Value, path: &Path) -> Result<usize, String> {
    let data = archive(config);
    let count = data["records"].as_array().unwrap().len();
    if count == 0 {
        return Err("没有可以导出的成交记录".into());
    }
    let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or("无效的导出位置")?)
        .map_err(|e| e.to_string())?;
    serde_json::to_writer_pretty(&mut file, &data).map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())?;
    file.persist(path).map_err(|e| e.to_string())?;
    Ok(count)
}

struct Item {
    asset: String,
    id: String,
    trade: Purchase,
    replace: Option<usize>,
}
pub struct Plan {
    items: Vec<Item>,
}

impl Plan {
    pub fn counts(&self) -> (usize, usize) {
        let conflicts = self.items.iter().filter(|i| i.replace.is_some()).count();
        (self.items.len() - conflicts, conflicts)
    }
    pub fn conflicts(&self) -> impl Iterator<Item = String> + '_ {
        self.items.iter().filter(|i| i.replace.is_some()).map(|i| {
            format!(
                "{} · {} · {} · {} · 数量 {} · 单价 {}",
                i.asset,
                model::account_label(&i.trade.account),
                crate::beijing(i.trade.stamp, "%Y-%m-%d %H:%M:%S"),
                i.trade.side.label(),
                i.trade.quantity,
                i.trade.price
            )
        })
    }
    pub fn apply(&self, config: &Value, overwrite: bool) -> Result<Value, String> {
        let mut next = config.clone();
        let mut changed = HashSet::new();
        for item in &self.items {
            if !overwrite && item.replace.is_some() {
                continue;
            }
            model::ensure_trade_asset(&mut next, &item.asset, model::Side::Buy)?;
            let row = &mut next[&item.asset];
            let entries = row
                .as_object_mut()
                .ok_or("币种数据异常")?
                .entry("purchases")
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .ok_or("成交记录格式异常")?;
            let mut value = model::purchase_value(item.trade.clone());
            value["trade_id"] = json!(item.id);
            if let Some(index) = item.replace {
                let entry = entries
                    .get_mut(index)
                    .and_then(Value::as_object_mut)
                    .ok_or("本机记录已变化，请重新导入")?;
                entry.extend(value.as_object().unwrap().clone());
            } else {
                entries.push(value);
            }
            changed.insert(&item.asset);
        }
        for asset in changed {
            model::ensure_inventory(&next[asset])
                .map_err(|e| format!("{asset}：{e}。请核对成交顺序及期初持仓"))?;
        }
        Ok(next)
    }
}

pub fn read(config: &Value, path: &Path) -> Result<Plan, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let data: Value = serde_json::from_reader(std::io::BufReader::new(file))
        .map_err(|e| format!("成交文件解析失败：{e}"))?;
    prepare(config, &data)
}

fn prepare(config: &Value, data: &Value) -> Result<Plan, String> {
    if data["format"] != FORMAT {
        return Err("请选择虚拟日记导出的成交明细 JSON".into());
    }
    let rows = data["records"]
        .as_array()
        .filter(|r| !r.is_empty())
        .ok_or("文件没有成交明细")?;
    let mut items = Vec::with_capacity(rows.len());
    let mut incoming = HashSet::new();
    for (i, row) in rows.iter().enumerate() {
        let err = || format!("第 {} 条成交记录无效", i + 1);
        let asset = row["asset"]
            .as_str()
            .filter(|a| model::valid_asset(a))
            .ok_or_else(err)?;
        let id = row["id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .ok_or_else(err)?;
        let raw = &row["trade"];
        if !matches!(raw["side"].as_str(), Some("buy" | "sell"))
            || !raw["fee_in_base"].is_boolean()
            || !raw["fee_estimated"].is_boolean()
            || !raw
                .get("cost_override")
                .is_some_and(|v| v.is_null() || v.as_f64().is_some_and(|n| n > 0.0))
        {
            return Err(err());
        }
        let trade = model::decode_purchase(raw).ok_or_else(err)?;
        if !incoming.insert((asset.to_owned(), id.to_owned())) {
            return Err(format!("文件内成交编号重复（第 {} 条），请重新导出", i + 1));
        }
        items.push(Item {
            asset: asset.into(),
            id: id.into(),
            trade,
            replace: None,
        });
    }
    let mut ids = HashMap::new();
    let mut fills = HashMap::<_, VecDeque<usize>>::new();
    for asset in model::assets(config) {
        let row = &config[&asset];
        for (index, p) in model::purchase_rows(row) {
            let id = identity(&row["purchases"][index], index, &p);
            if ids.insert((asset.clone(), id.clone()), index).is_some() {
                return Err("本机存在重复成交编号，请核对明细".into());
            }
            // Reserve exact ID matches before checking fills copied or entered independently.
            if !incoming.contains(&(asset.clone(), id)) {
                let (account, side, stamp, qty, price) = p.fill_key();
                fills
                    .entry((asset.clone(), account.to_owned(), side, stamp, qty, price))
                    .or_default()
                    .push_back(index);
            }
        }
    }
    for i in &mut items {
        let (account, side, stamp, qty, price) = i.trade.fill_key();
        i.replace = ids
            .get(&(i.asset.clone(), i.id.clone()))
            .copied()
            .or_else(|| {
                fills
                    .get_mut(&(i.asset.clone(), account.to_owned(), side, stamp, qty, price))
                    .and_then(VecDeque::pop_front)
            });
    }
    Ok(Plan { items })
}

#[cfg(any(windows, target_os = "macos"))]
pub fn pick(exporting: bool) -> Option<std::path::PathBuf> {
    let dialog = rfd::FileDialog::new().add_filter("成交明细 JSON", &["json"]);
    if exporting {
        dialog
            .set_file_name(format!(
                "虚拟日记-成交明细-{}.json",
                chrono::Local::now().format("%Y%m%d-%H%M%S")
            ))
            .save_file()
    } else {
        dialog.pick_file()
    }
}
#[cfg(not(any(windows, target_os = "macos")))]
pub fn pick(_: bool) -> Option<std::path::PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_merges_only_confirmed_changes_and_replays_holdings() {
        let buy = json!({"account":"OKX","stamp":10,"quantity":2.0,"price":100.0,"fee":0.0});
        let sell = json!({"account":"OKX","side":"sell","stamp":11,"quantity":1.0,"price":120.0,"fee":0.0});
        let old = json!({"BTC":{"purchases":[buy]}});
        let dst = prepare(&json!({}), &archive(&old))
            .unwrap()
            .apply(&json!({}), false)
            .unwrap();
        let mut edited = old.clone();
        let mut trade = model::purchase_at(&old["BTC"], 0).unwrap();
        trade.quantity = 3.0;
        model::update_purchase(&mut edited, "BTC", 0, trade).unwrap();
        edited["BTC"]["purchases"]
            .as_array_mut()
            .unwrap()
            .push(sell);
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("trades.json");
        assert_eq!(export(&edited, &file).unwrap(), 2);
        let plan = read(&dst, &file).unwrap();
        assert_eq!(plan.counts(), (1, 1));
        for (overwrite, quantity) in [(false, 1.0), (true, 2.0)] {
            let merged = plan.apply(&dst, overwrite).unwrap();
            assert_eq!(
                model::tracked_position_typed(&merged["BTC"], "OKX").quantity,
                Some(quantity)
            );
            assert_eq!(read(&merged, &file).unwrap().counts(), (0, 2));
        }
        let mut broken = archive(&edited);
        broken["records"][1]["trade"]["quantity"] = json!(99);
        assert!(prepare(&dst, &broken).unwrap().apply(&dst, true).is_err());
        assert_eq!(model::purchases(&dst["BTC"]).count(), 1);
    }
}
