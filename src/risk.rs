//! Risk and position sizing engine.
//!
//! Enforces:
//! - Per-trade maximum risk budget (`max_risk_per_trade_pct` of equity)
//! - Single-position and total portfolio exposure caps
//! - Peak-to-trough maximum drawdown circuit breaker (`max_drawdown_pct`)
//! - Intraday loss limit circuit breaker (`daily_loss_limit_pct`)
//! - Maximum leverage cap and isolated-margin liquidation price safety buffer
//! - Minimum Risk/Reward ratio verification when both stop-loss and take-profit are provided

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum PositionSide {
    #[default]
    Long,
    Short,
}

impl PositionSide {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Long => "LONG",
            Self::Short => "SHORT",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Long => "做多",
            Self::Short => "做空",
        }
    }

    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_uppercase().as_str() {
            "LONG" | "BUY" => Some(Self::Long),
            "SHORT" | "SELL" => Some(Self::Short),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RiskConfig {
    /// Max equity percentage risked to stop-loss on a single trade (e.g. `1.0` = 1%).
    pub max_risk_per_trade_pct: f64,
    /// Max single-position margin allocation as percentage of equity (e.g. `30.0` = 30%).
    pub max_position_margin_pct: f64,
    /// Max total gross notional exposure as percentage of equity (e.g. `250.0` = 2.5x equity).
    pub max_total_exposure_pct: f64,
    /// Peak-to-trough equity drawdown percentage that trips the global circuit breaker.
    pub max_drawdown_pct: f64,
    /// Daily loss percentage relative to day-start equity that trips the intraday circuit breaker.
    pub daily_loss_limit_pct: f64,
    /// Hard maximum allowed leverage multiplier.
    pub max_leverage: f64,
    /// Assumed maintenance margin rate for isolated-margin liquidation estimation (default `0.005` = 0.5%).
    pub maintenance_margin_rate: f64,
    /// Minimum buffer between stop-loss and liquidation price as a percentage of entry-to-liq distance.
    /// E.g., `20.0` means stop-loss must trigger at least 20% before liquidation price.
    pub min_liq_buffer_pct: f64,
    /// Minimum acceptable Risk/Reward ratio when both SL and TP are specified.
    pub min_risk_reward: f64,
    /// Whether opening new positions without an explicit stop-loss is rejected.
    pub require_stop_loss: bool,
}

impl Default for RiskConfig {
    fn default() -> Self {
        Self {
            max_risk_per_trade_pct: 1.5,
            max_position_margin_pct: 30.0,
            max_total_exposure_pct: 250.0,
            max_drawdown_pct: 12.0,
            daily_loss_limit_pct: 4.5,
            max_leverage: 5.0,
            maintenance_margin_rate: 0.005,
            min_liq_buffer_pct: 20.0,
            min_risk_reward: 1.5,
            require_stop_loss: true,
        }
    }
}

impl RiskConfig {
    pub fn sanitized(&self) -> Self {
        Self {
            max_risk_per_trade_pct: self.max_risk_per_trade_pct.clamp(0.1, 10.0),
            max_position_margin_pct: self.max_position_margin_pct.clamp(1.0, 100.0),
            max_total_exposure_pct: self.max_total_exposure_pct.clamp(10.0, 1000.0),
            max_drawdown_pct: self.max_drawdown_pct.clamp(1.0, 50.0),
            daily_loss_limit_pct: self.daily_loss_limit_pct.clamp(0.5, 30.0),
            max_leverage: self.max_leverage.clamp(1.0, 20.0),
            maintenance_margin_rate: self.maintenance_margin_rate.clamp(0.001, 0.05),
            min_liq_buffer_pct: self.min_liq_buffer_pct.clamp(5.0, 80.0),
            min_risk_reward: self.min_risk_reward.clamp(0.5, 10.0),
            require_stop_loss: self.require_stop_loss,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountRiskState {
    pub equity: f64,
    pub available_cash: f64,
    pub peak_equity: f64,
    pub day_start_equity: f64,
    pub current_exposure_notional: f64,
    pub circuit_breaker_tripped: bool,
    pub breaker_reason: Option<String>,
}

impl AccountRiskState {
    pub fn drawdown_pct(&self) -> f64 {
        if self.peak_equity <= 0.0 {
            return 0.0;
        }
        (((self.peak_equity - self.equity) / self.peak_equity) * 100.0).max(0.0)
    }

    pub fn daily_loss_pct(&self) -> f64 {
        if self.day_start_equity <= 0.0 {
            return 0.0;
        }
        (((self.day_start_equity - self.equity) / self.day_start_equity) * 100.0).max(0.0)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RiskCheckInput {
    pub symbol: String,
    pub side: PositionSide,
    pub entry_price: f64,
    pub stop_loss: Option<f64>,
    pub take_profit: Option<f64>,
    pub leverage: f64,
    /// Optional caller-requested quantity. If `None`, the engine auto-sizes to fit the risk budget.
    pub requested_qty: Option<f64>,
    /// If true, this order reduces/closes an existing position and bypasses new-risk circuit breakers.
    pub reduce_only: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RiskDecision {
    pub approved: bool,
    pub adjusted_qty: f64,
    pub notional_usd: f64,
    pub margin_required_usd: f64,
    pub estimated_risk_usd: f64,
    pub risk_pct_of_equity: f64,
    pub liquidation_price: f64,
    pub liq_distance_pct: f64,
    pub risk_reward: Option<f64>,
    pub drawdown_pct: f64,
    pub daily_loss_pct: f64,
    pub circuit_breaker_active: bool,
    pub reasons: Vec<String>,
}

/// Computes isolated-margin estimated liquidation price.
/// - Long: `entry * (1 - 1/leverage + mmr)` (clamped at 0 for 1x spot)
/// - Short: `entry * (1 + 1/leverage - mmr)`
pub fn estimate_liquidation_price(
    side: PositionSide,
    entry_price: f64,
    leverage: f64,
    mmr: f64,
) -> f64 {
    if !entry_price.is_finite() || entry_price <= 0.0 {
        return 0.0;
    }
    let lev = leverage.max(1.0);
    let mmr = mmr.clamp(0.0, 0.25);
    match side {
        PositionSide::Long => {
            if lev <= 1.0001 {
                0.0
            } else {
                (entry_price * (1.0 - (1.0 / lev) + mmr)).max(0.0)
            }
        }
        PositionSide::Short => entry_price * (1.0 + (1.0 / lev) - mmr),
    }
}

/// Evaluates whether the account should trip the drawdown or daily-loss circuit breaker.
pub fn check_circuit_breaker(state: &AccountRiskState, cfg: &RiskConfig) -> Option<String> {
    let cfg = cfg.sanitized();
    if state.circuit_breaker_tripped {
        return Some(
            state
                .breaker_reason
                .clone()
                .unwrap_or_else(|| "账户处于熔断保护状态".into()),
        );
    }
    let dd = state.drawdown_pct();
    if dd >= cfg.max_drawdown_pct {
        return Some(format!(
            "最大回撤熔断触发：当前回撤 {dd:.2}% >= 上限 {:.2}%",
            cfg.max_drawdown_pct
        ));
    }
    let daily = state.daily_loss_pct();
    if daily >= cfg.daily_loss_limit_pct {
        return Some(format!(
            "当日亏损熔断触发：日内回撤 {daily:.2}% >= 上限 {:.2}%",
            cfg.daily_loss_limit_pct
        ));
    }
    None
}

/// Evaluates an order against all risk, sizing, drawdown, leverage, and liquidation constraints.
pub fn evaluate_order(
    input: &RiskCheckInput,
    state: &AccountRiskState,
    cfg: &RiskConfig,
) -> RiskDecision {
    let cfg = cfg.sanitized();
    let drawdown_pct = state.drawdown_pct();
    let daily_loss_pct = state.daily_loss_pct();
    let breaker = check_circuit_breaker(state, &cfg);
    let liq_price = estimate_liquidation_price(
        input.side,
        input.entry_price,
        input.leverage.max(1.0),
        cfg.maintenance_margin_rate,
    );
    let liq_distance_pct = if input.entry_price > 0.0 && liq_price > 0.0 {
        ((input.entry_price - liq_price).abs() / input.entry_price) * 100.0
    } else if input.side == PositionSide::Long && input.leverage <= 1.0001 {
        100.0
    } else {
        0.0
    };

    let mut reasons = Vec::new();
    let mut rejected = false;

    if !input.entry_price.is_finite() || input.entry_price <= 0.0 {
        rejected = true;
        reasons.push("入场价格无效（必须大于 0）".into());
    }
    if !input.leverage.is_finite() || input.leverage < 1.0 {
        rejected = true;
        reasons.push("杠杆倍数必须 >= 1.0x".into());
    } else if input.leverage > cfg.max_leverage + 1e-9 {
        rejected = true;
        reasons.push(format!(
            "杠杆超限：{:.1}x > 允许上限 {:.1}x",
            input.leverage, cfg.max_leverage
        ));
    }

    // Reduce-only orders are always allowed to close risk as long as basic price/qty are valid.
    if input.reduce_only {
        let qty = input.requested_qty.unwrap_or(0.0);
        if !qty.is_finite() || qty <= 0.0 {
            rejected = true;
            reasons.push("平仓数量必须大于 0".into());
        }
        let notional = qty.max(0.0) * input.entry_price.max(0.0);
        return RiskDecision {
            approved: !rejected,
            adjusted_qty: if rejected { 0.0 } else { qty },
            notional_usd: notional,
            margin_required_usd: 0.0,
            estimated_risk_usd: 0.0,
            risk_pct_of_equity: 0.0,
            liquidation_price: liq_price,
            liq_distance_pct,
            risk_reward: None,
            drawdown_pct,
            daily_loss_pct,
            circuit_breaker_active: breaker.is_some(),
            reasons,
        };
    }

    if let Some(ref breaker_msg) = breaker {
        rejected = true;
        reasons.push(breaker_msg.clone());
    }

    if state.equity <= 0.0 || state.available_cash <= 0.0 {
        rejected = true;
        reasons.push("账户可用权益或可用资金不足".into());
    }

    // Validate Stop-Loss direction and Liquidation safety buffer.
    let stop_distance = match input.stop_loss {
        Some(sl) if sl.is_finite() && sl > 0.0 => {
            let valid_side = match input.side {
                PositionSide::Long => sl < input.entry_price,
                PositionSide::Short => sl > input.entry_price,
            };
            if !valid_side {
                rejected = true;
                reasons.push(format!(
                    "止损价 {sl:.4} 与 {} 方向矛盾（入场价 {:.4}）",
                    input.side.label(),
                    input.entry_price
                ));
                None
            } else {
                // Check liquidation buffer when leveraged (or shorting).
                if liq_price > 0.0 {
                    let sl_dist = (input.entry_price - sl).abs();
                    let liq_dist = (input.entry_price - liq_price).abs();
                    let max_allowed_sl_dist = liq_dist * (1.0 - cfg.min_liq_buffer_pct / 100.0);
                    let breaches_liq = match input.side {
                        PositionSide::Long => sl <= liq_price,
                        PositionSide::Short => sl >= liq_price,
                    };
                    if breaches_liq {
                        rejected = true;
                        reasons.push(format!(
                            "止损价 {sl:.4} 超出预估强平价 {liq_price:.4}，存在穿仓爆仓风险"
                        ));
                    } else if sl_dist > max_allowed_sl_dist {
                        rejected = true;
                        reasons.push(format!(
                            "止损距强平价过近（强平价 {liq_price:.4}，需保留至少 {:.0}% 安全缓冲，请降低杠杆或收紧止损）",
                            cfg.min_liq_buffer_pct
                        ));
                    }
                }
                Some((input.entry_price - sl).abs())
            }
        }
        Some(_) => {
            rejected = true;
            reasons.push("止损价数值无效".into());
            None
        }
        None => {
            if cfg.require_stop_loss {
                rejected = true;
                reasons.push("风控要求开仓必须设置止损价（Stop-Loss）".into());
            }
            None
        }
    };

    // Validate Take-Profit & Risk/Reward ratio.
    let risk_reward = match (input.take_profit, stop_distance) {
        (Some(tp), Some(sl_dist)) if tp.is_finite() && tp > 0.0 && sl_dist > 0.0 => {
            let valid_tp = match input.side {
                PositionSide::Long => tp > input.entry_price,
                PositionSide::Short => tp < input.entry_price,
            };
            if !valid_tp {
                rejected = true;
                reasons.push(format!(
                    "止盈价 {tp:.4} 与 {} 方向矛盾（入场价 {:.4}）",
                    input.side.label(),
                    input.entry_price
                ));
                None
            } else {
                let rr = (tp - input.entry_price).abs() / sl_dist;
                if rr + 1e-6 < cfg.min_risk_reward {
                    rejected = true;
                    reasons.push(format!(
                        "盈亏比过低：{rr:.2}R < 最低要求 {:.2}R",
                        cfg.min_risk_reward
                    ));
                }
                Some(rr)
            }
        }
        (Some(tp), None) if tp.is_finite() && tp > 0.0 => {
            let valid_tp = match input.side {
                PositionSide::Long => tp > input.entry_price,
                PositionSide::Short => tp < input.entry_price,
            };
            if !valid_tp {
                rejected = true;
                reasons.push(format!(
                    "止盈价 {tp:.4} 与 {} 方向矛盾（入场价 {:.4}）",
                    input.side.label(),
                    input.entry_price
                ));
            }
            None
        }
        _ => None,
    };

    // Compute maximum permitted quantity from risk budget, margin cap, exposure cap, and available cash.
    let lev = input.leverage.max(1.0);
    let risk_budget_usd = state.equity.max(0.0) * (cfg.max_risk_per_trade_pct / 100.0);
    let max_margin_usd = (state.equity.max(0.0) * (cfg.max_position_margin_pct / 100.0))
        .min(state.available_cash.max(0.0) * 0.995);
    let max_notional_by_margin = max_margin_usd * lev;
    let remaining_exposure_usd = (state.equity.max(0.0) * (cfg.max_total_exposure_pct / 100.0)
        - state.current_exposure_notional.max(0.0))
    .max(0.0);
    let max_notional = max_notional_by_margin.min(remaining_exposure_usd);

    let max_qty_by_notional = if input.entry_price > 0.0 {
        max_notional / input.entry_price
    } else {
        0.0
    };
    let max_qty_by_risk = match stop_distance {
        Some(sl_dist) if sl_dist > 0.0 => risk_budget_usd / sl_dist,
        _ => max_qty_by_notional,
    };
    let max_allowed_qty = max_qty_by_notional.min(max_qty_by_risk).max(0.0);

    let adjusted_qty = match input.requested_qty {
        Some(req_qty) if req_qty.is_finite() && req_qty > 0.0 => {
            if req_qty > max_allowed_qty + 1e-12 {
                if max_allowed_qty <= 1e-12 {
                    rejected = true;
                    reasons.push("超出风控仓位或可用保证金上限，可开仓数量为 0".into());
                    0.0
                } else {
                    reasons.push(format!(
                        "仓位已按单笔风险/敞口上限自动缩减：{req_qty:.6} → {max_allowed_qty:.6}"
                    ));
                    max_allowed_qty
                }
            } else {
                req_qty
            }
        }
        Some(_) => {
            rejected = true;
            reasons.push("委托数量必须大于 0".into());
            0.0
        }
        None => max_allowed_qty,
    };

    if !rejected && adjusted_qty <= 1e-12 {
        rejected = true;
        reasons.push("可用资金或总敞口余量不足，无法开仓".into());
    }

    let final_qty = if rejected { 0.0 } else { adjusted_qty };
    let notional_usd = final_qty * input.entry_price.max(0.0);
    let margin_required_usd = notional_usd / lev;
    let estimated_risk_usd = match stop_distance {
        Some(sl_dist) => final_qty * sl_dist,
        None => margin_required_usd,
    };
    let risk_pct_of_equity = if state.equity > 0.0 {
        (estimated_risk_usd / state.equity) * 100.0
    } else {
        0.0
    };

    RiskDecision {
        approved: !rejected,
        adjusted_qty: final_qty,
        notional_usd,
        margin_required_usd,
        estimated_risk_usd,
        risk_pct_of_equity,
        liquidation_price: liq_price,
        liq_distance_pct,
        risk_reward,
        drawdown_pct,
        daily_loss_pct,
        circuit_breaker_active: breaker.is_some(),
        reasons,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_state() -> AccountRiskState {
        AccountRiskState {
            equity: 10_000.0,
            available_cash: 10_000.0,
            peak_equity: 10_000.0,
            day_start_equity: 10_000.0,
            current_exposure_notional: 0.0,
            circuit_breaker_tripped: false,
            breaker_reason: None,
        }
    }

    #[test]
    fn auto_sizes_position_by_single_trade_risk_budget() {
        let cfg = RiskConfig {
            max_risk_per_trade_pct: 1.0, // $100 risk budget
            max_leverage: 5.0,
            ..Default::default()
        };
        let input = RiskCheckInput {
            symbol: "BTC".into(),
            side: PositionSide::Long,
            entry_price: 50_000.0,
            stop_loss: Some(49_000.0),   // $1000 stop distance -> 0.1 BTC max
            take_profit: Some(52_500.0), // 2.5R
            leverage: 2.0,
            requested_qty: None,
            reduce_only: false,
        };
        let dec = evaluate_order(&input, &sample_state(), &cfg);
        assert!(dec.approved, "reasons: {:?}", dec.reasons);
        assert!((dec.adjusted_qty - 0.1).abs() < 1e-6);
        assert!((dec.estimated_risk_usd - 100.0).abs() < 1e-4);
        assert!((dec.risk_reward.unwrap() - 2.5).abs() < 1e-6);
    }

    #[test]
    fn trips_drawdown_circuit_breaker_and_blocks_new_opens() {
        let mut state = sample_state();
        state.peak_equity = 10_000.0;
        state.equity = 8_700.0; // 13% drawdown > 12% limit
        state.available_cash = 8_700.0;

        let input = RiskCheckInput {
            symbol: "ETH".into(),
            side: PositionSide::Long,
            entry_price: 3000.0,
            stop_loss: Some(2900.0),
            take_profit: Some(3300.0),
            leverage: 2.0,
            requested_qty: Some(0.5),
            reduce_only: false,
        };
        let dec = evaluate_order(&input, &state, &RiskConfig::default());
        assert!(!dec.approved);
        assert!(dec.circuit_breaker_active);
        assert!(dec.reasons.iter().any(|r| r.contains("最大回撤熔断")));

        // Reduce-only close is still permitted during circuit breaker.
        let mut close_input = input;
        close_input.reduce_only = true;
        let close_dec = evaluate_order(&close_input, &state, &RiskConfig::default());
        assert!(close_dec.approved);
    }

    #[test]
    fn rejects_excessive_leverage_and_stop_past_liquidation() {
        let cfg = RiskConfig {
            max_leverage: 5.0,
            maintenance_margin_rate: 0.005,
            min_liq_buffer_pct: 20.0,
            ..Default::default()
        };
        // 5x long at 100 -> liq = 100 * (1 - 0.2 + 0.005) = 80.5.
        // Putting SL at 82 leaves only 1.5/19.5 = 7.7% buffer (< 20%) -> rejected!
        let input = RiskCheckInput {
            symbol: "SOL".into(),
            side: PositionSide::Long,
            entry_price: 100.0,
            stop_loss: Some(82.0),
            take_profit: Some(140.0),
            leverage: 5.0,
            requested_qty: Some(1.0),
            reduce_only: false,
        };
        let dec = evaluate_order(&input, &sample_state(), &cfg);
        assert!(!dec.approved);
        assert!((dec.liquidation_price - 80.5).abs() < 1e-6);
        assert!(dec.reasons.iter().any(|r| r.contains("强平价")));
    }

    #[test]
    fn rejects_low_risk_reward_ratio() {
        let cfg = RiskConfig {
            min_risk_reward: 2.0,
            ..Default::default()
        };
        let input = RiskCheckInput {
            symbol: "BTC".into(),
            side: PositionSide::Short,
            entry_price: 60_000.0,
            stop_loss: Some(61_000.0),
            take_profit: Some(59_000.0), // 1.0R < 2.0R
            leverage: 2.0,
            requested_qty: Some(0.05),
            reduce_only: false,
        };
        let dec = evaluate_order(&input, &sample_state(), &cfg);
        assert!(!dec.approved);
        assert!(dec.reasons.iter().any(|r| r.contains("盈亏比过低")));
    }
}
