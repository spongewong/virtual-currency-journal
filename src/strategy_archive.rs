use crate::calibration::{CalibrationProfile, EvalMetrics, StrategyLedger};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub fn directory() -> PathBuf {
    StrategyLedger::file_path().with_file_name("strategy_archives")
}

pub fn open_directory() -> Result<String, String> {
    let path = directory();
    fs::create_dir_all(&path).map_err(|e| e.to_string())?;
    let opener = if cfg!(windows) {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener)
        .arg(&path)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(format!("策略档案目录 · {}", path.display()))
}

pub fn archive(
    asset: &str,
    period: &str,
    profile: CalibrationProfile,
    baseline: EvalMetrics,
    candidate: EvalMetrics,
    (source, training_samples): (&str, u16),
) -> Result<PathBuf, String> {
    if training_samples < 6 || !crate::calibration::passes_holdout(baseline, candidate) {
        return Err("验证证据不足，请重新校准".into());
    }
    let payload = json!({"schema":"resonance/1","asset":asset,"period":period,"profile":profile.to_json(),"baseline":baseline.to_json(),"candidate":candidate.to_json(),"training_samples":training_samples,"source":source,"approved":true,"stamp":chrono::Utc::now().timestamp_millis()});
    store(&directory(), &payload)
}

fn store(dir: &Path, payload: &Value) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut temp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    serde_json::to_writer_pretty(&mut temp, payload).map_err(|e| e.to_string())?;
    temp.as_file().sync_all().map_err(|e| e.to_string())?;
    let name = format!(
        "{}-{}.json",
        payload["stamp"],
        temp.path().file_name().unwrap().to_string_lossy()
    );
    let path = dir.join(name);
    temp.persist_noclobber(&path).map_err(|e| e.to_string())?;
    Ok(path)
}

fn read(path: &Path) -> Result<Value, String> {
    let value: Value = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let valid = value["schema"] == "resonance/1"
        && value["approved"] == true
        && matches!(value["source"].as_str(), Some("walk_forward" | "gemini"))
        && value["asset"].as_str().is_some_and(|s| {
            !s.is_empty()
                && s != "USDT"
                && s.len() <= 32
                && s.bytes()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        })
        && matches!(
            value["period"].as_str(),
            Some("1H" | "4H" | "日K" | "周K" | "月K")
        )
        && value["training_samples"]
            .as_u64()
            .is_some_and(|v| (6..=65535).contains(&v))
        && crate::calibration::passes_holdout(
            EvalMetrics::from_json(&value["baseline"]),
            EvalMetrics::from_json(&value["candidate"]),
        )
        && value["stamp"].as_i64().is_some()
        && CalibrationProfile::from_json(&value["profile"]).to_json() == value["profile"]
        && ["baseline", "candidate"].iter().all(|k| {
            let metrics = EvalMetrics::from_json(&value[k]);
            metrics.to_json() == value[k]
                && u32::from(metrics.wins) + u32::from(metrics.losses) == u32::from(metrics.total)
                && (metrics.win_rate_pct
                    - 100.0 * f64::from(metrics.wins) / f64::from(metrics.total))
                .abs()
                    < 1e-8
                && (0.0..=100.0).contains(&metrics.near_miss_pct)
        })
        && value.as_object().is_some_and(|v| v.len() == 10);
    if valid {
        Ok(value)
    } else {
        Err("档案格式、验证证据或参数范围无效".into())
    }
}

pub fn import(path: &Path, ledger: &mut StrategyLedger) -> Result<String, String> {
    let v = read(path)?;
    store(&directory(), &v)?;
    let asset = v["asset"].as_str().unwrap();
    let period = v["period"].as_str().unwrap();
    ledger.apply_profile(asset, period, CalibrationProfile::from_json(&v["profile"]))?;
    Ok(format!("已恢复 {asset} {period} 共振参数"))
}

pub fn export(asset: &str, period: &str, path: &Path) -> Result<String, String> {
    let v = fs::read_dir(directory())
        .map_err(|e| e.to_string())?
        .flatten()
        .filter_map(|e| read(&e.path()).ok())
        .filter(|v| v["asset"] == asset && v["period"] == period)
        .max_by_key(|v| v["stamp"].as_i64())
        .ok_or("没有匹配的已采纳档案")?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut out = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    serde_json::to_writer_pretty(&mut out, &v).map_err(|e| e.to_string())?;
    out.persist_noclobber(path).map_err(|e| e.to_string())?;
    Ok(format!("已导出至 {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_archive_requires_complete_winning_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let baseline = EvalMetrics {
            total: 10,
            wins: 4,
            losses: 6,
            win_rate_pct: 40.0,
            ..Default::default()
        };
        let candidate = EvalMetrics {
            wins: 6,
            losses: 4,
            win_rate_pct: 60.0,
            expectancy_r: 0.15,
            ..baseline
        };
        let mut payload = json!({"schema":"resonance/1","asset":"BTC","period":"日K","profile":CalibrationProfile::default().to_json(),"baseline":baseline.to_json(),"candidate":candidate.to_json(),"source":"walk_forward","training_samples":6,"approved":true,"stamp":1234});
        let path = store(dir.path(), &payload).unwrap();
        assert_eq!(read(&path).unwrap(), payload);
        payload["candidate"] = payload["baseline"].clone();
        assert!(read(&store(dir.path(), &payload).unwrap()).is_err());
        payload["candidate"] = candidate.to_json();
        payload["profile"]["min_rr"] = json!(90);
        assert!(read(&store(dir.path(), &payload).unwrap()).is_err());
    }
}
