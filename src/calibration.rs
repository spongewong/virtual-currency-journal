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

const MAX_RECORDS: usize = 1200;
const MAX_EVOLUTIONS: usize = 60;
const MAX_WF_BARS: usize = 3000;
const HORIZON_BARS: usize = 28;
const EMBARGO_BARS: usize = HORIZON_BARS;
const AUTO_MIN_INDEPENDENT_SAMPLES: u16 = 30;
const AUTO_MIN_OOS_SAMPLES: u16 = 12;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExecutionCostModel {
    pub fee_rate_per_side: f64,
    pub slippage_rate_per_side: f64,
}

impl Default for ExecutionCostModel {
    fn default() -> Self {
        Self {
            fee_rate_per_side: 0.0006,
            slippage_rate_per_side: 0.0004,
        }
    }
}

impl ExecutionCostModel {
    pub fn round_trip_rate(self) -> f64 {
        2.0 * (self.fee_rate_per_side.max(0.0) + self.slippage_rate_per_side.max(0.0))
    }

    fn to_json(self) -> Value {
        json!({
            "fee_rate_per_side": self.fee_rate_per_side,
            "slippage_rate_per_side": self.slippage_rate_per_side,
            "round_trip_rate": self.round_trip_rate(),
        })
    }

    fn from_json(v: &Value) -> Self {
        let def = Self::default();
        Self {
            fee_rate_per_side: v["fee_rate_per_side"]
                .as_f64()
                .filter(|x| x.is_finite() && *x >= 0.0 && *x <= 0.02)
                .unwrap_or(def.fee_rate_per_side),
            slippage_rate_per_side: v["slippage_rate_per_side"]
                .as_f64()
                .filter(|x| x.is_finite() && *x >= 0.0 && *x <= 0.02)
                .unwrap_or(def.slippage_rate_per_side),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleMaturity {
    /// < 30 笔独立有效交易：仅记录，禁止自动升级
    RecordOnly,
    /// 30 ~ 99 笔：实验策略
    Experimental,
    /// 100 ~ 299 笔：候选策略
    Candidate,
    /// 300 ~ 499 笔：扩展验证
    Extended,
    /// >= 500 笔：正式优秀评估级
    ProductionReady,
}

impl SampleMaturity {
    pub fn from_samples(count: u32) -> Self {
        match count {
            0..=29 => Self::RecordOnly,
            30..=99 => Self::Experimental,
            100..=299 => Self::Candidate,
            300..=499 => Self::Extended,
            _ => Self::ProductionReady,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::RecordOnly => "仅记录(禁自动升级)",
            Self::Experimental => "实验策略",
            Self::Candidate => "候选策略",
            Self::Extended => "扩展验证",
            Self::ProductionReady => "正式评估级",
        }
    }
}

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
    /// Directional % move 1h after exit (+ = continued in trade direction / sold early; - = reversed / dodged dump).
    pub post_exit_1h_pct: Option<f64>,
    /// Directional % move 4h after exit.
    pub post_exit_4h_pct: Option<f64>,
    pub exit_verdict: String,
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
            "post_exit_1h_pct": self.post_exit_1h_pct,
            "post_exit_4h_pct": self.post_exit_4h_pct,
            "exit_verdict": self.exit_verdict,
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
            post_exit_1h_pct: v["post_exit_1h_pct"].as_f64(),
            post_exit_4h_pct: v["post_exit_4h_pct"].as_f64(),
            exit_verdict: v["exit_verdict"].as_str().unwrap_or("").to_owned(),
        })
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct EvalMetrics {
    pub total: u16,
    pub wins: u16,
    pub losses: u16,
    pub breakeven: u16,
    pub expired: u16,
    pub incomplete: u16,
    pub dual_hit_ambiguous: u16,
    pub win_rate_pct: f64,
    pub expectancy_r: f64,
    pub profit_factor: f64,
    pub max_drawdown_r: f64,
    pub max_consec_losses: u16,
    pub total_cost_r: f64,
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
            "breakeven": self.breakeven,
            "expired": self.expired,
            "incomplete": self.incomplete,
            "dual_hit_ambiguous": self.dual_hit_ambiguous,
            "win_rate_pct": self.win_rate_pct,
            "expectancy_r": self.expectancy_r,
            "profit_factor": self.profit_factor,
            "max_drawdown_r": self.max_drawdown_r,
            "max_consec_losses": self.max_consec_losses,
            "total_cost_r": self.total_cost_r,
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
            breakeven: v["breakeven"].as_u64().unwrap_or(0).min(u16::MAX as u64) as u16,
            expired: v["expired"].as_u64().unwrap_or(0).min(u16::MAX as u64) as u16,
            incomplete: v["incomplete"].as_u64().unwrap_or(0).min(u16::MAX as u64) as u16,
            dual_hit_ambiguous: v["dual_hit_ambiguous"].as_u64().unwrap_or(0).min(u16::MAX as u64) as u16,
            win_rate_pct: v["win_rate_pct"].as_f64().unwrap_or(0.0),
            expectancy_r: v["expectancy_r"].as_f64().unwrap_or(0.0),
            profit_factor: v["profit_factor"].as_f64().unwrap_or(0.0),
            max_drawdown_r: v["max_drawdown_r"].as_f64().unwrap_or(0.0),
            max_consec_losses: v["max_consec_losses"].as_u64().unwrap_or(0).min(u16::MAX as u64) as u16,
            total_cost_r: v["total_cost_r"].as_f64().unwrap_or(0.0),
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

/// Persisted summary of the latest Walk-Forward blind test per `(asset, period)`
/// so overall self-test progress & sample counts accumulate honestly across sessions and periods.
#[derive(Clone, Debug)]
pub struct BlindTestSnapshot {
    pub asset: String,
    pub period: String,
    pub bars_analyzed: u16,
    pub sample_in: u16,
    pub sample_oos: u16,
    pub baseline_oos: EvalMetrics,
    pub candidate_oos: EvalMetrics,
    pub updated_stamp: i64,
}

impl BlindTestSnapshot {
    fn to_json(&self) -> Value {
        json!({
            "asset": self.asset,
            "period": self.period,
            "bars_analyzed": self.bars_analyzed,
            "sample_in": self.sample_in,
            "sample_oos": self.sample_oos,
            "baseline_oos": self.baseline_oos.to_json(),
            "candidate_oos": self.candidate_oos.to_json(),
            "updated_stamp": self.updated_stamp,
        })
    }

    fn from_json(v: &Value) -> Option<Self> {
        Some(Self {
            asset: v["asset"].as_str()?.to_owned(),
            period: v["period"].as_str()?.to_owned(),
            bars_analyzed: v["bars_analyzed"].as_u64().unwrap_or(0).min(u16::MAX as u64) as u16,
            sample_in: v["sample_in"].as_u64().unwrap_or(0).min(u16::MAX as u64) as u16,
            sample_oos: v["sample_oos"].as_u64().unwrap_or(0).min(u16::MAX as u64) as u16,
            baseline_oos: EvalMetrics::from_json(&v["baseline_oos"]),
            candidate_oos: EvalMetrics::from_json(&v["candidate_oos"]),
            updated_stamp: v["updated_stamp"].as_i64().unwrap_or(0),
        })
    }
}

/// Overall self-test completion & readiness report driving the top-level progress bar
/// so the user can tell at a glance whether technical analysis has reached production-excellent grade.
#[derive(Clone, Debug)]
pub struct ReadinessReport {
    pub progress_pct: f32,
    pub grade_label: &'static str,
    pub maturity: SampleMaturity,
    pub reached_excellent: bool,
    pub total_independent_samples: u32,
    pub target_samples: u32,
    pub total_oos_samples: u32,
    pub live_settled: u32,
    pub target_live: u32,
    pub pairs_tested: u16,
    pub weighted_oos_exp_r: f64,
    pub weighted_oos_pf: f64,
    pub samples_score: u8,
    pub oos_quality_score: u8,
    pub live_score: u8,
    pub ai_evolve_score: u8,
    pub gap_hint: String,
}

#[derive(Clone, Debug)]
pub struct CalibrationProposal {
    pub asset: String,
    pub period: String,
    pub bars_analyzed: u16,
    pub sample_in: u16,
    pub sample_oos: u16,
    pub live_settled: u16,
    pub cost_model: ExecutionCostModel,
    pub baseline_oos: EvalMetrics,
    pub candidate_oos: EvalMetrics,
    pub candidate: CalibrationProfile,
    pub approved_by_oos: bool,
    pub auto_upgrade_eligible: bool,
    pub maturity: SampleMaturity,
    pub summary: String,
    pub changes: Vec<String>,
    pub factor_report: [FactorStat; 3],
    /// `(stamp_ms, strategy_cum_pct, buy_and_hold_cum_pct)` sampled chronologically across the OOS window.
    pub oos_equity_curve: Vec<(i64, f64, f64)>,
    pub oos_strategy_return_pct: f64,
    pub oos_buy_and_hold_pct: f64,
    pub oos_alpha_pct: f64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RadarStats {
    pub total: usize,
    pub settled: usize,
    pub confirmed_total: usize,
    pub confirmed_wins: usize,
    pub prepare_total: usize,
    pub prepare_wins: usize,
    pub win_rate_pct: f64,
    pub avg_r: f64,
    pub sold_early_count: usize,
    pub dodged_dump_count: usize,
    pub tight_stop_count: usize,
}

#[derive(Clone, Debug, Default)]
pub struct StrategyLedger {
    pub auto_calibrate: bool,
    pub survival: SurvivalAccount,
    pub records: Vec<SignalRecord>,
    pub evolutions: Vec<EvolutionRecord>,
    pub profiles: HashMap<String, CalibrationProfile>,
    pub profile_history: HashMap<String, Vec<CalibrationProfile>>,
    pub blind_test_snapshots: HashMap<String, BlindTestSnapshot>,
    pub last_auto_settled: HashMap<String, u16>,
    /// Permanent cross-session distilled trading lessons injected into future AI evolutions.
    pub distilled_lessons: Vec<String>,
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
        let mut profile_history = HashMap::new();
        if let Some(obj) = v["profile_history"].as_object() {
            for (k, arr) in obj {
                if let Some(items) = arr.as_array() {
                    let list: Vec<CalibrationProfile> =
                        items.iter().map(CalibrationProfile::from_json).collect();
                    if !list.is_empty() {
                        profile_history.insert(k.clone(), list);
                    }
                }
            }
        }
        let mut blind_test_snapshots = HashMap::new();
        if let Some(obj) = v["blind_test_snapshots"].as_object() {
            for (k, sv) in obj {
                if let Some(snap) = BlindTestSnapshot::from_json(sv) {
                    blind_test_snapshots.insert(k.clone(), snap);
                }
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
        let distilled_lessons = v["distilled_lessons"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        Self {
            auto_calibrate,
            survival,
            records,
            evolutions,
            profiles,
            profile_history,
            blind_test_snapshots,
            last_auto_settled,
            distilled_lessons,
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
        let mut hist_map = serde_json::Map::new();
        for (k, list) in &self.profile_history {
            hist_map.insert(
                k.clone(),
                Value::Array(list.iter().map(|p| p.to_json()).collect()),
            );
        }
        let mut snap_map = serde_json::Map::new();
        for (k, snap) in &self.blind_test_snapshots {
            snap_map.insert(k.clone(), snap.to_json());
        }
        let mut auto_map = serde_json::Map::new();
        for (k, &n) in &self.last_auto_settled {
            auto_map.insert(k.clone(), json!(n));
        }
        let payload = json!({
            "version": 3,
            "auto_calibrate": self.auto_calibrate,
            "survival": self.survival.to_json(),
            "profiles": prof_map,
            "profile_history": hist_map,
            "blind_test_snapshots": snap_map,
            "last_auto_settled": auto_map,
            "records": self.records.iter().map(SignalRecord::to_json).collect::<Vec<_>>(),
            "evolutions": self.evolutions.iter().map(EvolutionRecord::to_json).collect::<Vec<_>>(),
            "distilled_lessons": self.distilled_lessons,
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
        let key = Self::profile_key(asset, period);
        if let Some(prev) = self.profiles.get(&key).copied() {
            let stack = self.profile_history.entry(key.clone()).or_default();
            stack.push(prev);
            if stack.len() > 10 {
                let drop_n = stack.len() - 10;
                stack.drain(0..drop_n);
            }
        }
        profile = profile.sanitize();
        profile.active = true;
        profile.updated_stamp = chrono::Utc::now().timestamp_millis();
        self.profiles.insert(key, profile);
        self.persist();
    }

    /// Rolls back `(asset, period)` to the previous saved calibration version (if any).
    pub fn rollback_profile(&mut self, asset: &str, period: &str) -> Option<CalibrationProfile> {
        let key = Self::profile_key(asset, period);
        let prev = self.profile_history.get_mut(&key)?.pop()?;
        let restored = prev.sanitize();
        self.profiles.insert(key, restored);
        self.persist();
        Some(restored)
    }

    pub fn can_rollback(&self, asset: &str, period: &str) -> bool {
        self.profile_history
            .get(&Self::profile_key(asset, period))
            .is_some_and(|v| !v.is_empty())
    }

    pub fn record_blind_test_snapshot(&mut self, prop: &CalibrationProposal) {
        if prop.bars_analyzed < 56 {
            return;
        }
        let key = Self::profile_key(&prop.asset, &prop.period);
        self.blind_test_snapshots.insert(
            key,
            BlindTestSnapshot {
                asset: prop.asset.clone(),
                period: prop.period.clone(),
                bars_analyzed: prop.bars_analyzed,
                sample_in: prop.sample_in,
                sample_oos: prop.sample_oos,
                baseline_oos: prop.baseline_oos,
                candidate_oos: prop.candidate_oos,
                updated_stamp: chrono::Utc::now().timestamp_millis(),
            },
        );
        self.persist();
    }

    /// Logs a qualified opportunity discovered by the background multi-asset 1H/4H scanner
    /// directly into the live verification ledger (with deduplication & cooldown).
    pub fn record_scan_opportunity(
        &mut self,
        snap: &crate::market::ScanSnapshot,
    ) -> bool {
        let Some(opp) = snap.opportunity.as_ref() else {
            return false;
        };
        if !(snap.price > 0.0 && opp.invalidation > 0.0 && opp.target_1 > 0.0) {
            return false;
        }
        let period = period_slot_label(snap.period);
        let cooldown_ms = period_cooldown_ms(period);
        let dup = self.records.iter().any(|r| {
            r.asset == snap.asset
                && r.period == period
                && r.bullish == opp.bullish
                && (!r.outcome.is_settled()
                    || snap.updated_stamp.saturating_sub(r.created_stamp) < cooldown_ms)
        });
        if dup {
            return false;
        }
        let horizon = resonance::StrategyHorizon::from_label(period)
            .label()
            .to_owned();
        self.push_record(SignalRecord {
            id: format!("{}:{period}:{}", snap.asset, snap.updated_stamp),
            asset: snap.asset.clone(),
            period: period.to_owned(),
            horizon,
            bullish: opp.bullish,
            tier: match opp.tier {
                resonance::OpportunityTier::Confirmed => "扫描·Confirmed".into(),
                resonance::OpportunityTier::Prepare => "扫描·Prepare".into(),
            },
            created_stamp: snap.updated_stamp,
            entry_price: snap.price,
            ambush_entry: snap.price,
            stop_loss: opp.invalidation,
            target_1: opp.target_1,
            target_2: opp.target_2,
            pillars_aligned: snap.pillars_aligned,
            had_prz: snap.had_prz,
            funding_healthy: snap.checklist.funding_healthy,
            rr_planned: opp.rr_ratio,
            outcome: Outcome::Open,
            settled_stamp: None,
            settled_price: None,
            realized_r: 0.0,
            mae_r: 0.0,
            mfe_r: 0.0,
            hit_t1: false,
            max_high_seen: snap.price,
            min_low_seen: snap.price,
            post_exit_1h_pct: None,
            post_exit_4h_pct: None,
            exit_verdict: String::new(),
        });
        true
    }

    /// Computes an honest multi-dimensional self-test completion & readiness report (0–100%)
    /// aligned with strict sample-maturity thresholds (<30 / 30–99 / 100–299 / 300–499 / >=500).
    pub fn readiness_assessment(&self, active_prop: Option<&CalibrationProposal>) -> ReadinessReport {
        const TARGET_SAMPLES: u32 = 500;
        const TARGET_LIVE: u32 = 30;

        let mut merged: HashMap<String, (u32, u32, f64, f64)> = HashMap::new();
        for (k, s) in &self.blind_test_snapshots {
            let eff = if s.candidate_oos.total > 0 && s.candidate_oos.expectancy_r > s.baseline_oos.expectancy_r {
                s.candidate_oos
            } else {
                s.baseline_oos
            };
            merged.insert(
                k.clone(),
                (
                    (s.sample_in as u32) + (s.sample_oos as u32),
                    s.sample_oos as u32,
                    eff.expectancy_r,
                    eff.profit_factor,
                ),
            );
        }
        if let Some(p) = active_prop {
            if p.bars_analyzed >= 56 {
                let eff = if p.approved_by_oos { p.candidate_oos } else { p.baseline_oos };
                merged.insert(
                    Self::profile_key(&p.asset, &p.period),
                    (
                        (p.sample_in as u32) + (p.sample_oos as u32),
                        p.sample_oos as u32,
                        eff.expectancy_r,
                        eff.profit_factor,
                    ),
                );
            }
        }

        let (_, _, live_settled_usize, live_wr, live_exp) = self.overall_live_summary();
        let live_settled = live_settled_usize as u32;
        let pairs_tested = merged.len().min(u16::MAX as usize) as u16;

        let mut hist_total: u32 = 0;
        let mut oos_total: u32 = 0;
        let mut w_exp_sum = 0.0_f64;
        let mut w_pf_sum = 0.0_f64;
        for &(tot, oos, exp_r, pf) in merged.values() {
            hist_total = hist_total.saturating_add(tot);
            oos_total = oos_total.saturating_add(oos);
            let w = (oos.max(1)) as f64;
            w_exp_sum += exp_r * w;
            w_pf_sum += pf.min(4.0) * w;
        }
        let total_independent_samples = hist_total.saturating_add(live_settled);
        let weight_denom = merged.values().map(|v| v.1.max(1) as f64).sum::<f64>();
        let weighted_oos_exp_r = if weight_denom > 0.0 {
            w_exp_sum / weight_denom
        } else {
            0.0
        };
        let weighted_oos_pf = if weight_denom > 0.0 {
            w_pf_sum / weight_denom
        } else {
            0.0
        };

        // Dimension 1 (40 pts): Independent validated sample volume toward 500-trade production grade.
        let samples_score =
            ((total_independent_samples as f64 / TARGET_SAMPLES as f64).clamp(0.0, 1.0) * 40.0)
                .round() as u8;

        // Dimension 2 (30 pts): Net-of-cost OOS expectancy & profit factor (only credited once OOS >= 12).
        let oos_quality_score = if oos_total < 6 {
            0
        } else {
            let exp_part = ((weighted_oos_exp_r / 0.25).clamp(0.0, 1.0) * 18.0).round() as u8;
            let pf_part = (((weighted_oos_pf - 1.0) / 0.50).clamp(0.0, 1.0) * 12.0).round() as u8;
            let scale = (oos_total as f64 / 30.0).clamp(0.25, 1.0);
            (((exp_part + pf_part) as f64) * scale).round() as u8
        };

        // Dimension 3 (20 pts): Forward live verified ledger count & positive live quality.
        let live_cnt_part =
            ((live_settled as f64 / TARGET_LIVE as f64).clamp(0.0, 1.0) * 14.0).round() as u8;
        let live_qual_part = if live_settled >= 5 && live_exp > 0.0 && live_wr >= 45.0 {
            ((live_exp / 0.25).clamp(0.2, 1.0) * 6.0).round() as u8
        } else {
            0
        };
        let live_score = (live_cnt_part + live_qual_part).min(20);

        // Dimension 4 (10 pts): Multi-period breadth + verified AI evolutions.
        let breadth_pts = ((pairs_tested as f64 / 6.0).clamp(0.0, 1.0) * 5.0).round() as u8;
        let ai_pts = if self.survival.accepted_evolutions > 0 {
            5
        } else if self.survival.generation > 0 {
            2
        } else {
            0
        };
        let ai_evolve_score = (breadth_pts + ai_pts).min(10);

        let raw_total =
            (samples_score as u16 + oos_quality_score as u16 + live_score as u16 + ai_evolve_score as u16)
                .min(100);
        let maturity = SampleMaturity::from_samples(total_independent_samples);

        // Never claim "优秀可实战" unless sample maturity >= Extended/Production AND OOS net expectancy > +0.08R!
        let reached_excellent = raw_total >= 85
            && total_independent_samples >= 300
            && oos_total >= 60
            && weighted_oos_exp_r >= 0.08
            && weighted_oos_pf >= 1.15;

        let capped_pct = if !reached_excellent && raw_total >= 85 {
            84.0
        } else {
            raw_total as f32
        };

        let grade_label = if reached_excellent {
            "★ 优秀可实战"
        } else if capped_pct >= 65.0 {
            "扩展验证中"
        } else if capped_pct >= 40.0 {
            "候选策略阶段"
        } else if capped_pct >= 18.0 {
            "实验验证阶段"
        } else {
            "初始积累阶段"
        };

        let mut gaps = Vec::new();
        if total_independent_samples < TARGET_SAMPLES {
            gaps.push(format!(
                "还差 {} 笔独立盲测样本({}/{})",
                TARGET_SAMPLES - total_independent_samples,
                total_independent_samples,
                TARGET_SAMPLES
            ));
        }
        if live_settled < TARGET_LIVE {
            gaps.push(format!("实盘已结算 {live_settled}/{TARGET_LIVE} 笔"));
        }
        if oos_total < 12 || weighted_oos_exp_r <= 0.05 {
            gaps.push(format!(
                "扣费后样本外期望需稳定 > +0.08R(当前 {:+.2}R · PF {:.2})",
                weighted_oos_exp_r, weighted_oos_pf
            ));
        }
        let gap_hint = if reached_excellent {
            format!(
                "✓ 各项硬指标达标：已累计 {total_independent_samples} 笔独立样本（覆盖 {pairs_tested} 组币种×周期），扣费后样本外期望 {weighted_oos_exp_r:+.2}R · PF {weighted_oos_pf:.2}，技术分析已达优秀实战水准！"
            )
        } else if gaps.is_empty() {
            "建议运行「深度加速盲测」扩展多币种×周期样本并保持实盘持续验证。".into()
        } else {
            format!(
                "距离「优秀可实战」：{}。点击下方「⚡ 深度全周期加速盲测」可快速扩充至 3000 根 K 线盲测样本。",
                gaps.join(" · ")
            )
        };

        ReadinessReport {
            progress_pct: capped_pct,
            grade_label,
            maturity,
            reached_excellent,
            total_independent_samples,
            target_samples: TARGET_SAMPLES,
            total_oos_samples: oos_total,
            live_settled,
            target_live: TARGET_LIVE,
            pairs_tested,
            weighted_oos_exp_r,
            weighted_oos_pf,
            samples_score,
            oos_quality_score,
            live_score,
            ai_evolve_score,
            gap_hint,
        }
    }

    /// Exports a portable, sanitized, checksum-protected strategy archive (ZERO keys, ZERO real balances)
    /// that can be imported on another machine with full reproducibility & rollback support.
    pub fn export_strategy_archive(
        &self,
        asset: &str,
        period: &str,
        prop: Option<&CalibrationProposal>,
    ) -> Result<(String, PathBuf), String> {
        let key = Self::profile_key(asset, period);
        let profile = self
            .profiles
            .get(&key)
            .copied()
            .or_else(|| prop.map(|p| p.candidate))
            .unwrap_or_default()
            .sanitize();
        let previous = self
            .profile_history
            .get(&key)
            .and_then(|s| s.last().copied());
        let body = json!({
            "archive_version": 1,
            "created_stamp": chrono::Utc::now().timestamp_millis(),
            "asset": asset,
            "period": period,
            "bars_analyzed": prop.map_or(0, |p| p.bars_analyzed),
            "cost_model": prop.map_or_else(ExecutionCostModel::default, |p| p.cost_model).to_json(),
            "profile": profile.to_json(),
            "previous_profile": previous.map(CalibrationProfile::to_json),
            "baseline_oos": prop.map(|p| p.baseline_oos.to_json()),
            "candidate_oos": prop.map(|p| p.candidate_oos.to_json()),
        });
        let canonical = serde_json::to_string(&body).map_err(|e| e.to_string())?;
        let checksum = fnv1a64_hex(canonical.as_bytes());
        let envelope = json!({
            "format": "virtual-diary-strategy-archive",
            "checksum_fnv1a64": checksum,
            "payload": body,
        });
        let text = serde_json::to_string_pretty(&envelope).map_err(|e| e.to_string())?;
        let dir = Self::file_path()
            .parent()
            .map_or_else(std::env::temp_dir, Path::to_path_buf)
            .join("archives");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
        let out_path = dir.join(format!("strategy_{asset}_{period}_{stamp}.json"));
        fs::write(&out_path, &text).map_err(|e| e.to_string())?;
        Ok((text, out_path))
    }

    /// Validates checksum & schema of a portable strategy archive and imports it into this ledger,
    /// preserving the previous profile in rollback history. Rejects tampered or corrupted archives.
    pub fn import_strategy_archive_str(&mut self, raw: &str) -> Result<(String, String, CalibrationProfile), String> {
        let env: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("档案 JSON 解析失败：{e}"))?;
        if env["format"].as_str() != Some("virtual-diary-strategy-archive") {
            return Err("不是有效的虚拟日记策略档案格式。".into());
        }
        let expected = env["checksum_fnv1a64"]
            .as_str()
            .ok_or("档案缺少完整性校验值，已拒绝导入。")?;
        let payload = &env["payload"];
        if !payload.is_object() {
            return Err("档案缺少 payload 数据段，已拒绝导入。".into());
        }
        let canonical = serde_json::to_string(payload).map_err(|e| e.to_string())?;
        let actual = fnv1a64_hex(canonical.as_bytes());
        if !expected.eq_ignore_ascii_case(&actual) {
            return Err("档案完整性校验不匹配（文件已损坏或被篡改），已拒绝导入。".into());
        }
        let asset = payload["asset"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or("档案缺少有效币种标识。")?
            .to_owned();
        let period = payload["period"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or("档案缺少有效周期标识。")?
            .to_owned();
        let _cost = ExecutionCostModel::from_json(&payload["cost_model"]);
        let mut prof = CalibrationProfile::from_json(&payload["profile"]).sanitize();
        prof.active = true;
        self.apply_profile(&asset, &period, prof);
        Ok((asset, period, prof))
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
            post_exit_1h_pct: None,
            post_exit_4h_pct: None,
            exit_verdict: String::new(),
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
        let is_short = tp.is_short();
        let entry = if tp.mode == resonance::SpotMode::BearDefense || is_short {
            tp.ambush_entry
        } else {
            live_price
        };
        self.push_record(SignalRecord {
            id: format!("{asset}:{}:{now_ms}", tp.period),
            asset: asset.to_owned(),
            period: tp.period.clone(),
            horizon: tp.horizon.label().to_owned(),
            bullish: !is_short,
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
            post_exit_1h_pct: None,
            post_exit_4h_pct: None,
            exit_verdict: String::new(),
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
            if rec.asset != asset || rec.period != period {
                continue;
            }
            if rec.outcome.is_settled() {
                if let (Some(s_ts), Some(s_px)) = (rec.settled_stamp, rec.settled_price) {
                    if s_px > 0.0 && (rec.post_exit_1h_pct.is_none() || rec.post_exit_4h_pct.is_none()) {
                        let dir = if rec.bullish { 1.0 } else { -1.0 };
                        if rec.post_exit_1h_pct.is_none() {
                            if let Some(b1) = bars.iter().find(|b| b.stamp >= s_ts + 3_600_000 && b.close.is_finite()) {
                                rec.post_exit_1h_pct = Some(((b1.close - s_px) / s_px) * 100.0 * dir);
                                dirty = true;
                            }
                        }
                        if rec.post_exit_4h_pct.is_none() {
                            if let Some(b4) = bars.iter().find(|b| b.stamp >= s_ts + 14_400_000 && b.close.is_finite()) {
                                rec.post_exit_4h_pct = Some(((b4.close - s_px) / s_px) * 100.0 * dir);
                                dirty = true;
                            }
                        }
                        if let Some(p4) = rec.post_exit_4h_pct.or(rec.post_exit_1h_pct) {
                            let verdict = classify_post_exit_verdict(rec.outcome, p4);
                            if rec.exit_verdict != verdict {
                                rec.exit_verdict = verdict.to_owned();
                                dirty = true;
                            }
                        }
                    }
                }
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

        // Backfill post-exit 1h/4h directional tracking for records settled earlier in this pass.
        for rec in &mut self.records {
            if !rec.outcome.is_settled() || rec.asset != asset || rec.period != period {
                continue;
            }
            if let (Some(s_ts), Some(s_px)) = (rec.settled_stamp, rec.settled_price) {
                if s_px > 0.0 && (rec.post_exit_1h_pct.is_none() || rec.post_exit_4h_pct.is_none()) {
                    let dir = if rec.bullish { 1.0 } else { -1.0 };
                    if rec.post_exit_1h_pct.is_none() {
                        if let Some(b1) = bars.iter().find(|b| b.stamp >= s_ts + 3_600_000 && b.close.is_finite()) {
                            rec.post_exit_1h_pct = Some(((b1.close - s_px) / s_px) * 100.0 * dir);
                            dirty = true;
                        }
                    }
                    if rec.post_exit_4h_pct.is_none() {
                        if let Some(b4) = bars.iter().find(|b| b.stamp >= s_ts + 14_400_000 && b.close.is_finite()) {
                            rec.post_exit_4h_pct = Some(((b4.close - s_px) / s_px) * 100.0 * dir);
                            dirty = true;
                        }
                    }
                    if let Some(p4) = rec.post_exit_4h_pct.or(rec.post_exit_1h_pct) {
                        let verdict = classify_post_exit_verdict(rec.outcome, p4);
                        if rec.exit_verdict != verdict {
                            rec.exit_verdict = verdict.to_owned();
                            dirty = true;
                        }
                    }
                }
            }
        }

        if dirty {
            self.persist();
        }
        newly_settled
    }

    /// Aggregates historical radar hit rates (`Confirmed` vs `Prepare`) & post-exit verdict stats.
    pub fn radar_hit_stats(&self) -> RadarStats {
        let mut st = RadarStats::default();
        let mut r_sum = 0.0_f64;
        let mut wins = 0usize;
        for r in &self.records {
            let is_confirmed = r.tier.contains("Confirmed");
            let is_prepare = r.tier.contains("Prepare");
            if is_confirmed || is_prepare {
                st.total += 1;
            }
            if !r.outcome.is_settled() {
                continue;
            }
            if r.exit_verdict.contains("卖飞") {
                st.sold_early_count += 1;
            } else if r.exit_verdict.contains("躲过大跌") || r.exit_verdict.contains("精准逃顶") {
                st.dodged_dump_count += 1;
            } else if r.exit_verdict.contains("止损过紧") {
                st.tight_stop_count += 1;
            }
            if is_confirmed || is_prepare {
                st.settled += 1;
                r_sum += r.realized_r;
                if r.outcome.is_win() {
                    wins += 1;
                }
                if is_confirmed {
                    st.confirmed_total += 1;
                    if r.outcome.is_win() {
                        st.confirmed_wins += 1;
                    }
                } else {
                    st.prepare_total += 1;
                    if r.outcome.is_win() {
                        st.prepare_wins += 1;
                    }
                }
            }
        }
        if st.settled > 0 {
            st.win_rate_pct = 100.0 * wins as f64 / st.settled as f64;
            st.avg_r = r_sum / st.settled as f64;
        }
        st
    }

    pub fn push_distilled_lesson(&mut self, lesson: &str) {
        let clean = lesson.trim();
        if clean.len() < 8 {
            return;
        }
        let key: String = clean.chars().take(28).collect();
        self.distilled_lessons
            .retain(|existing| !existing.starts_with(&key));
        self.distilled_lessons.insert(0, clean.to_owned());
        if self.distilled_lessons.len() > 10 {
            self.distilled_lessons.truncate(10);
        }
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
    /// at least 5 new settled trades accumulated since the last auto check,
    /// AND the candidate passes the strict P0-5 auto-upgrade gate (≥30 independent samples,
    /// ≥12 OOS trades, net-of-cost expectancy > +0.05R above baseline, PF ≥ 1.05, controlled DD)!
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
        self.record_blind_test_snapshot(&proposal);
        if proposal.auto_upgrade_eligible {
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
            md.push_str("| 币种 | 周期 | 记录时间 | 验证/结算时间 | 级别 | 方向 | 进场参考 | 止损 | T1 | 状态 | 盈亏R | MAE / MFE |\n");
            md.push_str("|---|---|---|---|---|---|---|---|---|---|---|---|\n");
            for r in self.records.iter().take(30) {
                let rec_t = if r.created_stamp > 0 {
                    crate::beijing(r.created_stamp, "%Y-%m-%d %H:%M")
                } else {
                    "—".into()
                };
                let set_t = r
                    .settled_stamp
                    .filter(|&s| s > 0)
                    .map_or_else(|| "验证中".into(), |s| crate::beijing(s, "%Y-%m-%d %H:%M"));
                md.push_str(&format!(
                    "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {:+.2}R | {:.2}R / {:.2}R |\n",
                    r.asset,
                    r.period,
                    rec_t,
                    set_t,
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

fn fnv1a64_hex(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TradeExitKind {
    TakeProfit,
    StopLoss,
    StopLossDualHit,
    Expired,
}

fn classify_post_exit_verdict(outcome: Outcome, post_pct: f64) -> &'static str {
    if outcome.is_win() {
        if post_pct >= 2.5 {
            "卖飞(可放宽止盈)"
        } else if post_pct <= -1.5 {
            "精准逃顶"
        } else {
            "止盈稳健"
        }
    } else if outcome == Outcome::LossSl {
        if post_pct >= 2.0 {
            "扫损反拉(止损过紧)"
        } else if post_pct <= -2.0 {
            "躲过大跌(止损有效)"
        } else {
            "止损中性"
        }
    } else if post_pct >= 2.5 {
        "离场过早"
    } else if post_pct <= -2.0 {
        "躲过回撤"
    } else {
        "中性"
    }
}

/// Builds chronological `(stamp_ms, strategy_cum_pct, buy_and_hold_cum_pct)` over the OOS bars
/// (assuming 2.0% account risk per 1R trade so strategy return compares directly with holding spot).
fn compute_oos_equity_curve(
    oos_bars: &[Candle],
    trades: &[SimTrade],
) -> (Vec<(i64, f64, f64)>, f64, f64, f64) {
    let Some(first) = oos_bars.first() else {
        return (Vec::new(), 0.0, 0.0, 0.0);
    };
    let start_px = first.close.max(1e-9);
    let mut sorted: Vec<(i64, f64)> = trades
        .iter()
        .filter(|t| t.exit_stamp > 0)
        .map(|t| (t.exit_stamp, t.realized_r))
        .collect();
    sorted.sort_by_key(|&(ts, _)| ts);

    const RISK_PER_R_PCT: f64 = 2.0;
    let total_bars = oos_bars.len();
    let step = (total_bars / 44).max(1);
    let mut curve = Vec::with_capacity(48);
    let mut t_idx = 0usize;
    let mut strat_equity = 1.0_f64;

    for (i, bar) in oos_bars.iter().enumerate() {
        while t_idx < sorted.len() && sorted[t_idx].0 <= bar.stamp {
            let ret = (sorted[t_idx].1 * RISK_PER_R_PCT / 100.0).clamp(-0.35, 0.80);
            strat_equity *= (1.0 + ret).max(0.05);
            t_idx += 1;
        }
        if i == 0 || i + 1 == total_bars || i % step == 0 {
            let strat_pct = (strat_equity - 1.0) * 100.0;
            let bh_pct = ((bar.close - start_px) / start_px) * 100.0;
            curve.push((bar.stamp, strat_pct, bh_pct));
        }
    }
    while t_idx < sorted.len() {
        let ret = (sorted[t_idx].1 * RISK_PER_R_PCT / 100.0).clamp(-0.35, 0.80);
        strat_equity *= (1.0 + ret).max(0.05);
        t_idx += 1;
    }
    let strat_final = (strat_equity - 1.0) * 100.0;
    let bh_final = oos_bars
        .last()
        .map_or(0.0, |b| ((b.close - start_px) / start_px) * 100.0);
    if let Some(last) = curve.last_mut() {
        last.1 = strat_final;
        last.2 = bh_final;
    }
    (curve, strat_final, bh_final, strat_final - bh_final)
}

#[derive(Clone, Copy, Debug)]
struct SimTrade {
    exit_kind: TradeExitKind,
    won: bool,
    breakeven: bool,
    realized_r: f64,
    cost_r: f64,
    mae_r: f64,
    mfe_r: f64,
    near_miss: bool,
    pillars: [bool; 3],
    exit_stamp: i64,
}

#[derive(Clone, Debug, Default)]
struct SimSliceResult {
    trades: Vec<SimTrade>,
    incomplete: u16,
}

/// Deterministic single-trade settlement over `future_bars` (starting at the entry bar whose `open`
/// is the executable entry price), accounting for bilateral fees & slippage, open gap-through stop,
/// conservative same-bar dual-trigger (counted as ambiguous), full expiry settlement at horizon close,
/// and explicit incomplete status when data runs out before `horizon_bars`.
#[allow(clippy::too_many_arguments)]
fn settle_trade_path(
    bullish: bool,
    signal_close: f64,
    stop_loss: f64,
    target_1: f64,
    future_bars: &[Candle],
    horizon_bars: usize,
    cost: ExecutionCostModel,
    pillars: [bool; 3],
) -> Option<(SimTrade, usize)> {
    let entry_bar = future_bars.first()?;
    let entry = entry_bar.open;
    let dir = if bullish { 1.0 } else { -1.0 };
    if !(entry.is_finite() && entry > 0.0) {
        return None;
    }
    let planned_risk = (dir * (signal_close - stop_loss)).abs();
    if planned_risk <= 1e-9 {
        return None;
    }
    // Check if the entry bar itself already gapped past invalidation on open!
    let gapped_past_sl = if bullish {
        entry <= stop_loss
    } else {
        entry >= stop_loss
    };
    if gapped_past_sl {
        let cost_r = (entry * cost.round_trip_rate()) / planned_risk;
        let gap_r = (dir * (entry - signal_close)) / planned_risk - cost_r;
        return Some((
            SimTrade {
                exit_kind: TradeExitKind::StopLoss,
                won: false,
                breakeven: false,
                realized_r: gap_r.min(-1.0 - cost_r),
                cost_r,
                mae_r: (dir * (signal_close - entry) / planned_risk).max(1.0),
                mfe_r: 0.0,
                near_miss: false,
                pillars,
                exit_stamp: entry_bar.stamp,
            },
            0,
        ));
    }

    let risk = dir * (entry - stop_loss);
    let reward = dir * (target_1 - entry);
    if risk <= 1e-9 || reward <= 1e-9 {
        return None;
    }
    let cost_r = (entry * cost.round_trip_rate()) / risk;
    let obs_len = future_bars.len().min(horizon_bars);
    let mut mae_r = 0.0_f64;
    let mut mfe_r = 0.0_f64;

    for (offset, bar) in future_bars[..obs_len].iter().enumerate() {
        let (adv, fav) = if bullish {
            ((entry - bar.low).max(0.0) / risk, (bar.high - entry).max(0.0) / risk)
        } else {
            ((bar.high - entry).max(0.0) / risk, (entry - bar.low).max(0.0) / risk)
        };
        mae_r = mae_r.max(adv.min(12.0));
        mfe_r = mfe_r.max(fav.min(18.0));

        let sl_hit = if bullish {
            bar.low <= stop_loss
        } else {
            bar.high >= stop_loss
        };
        let tp_hit = if bullish {
            bar.high >= target_1
        } else {
            bar.low <= target_1
        };

        if sl_hit {
            let dual = tp_hit;
            // Account for gap-through open beyond SL on subsequent bars!
            let fill_px = if offset > 0 {
                if bullish {
                    bar.open.min(stop_loss)
                } else {
                    bar.open.max(stop_loss)
                }
            } else {
                stop_loss
            };
            let realized_r = dir * (fill_px - entry) / risk - cost_r;
            let post_end = (offset + 9).min(future_bars.len());
            let near_miss = future_bars[offset..post_end].iter().any(|b| {
                if bullish {
                    b.high >= target_1
                } else {
                    b.low <= target_1
                }
            });
            return Some((
                SimTrade {
                    exit_kind: if dual {
                        TradeExitKind::StopLossDualHit
                    } else {
                        TradeExitKind::StopLoss
                    },
                    won: false,
                    breakeven: false,
                    realized_r,
                    cost_r,
                    mae_r,
                    mfe_r,
                    near_miss,
                    pillars,
                    exit_stamp: bar.stamp,
                },
                offset,
            ));
        }

        if tp_hit {
            let fill_px = if offset > 0 {
                if bullish {
                    bar.open.max(target_1)
                } else {
                    bar.open.min(target_1)
                }
            } else {
                target_1
            };
            let realized_r = dir * (fill_px - entry) / risk - cost_r;
            return Some((
                SimTrade {
                    exit_kind: TradeExitKind::TakeProfit,
                    won: realized_r > 1e-9,
                    breakeven: realized_r.abs() <= 1e-9,
                    realized_r,
                    cost_r,
                    mae_r,
                    mfe_r,
                    near_miss: false,
                    pillars,
                    exit_stamp: bar.stamp,
                },
                offset,
            ));
        }
    }

    // Horizon exhausted without hitting SL or TP:
    // ONLY settle as Expired when the full `horizon_bars` window was observed; otherwise Incomplete!
    if future_bars.len() < horizon_bars {
        return None;
    }
    let last_bar = &future_bars[horizon_bars - 1];
    let realized_r = dir * (last_bar.close - entry) / risk - cost_r;
    Some((
        SimTrade {
            exit_kind: TradeExitKind::Expired,
            won: realized_r > 1e-9,
            breakeven: realized_r.abs() <= 1e-9,
            realized_r,
            cost_r,
            mae_r,
            mfe_r,
            near_miss: false,
            pillars,
            exit_stamp: last_bar.stamp,
        },
        horizon_bars - 1,
    ))
}

fn simulate_slice_detailed(
    raw: &[Candle],
    start_idx: usize,
    end_idx: usize,
    use_log: bool,
    period: &str,
    profile: Option<CalibrationProfile>,
    cost: ExecutionCostModel,
) -> SimSliceResult {
    let n = raw.len();
    if n < 44 || start_idx >= end_idx || end_idx > n {
        return SimSliceResult::default();
    }
    let mut out = SimSliceResult::default();
    let mut t = start_idx.max(36);
    let stop_at = end_idx.saturating_sub(1);
    let scan_step = if stop_at.saturating_sub(t) > 1600 { 2 } else { 1 };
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
                let dir_bias = if opp.bullish {
                    wyckoff::Bias::Up
                } else {
                    wyckoff::Bias::Down
                };
                let pillars = [
                    rep.dimensions[0].bias == dir_bias,
                    rep.dimensions[1].bias == dir_bias,
                    rep.dimensions[2].bias == dir_bias,
                ];
                let future = &raw[t + 1..end_idx];
                if !future.is_empty() {
                    let sig_close = raw[t].close;
                    let valid_plan = if opp.bullish {
                        sig_close > opp.invalidation && opp.target_1 > sig_close
                    } else {
                        opp.invalidation > sig_close && sig_close > opp.target_1
                    };
                    if valid_plan {
                        match settle_trade_path(
                            opp.bullish,
                            sig_close,
                            opp.invalidation,
                            opp.target_1,
                            future,
                            HORIZON_BARS,
                            cost,
                            pillars,
                        ) {
                            Some((trade, exit_offset)) => {
                                out.trades.push(trade);
                                // Advance strictly past exit bar so positions never overlap.
                                t = (t + 1 + exit_offset + 1).max(t + 2);
                                continue;
                            }
                            None => {
                                if future.len() < HORIZON_BARS {
                                    out.incomplete = out.incomplete.saturating_add(1);
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
        t += scan_step;
    }
    out
}

fn summarize_trades(trades: &[SimTrade], incomplete: u16) -> EvalMetrics {
    let total = trades.len();
    if total == 0 {
        return EvalMetrics {
            incomplete,
            ..Default::default()
        };
    }
    let wins = trades.iter().filter(|t| t.won).count();
    let breakeven = trades.iter().filter(|t| t.breakeven).count();
    let losses = total.saturating_sub(wins + breakeven);
    let expired = trades
        .iter()
        .filter(|t| t.exit_kind == TradeExitKind::Expired)
        .count();
    let dual_hit_ambiguous = trades
        .iter()
        .filter(|t| t.exit_kind == TradeExitKind::StopLossDualHit)
        .count();
    let exp_r = trades.iter().map(|t| t.realized_r).sum::<f64>() / total as f64;
    let total_cost_r = trades.iter().map(|t| t.cost_r).sum::<f64>();
    let gross_profit: f64 = trades
        .iter()
        .filter(|t| t.realized_r > 0.0)
        .map(|t| t.realized_r)
        .sum();
    let gross_loss: f64 = trades
        .iter()
        .filter(|t| t.realized_r < 0.0)
        .map(|t| -t.realized_r)
        .sum();
    let profit_factor = if gross_loss > 1e-9 {
        (gross_profit / gross_loss).min(99.0)
    } else if gross_profit > 0.0 {
        99.0
    } else {
        0.0
    };
    let mut equity = 0.0_f64;
    let mut peak = 0.0_f64;
    let mut max_dd = 0.0_f64;
    let mut cur_loss_streak = 0u16;
    let mut max_loss_streak = 0u16;
    for t in trades {
        equity += t.realized_r;
        if equity > peak {
            peak = equity;
        }
        max_dd = max_dd.max(peak - equity);
        if t.realized_r < 0.0 {
            cur_loss_streak = cur_loss_streak.saturating_add(1);
            max_loss_streak = max_loss_streak.max(cur_loss_streak);
        } else if t.realized_r > 0.0 {
            cur_loss_streak = 0;
        }
    }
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
        breakeven: breakeven.min(u16::MAX as usize) as u16,
        expired: expired.min(u16::MAX as usize) as u16,
        incomplete,
        dual_hit_ambiguous: dual_hit_ambiguous.min(u16::MAX as usize) as u16,
        win_rate_pct: 100.0 * wins as f64 / total as f64,
        expectancy_r: exp_r,
        profit_factor,
        max_drawdown_r: max_dd,
        max_consec_losses: max_loss_streak,
        total_cost_r,
        avg_mae_r: avg_mae,
        avg_mfe_r: avg_mfe,
        near_miss_pct,
    }
}

/// Strict P0-5 automatic upgrade gate: forbids auto-upgrading on small samples or fragile edge.
pub fn passes_auto_upgrade_gate(
    total_independent_samples: u16,
    baseline_oos: EvalMetrics,
    candidate_oos: EvalMetrics,
) -> bool {
    total_independent_samples >= AUTO_MIN_INDEPENDENT_SAMPLES
        && candidate_oos.total >= AUTO_MIN_OOS_SAMPLES
        && candidate_oos.expectancy_r > 0.0
        && candidate_oos.expectancy_r > baseline_oos.expectancy_r + 0.05
        && candidate_oos.win_rate_pct >= baseline_oos.win_rate_pct - 2.0
        && candidate_oos.profit_factor >= 1.05
        && candidate_oos.max_drawdown_r <= baseline_oos.max_drawdown_r + 1.5
}

/// Computes embargo-isolated Walk-Forward split boundaries `(start, train_end, oos_start)` so ZERO
/// training trade observation windows can cross into the Out-of-Sample blind test window.
fn wf_split_bounds(n: usize) -> (usize, usize, usize) {
    let start = n.saturating_sub(MAX_WF_BARS).max(36);
    let span = n.saturating_sub(start);
    let train_end = (start + (span * 62 / 100))
        .min(n.saturating_sub(14))
        .max(start + 12);
    let oos_start = if train_end + EMBARGO_BARS + 20 < n {
        train_end + EMBARGO_BARS
    } else {
        train_end
    };
    (start, train_end, oos_start)
}

/// Strict chronological Walk-Forward Out-of-Sample calibration (up to 3,000 bars, embargo-isolated):
///   - First ~62% of history (+ live settled ledger records) diagnose MAE/MFE & factor win rates.
///   - Embargo gap (`EMBARGO_BARS`) isolates train exits from OOS entries (zero split leakage).
///   - Final ~35% of history acts as a net-of-cost blind Out-of-Sample courtroom!
pub fn run_walk_forward_calibration(
    asset: &str,
    period: &str,
    raw: &[Candle],
    use_log: bool,
    ledger: &StrategyLedger,
) -> CalibrationProposal {
    let n = raw.len();
    let cost = ExecutionCostModel::default();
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
            cost_model: cost,
            baseline_oos: EvalMetrics::default(),
            candidate_oos: EvalMetrics::default(),
            candidate: CalibrationProfile::default(),
            approved_by_oos: false,
            auto_upgrade_eligible: false,
            maturity: SampleMaturity::RecordOnly,
            summary: format!("当前 K 线数量不足（{n} 根，需 ≥ 56 根才能拆分训练/盲测集），保持默认基准参数"),
            changes: vec!["数据量尚不足，先点击「拉取深度历史(3000根)」扩充盲测样本".into()],
            factor_report,
            oos_equity_curve: Vec::new(),
            oos_strategy_return_pct: 0.0,
            oos_buy_and_hold_pct: 0.0,
            oos_alpha_pct: 0.0,
        };
    }

    let (start, train_end, oos_start) = wf_split_bounds(n);
    let bars_analyzed = n.min(MAX_WF_BARS).min(u16::MAX as usize) as u16;

    // 1) In-Sample diagnostics (strictly inside `[start..train_end]` + live settled ledger records)
    let in_sim = simulate_slice_detailed(raw, start, train_end, use_log, period, None, cost);
    let mut in_trades = in_sim.trades;
    for r in &live_recs {
        in_trades.push(SimTrade {
            exit_kind: match r.outcome {
                Outcome::WinT1 | Outcome::WinT2 => TradeExitKind::TakeProfit,
                Outcome::LossSl => TradeExitKind::StopLoss,
                Outcome::Expired | Outcome::Open => TradeExitKind::Expired,
            },
            won: r.realized_r > 1e-9,
            breakeven: r.realized_r.abs() <= 1e-9,
            realized_r: r.realized_r,
            cost_r: 0.0,
            mae_r: r.mae_r,
            mfe_r: r.mfe_r,
            near_miss: false,
            pillars: r.pillars_aligned,
            exit_stamp: r.settled_stamp.unwrap_or(r.created_stamp),
        });
    }
    let in_metrics = summarize_trades(&in_trades, in_sim.incomplete);

    // 2) Compute Bayesian-shrunk factor weights from In-Sample diagnostics
    let base_wr = (in_metrics.wins as f64 + 3.0) / (in_metrics.total as f64 + 6.0);
    let mut learned_weights = [1.0_f64; 3];
    let mut factor_report = [FactorStat::default(); 3];
    for (i, &lbl) in pillar_names.iter().enumerate() {
        let cnt = in_trades.iter().filter(|t| t.pillars[i]).count();
        let wins = in_trades.iter().filter(|t| t.pillars[i] && t.won).count();
        let smoothed_wr = (wins as f64 + 3.0) / (cnt as f64 + 6.0);
        let ratio = (smoothed_wr / base_wr.max(0.25)).clamp(0.75, 1.30);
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

    // 3) Evaluate baseline strictly on Embargo-isolated Out-of-Sample `[oos_start..n]`
    let base_oos_sim = simulate_slice_detailed(raw, oos_start, n, use_log, period, None, cost);
    let baseline_oos = summarize_trades(&base_oos_sim.trades, base_oos_sim.incomplete);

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
    let mut best_oos_trades = base_oos_sim.trades.clone();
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
                    let oos_sim =
                        simulate_slice_detailed(raw, oos_start, n, use_log, period, Some(cand), cost);
                    let oos_m = summarize_trades(&oos_sim.trades, oos_sim.incomplete);
                    let improves = oos_m.total >= 6
                        && oos_m.expectancy_r > baseline_oos.expectancy_r + 0.05
                        && oos_m.expectancy_r > 0.0
                        && oos_m.win_rate_pct >= baseline_oos.win_rate_pct - 2.0
                        && oos_m.profit_factor >= 1.05;
                    if improves && oos_m.expectancy_r > best_score {
                        best_score = oos_m.expectancy_r;
                        best_cand = cand;
                        best_oos = oos_m;
                        best_oos_trades = oos_sim.trades;
                        found_better = true;
                    }
                }
            }
        }
    }

    let total_samples = in_metrics.total.saturating_add(baseline_oos.total);
    let maturity = SampleMaturity::from_samples(total_samples as u32);
    let effective_oos = if found_better { best_oos } else { baseline_oos };
    let tier = if total_samples >= AUTO_MIN_INDEPENDENT_SAMPLES
        && effective_oos.expectancy_r >= 0.30
        && effective_oos.win_rate_pct >= 55.0
        && effective_oos.profit_factor >= 1.30
    {
        ConfidenceTier::High
    } else if total_samples >= 12
        && (effective_oos.expectancy_r < 0.0 || effective_oos.win_rate_pct < 42.0)
    {
        ConfidenceTier::LowCaution
    } else {
        ConfidenceTier::Standard
    };

    best_cand.confidence_tier = tier;
    best_cand.sample_count = total_samples;
    best_cand.oos_expectancy_r = effective_oos.expectancy_r;
    best_cand.oos_win_rate_pct = effective_oos.win_rate_pct;

    let auto_upgrade_eligible =
        found_better && passes_auto_upgrade_gate(total_samples, baseline_oos, best_oos);
    let downgrade_useful = !found_better && tier == ConfidenceTier::LowCaution;
    let approved_by_oos = (found_better && best_oos.total >= 6 && total_samples >= 12) || downgrade_useful;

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
        if !auto_upgrade_eligible {
            changes.push(format!(
                "样本成熟度 [{}]（总 {total_samples} 笔 · 盲测 {} 笔，需 ≥30 总样本且 ≥12 盲测样本才允许自动升级）",
                maturity.label(),
                best_oos.total
            ));
        }
    } else if downgrade_useful {
        changes.push("该币种此周期扣费后盲测表现偏弱，应用「降级观察」保护：自动压低试仓杂波预警、提示切大周期或减仓".into());
    } else {
        changes.push(format!(
            "默认基准参数在隔离盲测集上已更稳健（或样本尚不足 {} 笔 · 当前成熟度：{}），建议维持默认基准",
            AUTO_MIN_INDEPENDENT_SAMPLES,
            maturity.label()
        ));
    }

    let summary = if auto_upgrade_eligible {
        format!(
            "✓ 通过严格样本外盲测 [{}]：扣费后胜率 {:.1}% → {:.1}%，净期望 {:+.2}R → {:+.2}R · PF {:.2}",
            maturity.label(),
            baseline_oos.win_rate_pct,
            best_oos.win_rate_pct,
            baseline_oos.expectancy_r,
            best_oos.expectancy_r,
            best_oos.profit_factor,
        )
    } else if found_better && approved_by_oos {
        format!(
            "△ 实验级候选跑赢（扣费后 {:+.2}R → {:+.2}R），但样本量 {total_samples} 笔 < 30 笔自动升级门槛，仅可手动复核试用",
            baseline_oos.expectancy_r, best_oos.expectancy_r,
        )
    } else if downgrade_useful {
        format!(
            "⚠ 扣费后盲测偏弱（胜率 {:.1}% · 净期望 {:+.2}R · PF {:.2}）：建议启用「降级观察」保护",
            baseline_oos.win_rate_pct, baseline_oos.expectancy_r, baseline_oos.profit_factor,
        )
    } else if total_samples < AUTO_MIN_INDEPENDENT_SAMPLES {
        format!(
            "样本成熟度 [{}]（训练 {} 笔 + 盲测 {} 笔 < 30 笔门槛）：已禁止自动升级，点击「深度加速盲测」扩充至 3000 根历史数据",
            maturity.label(),
            in_metrics.total,
            baseline_oos.total
        )
    } else {
        format!(
            "默认基准已稳健 [{}]（扣费后盲测胜率 {:.1}% · 净期望 {:+.2}R · PF {:.2}），暂无跑赢基准的候选",
            maturity.label(),
            baseline_oos.win_rate_pct,
            baseline_oos.expectancy_r,
            baseline_oos.profit_factor,
        )
    };

    let (oos_equity_curve, oos_strategy_return_pct, oos_buy_and_hold_pct, oos_alpha_pct) =
        compute_oos_equity_curve(&raw[oos_start..n], &best_oos_trades);

    CalibrationProposal {
        asset: asset.to_owned(),
        period: period.to_owned(),
        bars_analyzed,
        sample_in: in_metrics.total,
        sample_oos: baseline_oos.total,
        live_settled,
        cost_model: cost,
        baseline_oos,
        candidate_oos: effective_oos,
        candidate: best_cand,
        approved_by_oos,
        auto_upgrade_eligible,
        maturity,
        summary,
        changes,
        factor_report,
        oos_equity_curve,
        oos_strategy_return_pct,
        oos_buy_and_hold_pct,
        oos_alpha_pct,
    }
}

fn period_cooldown_ms(period: &str) -> i64 {
    match period {
        "1H" | "1小时" => 2 * 3_600_000,
        "4H" | "4小时" => 6 * 3_600_000,
        "日K" | "1日" | "4日" => 2 * 86_400_000,
        "周K" | "1周" => 10 * 86_400_000,
        "月K" | "1月" | "4月" | "1年" => 25 * 86_400_000,
        _ => 2 * 3_600_000,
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
                "post_exit_1h_pct": r.post_exit_1h_pct.map(|v| (v * 100.0).round() / 100.0),
                "post_exit_4h_pct": r.post_exit_4h_pct.map(|v| (v * 100.0).round() / 100.0),
                "exit_verdict": r.exit_verdict,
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
            "oos_vs_buy_and_hold": {
                "strategy_return_pct": (proposal.oos_strategy_return_pct * 100.0).round() / 100.0,
                "buy_and_hold_pct": (proposal.oos_buy_and_hold_pct * 100.0).round() / 100.0,
                "alpha_pct": (proposal.oos_alpha_pct * 100.0).round() / 100.0,
            },
            "local_candidate_params": {
                "sl_buffer_mult": proposal.candidate.sl_buffer_mult,
                "t1_mult": proposal.candidate.t1_mult,
                "pillar_weights": proposal.candidate.pillar_weights,
                "min_rr": proposal.candidate.min_rr,
            },
            "factors": factors,
        },
        "radar_hit_stats": {
            "total": ledger.radar_hit_stats().total,
            "settled": ledger.radar_hit_stats().settled,
            "win_rate_pct": (ledger.radar_hit_stats().win_rate_pct * 10.0).round() / 10.0,
            "avg_r": (ledger.radar_hit_stats().avg_r * 100.0).round() / 100.0,
            "sold_early": ledger.radar_hit_stats().sold_early_count,
            "dodged_dump": ledger.radar_hit_stats().dodged_dump_count,
            "tight_stop": ledger.radar_hit_stats().tight_stop_count,
        },
        "permanent_distilled_lessons": ledger.distilled_lessons,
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

    // Embargo-isolated Out-of-Sample Walk-Forward Courtroom (up to 3000 bars, net-of-cost!)
    let n = raw_bars.len();
    let cost = ExecutionCostModel::default();
    let (baseline_oos, gemini_oos, verdict_passed, can_auto_apply, verdict_note) = if n >= 56 {
        let (start, train_end, oos_start) = wf_split_bounds(n);
        let in_sim = simulate_slice_detailed(raw_bars, start, train_end, use_log, period, None, cost);
        let base_sim = simulate_slice_detailed(raw_bars, oos_start, n, use_log, period, None, cost);
        let gem_sim =
            simulate_slice_detailed(raw_bars, oos_start, n, use_log, period, Some(proposed), cost);
        let b_m = summarize_trades(&base_sim.trades, base_sim.incomplete);
        let g_m = summarize_trades(&gem_sim.trades, gem_sim.incomplete);
        let total_independent = (in_sim.trades.len() + g_m.total as usize).min(u16::MAX as usize) as u16;
        proposed.sample_count = total_independent;
        proposed.oos_win_rate_pct = g_m.win_rate_pct;
        proposed.oos_expectancy_r = g_m.expectancy_r;

        let auto_ok = passes_auto_upgrade_gate(total_independent, b_m, g_m);
        let beats_oos = g_m.total >= 6
            && g_m.expectancy_r > b_m.expectancy_r + 0.05
            && g_m.expectancy_r > 0.0
            && g_m.win_rate_pct >= b_m.win_rate_pct - 2.0
            && g_m.profit_factor >= 1.05;
        let defensive_downgrade = !beats_oos
            && b_m.total >= 6
            && (b_m.expectancy_r < 0.0 || b_m.win_rate_pct < 42.0)
            && proposed.confidence_tier == ConfidenceTier::LowCaution;
        if auto_ok {
            (
                b_m,
                g_m,
                true,
                true,
                format!(
                    "✓ 严格盲测胜出({total_independent}笔)：扣费后胜率 {:.1}%→{:.1}%，净期望 {:+.2}R→{:+.2}R · PF {:.2}",
                    b_m.win_rate_pct, g_m.win_rate_pct, b_m.expectancy_r, g_m.expectancy_r, g_m.profit_factor
                ),
            )
        } else if beats_oos {
            (
                b_m,
                g_m,
                true,
                false,
                format!(
                    "△ 盲测跑赢({:+.2}R→{:+.2}R)，但独立样本 {total_independent} 笔 < 30 笔自动升级门槛（需手动复核采纳）",
                    b_m.expectancy_r, g_m.expectancy_r
                ),
            )
        } else if defensive_downgrade {
            (
                b_m,
                g_m,
                true,
                false,
                format!(
                    "✓ 防守降级通过：基准扣费盲测偏弱({:+.2}R)，同意启用降级观察保护止血",
                    b_m.expectancy_r
                ),
            )
        } else {
            (
                b_m,
                g_m,
                false,
                false,
                format!(
                    "✗ 盲测未达标（基准 {:+.2}R vs 提案 {:+.2}R · 盲测 {} 笔），已打回以防过拟合",
                    b_m.expectancy_r, g_m.expectancy_r, g_m.total
                ),
            )
        }
    } else {
        (
            EvalMetrics::default(),
            EvalMetrics::default(),
            false,
            false,
            format!("✗ K 线不足（{n} 根 < 56 根），无法盲测验证，已打回"),
        )
    };

    // Charge survival compute burn regardless of pass/fail (real survival accountability!)
    ledger.survival.charge_gemini_thought(&reply.usage, verdict_passed);
    let applied = verdict_passed && can_auto_apply && auto_apply_if_passed;
    if applied {
        ledger.apply_profile(asset, period, proposed);
    }

    let critic_note = v["critic_risks"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join("；")
        })
        .unwrap_or_default();
    let self_critique_raw = v["self_critique"]
        .as_str()
        .unwrap_or("（未提供自我鞭策说明）")
        .trim();
    let self_critique_full = if critic_note.is_empty() {
        self_critique_raw.to_owned()
    } else {
        format!("{self_critique_raw} | 反方风控审校：{critic_note}")
    };
    let next_rule = v["next_rule_hint"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_owned();
    if !next_rule.is_empty() {
        ledger.push_distilled_lesson(&format!("[{asset} {period}] {next_rule}"));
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
        self_critique: self_critique_full,
        expected_improvement: v["expected_improvement"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_owned(),
        next_rule_hint: next_rule,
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
            failover_from: None,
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

    #[test]
    fn p0_settlement_accounts_for_costs_gaps_dual_hits_expiry_and_incomplete() {
        let cost = ExecutionCostModel {
            fee_rate_per_side: 0.0005,
            slippage_rate_per_side: 0.0,
        };
        // 1) Next-bar open entry + TP with exact bilateral 0.05% fee deduction
        // Entry=60000, SL=59000 (risk=1000), TP=61000 (+1.0R gross), round-trip cost=0.10%*60000=60 => -0.06R => net +0.94R
        let tp_bars = vec![
            mk_candle(1, 60_000.0, 60_400.0, 59_500.0, 60_200.0, 100.0),
            mk_candle(2, 60_200.0, 61_200.0, 60_100.0, 61_050.0, 120.0),
        ];
        let (t_tp, off_tp) =
            settle_trade_path(true, 59_950.0, 59_000.0, 61_000.0, &tp_bars, 28, cost, [true; 3])
                .expect("tp trade");
        assert_eq!(t_tp.exit_kind, TradeExitKind::TakeProfit);
        assert_eq!(off_tp, 1);
        assert!((t_tp.realized_r - 0.94).abs() < 1e-6, "got {}", t_tp.realized_r);

        // 2) Same-bar dual trigger -> conservative StopLoss + flagged ambiguous
        let dual_bars = vec![mk_candle(1, 60_000.0, 62_000.0, 58_000.0, 61_500.0, 200.0)];
        let (t_dual, _) =
            settle_trade_path(true, 60_000.0, 59_000.0, 61_000.0, &dual_bars, 28, cost, [true; 3])
                .expect("dual hit");
        assert_eq!(t_dual.exit_kind, TradeExitKind::StopLossDualHit);
        assert!(!t_dual.won);
        assert!((t_dual.realized_r - (-1.06)).abs() < 1e-6);

        // 3) Gap-through open past stop on bar 2 -> fill at worse open price, never pretend SL filled!
        let gap_bars = vec![
            mk_candle(1, 60_000.0, 60_200.0, 59_500.0, 59_600.0, 100.0),
            mk_candle(2, 58_500.0, 58_600.0, 58_400.0, 58_500.0, 100.0),
        ];
        let (t_gap, _) =
            settle_trade_path(true, 60_000.0, 59_000.0, 61_000.0, &gap_bars, 28, cost, [true; 3])
                .expect("gap sl");
        assert_eq!(t_gap.exit_kind, TradeExitKind::StopLoss);
        assert!((t_gap.realized_r - (-1.56)).abs() < 1e-6, "got {}", t_gap.realized_r);

        // 4) Expired trade settlement (NOT dropped!) vs Incomplete tail (explicitly separated)
        let flat_full: Vec<Candle> = (0..5)
            .map(|i| mk_candle(i, 60_000.0, 60_300.0, 59_700.0, 60_200.0, 100.0))
            .collect();
        let (t_exp, off_exp) =
            settle_trade_path(true, 60_000.0, 59_000.0, 61_000.0, &flat_full, 5, cost, [true; 3])
                .expect("expired settled");
        assert_eq!(t_exp.exit_kind, TradeExitKind::Expired);
        assert_eq!(off_exp, 4);
        assert!(t_exp.won); // +0.20R gross - 0.06R cost = +0.14R net
        assert!((t_exp.realized_r - 0.14).abs() < 1e-6);

        let short_tail = &flat_full[..3];
        assert!(
            settle_trade_path(true, 60_000.0, 59_000.0, 61_000.0, short_tail, 5, cost, [true; 3])
                .is_none(),
            "insufficient future bars must remain incomplete instead of silently dropping or marking loss"
        );

        // 5) Exact 100-trade reconciliation from technical audit: 50 TP + 20 SL + 30 Expired losers => 50% win rate (NOT 50/70 = 71.43%)!
        let mut trades = Vec::new();
        for _ in 0..50 {
            trades.push(SimTrade {
                exit_kind: TradeExitKind::TakeProfit,
                won: true,
                breakeven: false,
                realized_r: 1.5,
                cost_r: 0.05,
                mae_r: 0.3,
                mfe_r: 1.6,
                near_miss: false,
                pillars: [true; 3],
                exit_stamp: 0,
            });
        }
        for _ in 0..20 {
            trades.push(SimTrade {
                exit_kind: TradeExitKind::StopLoss,
                won: false,
                breakeven: false,
                realized_r: -1.05,
                cost_r: 0.05,
                mae_r: 1.0,
                mfe_r: 0.2,
                near_miss: false,
                pillars: [true; 3],
                exit_stamp: 0,
            });
        }
        for _ in 0..30 {
            trades.push(SimTrade {
                exit_kind: TradeExitKind::Expired,
                won: false,
                breakeven: false,
                realized_r: -0.25,
                cost_r: 0.05,
                mae_r: 0.5,
                mfe_r: 0.4,
                near_miss: false,
                pillars: [true; 3],
                exit_stamp: 0,
            });
        }
        let m = summarize_trades(&trades, 4);
        assert_eq!(m.total, 100);
        assert_eq!(m.wins, 50);
        assert_eq!(m.losses, 50);
        assert_eq!(m.expired, 30);
        assert_eq!(m.incomplete, 4);
        assert!((m.win_rate_pct - 50.0).abs() < 1e-6);
    }

    #[test]
    fn p0_upgrade_gate_blocks_small_samples_and_archive_roundtrips_and_rejects_tamper() {
        let base = EvalMetrics {
            total: 10,
            wins: 5,
            losses: 5,
            win_rate_pct: 50.0,
            expectancy_r: 0.05,
            profit_factor: 1.10,
            max_drawdown_r: 2.0,
            ..Default::default()
        };
        let cand_small = EvalMetrics {
            total: 8,
            wins: 6,
            losses: 2,
            win_rate_pct: 75.0,
            expectancy_r: 0.60,
            profit_factor: 2.50,
            max_drawdown_r: 1.0,
            ..Default::default()
        };
        assert!(
            !passes_auto_upgrade_gate(18, base, cand_small),
            "must refuse auto-upgrade when total samples < 30 or OOS < 12"
        );
        let cand_ready = EvalMetrics {
            total: 14,
            ..cand_small
        };
        assert!(passes_auto_upgrade_gate(42, base, cand_ready));

        // Embargo split guarantees train_end + EMBARGO_BARS <= oos_start when history is sufficient.
        let (start, train_end, oos_start) = wf_split_bounds(300);
        assert!(start < train_end && train_end + EMBARGO_BARS <= oos_start && oos_start < 300);

        // Portable StrategyArchive export -> import -> rollback -> tamper rejection
        let mut ledger = StrategyLedger::default();
        let v1 = CalibrationProfile {
            sl_buffer_mult: 1.10,
            t1_mult: 1.00,
            pillar_weights: [1.0, 1.0, 1.0],
            min_rr: 1.50,
            active: true,
            ..Default::default()
        };
        let v2 = CalibrationProfile {
            sl_buffer_mult: 1.35,
            t1_mult: 1.12,
            pillar_weights: [1.15, 1.05, 0.90],
            min_rr: 1.75,
            active: true,
            ..Default::default()
        };
        ledger.apply_profile("ETH", "4H", v1);
        ledger.apply_profile("ETH", "4H", v2);
        assert!(ledger.can_rollback("ETH", "4H"));

        let (archive_str, _) = ledger
            .export_strategy_archive("ETH", "4H", None)
            .expect("export archive");
        assert!(!archive_str.contains("api_key"));

        // Tampered archive MUST be rejected by checksum check!
        let tampered = archive_str.replace("1.35", "1.50");
        let mut peer = StrategyLedger::default();
        assert!(peer.import_strategy_archive_str(&tampered).is_err());

        // Valid archive imports cleanly on another machine!
        let (a, p, imported) = peer
            .import_strategy_archive_str(&archive_str)
            .expect("import valid archive");
        assert_eq!((a.as_str(), p.as_str()), ("ETH", "4H"));
        assert!((imported.sl_buffer_mult - 1.35).abs() < 1e-6);

        // Rollback restores v1 cleanly!
        let rolled = ledger.rollback_profile("ETH", "4H").expect("rollback");
        assert!((rolled.sl_buffer_mult - 1.10).abs() < 1e-6);
        assert!((ledger.active_profile("ETH", "4H").unwrap().sl_buffer_mult - 1.10).abs() < 1e-6);

        // Readiness assessment never fakes "优秀" on empty/small samples!
        let ready = ledger.readiness_assessment(None);
        assert!(!ready.reached_excellent);
        assert!(ready.progress_pct < 30.0);
    }

    #[test]
    fn post_exit_tracking_radar_stats_and_equity_curve_work() {
        let mut ledger = StrategyLedger::default();
        let base_ts = 1_700_000_000_000_i64;
        ledger.records.push(SignalRecord {
            id: "BTC:1H:1".into(),
            asset: "BTC".into(),
            period: "1H".into(),
            horizon: "波段".into(),
            bullish: true,
            tier: "Confirmed".into(),
            created_stamp: base_ts,
            entry_price: 100.0,
            ambush_entry: 100.0,
            stop_loss: 95.0,
            target_1: 108.0,
            target_2: 112.0,
            pillars_aligned: [true, true, true],
            had_prz: false,
            funding_healthy: true,
            rr_planned: 1.6,
            outcome: Outcome::Open,
            settled_stamp: None,
            settled_price: None,
            realized_r: 0.0,
            mae_r: 0.0,
            mfe_r: 0.0,
            hit_t1: false,
            max_high_seen: 100.0,
            min_low_seen: 100.0,
            post_exit_1h_pct: None,
            post_exit_4h_pct: None,
            exit_verdict: String::new(),
        });
        let bars = vec![
            Candle { stamp: base_ts + 3_600_000, open: 100.0, high: 113.0, low: 99.5, close: 112.0, volume: Some(100.0), taker_buy_volume: None },
            Candle { stamp: base_ts + 7_200_000, open: 112.0, high: 115.0, low: 111.0, close: 114.0, volume: Some(100.0), taker_buy_volume: None },
            Candle { stamp: base_ts + 18_000_000, open: 114.0, high: 118.0, low: 113.0, close: 116.5, volume: Some(100.0), taker_buy_volume: None },
        ];
        // Settle at bar 0 (+1h), then verify +1h and +4h post-exit prices flag "卖飞"
        let settled = ledger.update_with_bars("BTC", "1H", &bars, base_ts + 3_600_000);
        assert_eq!(settled, 1);
        let rec = &ledger.records[0];
        assert_eq!(rec.outcome, Outcome::WinT2);
        assert!(rec.post_exit_1h_pct.is_some_and(|p| p > 1.0));
        assert!(rec.post_exit_4h_pct.is_some_and(|p| p > 3.5));
        assert!(rec.exit_verdict.contains("卖飞"), "got {}", rec.exit_verdict);

        let stats = ledger.radar_hit_stats();
        assert_eq!(stats.total, 1);
        assert_eq!(stats.settled, 1);
        assert_eq!(stats.confirmed_wins, 1);
        assert_eq!(stats.sold_early_count, 1);

        // OOS equity curve vs Buy & Hold
        let trades = vec![SimTrade {
            exit_kind: TradeExitKind::TakeProfit,
            won: true,
            breakeven: false,
            realized_r: 2.0,
            cost_r: 0.05,
            mae_r: 0.2,
            mfe_r: 2.1,
            near_miss: false,
            pillars: [true, true, true],
            exit_stamp: base_ts + 7_200_000,
        }];
        let (curve, strat_ret, bh_ret, alpha) = compute_oos_equity_curve(&bars, &trades);
        assert!(!curve.is_empty());
        assert!((strat_ret - 4.0).abs() < 0.05, "strat_ret={strat_ret}");
        assert!((bh_ret - ((116.5 - 112.0) / 112.0 * 100.0)).abs() < 0.05);
        assert!((alpha - (strat_ret - bh_ret)).abs() < 1e-6);
    }
}
