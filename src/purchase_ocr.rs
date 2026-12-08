use crate::model::Side;
use chrono::{Datelike, Duration, NaiveDate, NaiveDateTime, Utc};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::process::Command;

#[derive(Debug)]
pub struct Receipt {
    pub asset: String,
    pub side: Side,
    pub account: Option<&'static str>,
    pub quantity: Option<String>,
    pub price: Option<String>,
    pub fee: Option<String>,
    pub fee_in_base: bool,
    pub total: Option<String>,
    pub date: Option<String>,
    pub assumed_beijing: bool,
    pub other_fee_currency: bool,
}

pub struct Import {
    pub receipts: Vec<Receipt>,
    pub skipped: usize,
    pub is_list: bool,
    pub card_layout: bool,
}

pub enum CaptureTask {
    Screen,
    #[cfg(target_os = "macos")]
    MacFile(std::pin::Pin<Box<dyn std::future::Future<Output = Option<rfd::FileHandle>> + Send>>),
    #[cfg(not(target_os = "macos"))]
    File,
}

// Unified spot/status word lists shared across cards, tables, and single-order detail views.
const DERIVATIVE_TERMS: &[&str] = &[
    "合约", "合約", "永续", "永續", "杠杆", "槓桿", "平仓", "平倉", "开仓", "開倉", "FUTURES",
    "PERPETUAL", "MARGIN", "SWAP",
];
const UNFILLED_TERMS: &[&str] = &[
    "部分成交", "未成交", "未完全成交", "已撤", "已撤销", "已撤單", "已取消", "PARTIALLYFILLED",
    "CANCELLED", "CANCELED", "UNFILLED", "PENDING",
];
const COMPLETED_EXACT: &[&str] = &[
    "已成交", "全部成交", "完全成交", "已完成", "FILLED", "COMPLETED",
];
const QUANTITY: &[&str] = &[
    "实际成交数量", "已成交数量", "成交数量", "已成交量", "成交量", "成交數量", "已成交數量",
    "已成交", "EXECUTED QUANTITY", "EXECUTED QTY", "FILLED QUANTITY", "FILLED QTY",
    "FILLED AMOUNT",
];
const PRICE: &[&str] = &[
    "实际成交单价", "成交单价", "成交單價", "平均成交价格", "平均成交价", "成交均价", "成交价格",
    "成交價", "成交均價", "成交价", "均价", "AVERAGE FILLED PRICE", "AVERAGE EXECUTION PRICE",
    "AVERAGE PRICE", "AVG PRICE", "EXECUTION PRICE", "FILLED PRICE", "FILL PRICE",
];
const FEE: &[&str] = &["成交手续费", "交易手续费", "手續費", "手续费", "TRADING FEE", "FEE"];
const BUY_TOTAL: &[&str] = &[
    "实际支付金额", "实际支付", "实付金额", "总支出", "實付金額", "TOTAL PAID", "TOTAL COST",
];
const SELL_TOTAL: &[&str] = &[
    "实际到账", "实际到账金额", "實際到帳", "净到账", "净收入", "NET PROCEEDS",
    "TOTAL RECEIVED", "NET RECEIVED",
];
const DATE: &[&str] = &[
    "成交时间", "完成时间", "交易时间", "成交時間", "交易時間", "FILLED AT",
    "EXECUTION TIME", "TRADE TIME", "FILL TIME", "COMPLETED AT",
];
const FALLBACK_DATE: &[&str] = &[
    "更新时间", "更新時間", "创建时间", "創建時間", "下单时间", "下單時間", "委托时间", "委託時間",
    "UPDATED AT", "CREATED AT", "ORDER TIME",
];

#[cfg(target_os = "macos")]
const MAX_IMAGE_BYTES: u64 = 30 * 1024 * 1024;

/// Prepare a file-picker or screen-capture task on the UI (main) thread.
/// On macOS, opening `rfd::AsyncFileDialog` on the main thread presents the native
/// `NSOpenPanel` inside the main app process so Desktop/Documents/Downloads remain accessible.
pub fn prepare_capture(screen: bool) -> CaptureTask {
    if screen {
        return CaptureTask::Screen;
    }
    #[cfg(target_os = "macos")]
    {
        let future = rfd::AsyncFileDialog::new()
            .set_title("选择现货成交截图")
            .add_filter("图片", &["png", "jpg", "jpeg", "bmp", "tif", "tiff", "heic"])
            .pick_file();
        CaptureTask::MacFile(Box::pin(future))
    }
    #[cfg(not(target_os = "macos"))]
    {
        CaptureTask::File
    }
}

pub fn run_capture(task: CaptureTask) -> Result<Option<Import>, &'static str> {
    let Some(output) = native_ocr(task)? else {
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
        Some(6) => Err("图片没有识别到文字，请选择清晰的订单截图。若使用截屏识别，请确认已在系统设置中授予屏幕录制权限。"),
        Some(7) => Err("未收到截图。可重新框选，或保存截图后选择导入图片。"),
        Some(8) => Err("无法启动系统截图，请检查系统的截图功能和权限。"),
        _ => Err("本机无法读取这张图片，请尝试 PNG 或 JPG。"),
    }
}

fn contains_any(compact: &str, terms: &[&str]) -> bool {
    terms.iter().any(|term| compact.contains(term))
}

fn has_ascii_word(text: &str, target: &str) -> bool {
    text.split(|c: char| !c.is_ascii_alphabetic())
        .any(|word| word == target)
}

fn parse_fee_cell(raw: &str, asset: &str, quote: &str) -> (Option<String>, bool, bool) {
    let parsed = read_fee(raw, asset, quote);
    let fee_in_base = parsed.as_ref().is_some_and(|(_, base)| *base);
    let fee = parsed.map(|(value, _)| value);
    let other_currency = !raw.trim().is_empty() && fee.is_none();
    (fee, fee_in_base, other_currency)
}

fn merge_receipt_missing(mut primary: Receipt, alternate: Receipt) -> Receipt {
    if primary.account.is_none() {
        primary.account = alternate.account;
    }
    if primary.date.is_none() {
        primary.date = alternate.date;
        primary.assumed_beijing = alternate.assumed_beijing;
    }
    if primary.quantity.is_none() {
        primary.quantity = alternate.quantity;
    }
    if primary.price.is_none() {
        primary.price = alternate.price;
    }
    if primary.fee.is_none() && alternate.fee.is_some() {
        primary.fee = alternate.fee;
        primary.fee_in_base = alternate.fee_in_base;
        primary.other_fee_currency = alternate.other_fee_currency;
    }
    if primary.total.is_none() {
        primary.total = alternate.total;
    }
    primary
}

fn extract_image_text(text: &str) -> Result<Import, &'static str> {
    let text = text.replace("\r\n", "\n");
    let (detail, table) = text
        .split_once("\n===OCR TABLE===\n")
        .unwrap_or((&text, &text));
    let (table, alternate) = table
        .split_once("\n===OCR CARD ALT===\n")
        .unwrap_or((table, ""));
    let table = normalize(table);
    let alternate = normalize(alternate);
    let today = (Utc::now() + Duration::hours(8)).date_naive();
    if let Some(cards) = extract_cards(&table, today) {
        let alternate = extract_cards(&alternate, today).filter(|rows| rows.len() == cards.len());
        let count = cards.len();
        let receipts: Vec<_> = match alternate {
            Some(alternate) => cards
                .into_iter()
                .zip(alternate)
                .filter_map(|(first, second)| match (first, second) {
                    (Some(a), Some(b))
                        if (a.asset.as_str(), a.side, &a.date, &a.quantity, &a.price)
                            != (b.asset.as_str(), b.side, &b.date, &b.quantity, &b.price) =>
                    {
                        None
                    }
                    (Some(a), Some(b)) => Some(merge_receipt_missing(a, b)),
                    (first, second) => first.or(second),
                })
                .collect(),
            None => cards.into_iter().flatten().collect(),
        };
        return if receipts.is_empty() {
            Err("历史委托中没有读到可核对的完整成交。请保留每笔的交易对、方向、时间、已成交量和成交均价。")
        } else {
            Ok(Import {
                skipped: count - receipts.len(),
                receipts,
                is_list: true,
                card_layout: true,
            })
        };
    }
    if let Some(result) = extract_order_detail(&table, &alternate, today) {
        return result.map(|receipt| Import {
            receipts: vec![receipt],
            skipped: 0,
            is_list: true,
            card_layout: true,
        });
    }
    match extract_table(&table) {
        Some(result) => result,
        None => {
            let primary = extract_detail_with_date(detail, false, today);
            match primary {
                Ok(receipt) => Ok(Import {
                    receipts: vec![receipt],
                    skipped: 0,
                    is_list: false,
                    card_layout: false,
                }),
                Err(error) if !alternate.trim().is_empty() => {
                    extract_detail_with_date(&alternate, false, today)
                        .map(|receipt| Import {
                            receipts: vec![receipt],
                            skipped: 0,
                            is_list: false,
                            card_layout: false,
                        })
                        .map_err(|_| error)
                }
                Err(error) => Err(error),
            }
        }
    }
}

fn extract_order_detail(
    text: &str,
    alternate: &str,
    today: NaiveDate,
) -> Option<Result<Receipt, &'static str>> {
    let compact: String = text.split_whitespace().collect();
    let has_title = contains_any(&compact, &["订单详情", "訂單詳情", "委托详情", "委託詳情"]);
    let has_status = contains_any(&compact, &["订单状态", "訂單狀態", "状态", "狀態"]);
    let has_qty = contains_any(
        &compact,
        &["已成交量", "已成交数量", "成交数量", "成交量", "已成交數量", "成交數量"],
    );
    if !has_title || !has_status || !has_qty {
        return None;
    }
    let lines: Vec<_> = text.lines().collect();
    let split = lines.iter().position(|line| {
        let c: String = line.split_whitespace().collect();
        c == "成交明细" || c == "成交明細"
    });
    let (head, fills) = split.map_or((lines.as_slice(), &[][..]), |i| {
        (&lines[..i], &lines[i + 1..])
    });
    let mut order = head
        .iter()
        .map(|line| {
            line.split_once('\t').map_or_else(
                || (*line).to_owned(),
                |(label, value)| format!("{label}: {value}"),
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let direction = side(&order);
    let alternate_direction = pair(&order)
        .ok()
        .filter(|pair_id| pair(alternate).ok().as_ref() == Some(pair_id))
        .and_then(|_| side(alternate));
    match (direction, alternate_direction) {
        (Some(first), Some(second)) if first != second => {
            return Some(Err("截图的买卖方向识别结果不一致，请核对订单。"));
        }
        (None, Some(value)) => {
            order.push('\n');
            order.push_str(value.label());
        }
        _ => {}
    }
    if let Some((date, assumed)) = fills
        .iter()
        .filter_map(|line| read_date(line))
        .max_by(|a, b| a.0.cmp(&b.0))
    {
        order.push_str(&format!(
            "\n成交时间: {date}{}",
            if assumed { "" } else { " 北京时间" }
        ));
    }
    Some(extract_detail_with_date(&order, true, today))
}

#[cfg(windows)]
fn choose_image() -> Result<Option<std::ffi::OsString>, &'static str> {
    use std::os::windows::ffi::OsStringExt;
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
        let end = file.iter().position(|&c| c == 0).unwrap_or(file.len());
        std::ffi::OsString::from_wide(&file[..end])
    };
    Ok(Some(selected))
}

#[cfg(windows)]
fn native_ocr(task: CaptureTask) -> Result<Option<std::process::Output>, &'static str> {
    use std::os::windows::process::CommandExt;
    let screen = matches!(task, CaptureTask::Screen);
    let root = std::env::var_os("SystemRoot").ok_or("找不到 Windows 图片识别组件")?;
    let shell =
        std::path::PathBuf::from(root).join("System32/WindowsPowerShell/v1.0/powershell.exe");
    let mut command = Command::new(shell);
    command
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-STA",
            "-Command",
            include_str!("purchase_ocr.ps1"),
        ])
        .env_remove("DIARY_OCR_SCREEN")
        .env_remove("DIARY_OCR_IMAGE")
        .creation_flags(0x08000000);
    if screen {
        command.env("DIARY_OCR_SCREEN", "1");
    } else {
        let Some(selected) = choose_image()? else {
            return Ok(None);
        };
        command.env("DIARY_OCR_IMAGE", selected);
    }
    command
        .output()
        .map(Some)
        .map_err(|_| "找不到 Windows 图片识别组件")
}

#[cfg(target_os = "macos")]
fn block_on<F: std::future::Future>(future: F) -> F::Output {
    use std::{
        sync::Arc,
        task::{Context, Poll, Wake, Waker},
        thread::{self, Thread},
    };
    struct ThreadWaker(Thread);
    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(ThreadWaker(thread::current())));
    let mut cx = Context::from_waker(&waker);
    let mut future = std::pin::pin!(future);
    loop {
        match future.as_mut().poll(&mut cx) {
            Poll::Ready(output) => return output,
            Poll::Pending => thread::park(),
        }
    }
}

#[cfg(target_os = "macos")]
fn stage_selected_image(path: &std::path::Path) -> Result<tempfile::NamedTempFile, &'static str> {
    let meta = std::fs::metadata(path).map_err(|_| "本机无法读取这张图片，请尝试 PNG 或 JPG。")?;
    if meta.len() > MAX_IMAGE_BYTES {
        return Err("图片超过 30 MB，请先裁剪订单详情。");
    }
    let suffix = path
        .extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| ext.len() <= 8 && ext.bytes().all(|b| b.is_ascii_alphanumeric()))
        .map(|ext| format!(".{ext}"))
        .unwrap_or_else(|| ".img".into());
    let mut staged = tempfile::Builder::new()
        .prefix("diary-import-")
        .suffix(&suffix)
        .tempfile()
        .map_err(|_| "本机无法读取这张图片，请尝试 PNG 或 JPG。")?;
    let mut source =
        std::fs::File::open(path).map_err(|_| "本机无法读取这张图片，请尝试 PNG 或 JPG。")?;
    std::io::copy(&mut source, &mut staged)
        .map_err(|_| "本机无法读取这张图片，请尝试 PNG 或 JPG。")?;
    staged
        .as_file()
        .sync_all()
        .map_err(|_| "本机无法读取这张图片，请尝试 PNG 或 JPG。")?;
    Ok(staged)
}

#[cfg(target_os = "macos")]
fn native_ocr(task: CaptureTask) -> Result<Option<std::process::Output>, &'static str> {
    let helper = std::env::current_exe()
        .map_err(|_| "找不到 macOS 图片识别组件")?
        .with_file_name("purchase-ocr");
    let mut command = Command::new(helper);
    let _staged = match task {
        CaptureTask::Screen => {
            command.arg("--capture");
            None
        }
        CaptureTask::MacFile(future) => {
            let Some(handle) = block_on(future) else {
                return Ok(None);
            };
            let staged = stage_selected_image(handle.path())?;
            command.arg("--file").arg(staged.path());
            Some(staged)
        }
    };
    command
        .output()
        .map(Some)
        .map_err(|_| "找不到 macOS 图片识别组件，请使用安装版。")
}

#[cfg(not(any(windows, target_os = "macos")))]
fn native_ocr(_task: CaptureTask) -> Result<Option<std::process::Output>, &'static str> {
    Err("图片识别适用于 Windows 和 macOS。")
}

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
    let compact: String = text.split_whitespace().collect();
    let buy = has_ascii_word(text, "BUY")
        || has_ascii_word(text, "BOUGHT")
        || compact.contains("买入")
        || compact.contains("買入");
    let sell = has_ascii_word(text, "SELL")
        || has_ascii_word(text, "SOLD")
        || compact.contains("卖出")
        || compact.contains("賣出");
    match (buy, sell) {
        (true, false) => Some(Side::Buy),
        (false, true) => Some(Side::Sell),
        _ => None,
    }
}

fn is_clock_token(text: &str) -> bool {
    let trimmed = text.trim();
    let Some((hour, rest)) = trimmed.split_once(':') else {
        return false;
    };
    if hour.is_empty() || hour.len() > 2 || !hour.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let digits = rest
        .trim_end_matches(|c: char| !c.is_ascii_digit())
        .split(':')
        .collect::<Vec<_>>();
    (1..=2).contains(&digits.len())
        && digits
            .iter()
            .all(|part| part.len() == 2 && part.bytes().all(|b| b.is_ascii_digit()))
}

fn looks_like_bare_date(text: &str) -> bool {
    let trimmed = text.trim();
    !trimmed.contains(':')
        && trimmed.chars().any(|c| c.is_ascii_digit())
        && trimmed
            .chars()
            .any(|c| matches!(c, '-' | '/' | '.' | '年' | '月' | '一' | '—' | '−'))
}

fn is_standalone_unit(text: &str) -> bool {
    let trimmed = text.trim();
    (2..=8).contains(&trimmed.len())
        && trimmed.bytes().all(|b| b.is_ascii_uppercase())
        && !matches!(
            trimmed,
            "BUY" | "SELL" | "BOUGHT" | "SOLD" | "SPOT" | "FILLED" | "COMPLETED" | "LIMIT" | "MARKET"
        )
}

fn repair_header_cells(cells: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(cells.len());
    for raw in cells {
        let cell = raw.trim();
        if cell.is_empty() {
            continue;
        }
        if cell.starts_with('(') && cell.ends_with(')') {
            if let Some(prev) = out.last_mut() {
                prev.push(' ');
                prev.push_str(cell);
                continue;
            }
        }
        out.push(cell.to_owned());
    }
    out
}

fn repair_value_cells(cells: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(cells.len());
    for raw in cells {
        let cell = raw.trim();
        if cell.is_empty() {
            continue;
        }
        if let Some(prev) = out.last_mut() {
            if is_clock_token(cell) && looks_like_bare_date(prev) {
                prev.push(' ');
                prev.push_str(cell);
                continue;
            }
            if is_standalone_unit(cell)
                && prev
                    .trim_end()
                    .chars()
                    .last()
                    .is_some_and(|c| c.is_ascii_digit())
            {
                prev.push(' ');
                prev.push_str(cell);
                continue;
            }
        }
        out.push(cell.to_owned());
    }
    out
}

fn first_slash_value(raw: &str) -> String {
    let Some((left, right)) = raw.split_once('/') else {
        return raw.trim().to_owned();
    };
    let left = left.trim();
    let right_unit = right
        .split_whitespace()
        .last()
        .filter(|tok| is_standalone_unit(tok));
    if let Some(unit) = right_unit {
        if !left.ends_with(unit) {
            return format!("{left} {unit}");
        }
    }
    left.to_owned()
}

fn extract_cards(text: &str, today: NaiveDate) -> Option<Vec<Option<Receipt>>> {
    let rows: Vec<_> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let account = identify_account(text);
    let metric_label = |cell: &str, labels: &[&str]| -> Option<(Option<String>, bool)> {
        let compact: String = cell.split_whitespace().collect();
        let (name, unit) = compact
            .split_once('(')
            .map_or((compact.as_str(), None), |(name, unit)| {
                (name, unit.strip_suffix(')'))
            });
        if labels.iter().any(|label| name == label.replace(' ', "")) {
            return Some((unit.map(str::to_owned), false));
        }
        if let Some((first, _)) = name.split_once('/') {
            if labels.iter().any(|label| first == label.replace(' ', "")) {
                return Some((unit.map(str::to_owned), true));
            }
        }
        None
    };
    let mut cards = Vec::new();
    let mut start = 0;
    for (index, line) in rows.iter().enumerate() {
        let raw_headers: Vec<_> = line.split(['\t', '|']).collect();
        let headers = repair_header_cells(&raw_headers);
        let find_col = |labels| {
            headers.iter().enumerate().find_map(|(col, lbl)| {
                metric_label(lbl, labels).map(|(unit, combined)| (col, unit, combined))
            })
        };
        let (Some((qty_col, qty_unit, qty_combined)), Some((price_col, price_unit, price_combined))) =
            (find_col(QUANTITY), find_col(PRICE))
        else {
            continue;
        };
        let header = rows[start..index].join("\n");
        let potential_values = rows.get(index + 1).copied();
        start = index + 1
            + usize::from(potential_values.is_some_and(|l| {
                l.trim_start().starts_with(|c: char| {
                    c.is_ascii_digit()
                        || matches!(c, '-' | '−' | '–' | '—' | '+' | '≈' | '~' | '$' | '¥')
                })
            }));
        let receipt = (|| {
            let raw_values: Vec<_> = potential_values?.split(['\t', '|']).collect();
            let values = repair_value_cells(&raw_values);
            if values.len() != headers.len() {
                return None;
            }
            let compact: String = header.split_whitespace().collect();
            if contains_any(&compact, DERIVATIVE_TERMS)
                || contains_any(&compact, UNFILLED_TERMS)
                || !contains_any(&compact, COMPLETED_EXACT)
            {
                return None;
            }
            let (asset, quote) = pair(&header).ok()?;
            if qty_unit.is_some_and(|u| u != asset) || price_unit.is_some_and(|u| u != quote) {
                return None;
            }
            let direction = side(&header)?;
            let dates: Vec<_> = header
                .lines()
                .flat_map(|line| line.split('\t'))
                .filter_map(|line| card_date(line, today))
                .collect();
            let date = unique(dates.iter().map(|(d, _)| d.clone())).ok()??;
            let assumed_beijing = dates.iter().any(|(_, assumed)| *assumed);
            let qty_cell = if qty_combined {
                first_slash_value(&values[qty_col])
            } else {
                values[qty_col].clone()
            };
            let price_cell = if price_combined {
                first_slash_value(&values[price_col])
            } else {
                values[price_col].clone()
            };
            let quantity = numeric(&qty_cell, Some(&asset), true).filter(|v| v != "0")?;
            let price = numeric(&price_cell, Some(&quote), true).filter(|v| v != "0")?;
            let (fee, fee_in_base, other_fee_currency) = headers
                .iter()
                .position(|lbl| metric_label(lbl, FEE).is_some())
                .map_or((None, false, false), |col| {
                    parse_fee_cell(&values[col], &asset, &quote)
                });
            let total_labels = if direction == Side::Buy {
                BUY_TOTAL
            } else {
                SELL_TOTAL
            };
            let total = headers
                .iter()
                .position(|lbl| metric_label(lbl, total_labels).is_some())
                .and_then(|col| numeric(&values[col], Some(&quote), true));
            Some(Receipt {
                asset,
                side: direction,
                account,
                quantity: Some(quantity),
                price: Some(price),
                fee,
                fee_in_base,
                total,
                date: Some(date),
                assumed_beijing,
                other_fee_currency,
            })
        })();
        cards.push(receipt);
    }
    let compact: String = text.split_whitespace().collect();
    (!cards.is_empty()
        && (cards.len() > 1 || contains_any(&compact, &["历史委托", "歷史委託", "ORDERHISTORY"])))
    .then_some(cards)
}

fn split_day_and_clock(time: &str) -> Vec<(String, String)> {
    let mut cleaned = String::with_capacity(time.len());
    let chars: Vec<char> = time.chars().collect();
    for (i, &c) in chars.iter().enumerate() {
        if c == 'T' || c == '日' {
            if !cleaned.ends_with(' ') {
                cleaned.push(' ');
            }
            continue;
        }
        if c.is_whitespace() {
            let prev_colon = cleaned.ends_with(':');
            let next_colon = chars[i + 1..]
                .iter()
                .find(|ch| !ch.is_whitespace())
                .is_some_and(|ch| *ch == ':');
            if prev_colon || next_colon {
                continue;
            }
            if !cleaned.ends_with(' ') {
                cleaned.push(' ');
            }
            continue;
        }
        cleaned.push(c);
    }
    let Some(colon) = cleaned.find(':') else {
        return Vec::new();
    };
    let before = &cleaned[..colon];
    let digit_run = before
        .bytes()
        .rev()
        .take_while(|b| b.is_ascii_digit())
        .count();
    let mut results = Vec::new();
    if (1..=2).contains(&digit_run)
        && before[..before.len() - digit_run]
            .chars()
            .last()
            .is_none_or(|c| !c.is_ascii_digit())
    {
        let start = colon - digit_run;
        let day: String = cleaned[..start]
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        let clock: String = cleaned[start..]
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        results.push((day, clock));
    }
    let compact: String = cleaned.chars().filter(|c| !c.is_whitespace()).collect();
    if let Some(c_idx) = compact.find(':') {
        for hour_digits in [2_usize, 1] {
            if let Some(boundary) = c_idx.checked_sub(hour_digits) {
                if let Some((day, clock)) = compact.split_at_checked(boundary) {
                    let candidate = (day.to_owned(), clock.to_owned());
                    if !results.contains(&candidate) {
                        results.push(candidate);
                    }
                }
            }
        }
    }
    results
}

fn card_date(text: &str, today: NaiveDate) -> Option<(String, bool)> {
    let start = text.find(|c: char| c.is_ascii_digit())?;
    let time = text.get(start..)?;
    if let Some(date) = read_date(time) {
        return Some(date);
    }
    for (raw_day, clock) in split_day_and_clock(time) {
        let day_norm: String = raw_day
            .chars()
            .map(|c| match c {
                '月' | '-' | '一' | '—' | '−' | 'ー' | '.' => '/',
                _ => c,
            })
            .collect();
        let day_norm = day_norm.trim_end_matches('/');
        let Some((month, day)) = day_norm.split_once('/') else {
            continue;
        };
        if month.is_empty() || month.len() > 2 || day.is_empty() || day.len() > 2 {
            continue;
        }
        let (Ok(month), Ok(day)) = (month.parse::<u32>(), day.parse::<u32>()) else {
            continue;
        };
        // Search up to 4 years back so 02/29 leap dates also resolve cleanly in non-leap years.
        if let Some(resolved) = (0..=4).find_map(|back| {
            let date = NaiveDate::from_ymd_opt(today.year() - back, month, day)?;
            (date <= today)
                .then(|| read_date(&format!("{date} {clock}")))
                .flatten()
        }) {
            return Some(resolved);
        }
    }
    None
}

fn extract_table(text: &str) -> Option<Result<Import, &'static str>> {
    let raw_rows: Vec<Vec<&str>> = text
        .lines()
        .map(|line| line.split(['\t', '|']).map(str::trim).collect())
        .collect();
    let matches = |cell: &str, labels: &[&str]| {
        let compact: String = cell.split_whitespace().collect();
        let name = compact.split_once('(').map_or(compact.as_str(), |(n, _)| n);
        labels.iter().any(|label| {
            let target = label.replace(' ', "");
            name == target || name.split_once('/').is_some_and(|(first, _)| first == target)
        })
    };
    let (header_index, header, columns) = raw_rows.iter().enumerate().find_map(|(index, raw)| {
        let header = repair_header_cells(raw);
        let col = |labels: &[&str]| header.iter().position(|cell| matches(cell, labels));
        let direction = col(&[
            "方向", "买卖方向", "買賣方向", "买卖", "買賣", "SIDE", "DIRECTION",
        ])?;
        let pair_col = col(&[
            "交易对", "交对", "交易對", "币对", "幣對", "交易品种", "PAIR", "SYMBOL",
            "TRADING PAIR", "INSTRUMENT",
        ])?;
        let cols = [
            col(DATE).or_else(|| col(&["时间", "時間", "TIME", "DATE"]))?,
            pair_col,
            direction,
            col(QUANTITY)?,
            col(PRICE)?,
        ];
        Some((index, header, cols))
    })?;
    let [date_index, pair_index, side_index, quantity_index, price_index] = columns;
    let col = |labels: &[&str]| header.iter().position(|cell| matches(cell, labels));
    let status = col(&["状态", "狀態", "订单状态", "STATUS", "ORDER STATUS"]);
    let market = col(&[
        "市场", "市場", "类型", "交易类型", "交类型", "交易類型", "MARKET", "MARKET TYPE", "TYPE",
    ]);
    let fee_index = col(FEE);
    let buy_total = col(BUY_TOTAL);
    let sell_total = col(SELL_TOTAL);
    let qty_combined = header[quantity_index].contains('/');
    let price_combined = header[price_index].contains('/');
    let compact: String = text.split_whitespace().collect();
    let spot = contains_any(&compact, &["现货", "現貨", "SPOT"]);
    let derivative = contains_any(&compact, DERIVATIVE_TERMS);
    let history = contains_any(
        &compact,
        &[
            "成交历史", "成交歷史", "成交记录", "成交記錄", "成交明细", "成交明細",
            "TRADEHISTORY", "SPOTTRADES", "FILLHISTORY",
        ],
    );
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
    for raw_cells in raw_rows.iter().skip(header_index + 1).take(250) {
        let cells = repair_value_cells(raw_cells);
        let cell = |index: usize| cells.get(index).map_or("", String::as_str);
        let direction = side(cell(side_index));
        let date = read_date(cell(date_index));
        if direction.is_none() && date.is_none() {
            continue;
        }
        let parsed = (|| {
            if cells.len() != header.len()
                || market.is_some_and(|i| !matches(cell(i), &["现货", "現貨", "SPOT"]))
                || status.is_some_and(|i| !matches(cell(i), COMPLETED_EXACT))
            {
                return None;
            }
            let side = direction?;
            let (asset, quote) = pair(cell(pair_index)).ok()?;
            let (date, assumed_beijing) = date?;
            let qty_raw = if qty_combined {
                first_slash_value(cell(quantity_index))
            } else {
                cell(quantity_index).to_owned()
            };
            let price_raw = if price_combined {
                first_slash_value(cell(price_index))
            } else {
                cell(price_index).to_owned()
            };
            let quantity = numeric(&qty_raw, Some(&asset), true).filter(|n| n != "0")?;
            let price = numeric(&price_raw, Some(&quote), true).filter(|n| n != "0")?;
            let (fee, fee_in_base, other_fee_currency) =
                parse_fee_cell(fee_index.map(cell).unwrap_or(""), &asset, &quote);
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
                fee_in_base,
                total,
                date: Some(date),
                assumed_beijing,
                other_fee_currency,
            })
        })();
        if let Some(receipt) = parsed {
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
            card_layout: false,
        })
    })
}

#[cfg(test)]
fn extract(text: &str) -> Result<Receipt, &'static str> {
    let today = (Utc::now() + Duration::hours(8)).date_naive();
    extract_detail_with_date(text, false, today)
}

fn extract_detail_with_date(
    text: &str,
    confirm_spot: bool,
    today: NaiveDate,
) -> Result<Receipt, &'static str> {
    let normalized = normalize(text);
    let lines: Vec<_> = normalized
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.len() > 160 {
        return Err("请裁剪为一笔现货成交详情或一张完整的成交列表。");
    }
    let compact: String = normalized.split_whitespace().collect();
    let spot = has_ascii_word(&normalized, "SPOT") || contains_any(&compact, &["现货", "現貨"]);
    let side = side(&normalized).ok_or("截图的现货买卖方向不明确。")?;
    if (!spot && !confirm_spot) || contains_any(&compact, DERIVATIVE_TERMS) {
        return Err("未能确认是单笔现货成交。请裁剪出交易类型和成交方向。");
    }
    let completed = lines.iter().any(|l| COMPLETED_EXACT.contains(l))
        || contains_any(
            &compact,
            &[
                "状态:已成交", "状态:已完成", "狀態:已成交", "STATUS:FILLED", "STATUS:COMPLETED",
                "成交详情", "成交詳情", "FILLDETAILS", "TRADEDETAILS", "全部成交", "完全成交",
            ],
        );
    if !completed || contains_any(&compact, UNFILLED_TERMS) {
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
    let parsed: Vec<_> = labeled_values(&lines, FEE)
        .filter_map(|value| read_fee(value, &asset, &quote))
        .collect();
    let fee_in_base = parsed.first().is_some_and(|(_, base)| *base);
    if parsed.iter().any(|(_, base)| *base != fee_in_base) {
        return Err("识别到多种手续费币种，请核对订单详情。");
    }
    let fee = unique(parsed.into_iter().map(|(value, _)| value))?;
    let other_fee_currency = fee.is_none()
        && labeled_values(&lines, FEE).any(|v| v.chars().any(|c| c.is_ascii_digit()));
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
    let mut dates: Vec<_> = labeled_values(&lines, DATE)
        .filter_map(|v| read_date(v).or_else(|| card_date(v, today)))
        .collect();
    if dates.is_empty() {
        dates = labeled_values(&lines, FALLBACK_DATE)
            .filter_map(|v| read_date(v).or_else(|| card_date(v, today)))
            .collect();
    }
    let date = unique(dates.iter().map(|(date, _)| date.clone()))?;
    let account = identify_account(&normalized);
    Ok(Receipt {
        asset,
        side,
        account,
        quantity,
        price,
        fee,
        fee_in_base,
        total,
        assumed_beijing: dates.iter().any(|(_, assumed)| *assumed),
        date,
        other_fee_currency,
    })
}

fn read_fee(value: &str, asset: &str, quote: &str) -> Option<(String, bool)> {
    let value = value
        .trim()
        .trim_start_matches(['-', '−', '–', '一', '—'])
        .trim_start();
    numeric(value, Some(quote), false)
        .map(|amount| (amount, false))
        .or_else(|| numeric(value, Some(asset), false).map(|amount| (amount, true)))
}

fn identify_account(text: &str) -> Option<&'static str> {
    let compact: String = text.split_whitespace().collect();
    let accounts = [("BINANCE", "Binance"), ("OKX", "OKX"), ("GATE", "Gate")];
    let mut matches = accounts.into_iter().filter(|(tag, _)| {
        has_ascii_word(text, tag)
            || (*tag == "BINANCE" && compact.contains("币安"))
            || (*tag == "OKX"
                && contains_any(
                    &compact,
                    &["欧易", "歐易", "OKX现货", "OKX現貨", "OKXSPOT", "OKX成交"],
                ))
    });
    matches
        .next()
        .filter(|_| matches.next().is_none())
        .map(|(_, account)| account)
}

fn pair(text: &str) -> Result<(String, String), &'static str> {
    const QUOTE_CODES: &[&str] = &[
        "USDT", "CNY", "USDC", "FDUSD", "USD", "EUR", "BTC", "ETH", "BNB",
    ];
    let mut compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    for sep in ["/", "-", "_"] {
        compact = compact
            .replace(&format!(" {sep}"), sep)
            .replace(&format!("{sep} "), sep);
    }
    let mut pairs = Vec::new();
    for token in
        compact.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '/' | '-' | '_'))
    {
        let Some((base, quote)) = token.split_once(['/', '-', '_']) else {
            continue;
        };
        if QUOTE_CODES.contains(&quote)
            && crate::model::valid_asset(base)
            && base.bytes().any(|b| b.is_ascii_alphabetic())
        {
            let item = (base.to_owned(), quote.to_owned());
            if !pairs.contains(&item) {
                pairs.push(item);
            }
        }
    }
    if pairs.is_empty() {
        for line in text.lines() {
            let name = line.rsplit_once(':').map_or(line, |(_, v)| v).trim();
            if let Some(base) = name.strip_suffix("USDT") {
                if base.len() <= 12
                    && base.bytes().all(|b| b.is_ascii_alphanumeric())
                    && base.bytes().any(|b| b.is_ascii_alphabetic())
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
    let mut text = text
        .trim()
        .trim_start_matches(['+', '≈', '~', '$', '¥'])
        .trim_start();
    let mut explicit_unit = false;
    if let Some((prefix, rest)) = text.strip_prefix('(').and_then(|v| v.split_once(')')) {
        if unit != Some(prefix.trim()) {
            return None;
        }
        text = rest
            .trim_start_matches([' ', '\t', ':', '=', '+', '≈', '~', '$', '¥']);
        explicit_unit = true;
    }
    let length: usize = text
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '.' | '·' | '・' | '。' | ',' | ' ' | '\t'))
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
    let mut suffix = suffix.trim();
    if let Some((head, tail)) = suffix.split_once('(') {
        if tail.trim_end().ends_with(')') {
            suffix = head.trim();
        }
    }
    if let Some(unit) = unit {
        if (suffix.is_empty() && !allow_no_unit && !explicit_unit)
            || (!suffix.is_empty() && suffix != unit)
        {
            return None;
        }
    } else if !suffix.is_empty() && !suffix.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let number: String = raw
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| if matches!(c, '·' | '・' | '。') { '.' } else { c })
        .collect();
    let int = number.split('.').next()?;
    if int.contains(',') {
        let mut groups = int.split(',');
        let first = groups.next()?;
        if first.is_empty() || first.len() > 3 || !groups.all(|g| g.len() == 3) {
            return None;
        }
    }
    if number.split_once('.').is_some_and(|(_, dec)| dec.contains(',')) {
        return None;
    }
    let value = number.replace(',', "").parse::<f64>().ok()?;
    (0.0..=1e15).contains(&value).then_some(value.to_string())
}

fn read_date(value: &str) -> Option<(String, bool)> {
    fn strip_tz<'a>(s: &'a str, tz: &str) -> Option<&'a str> {
        let s = s.trim_end();
        s.strip_suffix(&format!("({tz})"))
            .or_else(|| s.strip_suffix(tz))
            .map(str::trim_end)
    }
    let trimmed = value.trim();
    let (time, offset, assumed) = if let Some(time) = strip_tz(trimmed, "UTC+8")
        .or_else(|| strip_tz(trimmed, "UTC+08:00"))
        .or_else(|| strip_tz(trimmed, "北京时间"))
        .or_else(|| strip_tz(trimmed, "北京時間"))
    {
        (time, 0, false)
    } else if let Some(time) = strip_tz(trimmed, "UTC").or_else(|| strip_tz(trimmed, "Z")) {
        (time, 8, false)
    } else {
        (trimmed, 0, true)
    };
    let start = time.find(|c: char| c.is_ascii_digit())?;
    let time = &time[start..];
    for (raw_day, clock) in split_day_and_clock(time) {
        let day: String = raw_day
            .chars()
            .map(|c| match c {
                '/' | '.' | '年' | '月' | '一' | '—' | '−' | 'ー' => '-',
                _ => c,
            })
            .collect();
        let day = day.trim_end_matches('-');
        let candidate = format!("{day} {clock}");
        if let Some(parsed) = ["%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"]
            .into_iter()
            .find_map(|fmt| NaiveDateTime::parse_from_str(&candidate, fmt).ok())
        {
            let local = parsed.checked_add_signed(Duration::hours(offset))?;
            let fmt = if clock.matches(':').count() > 1 {
                "%Y-%m-%d %H:%M:%S"
            } else {
                "%Y-%m-%d %H:%M"
            };
            return Some((local.format(fmt).to_string(), assumed));
        }
    }
    None
}

fn unique(mut values: impl Iterator<Item = String>) -> Result<Option<String>, &'static str> {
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

    #[test]
    fn reads_negative_base_fee_and_fill_time_from_mobile_order_detail() {
        let sample = "订单详情\nBTC/USDT\t去交易\n买入\n订单状态\t@ 完全成交\n已成交量\t0.01724137 BTC\n成交均价\t58，000 USDT\n委托金额\t999.99 USDT\n手续费\t一 0．00001379 BTC\n委托时间\t11/20 09:54:41\n成交明细\n数量 (BTC)\t成交价 (USDT)\t手续费 (BTC)\n0.01724137\t58000\t−0.00001379\n2026/11/21 03:17:06";
        let imported = extract_image_text(sample).unwrap();
        let receipt = &imported.receipts[0];
        assert!(imported.card_layout && receipt.fee_in_base && !receipt.other_fee_currency);
        assert_eq!(receipt.fee.as_deref(), Some("0.00001379"));
        assert_eq!(receipt.date.as_deref(), Some("2026-11-21 03:17:06"));
        assert_eq!(receipt.total, None);
        assert!(extract_image_text(&sample.replace("完全成交", "未完全成交")).is_err());
        let missing_direction = sample.replace("买入\n", "");
        let alternate = "BTC/USDT\n买入";
        let joined = format!("{missing_direction}\n===OCR CARD ALT===\n{alternate}");
        assert_eq!(
            extract_image_text(&joined).unwrap().receipts[0].side,
            Side::Buy
        );
    }

    #[test]
    fn reads_mobile_order_cards_with_partial_visibility_and_both_directions() {
        let history = "历史委托\n委托数量 (BTC)\t已成交量 (BTC)\t成交均价\n0.03\t0.03\t57000\nBTC/USDT\t完全成交\n限价买入 11 / 21 03：17：06\n委托数量 (BTC)\t已成交量 (BTC)\t成交均价\n0.3\t0.2\t58，000\nBTC/USDT\t完全成交\n限价卖出 11 / 22 04：30：09\n委托数量 (BTC)\t已成交量 (BTC)\t成交均价\n0.1\t0.1\t59，000\nETH/USDT 永续\t完全成交\n限价买入 11 / 23 04：30：09\n委托数量 (ETH)\t已成交量 (ETH)\t成交均价\n1\t1\t3000\nBTC/USDT\t未完全成交\n限价买入 11 / 24 04：30：09\n委托数量 (BTC)\t已成交量 (BTC)\t成交均价\n0.2\t0.1\t60000";
        let today = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
        let cards = extract_cards(&normalize(history), today).unwrap();
        assert_eq!(cards.len(), 5);
        assert!(cards[0].is_none() && cards[3].is_none() && cards[4].is_none());
        let first = cards[1].as_ref().unwrap();
        assert_eq!(first.side, Side::Buy);
        assert_eq!(first.quantity.as_deref(), Some("0.2"));
        assert_eq!(first.date.as_deref(), Some("2026-11-21 03:17:06"));
        let sell = cards[2].as_ref().unwrap();
        assert_eq!(sell.side, Side::Sell);
        assert_eq!(sell.price.as_deref(), Some("59000"));
        let january = NaiveDate::from_ymd_opt(2026, 1, 2).unwrap();
        assert_eq!(
            card_date("卖出 12/31 23:59:59", january).unwrap().0,
            "2025-12-31 23:59:59"
        );
        // Leap day 02/29 resolves cleanly in non-leap year.
        assert_eq!(
            card_date("买入 02/29 10:00:00", january).unwrap().0,
            "2024-02-29 10:00:00"
        );
    }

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
        assert!(numeric(",000", None, true).is_none());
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
            format!("{SPOT}\n开仓"),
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

    #[test]
    fn repairs_split_cells_combined_columns_and_diverse_dates() {
        // Simulates macOS Vision splitting unit tokens and date/clock across tabs.
        let split_table = "OKX 成交历史\n成交时间\t交易对\t方向\t交易类型\t成交均价/委托价\t(USDT)\t已成交/委托\t(BTC)\t手续费\t状态\n2026.12.03\t9:15:01\tBTC/USDT\t买入\t现货\t58,000 / 57,900\tUSDT\t0.125 / 0.125\tBTC\t0.0001\tBTC\t已成交";
        let import = extract_table(&normalize(split_table)).unwrap().unwrap();
        assert_eq!(import.skipped, 0);
        assert_eq!(import.receipts.len(), 1);
        let r = &import.receipts[0];
        assert_eq!(r.asset, "BTC");
        assert_eq!(r.side, Side::Buy);
        assert_eq!(r.date.as_deref(), Some("2026-12-03 09:15:01"));
        assert_eq!(r.price.as_deref(), Some("58000"));
        assert_eq!(r.quantity.as_deref(), Some("0.125"));
        assert_eq!(r.fee.as_deref(), Some("0.0001"));
        assert!(r.fee_in_base);

        // Order detail cropped before 成交明细 falls back to 委托时间 (MM-DD format).
        let cropped_detail = "订单详情\nBTC/USDT\n买入\n订单状态\t完全成交\n已成交量\t0.05 BTC\n成交均价\t60,000 USDT\n委托时间\t11-20 9:54:41";
        let today = NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
        let detail_receipt = extract_order_detail(&normalize(cropped_detail), "", today)
            .unwrap()
            .unwrap();
        assert_eq!(detail_receipt.date.as_deref(), Some("2026-11-20 09:54:41"));
        assert_eq!(detail_receipt.quantity.as_deref(), Some("0.05"));
        assert_eq!(detail_receipt.price.as_deref(), Some("60000"));

        // Chinese date + parenthesized timezone + approximate numeric values.
        assert_eq!(
            read_date("2026年12月03日 9:15:30 (UTC+8)"),
            Some(("2026-12-03 09:15:30".into(), false))
        );
        assert_eq!(
            numeric("≈ 58,123。5 USDT (市价)", Some("USDT"), true).as_deref(),
            Some("58123.5")
        );
    }
}
