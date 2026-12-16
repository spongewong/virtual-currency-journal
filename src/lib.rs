pub mod exchange;
pub mod paper;
pub mod risk;
pub mod sentinel;

use std::path::PathBuf;
use std::time::Duration;

/// Returns the shared local data directory used by both the desktop app and the headless sentinel:
/// - macOS: `~/Library/Application Support/BTC Desktop`
/// - Windows: `%LOCALAPPDATA%\BTC Desktop`
/// - Linux/other: `$HOME/BTC Desktop`
pub fn default_data_dir() -> PathBuf {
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
    base.join("BTC Desktop")
}

/// Default SQLite file path for the paper trading engine and sentinel audit log.
pub fn default_paper_db_path() -> PathBuf {
    default_data_dir().join("paper_trading.db")
}

/// Default local AI keys file shared with the desktop app.
pub fn default_ai_keys_path() -> PathBuf {
    default_data_dir().join("ai_keys.json")
}

/// Default local exchange API keys file (never committed to Git).
pub fn default_exchange_keys_path() -> PathBuf {
    default_data_dir().join("exchange_keys.json")
}

/// Normalizes a manual or environment HTTP/HTTPS proxy URL string.
pub fn normalize_proxy_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('"');
    if trimmed.is_empty() {
        return None;
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        format!("http://{trimmed}")
    };
    let lower = with_scheme.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        Some(with_scheme)
    } else {
        None
    }
}

/// Detects an HTTP/HTTPS proxy URL from environment variables (or optional manual override).
pub fn detect_http_proxy_url(manual_override: Option<&str>) -> Option<String> {
    if let Some(manual) = manual_override.and_then(normalize_proxy_url) {
        return Some(manual);
    }
    for key in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"]
    {
        if let Ok(val) = std::env::var(key) {
            if let Some(url) = normalize_proxy_url(&val) {
                return Some(url);
            }
        }
    }
    None
}

/// Builds a configured `ureq::Agent` with sensible timeouts and optional proxy.
pub fn build_http_agent(timeout_secs: u64, manual_proxy: Option<&str>) -> ureq::Agent {
    let builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(timeout_secs.clamp(3, 10)))
        .timeout_read(Duration::from_secs(timeout_secs.max(5)))
        .timeout(Duration::from_secs(timeout_secs.max(6)));
    if let Some(proxy_url) = detect_http_proxy_url(manual_proxy) {
        if let Ok(proxy) = ureq::Proxy::new(&proxy_url) {
            return builder.proxy(proxy).build();
        }
    }
    builder.build()
}
