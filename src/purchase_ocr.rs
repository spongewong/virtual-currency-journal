use crate::model::Side;
use chrono::{Duration, NaiveDateTime};
use std::process::Command;

#[derive(Debug)]
pub struct Receipt {
    pub asset: String,
    pub side: Side,
    pub account: Option<&'static str>,
    pub quantity: Option<String>,
    pub price: Option<String>,
    pub fee: Option<String>,
    pub total: Option<String>,
    pub date: Option<String>,
    pub assumed_beijing: bool,
    pub other_fee_currency: bool,
}

pub struct Import {
    pub receipts: Vec<Receipt>,
    pub skipped: usize,
    pub is_list: bool,
}

pub fn capture() -> Result<Option<Import>, &'static str> {
    let Some(output) = native_ocr()? else {
        return Ok(None);
    };
    match output.status.code() {
        Some(0) => {
            let text = String::from_utf8(output.stdout).map_err(|_| "图片识别文字读取失败")?;
            if text.trim().is_empty() {
                Ok(None)
            } else {
                extract_image_text(&text).map(Some)
            }
        }
        Some(3) => Err("系统缺少 OCR 语言。请在 Windows 语言设置中安装截图对应的文字识别语言。"),
        Some(5) => Err("图片超过 30 MB，请先裁剪订单详情。"),
        Some(6) => Err("图片没有识别到文字，请选择清晰的订单截图。"),
        _ => Err("本机无法读取这张图片，请尝试 PNG 或 JPG。"),
    }
}

fn extract_image_text(text: &str) -> Result<Import, &'static str> {
    let text = text.replace("\r\n", "\n");
    let (detail, table) = text
        .split_once("\n===OCR TABLE===\n")
        .unwrap_or((&text, &text));
    match extract_table(&normalize(table)) {
        Some(result) => result,
        None => extract(detail).map(|receipt| Import {
            receipts: vec![receipt],
            skipped: 0,
            is_list: false,
        }),
    }
}

#[cfg(windows)]
fn native_ocr() -> Result<Option<std::process::Output>, &'static str> {
    use std::os::windows::{ffi::OsStringExt, process::CommandExt};
    use windows_sys::Win32::UI::{
        Controls::Dialogs::{
            CommDlgExtendedError, GetOpenFileNameW, OFN_DONTADDTORECENT, OFN_EXPLORER,
            OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
        },
        WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId},
    };
    let mut file = vec![0_u16; 32768];
    let title: Vec<u16> = "选择现货成交截图\0".encode_utf16().collect();
    let filter: Vec<u16> = "图片\0*.png;*.jpg;*.jpeg;*.bmp;*.tif;*.tiff\0\0"
        .encode_utf16()
        .collect();
    // The synchronous file dialog does not retain pointers to these buffers.
    let selected = unsafe {
        let mut options: OPENFILENAMEW = std::mem::zeroed();
        let foreground = GetForegroundWindow();
        let mut process = 0;
        if !foreground.is_null() {
            GetWindowThreadProcessId(foreground, &mut process);
            if process == std::process::id() {
                options.hwndOwner = foreground;
            }
        }
        options.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        options.lpstrFile = file.as_mut_ptr();
        options.nMaxFile = file.len() as u32;
        options.lpstrTitle = title.as_ptr();
        options.lpstrFilter = filter.as_ptr();
        options.nFilterIndex = 1;
        options.Flags = OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT;
        if GetOpenFileNameW(&mut options) == 0 {
            if CommDlgExtendedError() != 0 {
                return Err("无法打开图片选择器");
            }
            return Ok(None);
        }
        let end = file
            .iter()
            .position(|&character| character == 0)
            .unwrap_or(file.len());
        std::ffi::OsString::from_wide(&file[..end])
    };
    let root = std::env::var_os("SystemRoot").ok_or("找不到 Windows 图片识别组件")?;
    let shell =
        std::path::PathBuf::from(root).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    Command::new(shell)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("purchase_ocr.ps1"),
        ])
        .env("DIARY_OCR_IMAGE", selected)
        .creation_flags(0x08000000)
        .output()
        .map(Some)
        .map_err(|_| "找不到 Windows 图片识别组件")
}

#[cfg(target_os = "macos")]
fn native_ocr() -> Result<Option<std::process::Output>, &'static str> {
    let helper = std::env::current_exe()
        .map_err(|_| "找不到 macOS 图片识别组件")?
        .with_file_name("purchase-ocr");
    Command::new(helper)
        .output()
        .map(Some)
        .map_err(|_| "找不到 macOS 图片识别组件，请使用安装版。")
}

#[cfg(not(any(windows, target_os = "macos")))]
fn native_ocr() -> Result<Option<std::process::Output>, &'static str> {
    Err("图片识别适用于 Windows 和 macOS。")
}

const QUANTITY: &[&str] = &[
    "实际成交数量",
    "已成交数量",
    "成交数量",
    "已成交量",
    "成交量",
    "成交數量",
    "已成交數量",
    "EXECUTED QUANTITY",
    "EXECUTED QTY",
    "FILLED QUANTITY",
    "FILLED QTY",
    "FILLED AMOUNT",
];
const PRICE: &[&str] = &[
    "实际成交单价",
    "成交单价",
    "成交單價",
    "平均成交价格",
    "平均成交价",
    "成交均价",
    "成交价格",
    "成交價",
    "成交均價",
    "成交价",
    "AVERAGE FILLED PRICE",
    "AVERAGE EXECUTION PRICE",
    "AVERAGE PRICE",
    "AVG PRICE",
    "EXECUTION PRICE",
    "FILLED PRICE",
    "FILL PRICE",
];
const FEE: &[&str] = &[
    "成交手续费",
    "交易手续费",
    "手續費",
    "手续费",
    "TRADING FEE",
    "FEE",
];
const BUY_TOTAL: &[&str] = &[
    "实际支付金额",
    "实际支付",
    "实付金额",
    "总支出",
    "實付金額",
    "TOTAL PAID",
    "TOTAL COST",
];
const SELL_TOTAL: &[&str] = &[
    "实际到账",
    "实际到账金额",
    "實際到帳",
    "净到账",
    "净收入",
    "NET PROCEEDS",
    "TOTAL RECEIVED",
    "NET RECEIVED",
];
const DATE: &[&str] = &[
    "成交时间",
    "完成时间",
    "交易时间",
    "成交時間",
    "交易時間",
    "FILLED AT",
    "EXECUTION TIME",
    "TRADE TIME",
    "FILL TIME",
    "COMPLETED AT",
];

fn normalize(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{3000}' | '\u{00a0}' => ' ',
            '\u{ff01}'..='\u{ff5e}' => char::from_u32(c as u32 - 0xfee0)
                .unwrap_or(c)
                .to_ascii_uppercase(),
            _ => c.to_ascii_uppercase(),
        })
        .collect()
}

fn side(text: &str) -> Option<Side> {
    let word = |value| {
        text.split(|c: char| !c.is_ascii_alphabetic())
            .any(|word| word == value)
    };
    let compact: String = text.split_whitespace().collect();
    let buy = word("BUY") || word("BOUGHT") || compact.contains("买入") || compact.contains("買入");
    let sell = word("SELL") || word("SOLD") || compact.contains("卖出") || compact.contains("賣出");
    match (buy, sell) {
        (true, false) => Some(Side::Buy),
        (false, true) => Some(Side::Sell),
        _ => None,
    }
}

fn extract_table(text: &str) -> Option<Result<Import, &'static str>> {
    let rows: Vec<Vec<_>> = text
        .lines()
        .map(|line| line.split(['\t', '|']).map(str::trim).collect())
        .collect();
    let matches = |text: &str, labels: &[&str]| {
        let compact: String = text.split_whitespace().collect();
        labels.iter().any(|label| compact == label.replace(' ', ""))
    };
    let (header_index, header, columns) = rows.iter().enumerate().find_map(|(index, header)| {
        let col = |labels: &[&str]| header.iter().position(|cell| matches(cell, labels));
        let direction = col(&[
            "方向",
            "买卖方向",
            "買賣方向",
            "买卖",
            "買賣",
            "SIDE",
            "DIRECTION",
        ])?;
        let pair = col(&[
            "交易对",
            "交对",
            "交易對",
            "币对",
            "幣對",
            "交易品种",
            "PAIR",
            "SYMBOL",
            "TRADING PAIR",
            "INSTRUMENT",
        ])?;
        let columns = [
            col(DATE).or_else(|| col(&["时间", "時間", "TIME", "DATE"]))?,
            pair,
            direction,
            col(QUANTITY)?,
            col(PRICE)?,
        ];
        Some((index, header, columns))
    })?;
    let [date_index, pair_index, side_index, quantity_index, price_index] = columns;
    let col = |labels: &[&str]| header.iter().position(|cell| matches(cell, labels));
    let status = col(&["状态", "狀態", "订单状态", "STATUS", "ORDER STATUS"]);
    let market = col(&[
        "市场",
        "市場",
        "类型",
        "交易类型",
        "交类型",
        "交易類型",
        "MARKET",
        "MARKET TYPE",
        "TYPE",
    ]);
    let fee_index = col(FEE);
    let buy_total = col(BUY_TOTAL);
    let sell_total = col(SELL_TOTAL);
    let compact: String = text.split_whitespace().collect();
    let spot = compact.contains("现货") || compact.contains("現貨") || compact.contains("SPOT");
    let derivative = [
        "合约",
        "合約",
        "永续",
        "永續",
        "杠杆",
        "槓桿",
        "FUTURES",
        "PERPETUAL",
        "MARGIN",
    ]
    .iter()
    .any(|term| compact.contains(term));
    let history = [
        "成交历史",
        "成交歷史",
        "成交记录",
        "成交記錄",
        "成交明细",
        "成交明細",
        "TRADEHISTORY",
        "SPOTTRADES",
        "FILLHISTORY",
    ]
    .iter()
    .any(|term| compact.contains(term));
    if (market.is_none() && (!spot || derivative)) || (status.is_none() && !history) {
        return Some(Err(
            "请保留现货成交历史标题，或列表中的交易类型和已成交状态。",
        ));
    }
    let heading = text
        .lines()
        .take(header_index)
        .collect::<Vec<_>>()
        .join("\n");
    let account = identify_account(&heading);
    let mut receipts = Vec::new();
    let mut skipped = 0;
    for cells in rows.iter().skip(header_index + 1).take(250) {
        let cell = |index| cells.get(index).copied().unwrap_or("");
        let direction = side(cell(side_index));
        let date = read_date(cell(date_index));
        if direction.is_none() && date.is_none() {
            continue;
        }
        let parse = || {
            if cells.len() != header.len()
                || market.is_some_and(|i| !matches(cell(i), &["现货", "現貨", "SPOT"]))
                || status.is_some_and(|i| {
                    !matches(
                        cell(i),
                        &[
                            "已成交",
                            "全部成交",
                            "完全成交",
                            "已完成",
                            "FILLED",
                            "COMPLETED",
                        ],
                    )
                })
            {
                return None;
            }
            let side = direction?;
            let (asset, quote) = pair(cell(pair_index)).ok()?;
            let (date, assumed_beijing) = date?;
            let quantity =
                numeric(cell(quantity_index), Some(&asset), true).filter(|n| n != "0")?;
            let price = numeric(cell(price_index), Some(&quote), true).filter(|n| n != "0")?;
            let raw_fee = fee_index.map(cell).unwrap_or("");
            let fee = numeric(raw_fee, Some(&quote), false);
            let other_fee_currency = !raw_fee.is_empty() && fee.is_none();
            let total = match side {
                Side::Buy => buy_total,
                Side::Sell => sell_total,
            }
            .and_then(|i| numeric(cell(i), Some(&quote), true));
            Some(Receipt {
                asset,
                side,
                account,
                quantity: Some(quantity),
                price: Some(price),
                fee,
                total,
                date: Some(date),
                assumed_beijing,
                other_fee_currency,
            })
        };
        if let Some(receipt) = parse() {
            receipts.push(receipt);
        } else {
            skipped += 1;
        }
    }
    Some(if receipts.is_empty() {
        Err("列表中未识别到完整且已成交的现货记录。")
    } else {
        Ok(Import {
            receipts,
            skipped,
            is_list: true,
        })
    })
}

fn extract(text: &str) -> Result<Receipt, &'static str> {
    let normalized = normalize(text);
    let lines: Vec<_> = normalized
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.len() > 160 {
        return Err("请裁剪为一笔现货成交详情或一张完整的成交列表。");
    }
    let compact = normalized.split_whitespace().collect::<String>();
    let word = |value: &str| {
        normalized
            .split(|c: char| !c.is_ascii_alphabetic())
            .any(|word| word == value)
    };
    let contains = |terms: &[&str]| terms.iter().any(|term| compact.contains(term));
    let spot = word("SPOT") || contains(&["现货", "現貨"]);
    let side = side(&normalized).ok_or("截图的现货买卖方向不明确。")?;
    if !spot
        || word("FUTURES")
        || word("PERPETUAL")
        || word("MARGIN")
        || contains(&[
            "合约", "合約", "永续", "永續", "杠杆", "槓桿", "平仓", "開倉",
        ])
    {
        return Err("未能确认是单笔现货成交。请裁剪出交易类型和成交方向。");
    }
    let completed = lines.iter().any(|line| {
        matches!(
            *line,
            "FILLED" | "COMPLETED" | "已成交" | "全部成交" | "完全成交" | "已完成"
        )
    }) || contains(&[
        "状态:已成交",
        "状态:已完成",
        "狀態:已成交",
        "STATUS:FILLED",
        "STATUS:COMPLETED",
        "成交详情",
        "成交詳情",
        "FILLDETAILS",
        "TRADEDETAILS",
        "全部成交",
        "完全成交",
    ]);
    if !completed
        || word("UNFILLED")
        || word("PENDING")
        || word("CANCELED")
        || word("CANCELLED")
        || contains(&["部分成交", "未成交", "已撤销", "已撤單", "PARTIALLYFILLED"])
    {
        return Err("请使用已成交的现货详情，保留成交状态和实际成交数据。");
    }
    let (asset, quote) = pair(&normalized)?;
    unique(
        labeled_values(
            &lines,
            &["订单编号", "订单号", "訂單編號", "ORDER ID", "ORDER NO."],
        )
        .map(str::to_owned),
    )?;
    let positive = |number: &String| number != "0";
    let quantity = unique(
        labeled_values(&lines, QUANTITY)
            .filter_map(|value| numeric(value, Some(&asset), true))
            .filter(positive),
    )?;
    let price = unique(
        labeled_values(&lines, PRICE)
            .filter_map(|value| numeric(value, Some(&quote), true))
            .filter(positive),
    )?;
    if quantity.is_none() && price.is_none() {
        return Err("没有读到实际成交数量或单价，请换一张清晰的成交详情截图。");
    }
    let fee = unique(
        labeled_values(&lines, FEE).filter_map(|value| numeric(value, Some(&quote), false)),
    )?;
    let other_fee_currency = fee.is_none()
        && labeled_values(&lines, FEE).any(|value| numeric(value, None, true).is_some());
    let total_labels = if side == Side::Buy {
        BUY_TOTAL
    } else {
        SELL_TOTAL
    };
    let total = unique(
        labeled_values(&lines, total_labels)
            .filter_map(|value| numeric(value, Some(&quote), true))
            .filter(positive),
    )?;
    let dates: Vec<_> = labeled_values(&lines, DATE).filter_map(read_date).collect();
    let date = unique(dates.iter().map(|(date, _)| date.clone()))?;
    let account = identify_account(&normalized);
    Ok(Receipt {
        asset,
        side,
        account,
        quantity,
        price,
        fee,
        total,
        assumed_beijing: dates.iter().any(|(_, assumed)| *assumed),
        date,
        other_fee_currency,
    })
}

fn identify_account(text: &str) -> Option<&'static str> {
    let compact: String = text.split_whitespace().collect();
    let accounts = [("BINANCE", "Binance"), ("OKX", "OKX"), ("GATE", "Gate")];
    let mut matches = accounts.into_iter().filter(|(tag, _)| {
        text.split(|c: char| !c.is_ascii_alphabetic())
            .any(|word| word == *tag)
            || (*tag == "BINANCE" && compact.contains("币安"))
            || (*tag == "OKX"
                && ["欧易", "歐易", "OKX现货", "OKX現貨", "OKXSPOT", "OKX成交"]
                    .iter()
                    .any(|term| compact.contains(term)))
    });
    matches
        .next()
        .filter(|_| matches.next().is_none())
        .map(|(_, account)| account)
}

fn pair(text: &str) -> Result<(String, String), &'static str> {
    let quote_codes = [
        "USDT", "CNY", "USDC", "FDUSD", "USD", "EUR", "BTC", "ETH", "BNB",
    ];
    let mut compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for separator in ["/", "-", "_"] {
        compact = compact
            .replace(&format!(" {separator}"), separator)
            .replace(&format!("{separator} "), separator);
    }
    let mut pairs = Vec::new();
    for token in
        compact.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '/' | '-' | '_'))
    {
        let Some((base, quote)) = token.split_once(['/', '-', '_']) else {
            continue;
        };
        if quote_codes.contains(&quote)
            && crate::model::valid_asset(base)
            && base.bytes().any(|byte| byte.is_ascii_alphabetic())
        {
            let item = (base.to_owned(), quote.to_owned());
            if !pairs.contains(&item) {
                pairs.push(item);
            }
        }
    }
    if pairs.is_empty() {
        for line in text.lines() {
            let name = line
                .rsplit_once(':')
                .map_or(line, |(_, value)| value)
                .trim();
            if let Some(base) = name.strip_suffix("USDT") {
                if base.len() <= 12
                    && base.bytes().all(|byte| byte.is_ascii_alphanumeric())
                    && base.bytes().any(|byte| byte.is_ascii_alphabetic())
                    && !pairs.iter().any(|(asset, _)| asset == base)
                {
                    pairs.push((base.into(), "USDT".into()));
                }
            }
        }
    }
    let [(asset, quote)] = pairs.as_slice() else {
        return Err("交易对不明确或截图中有多笔记录，请裁剪到一笔成交。");
    };
    let supported = if asset == "USDT" {
        quote == "CNY"
    } else {
        quote == "USDT"
    };
    if !supported {
        return Err("截图计价币种与日记不一致。目前支持币种/USDT 和 USDT/CNY。");
    }
    Ok((asset.clone(), quote.clone()))
}

fn labeled_values<'a>(lines: &'a [&str], labels: &'a [&str]) -> impl Iterator<Item = &'a str> + 'a {
    lines.iter().enumerate().filter_map(move |(i, line)| {
        let value = labels.iter().find_map(|label| after_label(line, label))?;
        if value.is_empty() {
            lines.get(i + 1).copied()
        } else {
            Some(value)
        }
    })
}

fn after_label<'a>(line: &'a str, label: &str) -> Option<&'a str> {
    let mut actual = line.char_indices().filter(|(_, c)| !c.is_whitespace());
    let mut end = 0;
    for expected in label.chars().filter(|c| !c.is_whitespace()) {
        let (index, found) = actual.next()?;
        if found != expected {
            return None;
        }
        end = index + found.len_utf8();
    }
    let rest = &line[end..];
    if label.ends_with(|c: char| c.is_ascii_alphabetic())
        && rest.starts_with(|c: char| c.is_ascii_alphabetic())
    {
        return None;
    }
    Some(rest.trim_start_matches([' ', '\t', ':', '=']))
}

fn numeric(text: &str, unit: Option<&str>, allow_no_unit: bool) -> Option<String> {
    let mut text = text.trim();
    let mut explicit_unit = false;
    if let Some((prefix, rest)) = text
        .strip_prefix('(')
        .and_then(|value| value.split_once(')'))
    {
        if unit != Some(prefix.trim()) {
            return None;
        }
        text = rest.trim_start_matches([' ', '\t', ':', '=']);
        explicit_unit = true;
    }
    let length: usize = text
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '·' | '・' | ',' | ' ' | '\t'))
        .map(char::len_utf8)
        .sum();
    let (raw, suffix) = text.split_at(length);
    if raw
        .split_whitespace()
        .zip(raw.split_whitespace().skip(1))
        .any(|(left, right)| {
            left.ends_with(|c: char| c.is_ascii_digit())
                && right.starts_with(|c: char| c.is_ascii_digit())
        })
    {
        return None;
    }
    let suffix = suffix.trim();
    if let Some(unit) = unit {
        if suffix.is_empty() && !allow_no_unit && !explicit_unit {
            return None;
        }
        if !suffix.is_empty() && suffix != unit {
            return None;
        }
    } else if !suffix.is_empty() && !suffix.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    let number: String = raw
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| if matches!(c, '·' | '・') { '.' } else { c })
        .collect();
    let int = number.split('.').next()?;
    if int.contains(',') && !int.split(',').skip(1).all(|group| group.len() == 3) {
        return None;
    }
    if number
        .split_once('.')
        .is_some_and(|(_, decimal)| decimal.contains(','))
    {
        return None;
    }
    let number = number.replace(',', "");
    let value = number.parse::<f64>().ok()?;
    (0.0..=1e15).contains(&value).then_some(value.to_string())
}

fn read_date(value: &str) -> Option<(String, bool)> {
    let compact: String = value.chars().filter(|c| !c.is_whitespace()).collect();
    let value = compact.as_str();
    let (time, offset, assumed) = if let Some(time) = value
        .strip_suffix("UTC+8")
        .or_else(|| value.strip_suffix("UTC+08:00"))
    {
        (time, 0, false)
    } else if let Some(time) = value
        .strip_suffix("UTC")
        .or_else(|| value.strip_suffix("Z"))
    {
        (time, 8, false)
    } else if let Some(time) = value
        .strip_suffix("北京时间")
        .or_else(|| value.strip_suffix("北京時間"))
    {
        (time, 0, false)
    } else {
        (value, 0, true)
    };
    let compact: String = time
        .chars()
        .filter(|c| !c.is_whitespace() && *c != 'T')
        .map(|c| {
            if matches!(c, '/' | '一' | '—' | '−' | 'ー') {
                '-'
            } else {
                c
            }
        })
        .collect();
    let boundary = compact.find(':')?.checked_sub(2)?;
    let (day, clock) = compact.split_at_checked(boundary)?;
    let time = format!("{day} {clock}");
    let parsed = ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"]
        .into_iter()
        .find_map(|format| NaiveDateTime::parse_from_str(&time, format).ok())?;
    let local = parsed.checked_add_signed(Duration::hours(offset))?;
    let format = if clock.matches(':').count() > 1 {
        "%Y-%m-%d %H:%M:%S"
    } else {
        "%Y-%m-%d %H:%M"
    };
    Some((local.format(format).to_string(), assumed))
}

fn unique(values: impl Iterator<Item = String>) -> Result<Option<String>, &'static str> {
    let mut values = values;
    let first = values.next();
    if values.any(|value| Some(&value) != first.as_ref()) {
        Err("截图存在多组不同的成交数据，请裁剪到一笔成交。")
    } else {
        Ok(first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPOT: &str = "币 安 现 货 订 单\n交 对 ： BTC/USDT\n方 向 ： 买 入\n状 态 ： 已 成 交\n成 交 数 量 ： 0 · 0125 BTC\n成 交 均 价 ： 59 ， 220 · 50 USDT\n手 续 费 ： 0 · 73 USDT\n实 际 支 付 ： 740 · 99 USDT\n成 交 时 间 ： 2026 一 1 2 一 03 10 ： 15 ： 30 UTC+8";

    #[test]
    fn reads_only_labeled_executed_spot_fields() {
        let receipt = extract(SPOT).unwrap();
        assert_eq!(receipt.asset, "BTC");
        assert_eq!(receipt.account, Some("Binance"));
        assert_eq!(receipt.quantity.as_deref(), Some("0.0125"));
        assert_eq!(receipt.price.as_deref(), Some("59220.5"));
        assert_eq!(receipt.fee.as_deref(), Some("0.73"));
        assert_eq!(receipt.total.as_deref(), Some("740.99"));
        assert_eq!(receipt.date.as_deref(), Some("2026-12-03 10:15:30"));
        assert!(!receipt.assumed_beijing);
        let english = "OKX Spot\nTrading pair ETH / USDT\nBuy\nFilled\nFilled quantity\n0.20 ETH\nAverage price: 1850.12 USDT\nFee: 0.02 BNB\nTrade time: 2026-12-03 21:10:01 UTC";
        let receipt = extract(english).unwrap();
        assert_eq!(receipt.asset, "ETH");
        assert_eq!(receipt.price.as_deref(), Some("1850.12"));
        assert_eq!(receipt.date.as_deref(), Some("2026-12-04 05:10:01"));
        assert!(receipt.other_fee_currency && receipt.fee.is_none());
    }

    #[test]
    fn accepts_spot_sales_and_refuses_derivatives_open_orders_and_mixed_details() {
        let sale = SPOT
            .replace("买 入", "卖 出")
            .replace("实 际 支 付", "实 际 到 账");
        let receipt = extract(&sale).unwrap();
        assert_eq!(receipt.side, Side::Sell);
        assert_eq!(receipt.total.as_deref(), Some("740.99"));
        for unsuitable in [
            SPOT.replace("现 货", "合 约"),
            format!("{SPOT}\n卖出"),
            SPOT.replace("已 成 交", "未 成 交"),
            SPOT.replace("已 成 交", "部分成交"),
            format!("{SPOT}\nETH/USDT"),
            format!("{SPOT}\n成交数量: 0.99 BTC"),
            SPOT.replace("BTC/USDT", "BTC/USDC"),
        ] {
            assert!(extract(&unsuitable).is_err());
        }
        let partial = "Gate 现货成交详情\nETH_USDT\n买入\n成交价格 1600 USDT";
        let receipt = extract(partial).unwrap();
        assert!(receipt.quantity.is_none() && receipt.date.is_none());
        assert_eq!(receipt.price.as_deref(), Some("1600"));
    }

    #[test]
    fn only_imports_complete_spot_rows_from_a_mixed_table() {
        let text = "OKX 成交历史\n成交时间|交易对|方向|交易类型|成交单价|成交数量|手续费|状态\n2026-12-03 10:15:01|BTC/USDT|买入|现货|58000|0.125|1 USDT|已成交\n2026-12-03 10:15:02|BTC/USDT|卖出|现货|59000|0.1|0.1 BNB|已成交\n2026-12-03 10:15:03|BTC/USDT|卖出|合约|59000|0.2|1 USDT|已成交\n2026-12-03 10:15:04|BTC/USDT|买入|现货|58000|0.9|1 USDT|未成交";
        let native = format!(
            "detail\r\n===OCR TABLE===\r\n{}",
            text.replace('\n', "\r\n")
        );
        let import = extract_image_text(&native).unwrap();
        assert_eq!(import.skipped, 2);
        assert_eq!(import.receipts.len(), 2);
        assert_eq!(import.receipts[0].side, Side::Buy);
        assert_eq!(import.receipts[1].side, Side::Sell);
        assert_eq!(
            import.receipts[1].date.as_deref(),
            Some("2026-12-03 10:15:02")
        );
        assert_eq!(import.receipts[1].account, Some("OKX"));
        assert!(import.receipts[1].other_fee_currency);
    }
}
