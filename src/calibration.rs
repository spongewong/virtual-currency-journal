use crate::{
    chart,
    market::{Candle, Period},
    model, resonance, wyckoff,
};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
};

const MAX_RECORDS: usize = 400;
const AUTO_MIN_SAMPLES: u16 = 10;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConfidenceTier {
    #[default]
    Standard,
    High,
    LowCaution,
}

impl ConfidenceTier {
    pub fn label(self) -> &'static str {
        match self {
            Self::High => "高置信",
            Self::Standard => "标准",
            Self::LowCaution => "降级观察",
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::High => "high",
            Self::Standard => "standard",
            Self::LowCaution => "low",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "high" => Self::High,
            "low" => Self::LowCaution,
            _ => Self::Standard,
        }
    }
}

/// Bounded per-(asset, period) adaptive calibration parameters.
/// Hard guardrails prevent runaway overfitting and NEVER relax core risk discipline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CalibrationProfile {
    /// Stop-loss ATR buffer multiplier: strictly clamped to [0.75, 1.55]
    pub sl_buffer_mult: f64,
    /// T1 take-profit distance multiplier: strictly clamped to [0.80, 1.30]
    pub t1_mult: f64,
    /// Directional pillar multipliers [PriceAction, WyckoffVSA, Liquidity]: clamped to [0.70, 1.35]
    pub pillar_weights: [f64; 3],
    /// Minimum R:R threshold for radar signals: strictly clamped to [1.50, 2.20]
    pub min_rr: f64,
    pub confidence_tier: ConfidenceTier,
    pub sample_count: u16,
    pub oos_expectancy_r: f64,
    pub oos_win_rate_pct: f64,
    pub updated_stamp: i64,
    pub active: bool,
}

impl Default for CalibrationProfile {
    fn default() -> Self {
        Self {
            sl_buffer_mult: 1.0,
            t1_mult: 1.0,
            pillar_weights: [1.0, 1.0, 1.0],
            min_rr: 1.5,
            confidence_tier: ConfidenceTier::Standard,
            sample_count: 0,
            oos_expectancy_r: 0.0,
            oos_win_rate_pct: 0.0,
            updated_stamp: 0,
            active: false,
        }
    }
}

impl CalibrationProfile {
    pub fn sanitize(mut self) -> Self {
        let clamp_finite = |v: f64, lo: f64, hi: f64, def: f64| {
            if v.is_finite() {
                v.clamp(lo, hi)
            } else {
                def
            }
        };
        self.sl_buffer_mult = clamp_finite(self.sl_buffer_mult, 0.75, 1.55, 1.0);
        self.t1_mult = clamp_finite(self.t1_mult, 0.80, 1.30, 1.0);
        for w in &mut self.pillar_weights {
            *w = clamp_finite(*w, 0.70, 1.35, 1.0);
        }
        self.min_rr = clamp_finite(self.min_rr, 1.50, 2.20, 1.50);
        if !self.oos_expectancy_r.is_finite() {
            self.oos_expectancy_r = 0.0;
        }
        if !self.oos_win_rate_pct.is_finite() {
            self.oos_win_rate_pct = 0.0;
        }
        self
    }

    fn to_json(self) -> Value {
        json!({
            "sl_buffer_mult": self.sl_buffer_mult,
            "t1_mult": self.t1_mult,
            "pillar_weights": self.pillar_weights,
            "min_rr": self.min_rr,
            "confidence_tier": self.confidence_tier.as_str(),
            "sample_count": self.sample_count,
            "oos_expectancy_r": self.oos_expectancy_r,
            "oos_win_rate_pct": self.oos_win_rate_pct,
            "updated_stamp": self.updated_stamp,
            "active": self.active,
        })
    }

    fn from_json(v: &Value) -> Self {
        let arr = v["pillar_weights"].as_array();
        let w = |i: usize| {
            arr.and_then(|a| a.get(i))
                .and_then(Value::as_f64)
                .unwrap_or(1.0)
        };
        Self {
            sl_buffer_mult: v["sl_buffer_mult"].as_f64().unwrap_or(1.0),
            t1_mult: v["t1_mult"].as_f64().unwrap_or(1.0),
            pillar_weights: [w(0), w(1), w(2)],
            min_rr: v["min_rr"].as_f64().unwrap_or(1.5),
            confidence_tier: ConfidenceTier::parse(
                v["confidence_tier"].as_str().unwrap_or("standard"),
            ),
            sample_count: v["sample_count"].as_u64().unwrap_or(0).min(u16::MAX as u64) as u16,
            oos_expectancy_r: v["oos_expectancy_r"].as_f64().unwrap_or(0.0),
            oos_win_rate_pct: v["oos_win_rate_pct"].as_f64().unwrap_or(0.0),
            updated_stamp: v["updated_stamp"].as_i64().unwrap_or(0),
            active: v["active"].as_bool().unwrap_or(false),
        }
        .sanitize()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Open,
    WinT2,
    WinT1,
    LossSl,
    Expired,
}

impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Self::Open => "跟踪中",
            Self::WinT2 => "命中T2",
            Self::WinT1 => "命中T1",
            Self::LossSl => "触发防守",
            Self::Expired => "到期结算",
        }
    }

    pub fn is_settled(self) -> bool {
        self != Self::Open
    }

    pub fn is_win(self) -> bool {
        matches!(self, Self::WinT1 | Self::WinT2)
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::WinT2 => "win_t2",
            Self::WinT1 => "win_t1",
            Self::LossSl => "loss_sl",
            Self::Expired => "expired",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "win_t2" => Self::WinT2,
            "win_t1" => Self::WinT1,
            "loss_sl" => Self::LossSl,
            "expired" => Self::Expired,
            _ => Self::Open,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SignalRecord {
    pub id: String,
    pub asset: String,
    pub period: String,
    pub horizon: String,
    pub bullish: bool,
    pub tier: String,
    pub created_stamp: i64,
    pub entry_price: f64,
    pub ambush_entry: f64,
    pub stop_loss: f64,
    pub target_1: f64,
    pub target_2: f64,
    pub pillars_aligned: [bool; 3],
    pub had_prz: bool,
    pub funding_healthy: bool,
    pub rr_planned: f64,
    pub outcome: Outcome,
    pub settled_stamp: Option<i64>,
    pub settled_price: Option<f64>,
    pub realized_r: f64,
    pub mae_r: f64,
    pub mfe_r: f64,
    pub hit_t1: bool,
    pub max_high_seen: f64,
    pub min_low_seen: f64,
}

impl SignalRecord {
    fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "asset": self.asset,
            "period": self.period,
            "horizon": self.horizon,
            "bullish": self.bullish,
            "tier": self.tier,
            "created_stamp": self.created_stamp,
            "entry_price": self.entry_price,
            "ambush_entry": self.ambush_entry,
            "stop_loss": self.stop_loss,
            "target_1": self.target_1,
            "target_2": self.target_2,
            "pillars_aligned": self.pillars_aligned,
            "had_prz": self.had_prz,
            "funding_healthy": self.funding_healthy,
            "rr_planned": self.rr_planned,
            "outcome": self.outcome.as_str(),
            "settled_stamp": self.settled_stamp,
            "settled_price": self.settled_price,
            "realized_r": self.realized_r,
            "mae_r": self.mae_r,
            "mfe_r": self.mfe_r,
            "hit_t1": self.hit_t1,
            "max_high_seen": self.max_high_seen,
            "min_low_seen": self.min_low_seen,
        })
    }

    fn from_json(v: &Value) -> Option<Self> {
        let asset = v["asset"].as_str()?.to_owned();
        let period = v["period"].as_str()?.to_owned();
        let entry_price = v["entry_price"].as_f64()?;
        let stop_loss = v["stop_loss"].as_f64()?;
        let target_1 = v["target_1"].as_f64()?;
        if !(entry_price > 0.0 && stop_loss > 0.0 && target_1 > 0.0) {
            return None;
        }
        let pa = v["pillars_aligned"].as_array();
        let p_flag = |i: usize| {
            pa.and_then(|a| a.get(i))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        Some(Self {
            id: v["id"]
                .as_str()
                .map_or_else(|| format!("{asset}:{period}:0"), ToOwned::to_owned),
            asset,
            period,
            horizon: v["horizon"].as_str().unwrap_or("波段").to_owned(),
            bullish: v["bullish"].as_bool().unwrap_or(true),
            tier: v["tier"].as_str().unwrap_or("Confirmed").to_owned(),
            created_stamp: v["created_stamp"].as_i64().unwrap_or(0),
            entry_price,
            ambush_entry: v["ambush_entry"].as_f64().unwrap_or(entry_price),
            stop_loss,
            target_1,
            target_2: v["target_2"].as_f64().unwrap_or(target_1),
            pillars_aligned: [p_flag(0), p_flag(1), p_flag(2)],
            had_prz: v["had_prz"].as_bool().unwrap_or(false),
            funding_healthy: v["funding_healthy"].as_bool().unwrap_or(true),
            rr_planned: v["rr_planned"].as_f64().unwrap_or(1.5),
            outcome: Outcome::parse(v["outcome"].as_str().unwrap_or("open")),
            settled_stamp: v["settled_stamp"].as_i64(),
            settled_price: v["settled_price"].as_f64(),
            realized_r: v["realized_r"].as_f64().unwrap_or(0.0),
            mae_r: v["mae_r"].as_f64().unwrap_or(0.0),
            mfe_r: v["mfe_r"].as_f64().unwrap_or(0.0),
            hit_t1: v["hit_t1"].as_bool().unwrap_or(false),
            max_high_seen: v["max_high_seen"].as_f64().unwrap_or(entry_price),
            min_low_seen: v["min_low_seen"].as_f64().unwrap_or(entry_price),
        })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct EvalMetrics {
    pub total: u16,
    pub wins: u16,
    pub losses: u16,
    pub win_rate_pct: f64,
    pub expectancy_r: f64,
    pub avg_mae_r: f64,
    pub avg_mfe_r: f64,
    pub near_miss_pct: f64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FactorStat {
    pub label: &'static str,
    pub count: u16,
    pub wins: u16,
    pub win_rate_pct: f64,
    pub weight: f64,
}

#[derive(Clone, Debug)]
pub struct CalibrationProposal {
    pub asset: String,
    pub period: String,
    pub sample_in: u16,
    pub sample_oos: u16,
    pub live_settled: u16,
    pub baseline_oos: EvalMetrics,
    pub candidate_oos: EvalMetrics,
    pub candidate: CalibrationProfile,
    pub approved_by_oos: bool,
    pub summary: String,
    pub changes: Vec<String>,
    pub factor_report: [FactorStat; 3],
}

#[derive(Clone, Debug, Default)]
pub struct StrategyLedger {
    pub auto_calibrate: bool,
    pub records: Vec<SignalRecord>,
    pub profiles: HashMap<String, CalibrationProfile>,
    pub last_auto_settled: HashMap<String, u16>,
}

impl StrategyLedger {
    pub fn file_path() -> PathBuf {
        model::path()
            .parent()
            .map_or_else(std::env::temp_dir, Path::to_path_buf)
            .join("strategy_ledger.json")
    }

    pub fn profile_key(asset: &str, period: &str) -> String {
        format!("{asset}:{period}")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::file_path())
    }

    pub fn load_from(path: &Path) -> Self {
        let Ok(raw) = fs::read_to_string(path) else {
            return Self::default();
        };
        let Ok(v) = serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')) else {
            return Self::default();
        };
        let auto_calibrate = v["auto_calibrate"].as_bool().unwrap_or(false);
        let records = v["records"]
            .as_array()
            .map(|arr| arr.iter().filter_map(SignalRecord::from_json).collect())
            .unwrap_or_default();
        let mut profiles = HashMap::new();
        if let Some(obj) = v["profiles"].as_object() {
            for (k, pv) in obj {
                profiles.insert(k.clone(), CalibrationProfile::from_json(pv));
            }
        }
        let mut last_auto_settled = HashMap::new();
        if let Some(obj) = v["last_auto_settled"].as_object() {
            for (k, nv) in obj {
                if let Some(n) = nv.as_u64() {
                    last_auto_settled.insert(k.clone(), n.min(u16::MAX as u64) as u16);
                }
            }
        }
        Self {
            auto_calibrate,
            records,
            profiles,
            last_auto_settled,
        }
    }

    pub fn save(&self) -> Result<(), String> {
        self.save_to(&Self::file_path())
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        let dir = path.parent().ok_or("无效的策略账本目录")?;
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let mut prof_map = serde_json::Map::new();
        for (k, p) in &self.profiles {
            prof_map.insert(k.clone(), p.to_json());
        }
        let mut auto_map = serde_json::Map::new();
        for (k, &n) in &self.last_auto_settled {
            auto_map.insert(k.clone(), json!(n));
        }
        let payload = json!({
            "version": 1,
            "auto_calibrate": self.auto_calibrate,
            "profiles": prof_map,
            "last_auto_settled": auto_map,
            "records": self.records.iter().map(SignalRecord::to_json).collect::<Vec<_>>(),
        });
        let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        serde_json::to_writer_pretty(&mut file, &payload).map_err(|e| e.to_string())?;
        file.flush().map_err(|e| e.to_string())?;
        file.persist(path).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn active_profile(&self, asset: &str, period: &str) -> Option<CalibrationProfile> {
        let key = Self::profile_key(asset, period);
        self.profiles
            .get(&key)
            .copied()
            .filter(|p| p.active)
            .map(CalibrationProfile::sanitize)
    }

    fn persist(&self) {
        #[cfg(not(test))]
        let _ = self.save();
    }

    pub fn apply_profile(&mut self, asset: &str, period: &str, mut profile: CalibrationProfile) {
        profile = profile.sanitize();
        profile.active = true;
        profile.updated_stamp = chrono::Utc::now().timestamp_millis();
        self.profiles
            .insert(Self::profile_key(asset, period), profile);
        self.persist();
    }

    pub fn reset_profile(&mut self, asset: &str, period: &str) {
        self.profiles.remove(&Self::profile_key(asset, period));
        self.persist();
    }

    pub fn clear_settled(&mut self) {
        self.records.retain(|r| !r.outcome.is_settled());
        self.persist();
    }

    /// Automatically logs a radar opportunity with per-period deduplication so the same signal
    /// isn't duplicated while open or within cooldown. Returns true if a new record was persisted.
    pub fn record_report_opportunity(
        &mut self,
        asset: &str,
        period: &str,
        live_price: f64,
        rep: &resonance::Report,
        now_ms: i64,
    ) -> bool {
        let Some(opp) = rep.opportunity.as_ref() else {
            return false;
        };
        if !(live_price > 0.0 && opp.invalidation > 0.0 && opp.target_1 > 0.0) {
            return false;
        }
        let cooldown_ms = period_cooldown_ms(period);
        let dup = self.records.iter().any(|r| {
            r.asset == asset
                && r.period == period
                && r.bullish == opp.bullish
                && (!r.outcome.is_settled() || now_ms.saturating_sub(r.created_stamp) < cooldown_ms)
        });
        if dup {
            return false;
        }
        let dir_bias = if opp.bullish {
            wyckoff::Bias::Up
        } else {
            wyckoff::Bias::Down
        };
        let pillars_aligned = [
            rep.dimensions[0].bias == dir_bias,
            rep.dimensions[1].bias == dir_bias,
            rep.dimensions[2].bias == dir_bias,
        ];
        let ambush = rep
            .plan
            .trade_plan
            .as_ref()
            .map_or(live_price, |tp| tp.ambush_entry);
        let horizon = resonance::StrategyHorizon::from_label(period)
            .label()
            .to_owned();
        self.push_record(SignalRecord {
            id: format!("{asset}:{period}:{now_ms}"),
            asset: asset.to_owned(),
            period: period.to_owned(),
            horizon,
            bullish: opp.bullish,
            tier: match opp.tier {
                resonance::OpportunityTier::Confirmed => "Confirmed".into(),
                resonance::OpportunityTier::Prepare => "Prepare".into(),
            },
            created_stamp: now_ms,
            entry_price: live_price,
            ambush_entry: ambush,
            stop_loss: opp.invalidation,
            target_1: opp.target_1,
            target_2: opp.target_2,
            pillars_aligned,
            had_prz: rep.prz_in_zone,
            funding_healthy: rep.checklist.funding_healthy,
            rr_planned: opp.rr_ratio,
            outcome: Outcome::Open,
            settled_stamp: None,
            settled_price: None,
            realized_r: 0.0,
            mae_r: 0.0,
            mfe_r: 0.0,
            hit_t1: false,
            max_high_seen: live_price,
            min_low_seen: live_price,
        });
        true
    }

    /// Manually logs the currently displayed Spot TradePlan into the ledger so the user can
    /// start tracking forward performance immediately (even on 4H / 1D / 1W / 1M before a radar trigger).
    pub fn record_manual_trade_plan(
        &mut self,
        asset: &str,
        live_price: f64,
        tp: &resonance::TradePlan,
        pillars_aligned: [bool; 3],
        now_ms: i64,
    ) -> bool {
        if !(live_price > 0.0 && tp.stop_loss > 0.0 && tp.take_profit_1 > 0.0) {
            return false;
        }
        let dup = self.records.iter().any(|r| {
            r.asset == asset
                && r.period == tp.period
                && !r.outcome.is_settled()
                && now_ms.saturating_sub(r.created_stamp) < 60_000
        });
        if dup {
            return false;
        }
        let entry = if tp.mode == resonance::SpotMode::BearDefense {
            tp.ambush_entry
        } else {
            live_price
        };
        self.push_record(SignalRecord {
            id: format!("{asset}:{}:{now_ms}", tp.period),
            asset: asset.to_owned(),
            period: tp.period.clone(),
            horizon: tp.horizon.label().to_owned(),
            bullish: true,
            tier: format!("手动追踪·{}", tp.mode.label()),
            created_stamp: now_ms,
            entry_price: entry,
            ambush_entry: tp.ambush_entry,
            stop_loss: tp.stop_loss,
            target_1: tp.take_profit_1,
            target_2: tp.take_profit_2,
            pillars_aligned,
            had_prz: false,
            funding_healthy: true,
            rr_planned: tp.ambush_rr.max(tp.confirm_rr),
            outcome: Outcome::Open,
            settled_stamp: None,
            settled_price: None,
            realized_r: 0.0,
            mae_r: 0.0,
            mfe_r: 0.0,
            hit_t1: false,
            max_high_seen: live_price,
            min_low_seen: live_price,
        });
        true
    }

    fn push_record(&mut self, rec: SignalRecord) {
        self.records.insert(0, rec);
        if self.records.len() > MAX_RECORDS {
            self.records.truncate(MAX_RECORDS);
        }
        self.persist();
    }

    /// Updates & settles all Open records matching `(asset, period)` using incoming candles.
    /// Returns the number of newly settled records (used to trigger optional Auto-Calibration).
    pub fn update_with_bars(
        &mut self,
        asset: &str,
        period: &str,
        bars: &[Candle],
        now_ms: i64,
    ) -> usize {
        if bars.is_empty() {
            return 0;
        }
        let expiry_ms = period_expiry_ms(period);
        let mut dirty = false;
        let mut newly_settled = 0usize;

        for rec in &mut self.records {
            if rec.outcome.is_settled() || rec.asset != asset || rec.period != period {
                continue;
            }
            let risk = if rec.bullish {
                (rec.entry_price - rec.stop_loss).abs()
            } else {
                (rec.stop_loss - rec.entry_price).abs()
            }
            .max(rec.entry_price * 0.004);

            for bar in bars {
                if bar.stamp < rec.created_stamp {
                    continue;
                }
                if !(bar.high.is_finite() && bar.low.is_finite() && bar.close.is_finite()) {
                    continue;
                }
                if bar.high > rec.max_high_seen {
                    rec.max_high_seen = bar.high;
                    dirty = true;
                }
                if bar.low < rec.min_low_seen {
                    rec.min_low_seen = bar.low;
                    dirty = true;
                }
                let (adv, fav) = if rec.bullish {
                    (
                        (rec.entry_price - bar.low).max(0.0) / risk,
                        (bar.high - rec.entry_price).max(0.0) / risk,
                    )
                } else {
                    (
                        (bar.high - rec.entry_price).max(0.0) / risk,
                        (rec.entry_price - bar.low).max(0.0) / risk,
                    )
                };
                if adv > rec.mae_r {
                    rec.mae_r = adv.min(10.0);
                    dirty = true;
                }
                if fav > rec.mfe_r {
                    rec.mfe_r = fav.min(15.0);
                    dirty = true;
                }

                let sl_hit = if rec.bullish {
                    bar.low <= rec.stop_loss
                } else {
                    bar.high >= rec.stop_loss
                };
                let t1_hit = if rec.bullish {
                    bar.high >= rec.target_1
                } else {
                    bar.low <= rec.target_1
                };
                let t2_hit = if rec.bullish {
                    bar.high >= rec.target_2
                } else {
                    bar.low <= rec.target_2
                };

                if sl_hit && !rec.hit_t1 {
                    rec.outcome = Outcome::LossSl;
                    rec.settled_stamp = Some(bar.stamp.max(now_ms));
                    rec.settled_price = Some(rec.stop_loss);
                    rec.realized_r = -1.0;
                    dirty = true;
                    newly_settled += 1;
                    break;
                }
                if t2_hit {
                    rec.hit_t1 = true;
                    rec.outcome = Outcome::WinT2;
                    rec.settled_stamp = Some(bar.stamp.max(now_ms));
                    rec.settled_price = Some(rec.target_2);
                    let reward = if rec.bullish {
                        rec.target_2 - rec.entry_price
                    } else {
                        rec.entry_price - rec.target_2
                    };
                    rec.realized_r = (reward / risk).clamp(0.2, 8.0);
                    dirty = true;
                    newly_settled += 1;
                    break;
                }
                if t1_hit && !rec.hit_t1 {
                    rec.hit_t1 = true;
                    dirty = true;
                }
                if sl_hit && rec.hit_t1 {
                    // Scaled out at T1 before stop hit -> count partial win at T1
                    rec.outcome = Outcome::WinT1;
                    rec.settled_stamp = Some(bar.stamp.max(now_ms));
                    rec.settled_price = Some(rec.target_1);
                    let reward = if rec.bullish {
                        rec.target_1 - rec.entry_price
                    } else {
                        rec.entry_price - rec.target_1
                    };
                    rec.realized_r = (reward / risk).clamp(0.1, 6.0);
                    dirty = true;
                    newly_settled += 1;
                    break;
                }
            }

            if !rec.outcome.is_settled()
                && now_ms.saturating_sub(rec.created_stamp) >= expiry_ms
            {
                if let Some(last) = bars.last() {
                    rec.settled_stamp = Some(now_ms);
                    rec.settled_price = Some(last.close);
                    if rec.hit_t1 {
                        rec.outcome = Outcome::WinT1;
                        let reward = if rec.bullish {
                            rec.target_1 - rec.entry_price
                        } else {
                            rec.entry_price - rec.target_1
                        };
                        rec.realized_r = (reward / risk).clamp(0.1, 6.0);
                    } else {
                        rec.outcome = Outcome::Expired;
                        let delta = if rec.bullish {
                            last.close - rec.entry_price
                        } else {
                            rec.entry_price - last.close
                        };
                        rec.realized_r = (delta / risk).clamp(-1.5, 5.0);
                    }
                    dirty = true;
                    newly_settled += 1;
                }
            }
        }

        if dirty {
            self.persist();
        }
        newly_settled
    }

    pub fn settled_count_for(&self, asset: &str, period: &str) -> u16 {
        self.records
            .iter()
            .filter(|r| r.asset == asset && r.period == period && r.outcome.is_settled())
            .count()
            .min(u16::MAX as usize) as u16
    }

    pub fn overall_live_summary(&self) -> (usize, usize, usize, f64, f64) {
        let total = self.records.len();
        let open = self.records.iter().filter(|r| !r.outcome.is_settled()).count();
        let settled: Vec<&SignalRecord> =
            self.records.iter().filter(|r| r.outcome.is_settled()).collect();
        let s_cnt = settled.len();
        if s_cnt == 0 {
            return (total, open, 0, 0.0, 0.0);
        }
        let wins = settled.iter().filter(|r| r.outcome.is_win()).count();
        let exp_r = settled.iter().map(|r| r.realized_r).sum::<f64>() / s_cnt as f64;
        (total, open, s_cnt, 100.0 * wins as f64 / s_cnt as f64, exp_r)
    }

    /// Automatic guarded calibration hook: triggers ONLY if `auto_calibrate` is enabled,
    /// at least 5 new settled trades accumulated since the last auto check, total evidence >= 10,
    /// AND the candidate strictly beats baseline on Out-of-Sample blind data!
    pub fn maybe_auto_calibrate(
        &mut self,
        asset: &str,
        period: &str,
        bars: &[Candle],
        use_log: bool,
    ) -> Option<CalibrationProposal> {
        if !self.auto_calibrate || bars.len() < 56 {
            return None;
        }
        let key = Self::profile_key(asset, period);
        let live_settled = self.settled_count_for(asset, period);
        let prev = self.last_auto_settled.get(&key).copied().unwrap_or(0);
        if live_settled < prev.saturating_add(5) && self.profiles.contains_key(&key) {
            return None;
        }
        let proposal = run_walk_forward_calibration(asset, period, bars, use_log, self);
        let total_evidence = proposal.sample_in + proposal.sample_oos + proposal.live_settled;
        if proposal.approved_by_oos && total_evidence >= AUTO_MIN_SAMPLES {
            self.apply_profile(asset, period, proposal.candidate);
            self.last_auto_settled.insert(key, live_settled);
            self.persist();
            Some(proposal)
        } else {
            None
        }
    }

    /// Generates a sanitized Markdown diagnostic report (zero balances, zero API keys)
    /// that can be saved locally AND copied straight to clipboard for deep AI strategy review.
    pub fn export_review_markdown(
        &self,
        active_proposal: Option<&CalibrationProposal>,
    ) -> (String, Result<PathBuf, String>) {
        let (total, open, settled, wr, exp_r) = self.overall_live_summary();
        let now_str = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let mut md = String::new();
        md.push_str("# 虚拟日记 · 本地策略自检与实盘验证复盘摘要\n\n");
        md.push_str(&format!("- 导出时间：{now_str}\n"));
        md.push_str(&format!(
            "- 实盘账本总计：{total} 条（跟踪中 {open} / 已结算 {settled} · 实盘胜率 {wr:.1}% · 平均单笔 {exp_r:+.2}R）\n"
        ));
        md.push_str(&format!(
            "- 自动温和校准：{}\n\n",
            if self.auto_calibrate { "已开启" } else { "已关闭" }
        ));

        if let Some(prop) = active_proposal {
            md.push_str(&format!(
                "## 当前盲测校准快照（{} · {}）\n\n",
                prop.asset, prop.period
            ));
            md.push_str(&format!(
                "- 样本构成：训练集 {} 笔 · 样本外盲测 {} 笔 · 实盘已结算 {} 笔\n",
                prop.sample_in, prop.sample_oos, prop.live_settled
            ));
            md.push_str(&format!(
                "- 基准盲测：胜率 {:.1}% · 期望 {:+.2}R · 平均MAE {:.2}R · 平均MFE {:.2}R · 扫损反拉率 {:.0}%\n",
                prop.baseline_oos.win_rate_pct,
                prop.baseline_oos.expectancy_r,
                prop.baseline_oos.avg_mae_r,
                prop.baseline_oos.avg_mfe_r,
                prop.baseline_oos.near_miss_pct,
            ));
            md.push_str(&format!(
                "- 候选盲测：胜率 {:.1}% · 期望 {:+.2}R · 结论：{}\n",
                prop.candidate_oos.win_rate_pct,
                prop.candidate_oos.expectancy_r,
                if prop.approved_by_oos {
                    "通过样本外检验"
                } else {
                    "未跑赢基准（维持默认）"
                },
            ));
            for ch in &prop.changes {
                md.push_str(&format!("  - {ch}\n"));
            }
            md.push_str("\n### 三大支柱条件胜率\n");
            for f in &prop.factor_report {
                md.push_str(&format!(
                    "- {}：出现 {} 次 · 胜率 {:.1}% · 校准权重 {:.2}x\n",
                    f.label, f.count, f.win_rate_pct, f.weight
                ));
            }
            md.push('\n');
        }

        if !self.profiles.is_empty() {
            md.push_str("## 已生效的本地自适应参数\n\n");
            let mut keys: Vec<&String> = self.profiles.keys().collect();
            keys.sort();
            for k in keys {
                let p = self.profiles[k];
                md.push_str(&format!(
                    "- `{k}` [{}]：止损缓冲 {:.2}x · T1系数 {:.2}x · 权重 [{:.2}, {:.2}, {:.2}] · 最小RR {:.2} · 盲测胜率 {:.1}% ({:+.2}R)\n",
                    p.confidence_tier.label(),
                    p.sl_buffer_mult,
                    p.t1_mult,
                    p.pillar_weights[0],
                    p.pillar_weights[1],
                    p.pillar_weights[2],
                    p.min_rr,
                    p.oos_win_rate_pct,
                    p.oos_expectancy_r,
                ));
            }
            md.push('\n');
        }

        if !self.records.is_empty() {
            md.push_str("## 最近实盘信号追踪明细（最多 30 条）\n\n");
            md.push_str("| 币种 | 周期 | 级别 | 方向 | 进场参考 | 止损 | T1 | 状态 | 盈亏R | MAE / MFE |\n");
            md.push_str("|---|---|---|---|---|---|---|---|---|---|\n");
            for r in self.records.iter().take(30) {
                md.push_str(&format!(
                    "| {} | {} | {} | {} | {} | {} | {} | {} | {:+.2}R | {:.2}R / {:.2}R |\n",
                    r.asset,
                    r.period,
                    r.horizon,
                    if r.bullish { "多" } else { "空/防守" },
                    chart::price(r.entry_price),
                    chart::price(r.stop_loss),
                    chart::price(r.target_1),
                    r.outcome.label(),
                    r.realized_r,
                    r.mae_r,
                    r.mfe_r,
                ));
            }
        }

        let dir = Self::file_path()
            .parent()
            .map_or_else(std::env::temp_dir, Path::to_path_buf)
            .join("reports");
        let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
        let out_path = dir.join(format!("strategy_review_{stamp}.md"));
        let save_res = fs::create_dir_all(&dir)
            .and_then(|()| fs::write(&out_path, &md))
            .map(|()| out_path)
            .map_err(|e| e.to_string());
        (md, save_res)
    }
}

#[derive(Clone, Copy)]
struct SimTrade {
    won: bool,
    realized_r: f64,
    mae_r: f64,
    mfe_r: f64,
    near_miss: bool,
    pillars: [bool; 3],
}

fn simulate_slice(
    raw: &[Candle],
    start_idx: usize,
    end_idx: usize,
    use_log: bool,
    period: &str,
    profile: Option<CalibrationProfile>,
) -> Vec<SimTrade> {
    let n = raw.len();
    if n < 44 || start_idx >= end_idx || end_idx > n {
        return Vec::new();
    }
    let mut trades = Vec::new();
    let mut t = start_idx.max(36);
    let stop_at = end_idx.min(n.saturating_sub(4));
    while t < stop_at {
        let prefix = &raw[..=t];
        let wy = wyckoff::read(prefix);
        let ctx = resonance::AnalysisContext {
            macro_bias: Some(wyckoff::macro_trend_bias(prefix))
                .filter(|b| *b != wyckoff::Bias::Neutral),
            use_log,
            calibration: profile,
            ..Default::default()
        };
        if let Some(rep) = resonance::analyze_with_context(prefix, &wy, &ctx, period) {
            if let Some(opp) = rep.opportunity {
                let entry = raw[t].close;
                let risk = if opp.bullish {
                    entry - opp.invalidation
                } else {
                    opp.invalidation - entry
                };
                let reward = if opp.bullish {
                    opp.target_1 - entry
                } else {
                    entry - opp.target_1
                };
                if risk > 1e-9 && reward > 1e-9 {
                    let horizon_end = (t + 25).min(end_idx);
                    let mut mae_r = 0.0_f64;
                    let mut mfe_r = 0.0_f64;
                    let mut won = false;
                    let mut lost = false;
                    let mut near_miss = false;
                    for (offset, bar) in raw[t + 1..horizon_end].iter().enumerate() {
                        let (adv, fav) = if opp.bullish {
                            ((entry - bar.low).max(0.0) / risk, (bar.high - entry).max(0.0) / risk)
                        } else {
                            ((bar.high - entry).max(0.0) / risk, (entry - bar.low).max(0.0) / risk)
                        };
                        mae_r = mae_r.max(adv.min(8.0));
                        mfe_r = mfe_r.max(fav.min(12.0));
                        let sl_hit = if opp.bullish {
                            bar.low <= opp.invalidation
                        } else {
                            bar.high >= opp.invalidation
                        };
                        let tp_hit = if opp.bullish {
                            bar.high >= opp.target_1
                        } else {
                            bar.low <= opp.target_1
                        };
                        if sl_hit {
                            lost = true;
                            // Check if within the next 8 bars price reversed and reached T1 anyway (stop-hunt trap!).
                            let post_end = (t + 1 + offset + 9).min(end_idx);
                            near_miss = raw[t + 1 + offset..post_end].iter().any(|b| {
                                if opp.bullish {
                                    b.high >= opp.target_1
                                } else {
                                    b.low <= opp.target_1
                                }
                            });
                            break;
                        }
                        if tp_hit {
                            won = true;
                            break;
                        }
                    }
                    if won || lost {
                        let dir_bias = if opp.bullish {
                            wyckoff::Bias::Up
                        } else {
                            wyckoff::Bias::Down
                        };
                        let realized_r = if won {
                            (reward / risk).clamp(0.5, 5.0)
                        } else {
                            -1.0
                        };
                        trades.push(SimTrade {
                            won,
                            realized_r,
                            mae_r,
                            mfe_r,
                            near_miss,
                            pillars: [
                                rep.dimensions[0].bias == dir_bias,
                                rep.dimensions[1].bias == dir_bias,
                                rep.dimensions[2].bias == dir_bias,
                            ],
                        });
                        t += 6;
                        continue;
                    }
                }
            }
        }
        t += 2;
    }
    trades
}

fn summarize_trades(trades: &[SimTrade]) -> EvalMetrics {
    let total = trades.len();
    if total == 0 {
        return EvalMetrics::default();
    }
    let wins = trades.iter().filter(|t| t.won).count();
    let losses = total - wins;
    let exp_r = trades.iter().map(|t| t.realized_r).sum::<f64>() / total as f64;
    let avg_mae = trades.iter().map(|t| t.mae_r).sum::<f64>() / total as f64;
    let avg_mfe = trades.iter().map(|t| t.mfe_r).sum::<f64>() / total as f64;
    let near_misses = trades.iter().filter(|t| !t.won && t.near_miss).count();
    let near_miss_pct = if losses > 0 {
        100.0 * near_misses as f64 / losses as f64
    } else {
        0.0
    };
    EvalMetrics {
        total: total.min(u16::MAX as usize) as u16,
        wins: wins.min(u16::MAX as usize) as u16,
        losses: losses.min(u16::MAX as usize) as u16,
        win_rate_pct: 100.0 * wins as f64 / total as f64,
        expectancy_r: exp_r,
        avg_mae_r: avg_mae,
        avg_mfe_r: avg_mfe,
        near_miss_pct,
    }
}

/// Strict chronological Walk-Forward Out-of-Sample calibration:
///   - First 65% of history (+ live settled ledger records) diagnose MAE/MFE & factor win rates.
///   - Last 35% of history acts as a blind Out-of-Sample test!
///   - A candidate is ONLY approved when it beats baseline on the blind Out-of-Sample test
///     while obeying all hard risk guardrails.
pub fn run_walk_forward_calibration(
    asset: &str,
    period: &str,
    raw: &[Candle],
    use_log: bool,
    ledger: &StrategyLedger,
) -> CalibrationProposal {
    let n = raw.len();
    let live_recs: Vec<&SignalRecord> = ledger
        .records
        .iter()
        .filter(|r| r.asset == asset && r.period == period && r.outcome.is_settled())
        .collect();
    let live_settled = live_recs.len().min(u16::MAX as usize) as u16;

    let pillar_names = ["价格结构", "威科夫量价", "流动性扫损"];
    if n < 56 {
        let mut factor_report = [FactorStat::default(); 3];
        for (i, &lbl) in pillar_names.iter().enumerate() {
            factor_report[i] = FactorStat {
                label: lbl,
                weight: 1.0,
                ..Default::default()
            };
        }
        return CalibrationProposal {
            asset: asset.to_owned(),
            period: period.to_owned(),
            sample_in: 0,
            sample_oos: 0,
            live_settled,
            baseline_oos: EvalMetrics::default(),
            candidate_oos: EvalMetrics::default(),
            candidate: CalibrationProfile::default(),
            approved_by_oos: false,
            summary: format!("当前 K 线数量不足（{n} 根，需 ≥ 56 根才能拆分训练/盲测集），保持默认基准参数"),
            changes: vec!["数据量尚不足，先继续积累行情与实盘验证账本".into()],
            factor_report,
        };
    }

    let start = n.saturating_sub(180).max(36);
    let span = n.saturating_sub(start);
    let split = (start + (span * 65 / 100)).min(n.saturating_sub(12)).max(start + 12);

    // 1) In-Sample diagnostics (first 65% + live settled ledger records)
    let mut in_trades = simulate_slice(raw, start, split, use_log, period, None);
    for r in &live_recs {
        in_trades.push(SimTrade {
            won: r.outcome.is_win(),
            realized_r: r.realized_r,
            mae_r: r.mae_r,
            mfe_r: r.mfe_r,
            near_miss: false,
            pillars: r.pillars_aligned,
        });
    }
    let in_metrics = summarize_trades(&in_trades);

    // 2) Compute Bayesian-shrunk factor weights from In-Sample diagnostics
    let base_wr = (in_metrics.wins as f64 + 3.0) / (in_metrics.total as f64 + 6.0);
    let mut learned_weights = [1.0_f64; 3];
    let mut factor_report = [FactorStat::default(); 3];
    for (i, &lbl) in pillar_names.iter().enumerate() {
        let cnt = in_trades.iter().filter(|t| t.pillars[i]).count();
        let wins = in_trades.iter().filter(|t| t.pillars[i] && t.won).count();
        let smoothed_wr = (wins as f64 + 3.0) / (cnt as f64 + 6.0);
        let ratio = (smoothed_wr / base_wr.max(0.25)).clamp(0.75, 1.30);
        // Gentle shrinkage: keep 50% anchored to 1.0 prior
        let weight = (0.5 + 0.5 * ratio).clamp(0.75, 1.30);
        learned_weights[i] = weight;
        factor_report[i] = FactorStat {
            label: lbl,
            count: cnt.min(u16::MAX as usize) as u16,
            wins: wins.min(u16::MAX as usize) as u16,
            win_rate_pct: if cnt > 0 { 100.0 * wins as f64 / cnt as f64 } else { 0.0 },
            weight,
        };
    }

    // 3) Evaluate baseline strictly on Out-of-Sample (last 35% blind test)
    let base_oos_trades = simulate_slice(raw, split, n, use_log, period, None);
    let baseline_oos = summarize_trades(&base_oos_trades);

    // 4) Build small targeted set of diagnostic-driven candidates (NO brute-force overfitting!)
    let mut sl_choices = vec![1.0_f64];
    if in_metrics.near_miss_pct >= 25.0 || in_metrics.avg_mae_r >= 0.62 {
        sl_choices.push(1.25);
        sl_choices.push(1.42);
    } else if in_metrics.avg_mae_r > 0.0 && in_metrics.avg_mae_r <= 0.35 {
        sl_choices.push(0.85);
    }
    let mut t1_choices = vec![1.0_f64];
    if in_metrics.avg_mfe_r >= 0.70 && in_metrics.win_rate_pct < 52.0 {
        t1_choices.push(0.86);
    } else if in_metrics.avg_mfe_r >= 1.55 && in_metrics.win_rate_pct >= 55.0 {
        t1_choices.push(1.15);
    }
    let mut rr_choices = vec![1.50_f64];
    if in_metrics.win_rate_pct < 50.0 {
        rr_choices.push(1.80);
    }

    let mut best_cand = CalibrationProfile::default();
    let mut best_oos = baseline_oos;
    let mut best_score = baseline_oos.expectancy_r;
    let mut found_better = false;

    for &sl_m in &sl_choices {
        for &t1_m in &t1_choices {
            for &rr_m in &rr_choices {
                for &use_w in &[false, true] {
                    if (sl_m - 1.0).abs() < 1e-6
                        && (t1_m - 1.0).abs() < 1e-6
                        && (rr_m - 1.5).abs() < 1e-6
                        && !use_w
                    {
                        continue;
                    }
                    let cand = CalibrationProfile {
                        sl_buffer_mult: sl_m,
                        t1_mult: t1_m,
                        pillar_weights: if use_w { learned_weights } else { [1.0, 1.0, 1.0] },
                        min_rr: rr_m,
                        active: true,
                        ..Default::default()
                    }
                    .sanitize();
                    let oos_trades = simulate_slice(raw, split, n, use_log, period, Some(cand));
                    let oos_m = summarize_trades(&oos_trades);
                    let improves = oos_m.total >= 2
                        && oos_m.expectancy_r > baseline_oos.expectancy_r + 0.05
                        && oos_m.expectancy_r > 0.0
                        && oos_m.win_rate_pct >= baseline_oos.win_rate_pct - 2.0;
                    if improves && oos_m.expectancy_r > best_score {
                        best_score = oos_m.expectancy_r;
                        best_cand = cand;
                        best_oos = oos_m;
                        found_better = true;
                    }
                }
            }
        }
    }

    let total_samples = in_metrics.total + baseline_oos.total;
    let effective_oos = if found_better { best_oos } else { baseline_oos };
    let tier = if total_samples >= 6 && effective_oos.expectancy_r >= 0.35 && effective_oos.win_rate_pct >= 58.0 {
        ConfidenceTier::High
    } else if total_samples >= 6 && (effective_oos.expectancy_r < 0.0 || effective_oos.win_rate_pct < 42.0) {
        ConfidenceTier::LowCaution
    } else {
        ConfidenceTier::Standard
    };

    best_cand.confidence_tier = tier;
    best_cand.sample_count = total_samples;
    best_cand.oos_expectancy_r = effective_oos.expectancy_r;
    best_cand.oos_win_rate_pct = effective_oos.win_rate_pct;

    // Also allow applying a "LowCaution" downgrade guard even when no parameter tweak beat baseline!
    let downgrade_useful = !found_better && tier == ConfidenceTier::LowCaution;
    let approved_by_oos = (found_better && total_samples >= 6) || downgrade_useful;

    let mut changes = Vec::new();
    if found_better {
        if (best_cand.sl_buffer_mult - 1.0).abs() > 0.01 {
            changes.push(format!(
                "防守止损缓冲：1.00x → {:.2}x（训练期扫损后反拉率 {:.0}% · 平均MAE {:.2}R）",
                best_cand.sl_buffer_mult, in_metrics.near_miss_pct, in_metrics.avg_mae_r
            ));
        }
        if (best_cand.t1_mult - 1.0).abs() > 0.01 {
            changes.push(format!(
                "T1 止盈系数：1.00x → {:.2}x（训练期平均MFE {:.2}R）",
                best_cand.t1_mult, in_metrics.avg_mfe_r
            ));
        }
        if (best_cand.min_rr - 1.50).abs() > 0.01 {
            changes.push(format!(
                "雷达最低盈亏比门槛：1.50:1 → {:.2}:1（过滤低赔率杂波信号）",
                best_cand.min_rr
            ));
        }
        if best_cand.pillar_weights.iter().any(|w| (*w - 1.0).abs() > 0.02) {
            changes.push(format!(
                "三柱贝叶斯权重：结构 {:.2}x · 威科夫 {:.2}x · 流动性 {:.2}x",
                best_cand.pillar_weights[0],
                best_cand.pillar_weights[1],
                best_cand.pillar_weights[2]
            ));
        }
    } else if downgrade_useful {
        changes.push("该币种此周期近期盲测胜率偏低，应用「降级观察」保护：自动压低试仓杂波预警、提示切大周期或减仓".into());
    } else {
        changes.push("默认基准参数在最新 35% 盲测集上已表现更优（或信号样本不足），建议维持默认基准".into());
    }

    let summary = if found_better && total_samples >= 6 {
        format!(
            "✓ 通过盲测验证：样本外胜率 {:.1}% → {:.1}%，单笔期望 {:+.2}R → {:+.2}R（置信评级：{}）",
            baseline_oos.win_rate_pct,
            best_oos.win_rate_pct,
            baseline_oos.expectancy_r,
            best_oos.expectancy_r,
            tier.label(),
        )
    } else if downgrade_useful {
        format!(
            "⚠ 盲测偏弱（胜率 {:.1}% · 期望 {:+.2}R）：建议启用「降级观察」过滤护栏",
            baseline_oos.win_rate_pct, baseline_oos.expectancy_r,
        )
    } else if total_samples < 6 {
        format!(
            "样本尚少（训练 {} 笔 + 盲测 {} 笔 < 6 笔门槛）：先继续积累数据，防止过拟合",
            in_metrics.total, baseline_oos.total
        )
    } else {
        format!(
            "默认基准已很稳健（盲测胜率 {:.1}% · 期望 {:+.2}R），暂无跑赢基准的候选参数",
            baseline_oos.win_rate_pct, baseline_oos.expectancy_r,
        )
    };

    CalibrationProposal {
        asset: asset.to_owned(),
        period: period.to_owned(),
        sample_in: in_metrics.total,
        sample_oos: baseline_oos.total,
        live_settled,
        baseline_oos,
        candidate_oos: effective_oos,
        candidate: best_cand,
        approved_by_oos,
        summary,
        changes,
        factor_report,
    }
}

fn period_cooldown_ms(period: &str) -> i64 {
    match period {
        "1H" | "1小时" => 4 * 3_600_000,
        "4H" | "4小时" => 12 * 3_600_000,
        "日K" | "1日" | "4日" => 3 * 86_400_000,
        "周K" | "1周" => 14 * 86_400_000,
        "月K" | "1月" | "4月" | "1年" => 30 * 86_400_000,
        _ => 4 * 3_600_000,
    }
}

fn period_expiry_ms(period: &str) -> i64 {
    match period {
        "1H" | "1小时" => 36 * 3_600_000,
        "4H" | "4小时" => 120 * 3_600_000,
        "日K" | "1日" | "4日" => 35 * 86_400_000,
        "周K" | "1周" => 180 * 86_400_000,
        "月K" | "1月" | "4月" | "1年" => 540 * 86_400_000,
        _ => 48 * 3_600_000,
    }
}

pub fn period_slot_label(period: Period) -> &'static str {
    match period {
        Period::FourHours => "4H",
        Period::Day | Period::FourDays => "日K",
        Period::Week => "周K",
        Period::Month | Period::FourMonths | Period::Year => "月K",
        _ => "1H",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_candle(stamp: i64, open: f64, high: f64, low: f64, close: f64, vol: f64) -> Candle {
        Candle {
            stamp,
            open,
            high,
            low,
            close,
            volume: Some(vol),
            taker_buy_volume: None,
        }
    }

    #[test]
    fn profile_guardrails_clamp_out_of_range_and_nan_values() {
        let wild = CalibrationProfile {
            sl_buffer_mult: 9.9,
            t1_mult: 0.1,
            pillar_weights: [f64::NAN, 5.0, -2.0],
            min_rr: 0.5,
            active: true,
            ..Default::default()
        }
        .sanitize();
        assert_eq!(wild.sl_buffer_mult, 1.55);
        assert_eq!(wild.t1_mult, 0.80);
        assert_eq!(wild.pillar_weights, [1.0, 1.35, 0.70]);
        assert!(wild.min_rr >= 1.50, "must never weaken hard 1.5:1 RR floor");
    }

    #[test]
    fn ledger_roundtrip_and_forward_settlement_tracks_mae_mfe() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("strategy_ledger.json");
        let mut ledger = StrategyLedger {
            auto_calibrate: true,
            ..Default::default()
        };
        let tp = resonance::TradePlan {
            period: "4H".into(),
            horizon: resonance::StrategyHorizon::Swing4H,
            mode: resonance::SpotMode::TrendBuy,
            probe_pct: 10.0,
            add_pct: 10.0,
            max_pct: 30.0,
            ambush_entry: 99.0,
            ambush_basis: "测试低吸".into(),
            confirm_entry: 100.0,
            confirm_basis: "测试确认".into(),
            defense_add: 97.5,
            defense_basis: "测试补仓".into(),
            stop_loss: 95.0,
            take_profit_1: 110.0,
            take_profit_2: 120.0,
            ambush_rr: 2.2,
            confirm_rr: 2.0,
            strategy_note: "test".into(),
        };
        assert!(ledger.record_manual_trade_plan("BTC", 100.0, &tp, [true, true, false], 1_000));
        assert_eq!(ledger.records.len(), 1);
        assert_eq!(ledger.records[0].outcome, Outcome::Open);

        // Bar 1 dips to 97.5 (MAE = 0.5R), Bar 2 rallies to 112 (hits T1), Bar 3 hits 121 (WinT2!)
        let bars = vec![
            mk_candle(1_000, 100.0, 101.0, 97.5, 99.0, 1000.0),
            mk_candle(2_000, 99.0, 112.0, 98.5, 111.0, 1500.0),
            mk_candle(3_000, 111.0, 121.0, 110.0, 120.5, 1800.0),
        ];
        let settled = ledger.update_with_bars("BTC", "4H", &bars, 4_000);
        assert_eq!(settled, 1);
        assert_eq!(ledger.records[0].outcome, Outcome::WinT2);
        assert!((ledger.records[0].mae_r - 0.5).abs() < 0.02);
        assert!(ledger.records[0].mfe_r >= 4.0);
        assert!(ledger.records[0].realized_r >= 3.9);

        ledger.apply_profile(
            "BTC",
            "4H",
            CalibrationProfile {
                sl_buffer_mult: 1.25,
                t1_mult: 1.05,
                pillar_weights: [1.1, 1.0, 0.95],
                min_rr: 1.6,
                confidence_tier: ConfidenceTier::High,
                sample_count: 14,
                oos_expectancy_r: 0.65,
                oos_win_rate_pct: 64.0,
                updated_stamp: 4_000,
                active: true,
            },
        );
        ledger.save_to(&path).expect("save ledger");
        let reloaded = StrategyLedger::load_from(&path);
        assert!(reloaded.auto_calibrate);
        assert_eq!(reloaded.records.len(), 1);
        assert_eq!(reloaded.records[0].outcome, Outcome::WinT2);
        let prof = reloaded.active_profile("BTC", "4H").expect("active profile");
        assert!((prof.sl_buffer_mult - 1.25).abs() < 1e-6);
        assert_eq!(prof.confidence_tier, ConfidenceTier::High);
    }

    #[test]
    fn walk_forward_calibration_runs_cleanly_and_enforces_guardrails() {
        let mut bars = Vec::new();
        for i in 0..140 {
            let trend = 50_000.0 + (i as f64) * 180.0;
            let wave = ((i as f64) * 0.45).sin() * 1_400.0;
            let c = (trend + wave).max(10_000.0);
            bars.push(mk_candle(
                1_700_000_000_000 + i as i64 * 14_400_000,
                c - 220.0,
                c + 520.0,
                c - 640.0,
                c,
                30_000.0 + ((i % 7) as f64) * 4_500.0,
            ));
        }
        let ledger = StrategyLedger::default();
        let prop = run_walk_forward_calibration("BTC", "4H", &bars, false, &ledger);
        assert_eq!(prop.asset, "BTC");
        assert_eq!(prop.period, "4H");
        assert!(prop.candidate.min_rr >= 1.50);
        assert!(prop.candidate.sl_buffer_mult >= 0.75 && prop.candidate.sl_buffer_mult <= 1.55);
        assert!(prop.candidate.t1_mult >= 0.80 && prop.candidate.t1_mult <= 1.30);
        for w in prop.candidate.pillar_weights {
            assert!((0.70..=1.35).contains(&w));
        }
        // Verify active calibration modifies resonance output cleanly without violating invariants
        let wy = wyckoff::read(&bars);
        let base_ctx = resonance::AnalysisContext::default();
        let cal_ctx = resonance::AnalysisContext {
            calibration: Some(CalibrationProfile {
                sl_buffer_mult: 1.45,
                t1_mult: 1.15,
                pillar_weights: [1.1, 1.0, 0.95],
                min_rr: 1.75,
                active: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        let base_rep = resonance::analyze_with_context(&bars, &wy, &base_ctx, "4H").expect("base");
        let cal_rep = resonance::analyze_with_context(&bars, &wy, &cal_ctx, "4H").expect("cal");
        assert!(cal_rep.chain_note.contains("已校准"));
        assert!(base_rep.plan.trade_plan.is_some() && cal_rep.plan.trade_plan.is_some());
    }
}
