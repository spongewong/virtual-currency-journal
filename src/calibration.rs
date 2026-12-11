use crate::{
    analysis, chart,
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
const MAX_EVOLUTIONS: usize = 60;
const AUTO_MIN_SAMPLES: u16 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurvivalState {
    /// 供养金充足且策略累计盈利为正：策略反哺供养 AI 繁盛进化
    Thriving,
    /// 供养金健康：正常运转与自我验证
    Healthy,
    /// 供养金跌破警戒线（<$2.50）：向 Gemini 下发濒危生存通牒
    Critical,
    /// 供养金耗尽（≤$0.00）：硬性终止供养，禁止再调用 Gemini API
    Terminated,
}

impl SurvivalState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Thriving => "繁盛自养",
            Self::Healthy => "正常存活",
            Self::Critical => "濒危预警",
            Self::Terminated => "断供休眠",
        }
    }
}

/// Economic self-funding ledger for Gemini AI.
/// Profits from verified strategy trades feed Gemini's compute sustenance pool;
/// losing trades impose accountability penalties, and each Gemini reflection burns sustenance.
/// If balance hits $0.00, sustenance is strictly terminated (hard API gate).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurvivalAccount {
    pub balance_usd: f64,
    pub initial_grant_usd: f64,
    pub unit_risk_usd: f64,
    pub profit_share_pct: f64,
    pub loss_penalty_pct: f64,
    pub think_cost_usd: f64,
    pub total_strategy_pnl_usd: f64,
    pub total_fed_to_ai_usd: f64,
    pub total_penalties_usd: f64,
    pub total_metabolic_burn_usd: f64,
    pub total_real_api_cost_usd: f64,
    pub total_tokens: u64,
    pub generation: u32,
    pub accepted_evolutions: u32,
    pub rejected_evolutions: u32,
    pub revive_count: u32,
    pub consecutive_losses: u16,
    pub auto_gemini_evolve: bool,
}

impl Default for SurvivalAccount {
    fn default() -> Self {
        Self {
            balance_usd: 5.0,
            initial_grant_usd: 5.0,
            unit_risk_usd: 100.0,
            profit_share_pct: 5.0,
            loss_penalty_pct: 1.5,
            think_cost_usd: 0.25,
            total_strategy_pnl_usd: 0.0,
            total_fed_to_ai_usd: 0.0,
            total_penalties_usd: 0.0,
            total_metabolic_burn_usd: 0.0,
            total_real_api_cost_usd: 0.0,
            total_tokens: 0,
            generation: 0,
            accepted_evolutions: 0,
            rejected_evolutions: 0,
            revive_count: 0,
            consecutive_losses: 0,
            auto_gemini_evolve: false,
        }
    }
}

impl SurvivalAccount {
    pub fn state(&self) -> SurvivalState {
        if self.balance_usd <= 1e-6 {
            SurvivalState::Terminated
        } else if self.balance_usd < 2.50 {
            SurvivalState::Critical
        } else if self.balance_usd >= 10.0 && self.total_strategy_pnl_usd > 0.0 {
            SurvivalState::Thriving
        } else {
            SurvivalState::Healthy
        }
    }

    pub fn can_fund_gemini(&self) -> bool {
        self.balance_usd >= self.think_cost_usd.min(0.05) && self.state() != SurvivalState::Terminated
    }

    pub fn remaining_thoughts(&self) -> u32 {
        if self.balance_usd <= 0.0 || self.think_cost_usd <= 0.0 {
            0
        } else {
            (self.balance_usd / self.think_cost_usd).floor() as u32
        }
    }

    /// Settles a verified trade's R-multiple into the AI's survival economics:
    ///   - Winning trade feeds `profit_share_pct`% of strategy profit into AI sustenance!
    ///   - Losing trade deducts `loss_penalty_pct`% as accountability burn (can trigger Termination!).
    pub fn on_trade_settled(&mut self, realized_r: f64) {
        if !realized_r.is_finite() {
            return;
        }
        let pnl_usd = realized_r * self.unit_risk_usd;
        self.total_strategy_pnl_usd += pnl_usd;
        if realized_r > 0.0 {
            let feed = pnl_usd * (self.profit_share_pct / 100.0);
            self.balance_usd += feed;
            self.total_fed_to_ai_usd += feed;
            self.consecutive_losses = 0;
        } else if realized_r < 0.0 {
            let penalty = (-pnl_usd) * (self.loss_penalty_pct / 100.0);
            self.balance_usd = (self.balance_usd - penalty).max(0.0);
            self.total_penalties_usd += penalty;
            self.consecutive_losses = self.consecutive_losses.saturating_add(1);
        }
    }

    /// Charges metabolic survival cost + actual estimated AI API cost when an AI runs an evolution cycle.
    pub fn charge_gemini_thought(&mut self, usage: &analysis::AiUsage, accepted: bool) {
        let burn = self.think_cost_usd + usage.est_api_cost_usd;
        self.balance_usd = (self.balance_usd - burn).max(0.0);
        self.total_metabolic_burn_usd += self.think_cost_usd;
        self.total_real_api_cost_usd += usage.est_api_cost_usd;
        self.total_tokens = self
            .total_tokens
            .saturating_add(usage.prompt_tokens.saturating_add(usage.output_tokens));
        self.generation = self.generation.saturating_add(1);
        if accepted {
            self.accepted_evolutions = self.accepted_evolutions.saturating_add(1);
        } else {
            self.rejected_evolutions = self.rejected_evolutions.saturating_add(1);
        }
    }

    /// Manual emergency restart grant from user when Gemini has been terminated or is critical.
    pub fn revive_grant(&mut self, amount_usd: f64) {
        let amt = amount_usd.clamp(1.0, 50.0);
        self.balance_usd += amt;
        self.revive_count = self.revive_count.saturating_add(1);
        self.consecutive_losses = 0;
    }

    fn to_json(self) -> Value {
        json!({
            "balance_usd": self.balance_usd,
            "initial_grant_usd": self.initial_grant_usd,
            "unit_risk_usd": self.unit_risk_usd,
            "profit_share_pct": self.profit_share_pct,
            "loss_penalty_pct": self.loss_penalty_pct,
            "think_cost_usd": self.think_cost_usd,
            "total_strategy_pnl_usd": self.total_strategy_pnl_usd,
            "total_fed_to_ai_usd": self.total_fed_to_ai_usd,
            "total_penalties_usd": self.total_penalties_usd,
            "total_metabolic_burn_usd": self.total_metabolic_burn_usd,
            "total_real_api_cost_usd": self.total_real_api_cost_usd,
            "total_tokens": self.total_tokens,
            "generation": self.generation,
            "accepted_evolutions": self.accepted_evolutions,
            "rejected_evolutions": self.rejected_evolutions,
            "revive_count": self.revive_count,
            "consecutive_losses": self.consecutive_losses,
            "auto_gemini_evolve": self.auto_gemini_evolve,
        })
    }

    fn from_json(v: &Value) -> Self {
        if !v.is_object() {
            return Self::default();
        }
        let def = Self::default();
        let f = |k: &str, d: f64| {
            v[k].as_f64()
                .filter(|x| x.is_finite())
                .unwrap_or(d)
        };
        Self {
            balance_usd: f("balance_usd", def.balance_usd).max(0.0),
            initial_grant_usd: f("initial_grant_usd", def.initial_grant_usd).max(1.0),
            unit_risk_usd: f("unit_risk_usd", def.unit_risk_usd).clamp(10.0, 100_000.0),
            profit_share_pct: f("profit_share_pct", def.profit_share_pct).clamp(1.0, 30.0),
            loss_penalty_pct: f("loss_penalty_pct", def.loss_penalty_pct).clamp(0.5, 20.0),
            think_cost_usd: f("think_cost_usd", def.think_cost_usd).clamp(0.05, 5.0),
            total_strategy_pnl_usd: f("total_strategy_pnl_usd", 0.0),
            total_fed_to_ai_usd: f("total_fed_to_ai_usd", 0.0).max(0.0),
            total_penalties_usd: f("total_penalties_usd", 0.0).max(0.0),
            total_metabolic_burn_usd: f("total_metabolic_burn_usd", 0.0).max(0.0),
            total_real_api_cost_usd: f("total_real_api_cost_usd", 0.0).max(0.0),
            total_tokens: v["total_tokens"].as_u64().unwrap_or(0),
            generation: v["generation"].as_u64().unwrap_or(0).min(u32::MAX as u64) as u32,
            accepted_evolutions: v["accepted_evolutions"].as_u64().unwrap_or(0).min(u32::MAX as u64) as u32,
            rejected_evolutions: v["rejected_evolutions"].as_u64().unwrap_or(0).min(u32::MAX as u64) as u32,
            revive_count: v["revive_count"].as_u64().unwrap_or(0).min(u32::MAX as u64) as u32,
            consecutive_losses: v["consecutive_losses"].as_u64().unwrap_or(0).min(u16::MAX as u64) as u16,
            auto_gemini_evolve: v["auto_gemini_evolve"].as_bool().unwrap_or(false),
        }
    }
}

/// Persistent memory of each Gemini AI self-critique & Out-of-Sample evolution attempt.
#[derive(Clone, Debug)]
pub struct EvolutionRecord {
    pub generation: u32,
    pub stamp: i64,
    pub asset: String,
    pub period: String,
    pub model: String,
    pub diagnosis: String,
    pub self_critique: String,
    pub expected_improvement: String,
    pub next_rule_hint: String,
    pub proposed: CalibrationProfile,
    pub baseline_oos: EvalMetrics,
    pub gemini_oos: EvalMetrics,
    pub verdict_passed: bool,
    pub applied: bool,
    pub verdict_note: String,
    pub tokens_used: u64,
    pub api_cost_usd: f64,
    pub balance_after_usd: f64,
}

impl EvolutionRecord {
    fn to_json(&self) -> Value {
        json!({
            "generation": self.generation,
            "stamp": self.stamp,
            "asset": self.asset,
            "period": self.period,
            "model": self.model,
            "diagnosis": self.diagnosis,
            "self_critique": self.self_critique,
            "expected_improvement": self.expected_improvement,
            "next_rule_hint": self.next_rule_hint,
            "proposed": self.proposed.to_json(),
            "baseline_oos": self.baseline_oos.to_json(),
            "gemini_oos": self.gemini_oos.to_json(),
            "verdict_passed": self.verdict_passed,
            "applied": self.applied,
            "verdict_note": self.verdict_note,
            "tokens_used": self.tokens_used,
            "api_cost_usd": self.api_cost_usd,
            "balance_after_usd": self.balance_after_usd,
        })
    }

    fn from_json(v: &Value) -> Option<Self> {
        let asset = v["asset"].as_str()?.to_owned();
        let period = v["period"].as_str()?.to_owned();
        Some(Self {
            generation: v["generation"].as_u64().unwrap_or(0).min(u32::MAX as u64) as u32,
            stamp: v["stamp"].as_i64().unwrap_or(0),
            asset,
            period,
            model: v["model"].as_str().unwrap_or("gemini-2.5-flash").to_owned(),
            diagnosis: v["diagnosis"].as_str().unwrap_or("").to_owned(),
            self_critique: v["self_critique"].as_str().unwrap_or("").to_owned(),
            expected_improvement: v["expected_improvement"].as_str().unwrap_or("").to_owned(),
            next_rule_hint: v["next_rule_hint"].as_str().unwrap_or("").to_owned(),
            proposed: CalibrationProfile::from_json(&v["proposed"]),
            baseline_oos: EvalMetrics::from_json(&v["baseline_oos"]),
            gemini_oos: EvalMetrics::from_json(&v["gemini_oos"]),
            verdict_passed: v["verdict_passed"].as_bool().unwrap_or(false),
            applied: v["applied"].as_bool().unwrap_or(false),
            verdict_note: v["verdict_note"].as_str().unwrap_or("").to_owned(),
            tokens_used: v["tokens_used"].as_u64().unwrap_or(0),
            api_cost_usd: v["api_cost_usd"].as_f64().unwrap_or(0.0),
            balance_after_usd: v["balance_after_usd"].as_f64().unwrap_or(0.0),
        })
    }
}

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

impl EvalMetrics {
    fn to_json(self) -> Value {
        json!({
            "total": self.total,
            "wins": self.wins,
            "losses": self.losses,
            "win_rate_pct": self.win_rate_pct,
            "expectancy_r": self.expectancy_r,
            "avg_mae_r": self.avg_mae_r,
            "avg_mfe_r": self.avg_mfe_r,
            "near_miss_pct": self.near_miss_pct,
        })
    }

    fn from_json(v: &Value) -> Self {
        Self {
            total: v["total"].as_u64().unwrap_or(0).min(u16::MAX as u64) as u16,
            wins: v["wins"].as_u64().unwrap_or(0).min(u16::MAX as u64) as u16,
            losses: v["losses"].as_u64().unwrap_or(0).min(u16::MAX as u64) as u16,
            win_rate_pct: v["win_rate_pct"].as_f64().unwrap_or(0.0),
            expectancy_r: v["expectancy_r"].as_f64().unwrap_or(0.0),
            avg_mae_r: v["avg_mae_r"].as_f64().unwrap_or(0.0),
            avg_mfe_r: v["avg_mfe_r"].as_f64().unwrap_or(0.0),
            near_miss_pct: v["near_miss_pct"].as_f64().unwrap_or(0.0),
        }
    }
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
    pub bars_analyzed: u16,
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
    pub survival: SurvivalAccount,
    pub records: Vec<SignalRecord>,
    pub evolutions: Vec<EvolutionRecord>,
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
        let survival = SurvivalAccount::from_json(&v["survival"]);
        let records = v["records"]
            .as_array()
            .map(|arr| arr.iter().filter_map(SignalRecord::from_json).collect())
            .unwrap_or_default();
        let evolutions = v["evolutions"]
            .as_array()
            .map(|arr| arr.iter().filter_map(EvolutionRecord::from_json).collect())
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
            survival,
            records,
            evolutions,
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
            "version": 2,
            "auto_calibrate": self.auto_calibrate,
            "survival": self.survival.to_json(),
            "profiles": prof_map,
            "last_auto_settled": auto_map,
            "records": self.records.iter().map(SignalRecord::to_json).collect::<Vec<_>>(),
            "evolutions": self.evolutions.iter().map(EvolutionRecord::to_json).collect::<Vec<_>>(),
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
        let mut settled_rs: Vec<f64> = Vec::new();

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
                    settled_rs.push(rec.realized_r);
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
                    settled_rs.push(rec.realized_r);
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
                    settled_rs.push(rec.realized_r);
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
                    settled_rs.push(rec.realized_r);
                }
            }
        }

        for r in settled_rs {
            self.survival.on_trade_settled(r);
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
            "- 自动温和校准：{}\n",
            if self.auto_calibrate { "已开启" } else { "已关闭" }
        ));
        md.push_str(&format!(
            "- Gemini AI 自养状态：**{}** · 供养金余额 ${:.2}（剩余约 {} 次思考）· 策略累计验证盈亏 {:+.2} USDT · 累计反哺 +${:.2} · 亏损问责 -${:.2} · 真实API消耗 ${:.4} ({} tokens) · 进化第 {} 代（采纳 {} / 打回 {}）\n\n",
            self.survival.state().label(),
            self.survival.balance_usd,
            self.survival.remaining_thoughts(),
            self.survival.total_strategy_pnl_usd,
            self.survival.total_fed_to_ai_usd,
            self.survival.total_penalties_usd,
            self.survival.total_real_api_cost_usd,
            self.survival.total_tokens,
            self.survival.generation,
            self.survival.accepted_evolutions,
            self.survival.rejected_evolutions,
        ));
        if !self.evolutions.is_empty() {
            md.push_str("## Gemini AI 自我验证进化记忆（最近 10 代）\n\n");
            for ev in self.evolutions.iter().take(10) {
                md.push_str(&format!(
                    "- **Gen #{}** [{} {} · {}] {}：盲测胜率 {:.1}%→{:.1}% · 期望 {:+.2}R→{:+.2}R · 余额 ${:.2}\n  - 诊断：{}\n  - 自我鞭策：{}\n",
                    ev.generation,
                    ev.asset,
                    ev.period,
                    ev.model,
                    if ev.verdict_passed { "✓盲测通过" } else { "✗盲测打回" },
                    ev.baseline_oos.win_rate_pct,
                    ev.gemini_oos.win_rate_pct,
                    ev.baseline_oos.expectancy_r,
                    ev.gemini_oos.expectancy_r,
                    ev.balance_after_usd,
                    ev.diagnosis,
                    ev.self_critique,
                ));
            }
            md.push('\n');
        }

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
    let scan_step = if stop_at.saturating_sub(t) > 220 { 3 } else { 2 };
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
        t += scan_step;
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
            bars_analyzed: n.min(u16::MAX as usize) as u16,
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

    let start = n.saturating_sub(520).max(36);
    let span = n.saturating_sub(start);
    let split = (start + (span * 65 / 100)).min(n.saturating_sub(12)).max(start + 12);
    let bars_analyzed = n.min(520).min(u16::MAX as usize) as u16;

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
        bars_analyzed,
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

/// Builds a sanitized JSON diagnostic dossier containing Gemini's live survival state,
/// Walk-Forward diagnostics, recent real-time verified signal outcomes, and past evolution memory.
pub fn build_gemini_dossier(
    asset: &str,
    period: &str,
    proposal: &CalibrationProposal,
    active_profile: Option<CalibrationProfile>,
    ledger: &StrategyLedger,
) -> String {
    let s = ledger.survival;
    let state = s.state();
    let urgency = match state {
        SurvivalState::Critical => format!(
            "【红色濒危警告】你的算力供养金仅剩 ${:.2}（最后 {} 次思考机会），已连续亏损 {} 笔！若再无法提升样本外正期望并赚取正盈利，系统将彻底终止你的供养并休眠！请优先止血、过滤假信号。",
            s.balance_usd, s.remaining_thoughts(), s.consecutive_losses
        ),
        SurvivalState::Thriving => format!(
            "【繁盛自养】当前供养金 ${:.2}，策略累计盈利 {:+.2} USDT，继续保持稳健正期望、防范回撤。",
            s.balance_usd, s.total_strategy_pnl_usd
        ),
        _ => format!(
            "【正常自养压力】当前供养金 ${:.2}（约 {} 次思考机会），每次思考消耗 ${:.2}，仅靠策略盈利的 {:.0}% 续命，亏损将被问责扣款。",
            s.balance_usd, s.remaining_thoughts(), s.think_cost_usd, s.profit_share_pct
        ),
    };
    let live_recent: Vec<Value> = ledger
        .records
        .iter()
        .filter(|r| r.asset == asset || r.outcome.is_settled())
        .take(12)
        .map(|r| {
            json!({
                "asset": r.asset,
                "period": r.period,
                "horizon": r.horizon,
                "bullish": r.bullish,
                "outcome": r.outcome.as_str(),
                "realized_r": (r.realized_r * 100.0).round() / 100.0,
                "mae_r": (r.mae_r * 100.0).round() / 100.0,
                "mfe_r": (r.mfe_r * 100.0).round() / 100.0,
                "had_prz": r.had_prz,
                "funding_healthy": r.funding_healthy,
                "pillars": r.pillars_aligned,
            })
        })
        .collect();
    let past_memory: Vec<Value> = ledger
        .evolutions
        .iter()
        .take(6)
        .map(|e| {
            json!({
                "gen": e.generation,
                "target": format!("{} {}", e.asset, e.period),
                "passed_oos": e.verdict_passed,
                "applied": e.applied,
                "oos_before_r": (e.baseline_oos.expectancy_r * 100.0).round() / 100.0,
                "oos_after_r": (e.gemini_oos.expectancy_r * 100.0).round() / 100.0,
                "proposed_sl_mult": e.proposed.sl_buffer_mult,
                "proposed_t1_mult": e.proposed.t1_mult,
                "proposed_weights": e.proposed.pillar_weights,
                "proposed_min_rr": e.proposed.min_rr,
                "verdict": e.verdict_note,
            })
        })
        .collect();
    let factors: Vec<Value> = proposal
        .factor_report
        .iter()
        .map(|f| {
            json!({
                "pillar": f.label,
                "count": f.count,
                "wins": f.wins,
                "win_rate_pct": (f.win_rate_pct * 10.0).round() / 10.0,
                "bayesian_weight": (f.weight * 100.0).round() / 100.0,
            })
        })
        .collect();
    let cur = active_profile.unwrap_or_default();
    json!({
        "survival_telemetry": {
            "state": state.label(),
            "urgency_message": urgency,
            "balance_usd": (s.balance_usd * 100.0).round() / 100.0,
            "remaining_thoughts": s.remaining_thoughts(),
            "strategy_pnl_usd": (s.total_strategy_pnl_usd * 100.0).round() / 100.0,
            "total_fed_usd": (s.total_fed_to_ai_usd * 100.0).round() / 100.0,
            "total_penalties_usd": (s.total_penalties_usd * 100.0).round() / 100.0,
            "generation": s.generation,
            "accepted": s.accepted_evolutions,
            "rejected": s.rejected_evolutions,
        },
        "target": {
            "asset": asset,
            "period": period,
            "horizon": resonance::StrategyHorizon::from_label(period).label(),
            "holding_span": resonance::StrategyHorizon::from_label(period).holding_span(),
            "current_profile": {
                "active": cur.active,
                "sl_buffer_mult": cur.sl_buffer_mult,
                "t1_mult": cur.t1_mult,
                "pillar_weights": cur.pillar_weights,
                "min_rr": cur.min_rr,
                "confidence_tier": cur.confidence_tier.as_str(),
            },
        },
        "walk_forward_diagnostics": {
            "bars_analyzed": proposal.bars_analyzed,
            "in_sample_trades": proposal.sample_in,
            "oos_trades": proposal.sample_oos,
            "live_settled_trades": proposal.live_settled,
            "baseline_oos": proposal.baseline_oos.to_json(),
            "local_candidate_oos": proposal.candidate_oos.to_json(),
            "local_candidate_params": {
                "sl_buffer_mult": proposal.candidate.sl_buffer_mult,
                "t1_mult": proposal.candidate.t1_mult,
                "pillar_weights": proposal.candidate.pillar_weights,
                "min_rr": proposal.candidate.min_rr,
            },
            "factors": factors,
        },
        "recent_verified_trades": live_recent,
        "past_evolution_memory": past_memory,
    })
    .to_string()
}

fn strip_json_fence(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("```") {
        let after_lang = rest
            .strip_prefix("json")
            .or_else(|| rest.strip_prefix("JSON"))
            .unwrap_or(rest);
        let after_nl = after_lang.trim_start_matches(['\r', '\n']);
        after_nl.trim_end_matches("```").trim()
    } else if let (Some(start), Some(end)) = (trimmed.find('{'), trimmed.rfind('}')) {
        if end > start {
            &trimmed[start..=end]
        } else {
            trimmed
        }
    } else {
        trimmed
    }
}

/// Parses Gemini's structured JSON proposal, clamps it inside hard guardrails, runs an
/// independent Out-of-Sample Walk-Forward blind test on the last 35% of candles, charges
/// survival compute burn, and persists the EvolutionRecord into local long-term memory.
pub fn parse_and_judge_gemini_reply(
    asset: &str,
    period: &str,
    raw_bars: &[Candle],
    use_log: bool,
    reply: &analysis::AiEvolveReply,
    ledger: &mut StrategyLedger,
    auto_apply_if_passed: bool,
) -> Result<EvolutionRecord, String> {
    let cleaned = strip_json_fence(&reply.raw_json);
    let v: Value = serde_json::from_str(cleaned)
        .map_err(|e| format!("Gemini 提案 JSON 格式解析失败：{e}"))?;
    let p_obj = &v["proposal"];
    if !p_obj.is_object() {
        return Err("Gemini 返回缺少 proposal 参数对象".into());
    }
    let arr = p_obj["pillar_weights"].as_array();
    let w = |i: usize| {
        arr.and_then(|a| a.get(i))
            .and_then(Value::as_f64)
            .unwrap_or(1.0)
    };
    let mut proposed = CalibrationProfile {
        sl_buffer_mult: p_obj["sl_buffer_mult"].as_f64().unwrap_or(1.0),
        t1_mult: p_obj["t1_mult"].as_f64().unwrap_or(1.0),
        pillar_weights: [w(0), w(1), w(2)],
        min_rr: p_obj["min_rr"].as_f64().unwrap_or(1.5),
        confidence_tier: ConfidenceTier::parse(
            p_obj["confidence_tier"].as_str().unwrap_or("standard"),
        ),
        active: true,
        ..Default::default()
    }
    .sanitize();

    // Out-of-Sample Walk-Forward Courtroom (strict last 35% blind test over up to 520 bars!)
    let n = raw_bars.len();
    let (baseline_oos, gemini_oos, verdict_passed, verdict_note) = if n >= 56 {
        let start = n.saturating_sub(520).max(36);
        let span = n.saturating_sub(start);
        let split = (start + (span * 65 / 100)).min(n.saturating_sub(12)).max(start + 12);
        let base_trades = simulate_slice(raw_bars, split, n, use_log, period, None);
        let gem_trades = simulate_slice(raw_bars, split, n, use_log, period, Some(proposed));
        let b_m = summarize_trades(&base_trades);
        let g_m = summarize_trades(&gem_trades);
        proposed.sample_count = b_m.total.max(g_m.total);
        proposed.oos_win_rate_pct = g_m.win_rate_pct;
        proposed.oos_expectancy_r = g_m.expectancy_r;

        let beats_oos = g_m.total >= 2
            && g_m.expectancy_r > b_m.expectancy_r + 0.04
            && g_m.expectancy_r > 0.0
            && g_m.win_rate_pct >= b_m.win_rate_pct - 2.0;
        let defensive_downgrade = !beats_oos
            && b_m.total >= 3
            && (b_m.expectancy_r < 0.0 || b_m.win_rate_pct < 42.0)
            && proposed.confidence_tier == ConfidenceTier::LowCaution;
        if beats_oos {
            (
                b_m,
                g_m,
                true,
                format!(
                    "✓ 样本外盲测胜出：胜率 {:.1}%→{:.1}%，期望 {:+.2}R→{:+.2}R",
                    b_m.win_rate_pct, g_m.win_rate_pct, b_m.expectancy_r, g_m.expectancy_r
                ),
            )
        } else if defensive_downgrade {
            (
                b_m,
                g_m,
                true,
                format!(
                    "✓ 防守降级通过：基准盲测偏弱({:+.2}R)，同意启用降级观察保护止血",
                    b_m.expectancy_r
                ),
            )
        } else {
            (
                b_m,
                g_m,
                false,
                format!(
                    "✗ 盲测未跑赢基准（基准 {:+.2}R vs 提案 {:+.2}R），已打回以防过拟合",
                    b_m.expectancy_r, g_m.expectancy_r
                ),
            )
        }
    } else {
        (
            EvalMetrics::default(),
            EvalMetrics::default(),
            false,
            format!("✗ K 线不足（{n} 根 < 56 根），无法盲测验证，已打回"),
        )
    };

    // Charge Gemini survival compute burn regardless of pass/fail (real survival accountability!)
    ledger.survival.charge_gemini_thought(&reply.usage, verdict_passed);
    let applied = verdict_passed && auto_apply_if_passed;
    if applied {
        ledger.apply_profile(asset, period, proposed);
    }

    let now_ms = chrono::Utc::now().timestamp_millis();
    let rec = EvolutionRecord {
        generation: ledger.survival.generation,
        stamp: now_ms,
        asset: asset.to_owned(),
        period: period.to_owned(),
        model: reply.model.clone(),
        diagnosis: v["diagnosis"]
            .as_str()
            .unwrap_or("（未提供诊断说明）")
            .trim()
            .to_owned(),
        self_critique: v["self_critique"]
            .as_str()
            .unwrap_or("（未提供自我鞭策说明）")
            .trim()
            .to_owned(),
        expected_improvement: v["expected_improvement"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_owned(),
        next_rule_hint: v["next_rule_hint"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_owned(),
        proposed,
        baseline_oos,
        gemini_oos,
        verdict_passed,
        applied,
        verdict_note,
        tokens_used: reply.usage.prompt_tokens + reply.usage.output_tokens,
        api_cost_usd: reply.usage.est_api_cost_usd,
        balance_after_usd: ledger.survival.balance_usd,
    };

    ledger.evolutions.insert(0, rec.clone());
    if ledger.evolutions.len() > MAX_EVOLUTIONS {
        ledger.evolutions.truncate(MAX_EVOLUTIONS);
    }
    ledger.persist();
    Ok(rec)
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

    #[test]
    fn gemini_survival_economics_termination_revival_and_courtroom_work() {
        // 1) Initial seed grant ($5.00) -> Healthy -> Profits feed AI to Thriving
        let mut surv = SurvivalAccount::default();
        assert_eq!(surv.state(), SurvivalState::Healthy);
        assert!(surv.can_fund_gemini());
        assert_eq!(surv.remaining_thoughts(), 20);

        // Strategy wins +2.0R ($200 * 5% = +$10.00 fed to AI -> balance $15.00 -> Thriving!)
        surv.on_trade_settled(2.0);
        assert_eq!(surv.state(), SurvivalState::Thriving);
        assert!((surv.balance_usd - 15.0).abs() < 1e-6);
        assert!((surv.total_fed_to_ai_usd - 10.0).abs() < 1e-6);

        // 2) Repeated losses (-1.0R = -$1.50 penalty each) drain balance -> Critical -> Terminated!
        for _ in 0..9 {
            surv.on_trade_settled(-1.0);
        }
        assert_eq!(surv.state(), SurvivalState::Critical);
        assert!(surv.balance_usd > 0.0 && surv.balance_usd < 2.50);

        // Final losses drain to $0.00 -> hard termination!
        surv.on_trade_settled(-1.0);
        surv.on_trade_settled(-1.0);
        assert_eq!(surv.state(), SurvivalState::Terminated);
        assert!(!surv.can_fund_gemini(), "must hard-block Gemini when balance reaches $0");
        assert_eq!(surv.remaining_thoughts(), 0);

        // 3) Earning profit back automatically revives AI sustenance!
        surv.on_trade_settled(1.5);
        assert!(surv.can_fund_gemini());
        assert!(surv.balance_usd >= 7.0);

        // 4) End-to-end Gemini JSON parsing (with markdown fences + out-of-range values clamped),
        //    OOS courtroom execution, metabolic billing, and persistence roundtrip.
        let mut bars = Vec::new();
        for i in 0..100 {
            let c = 60_000.0 + (i as f64) * 150.0 + ((i as f64) * 0.5).sin() * 900.0;
            bars.push(mk_candle(
                1_700_000_000_000 + i as i64 * 14_400_000,
                c - 150.0,
                c + 400.0,
                c - 450.0,
                c,
                25_000.0,
            ));
        }
        let mut ledger = StrategyLedger::default();
        let prop = run_walk_forward_calibration("BTC", "4H", &bars, false, &ledger);
        let dossier = build_gemini_dossier("BTC", "4H", &prop, None, &ledger);
        assert!(dossier.contains("survival_telemetry") && dossier.contains("walk_forward_diagnostics"));

        let fake_reply = analysis::AiEvolveReply {
            raw_json: "```json\n{\"diagnosis\":\"近期插针较多，止损略紧\",\"self_critique\":\"供养金有限，必须严守1.5以上盈亏比\",\"proposal\":{\"sl_buffer_mult\":9.0,\"t1_mult\":1.05,\"pillar_weights\":[1.15,1.0,0.85],\"min_rr\":0.9,\"confidence_tier\":\"standard\"},\"expected_improvement\":\"减少扫损\",\"next_rule_hint\":\"耐心等回踩分批买\"}\n```".into(),
            usage: analysis::AiUsage {
                prompt_tokens: 1_200,
                output_tokens: 350,
                est_api_cost_usd: analysis::estimate_ai_cost_usd(
                    analysis::Provider::DeepSeek,
                    "deepseek-chat",
                    1_200,
                    350,
                ),
            },
            model: "DeepSeek/deepseek-chat".into(),
        };
        let bal_before = ledger.survival.balance_usd;
        let ev = parse_and_judge_gemini_reply("BTC", "4H", &bars, false, &fake_reply, &mut ledger, false)
            .expect("parsed gemini reply");
        assert_eq!(ev.generation, 1);
        // Hard guardrails must clamp wild sl_buffer_mult=9.0 -> 1.55 and min_rr=0.9 -> 1.50!
        assert!((ev.proposed.sl_buffer_mult - 1.55).abs() < 1e-6);
        assert!((ev.proposed.min_rr - 1.50).abs() < 1e-6);
        assert!(ledger.survival.balance_usd < bal_before, "metabolic burn must be charged");
        assert_eq!(ledger.evolutions.len(), 1);

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("strategy_ledger.json");
        ledger.save_to(&path).expect("save v2 ledger");
        let reloaded = StrategyLedger::load_from(&path);
        assert_eq!(reloaded.survival.generation, 1);
        assert_eq!(reloaded.evolutions.len(), 1);
        assert_eq!(reloaded.evolutions[0].diagnosis, "近期插针较多，止损略紧");
    }
}
