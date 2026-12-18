use std::collections::HashMap;
use virtual_diary::exchange::{is_scannable_altcoin, ExchangeKind};

// Exchanges report fractions. 0.0005 is 0.05 percentage points.
const MIN_MOVE: f64 = 0.0005;
const SMALL_NEGATIVE: f64 = -0.0005;
const MAX_GAP_MS: i64 = 90_000;
const ALERT_MS: i64 = 300_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Long,
    Short,
}

impl Direction {
    pub fn label(self) -> &'static str {
        match self {
            Self::Long => "做多观察",
            Self::Short => "做空观察",
        }
    }

    fn detect(before: f64, after: f64) -> Option<Self> {
        if !before.is_finite()
            || !after.is_finite()
            || (after - before).abs() + f64::EPSILON < MIN_MOVE
        {
            return None;
        }
        if before >= SMALL_NEGATIVE && after < 0.0 && after < before {
            Some(Self::Long)
        } else if before < 0.0 && after > 0.0 {
            Some(Self::Short)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone)]
pub struct Alert {
    pub symbol: String,
    pub direction: Direction,
    pub before: f64,
    pub after: f64,
    pub time: i64,
}

impl Alert {
    pub fn caption(&self) -> String {
        format!(
            "{} {} {:+.4}% → {:+.4}%",
            self.direction.label(),
            self.symbol,
            self.before * 100.0,
            self.after * 100.0
        )
    }
}

#[derive(Default)]
pub struct FundingMoves {
    pub source: Option<ExchangeKind>,
    previous: HashMap<String, f64>,
    sampled: i64,
    active: Vec<Alert>,
    notified: HashMap<(ExchangeKind, String, Direction), i64>,
}

impl FundingMoves {
    pub fn reset(&mut self) {
        self.previous.clear();
        self.active.clear();
        self.source = None;
    }

    pub fn status(&self, now: i64) -> &'static str {
        if self.previous.is_empty() {
            "暂无有效费率"
        } else if now - self.sampled > MAX_GAP_MS {
            "数据已过期"
        } else if self.visible(now).next().is_none() {
            "监测中"
        } else {
            "近 5 分钟"
        }
    }

    pub fn visible(&self, now: i64) -> impl Iterator<Item = &Alert> {
        self.active.iter().filter(move |a| {
            (0..=MAX_GAP_MS).contains(&(now - self.sampled)) && now - a.time < ALERT_MS
        })
    }

    pub fn update(
        &mut self,
        source: ExchangeKind,
        mut rates: HashMap<String, f64>,
        now: i64,
    ) -> Vec<Alert> {
        if self.source != Some(source) || !(1..=MAX_GAP_MS).contains(&(now - self.sampled)) {
            self.reset();
        }
        rates.retain(|symbol, rate| rate.is_finite() && is_scannable_altcoin(symbol));
        self.notified
            .retain(|_, time| (0..ALERT_MS).contains(&(now - *time)));
        self.active.retain(|a| {
            now - a.time < ALERT_MS
                && rates.get(&a.symbol).is_some_and(|&r| match a.direction {
                    Direction::Long => r < 0.0 && r < a.before,
                    Direction::Short => r > 0.0,
                })
        });
        let mut fresh = Vec::new();
        for (symbol, &after) in &rates {
            let Some(&before) = self.previous.get(symbol) else {
                continue;
            };
            let Some(direction) = Direction::detect(before, after) else {
                continue;
            };
            let alert = Alert {
                symbol: symbol.clone(),
                direction,
                before,
                after,
                time: now,
            };
            self.active.retain(|a| a.symbol != *symbol);
            let key = (source, symbol.clone(), direction);
            if let std::collections::hash_map::Entry::Vacant(slot) = self.notified.entry(key) {
                slot.insert(now);
                fresh.push(alert.clone());
            }
            self.active.push(alert);
        }
        // Rank by depth of the resulting funding rate, including negative extremes.
        let rank = |a: &Alert, b: &Alert| {
            b.after
                .abs()
                .total_cmp(&a.after.abs())
                .then_with(|| a.symbol.cmp(&b.symbol))
        };
        self.active.sort_by(rank);
        fresh.sort_by(rank);
        self.previous = rates;
        self.sampled = now;
        self.source = Some(source);
        fresh
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Direction::*;
    use ExchangeKind::{Gate, Okx};
    fn rates(r: f64) -> HashMap<String, f64> {
        HashMap::from([("CLO".into(), r)])
    }
    #[test]
    fn directional_boundaries() {
        assert_eq!(Direction::detect(0.0001, -0.0004), Some(Long));
        assert_eq!(Direction::detect(-0.0005, -0.02), Some(Long));
        assert_eq!(Direction::detect(-0.001, -0.02), None);
        assert_eq!(Direction::detect(-0.002, 0.0001), Some(Short));
        assert_eq!(Direction::detect(-0.02, -0.001), None);
        assert_eq!(Direction::detect(-0.001, 0.0), None);
        assert_eq!(Direction::detect(0.0001, -0.0001), None);
        assert_eq!(Direction::detect(0.01, 0.001), None);
        assert_eq!(Direction::detect(f64::NAN, -0.001), None);
    }
    #[test]
    fn no_cross_market_or_missing_baselines() {
        let mut w = FundingMoves::default();
        assert!(w.update(Gate, rates(0.001), 0).is_empty());
        assert!(w.update(Okx, rates(-0.001), 30000).is_empty());
        w.update(Okx, HashMap::new(), 60000);
        assert!(w.update(Okx, rates(0.001), 90000).is_empty());
        assert!(w.update(Okx, rates(-0.01), 200000).is_empty());
    }
    #[test]
    fn strongest_first_and_independent_cooldown() {
        let mut w = FundingMoves::default();
        let batch =
            |a, b| HashMap::from([("CLO".into(), a), ("AEON".into(), b), ("BTC".into(), b)]);
        w.update(Gate, batch(0.001, 0.001), 0);
        let alerts = w.update(Gate, batch(-0.001, -0.02), 30000);
        assert_eq!(alerts.len(), 2);
        assert_eq!(alerts[0].symbol, "AEON");
        assert_eq!(w.update(Gate, rates(0.001), 60000)[0].direction, Short);
        assert!(w.update(Gate, rates(-0.001), 90000).is_empty());
        assert_eq!(w.visible(90000).next().unwrap().direction, Long);
        assert_eq!(w.visible(190000).count(), 0);
        w.update(Gate, rates(0.001), 340000);
        assert_eq!(w.update(Gate, rates(-0.005), 370000).len(), 1);
    }
}
