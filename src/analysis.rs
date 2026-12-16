use crate::{chart, market::Candle, patterns, wyckoff};
use serde_json::{json, Value};
use std::{sync::mpsc, time::Duration};
use wyckoff::Bias;

#[derive(Clone, Copy, Default, Eq, PartialEq, Hash)]
pub enum Method {
    #[default]
    Patterns,
    Synthesis,
    Overview,
    Trend,
    Levels,
    Momentum,
    Volatility,
}

impl Method {
    pub const ALL: [Self; 7] = [
        Self::Synthesis,
        Self::Patterns,
        Self::Overview,
        Self::Trend,
        Self::Levels,
        Self::Momentum,
        Self::Volatility,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Patterns => "形态识别",
            Self::Synthesis => "趋势总览",
            Self::Overview => "综合分析",
            Self::Trend => "EMA 趋势",
            Self::Levels => "支撑与压力",
            Self::Momentum => "RSI 动量",
            Self::Volatility => "ATR 波动",
        }
    }
}

#[derive(Clone, Copy, Default, Eq, PartialEq, Debug)]
pub enum Provider {
    #[default]
    Gemini,
    DeepSeek,
    OpenAI,
}

impl Provider {
    pub const ALL: [Self; 3] = [Self::Gemini, Self::DeepSeek, Self::OpenAI];

    pub fn label(self) -> &'static str {
        match self {
            Self::Gemini => "Gemini",
            Self::DeepSeek => "DeepSeek",
            Self::OpenAI => "GPT (OpenAI)",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Gemini => "Gemini",
            Self::DeepSeek => "DeepSeek",
            Self::OpenAI => "GPT",
        }
    }

    pub fn models(self) -> &'static [&'static str] {
        match self {
            Self::Gemini => &[
                "gemini-flash-latest",
                GEMINI_LITE,
                "gemini-pro-latest",
                "gemini-2.5-flash",
                "gemini-2.5-pro",
            ],
            Self::DeepSeek => &["deepseek-chat", "deepseek-reasoner"],
            Self::OpenAI => &["gpt-4.1-mini", "gpt-5-mini", "gpt-4.1", "gpt-4o-mini"],
        }
    }

    pub fn default_model(self) -> &'static str {
        self.models()[0]
    }

    pub fn env_key(self) -> Option<(&'static str, String)> {
        let names: &[&str] = match self {
            Self::Gemini => &["GEMINI_API_KEY", "GOOGLE_API_KEY"],
            Self::DeepSeek => &["DEEPSEEK_API_KEY"],
            Self::OpenAI => &["OPENAI_API_KEY"],
        };
        names.iter().find_map(|&name| {
            std::env::var(name)
                .ok()
                .filter(|key| !key.trim().is_empty())
                .map(|key| (name, key))
        })
    }

    pub fn key_url(self) -> &'static str {
        match self {
            Self::Gemini => "https://aistudio.google.com/apikey",
            Self::DeepSeek => "https://platform.deepseek.com/api_keys",
            Self::OpenAI => "https://platform.openai.com/api-keys",
        }
    }

    pub fn key_hint(self) -> &'static str {
        match self {
            Self::Gemini => "Gemini API 密钥（自动保存本机）",
            Self::DeepSeek => "DeepSeek API 密钥（自动保存本机）",
            Self::OpenAI => "OpenAI GPT API 密钥（自动保存本机）",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Gemini => "gemini",
            Self::DeepSeek => "deepseek",
            Self::OpenAI => "openai",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        match id {
            "gemini" => Some(Self::Gemini),
            "deepseek" => Some(Self::DeepSeek),
            "openai" => Some(Self::OpenAI),
            _ => None,
        }
    }
}

pub struct Panel {
    pub open: bool,
    pub method: Method,
    pub provider: Provider,
    pub model: String,
    pub gemini_key: String,
    pub deepseek_key: String,
    pub openai_key: String,
    /// When enabled, runs a second adversarial Critic pass to challenge Long/Short confirmation bias.
    pub critic_enabled: bool,
    pub pending: Option<mpsc::Receiver<Result<String, String>>>,
    pub result: Option<Result<String, String>>,
    pub request_label: String,
}

impl Default for Panel {
    fn default() -> Self {
        let provider = if Provider::Gemini.env_key().is_some() {
            Provider::Gemini
        } else if Provider::DeepSeek.env_key().is_some() {
            Provider::DeepSeek
        } else if Provider::OpenAI.env_key().is_some() {
            Provider::OpenAI
        } else {
            Provider::Gemini
        };
        Self {
            open: false,
            method: Method::default(),
            model: provider.default_model().into(),
            provider,
            gemini_key: String::new(),
            deepseek_key: String::new(),
            openai_key: String::new(),
            critic_enabled: true,
            pending: None,
            result: None,
            request_label: String::new(),
        }
    }
}

impl Panel {
    pub fn set_provider(&mut self, provider: Provider) {
        if self.provider != provider {
            self.provider = provider;
            self.model = provider.default_model().into();
        }
    }

    pub fn key_for_mut(&mut self, provider: Provider) -> &mut String {
        match provider {
            Provider::Gemini => &mut self.gemini_key,
            Provider::DeepSeek => &mut self.deepseek_key,
            Provider::OpenAI => &mut self.openai_key,
        }
    }

    pub fn key_for(&self, provider: Provider) -> &str {
        match provider {
            Provider::Gemini => &self.gemini_key,
            Provider::DeepSeek => &self.deepseek_key,
            Provider::OpenAI => &self.openai_key,
        }
    }

    pub fn active_key_mut(&mut self) -> &mut String {
        self.key_for_mut(self.provider)
    }

    pub fn active_key(&self) -> &str {
        self.key_for(self.provider)
    }

    /// Builds a prioritized failover pool starting with `(primary_provider, primary_model)`,
    /// followed by any other providers that have a configured env or saved local API key.
    pub fn failover_candidates(
        &self,
        primary_provider: Provider,
        primary_model: &str,
    ) -> Vec<AiCandidate> {
        let mut out = Vec::new();
        let resolve = |p: Provider| -> Option<String> {
            p.env_key()
                .map(|(_, v)| v.trim().to_owned())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    let s = self.key_for(p).trim();
                    (!s.is_empty()).then(|| s.to_owned())
                })
        };
        if let Some(k) = resolve(primary_provider) {
            let mdl = if is_safe_model_id(primary_model) {
                primary_model.to_owned()
            } else {
                primary_provider.default_model().to_owned()
            };
            out.push(AiCandidate {
                provider: primary_provider,
                model: mdl,
                key: k,
            });
        }
        for p in Provider::ALL {
            if p == primary_provider {
                continue;
            }
            if let Some(k) = resolve(p) {
                out.push(AiCandidate {
                    provider: p,
                    model: p.default_model().to_owned(),
                    key: k,
                });
            }
        }
        out
    }

    pub fn scrub_key(&mut self) {
        for key in [&mut self.gemini_key, &mut self.deepseek_key, &mut self.openai_key] {
            unsafe {
                for byte in key.as_bytes_mut() {
                    std::ptr::write_volatile(byte, 0);
                }
            }
            key.clear();
        }
    }

    /// Dedicated local secrets file isolated from `positions.json`, `strategy_ledger.json`,
    /// exported Markdown reports, and Strategy Archives.
    pub fn keys_path() -> std::path::PathBuf {
        crate::model::path()
            .parent()
            .map_or_else(std::env::temp_dir, std::path::Path::to_path_buf)
            .join("ai_keys.json")
    }

    pub fn load_saved_keys(&mut self) -> Option<(Provider, String)> {
        self.load_keys_from(&Self::keys_path())
    }

    pub fn load_keys_from(&mut self, path: &std::path::Path) -> Option<(Provider, String)> {
        let raw = std::fs::read_to_string(path).ok()?;
        let val: Value = serde_json::from_str(raw.trim_start_matches('\u{feff}')).ok()?;
        if !val.is_object() {
            return None;
        }
        for (field, target) in [
            ("gemini", &mut self.gemini_key),
            ("deepseek", &mut self.deepseek_key),
            ("openai", &mut self.openai_key),
        ] {
            if let Some(s) = val[field].as_str().map(str::trim) {
                if !s.is_empty() {
                    *target = s.to_owned();
                }
            }
        }
        let saved_provider = val["last_provider"]
            .as_str()
            .and_then(Provider::from_id);
        if let Some(p) = saved_provider {
            self.provider = p;
            if let Some(m) = val["last_model"]
                .as_str()
                .map(str::trim)
                .filter(|m| !m.is_empty() && is_safe_model_id(m))
            {
                self.model = m.to_owned();
            } else {
                self.model = p.default_model().into();
            }
            return Some((p, self.model.clone()));
        }
        // If no explicit last_provider yet, prefer the first provider that has a saved key.
        let inferred = Provider::ALL
            .into_iter()
            .find(|&p| !self.key_for(p).trim().is_empty());
        if let Some(p) = inferred {
            self.provider = p;
            self.model = p.default_model().into();
            return Some((p, self.model.clone()));
        }
        None
    }

    pub fn save_keys(&self, last_provider: Provider, last_model: &str) {
        #[cfg(not(test))]
        let _ = self.save_keys_to(&Self::keys_path(), last_provider, last_model);
        #[cfg(test)]
        let _ = (last_provider, last_model);
    }

    pub fn save_keys_to(
        &self,
        path: &std::path::Path,
        last_provider: Provider,
        last_model: &str,
    ) -> Result<(), String> {
        use std::io::Write;
        let dir = path.parent().ok_or("无效的密钥保存目录")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let payload = json!({
            "version": 1,
            "gemini": self.gemini_key.trim(),
            "deepseek": self.deepseek_key.trim(),
            "openai": self.openai_key.trim(),
            "last_provider": last_provider.id(),
            "last_model": last_model.trim(),
        });
        let mut file = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file
                .as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o600));
        }
        serde_json::to_writer_pretty(&mut file, &payload).map_err(|e| e.to_string())?;
        file.flush().map_err(|e| e.to_string())?;
        file.persist(path).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn clear_key(&mut self, provider: Provider, last_provider: Provider, last_model: &str) {
        let key = self.key_for_mut(provider);
        unsafe {
            for byte in key.as_bytes_mut() {
                std::ptr::write_volatile(byte, 0);
            }
        }
        key.clear();
        self.save_keys(last_provider, last_model);
    }
}

#[inline]
pub fn true_range(prev_close: f64, bar: &Candle) -> f64 {
    bar.high.max(prev_close) - bar.low.min(prev_close)
}

pub fn report(
    method: Method,
    candles: &[Candle],
    averages: [Option<f64>; 4],
    levels: (Option<f64>, Option<f64>),
) -> Vec<String> {
    if method == Method::Patterns {
        return patterns::report(candles);
    }
    if method == Method::Synthesis {
        return synthesis(candles, averages, levels).map_or_else(
            || vec!["趋势总览至少需要 15 根已收盘 K 线。".into()],
            |mut summary| {
                summary.facts.push(
                    summary
                        .signals
                        .iter()
                        .map(|(name, signal)| {
                            format!("{name} {}", signal.map_or("数据不足", Bias::label))
                        })
                        .collect::<Vec<_>>()
                        .join(" · "),
                );
                summary.facts
            },
        );
    }
    let Some(last) = candles.last() else {
        return vec!["历史数据不足".into()];
    };
    let mut lines = Vec::new();
    let price = |v: Option<f64>| v.map(chart::price).unwrap_or_else(|| "—".into());
    if matches!(method, Method::Overview | Method::Trend) {
        let [fast, middle, slow, long] = averages;
        let structure = match (fast, middle, slow, long) {
            (Some(a), Some(b), Some(c), Some(d)) if a > b && b > c && c > d => "多头排列",
            (Some(a), Some(b), Some(c), Some(d)) if a < b && b < c && c < d => "空头排列",
            _ if averages.iter().any(Option::is_none) => "部分均线历史不足",
            _ => "均线交错",
        };
        lines.push(format!(
            "{structure}。EMA 144 / 166 / 200 / 360：{} / {} / {} / {}。",
            price(fast),
            price(middle),
            price(slow),
            price(long)
        ));
    }
    if matches!(method, Method::Overview | Method::Levels) {
        lines.push(format!(
            "摆动支撑 {}，压力 {}。基于近期高低点。",
            price(levels.0),
            price(levels.1)
        ));
    }
    if matches!(method, Method::Overview | Method::Momentum) {
        lines.push(match rsi(candles) {
            Some(value) => format!(
                "RSI(14) {value:.1}，{}。",
                if value >= 70.0 {
                    "进入超买区"
                } else if value <= 30.0 {
                    "进入超卖区"
                } else {
                    "处于中性区"
                }
            ),
            None => "RSI(14) 需要至少 15 根已结束 K 线。".into(),
        });
    }
    if matches!(method, Method::Overview | Method::Volatility) {
        lines.push(match atr(candles) {
            Some(value) => format!(
                "ATR(14) {}，约为收盘价的 {:.2}%。",
                chart::price(value),
                value / last.close * 100.0
            ),
            None => "ATR(14) 需要至少 15 根已结束 K 线。".into(),
        });
    }
    lines
}

#[derive(Clone)]
pub struct Synthesis {
    pub facts: Vec<String>,
    pub signals: [(&'static str, Option<Bias>); 7],
    pub heat: Option<VolumeHeat>,
}

#[derive(Clone)]
pub struct VolumeHeat {
    pub bands: Vec<VolumeBand>,
    pub exact_side: bool,
    pub total: f64,
    pub last_close: f64,
}

#[derive(Clone)]
pub struct VolumeBand {
    pub low: f64,
    pub high: f64,
    pub buy: f64,
    pub sell: f64,
    pub flat: f64,
}

impl VolumeBand {
    pub fn volume(&self) -> f64 {
        self.buy + self.sell + self.flat
    }
}

/// Single-pass Wilder RSI(14) series so divergence checks are O(1) lookups instead of O(N) recomputations.
fn rsi_series(candles: &[Candle]) -> Vec<Option<f64>> {
    let mut out = vec![None; candles.len()];
    if candles.len() < 15 {
        return out;
    }
    let (mut gain, mut loss) = (0.0, 0.0);
    for i in 1..=14 {
        let change = candles[i].close - candles[i - 1].close;
        gain += change.max(0.0) / 14.0;
        loss += (-change).max(0.0) / 14.0;
    }
    let score = |g: f64, l: f64| {
        if g == 0.0 && l == 0.0 {
            50.0
        } else {
            100.0 * g / (g + l)
        }
    };
    out[14] = Some(score(gain, loss));
    for i in 15..candles.len() {
        let change = candles[i].close - candles[i - 1].close;
        gain = (13.0 * gain + change.max(0.0)) / 14.0;
        loss = (13.0 * loss + (-change).max(0.0)) / 14.0;
        out[i] = Some(score(gain, loss));
    }
    out
}

pub fn synthesis(
    bars: &[Candle],
    ema: [Option<f64>; 4],
    levels: (Option<f64>, Option<f64>),
) -> Option<Synthesis> {
    use Bias::{Down, Neutral, Up};
    let last = bars.last()?;
    let rsi_all = rsi_series(bars);
    let rsi_value = *rsi_all.last()?.as_ref()?;
    let recent_offset = bars.len().saturating_sub(60);
    let recent = &bars[recent_offset..];
    let recent_pivots = |is_high: bool| {
        recent
            .windows(5)
            .enumerate()
            .filter_map(move |(i, window)| {
                let c = &window[2];
                let ok = if is_high {
                    [0, 1, 3, 4].into_iter().all(|k| c.high > window[k].high)
                } else {
                    [0, 1, 3, 4].into_iter().all(|k| c.low < window[k].low)
                };
                ok.then_some((recent_offset + i + 2, if is_high { c.high } else { c.low }))
            })
            .rev()
            .take(2)
            .collect::<Vec<_>>()
    };
    let highs = recent_pivots(true);
    let lows = recent_pivots(false);
    let structure = match (highs.as_slice(), lows.as_slice()) {
        ([(_, high), (_, former_high)], [(_, low), (_, former_low)]) => {
            Some(if high > former_high && low > former_low {
                Up
            } else if high < former_high && low < former_low {
                Down
            } else {
                Neutral
            })
        }
        _ => None,
    };
    let diverges = |points: &[(usize, f64)], is_high: bool| -> Option<bool> {
        let [(new_idx, new_price), (old_idx, old_price)] = points else {
            return None;
        };
        let change = rsi_all[*new_idx]? - rsi_all[*old_idx]?;
        Some(if is_high {
            new_price > old_price && change <= -2.0
        } else {
            new_price < old_price && change >= 2.0
        })
    };
    let bear_div = diverges(&highs, true);
    let bull_div = diverges(&lows, false);
    let divergence = match (bear_div, bull_div) {
        (Some(true), Some(true)) => Some(Neutral),
        (Some(true), _) => Some(Down),
        (_, Some(true)) => Some(Up),
        (Some(_), Some(_)) => Some(Neutral),
        _ => None,
    };
    let wy = wyckoff::read(bars);
    let wy_bias = wy.volume_ratio.map(|_| wy.bias);
    let ema_bias = match ema {
        [Some(a), Some(b), Some(c), Some(d)] => {
            Some(if a > b && b > c && c > d && last.close > a {
                Up
            } else if a < b && b < c && c < d && last.close < a {
                Down
            } else {
                Neutral
            })
        }
        _ => None,
    };
    let momentum = if rsi_value >= 55.0 {
        Up
    } else if rsi_value <= 45.0 {
        Down
    } else {
        Neutral
    };
    let prior = &bars[bars.len().saturating_sub(21)..bars.len() - 1];
    let average = prior
        .iter()
        .map(|bar| bar.volume)
        .sum::<Option<f64>>()
        .map(|sum| sum / prior.len() as f64)
        .filter(|avg| *avg > 0.0);
    let relative = last.volume.zip(average).map(|(vol, avg)| vol / avg);
    let volume_bias = relative.map(|ratio| {
        if ratio < 1.25 {
            Neutral
        } else if last.close > last.open && last.close > bars[bars.len() - 2].close {
            Up
        } else if last.close < last.open && last.close < bars[bars.len() - 2].close {
            Down
        } else {
            Neutral
        }
    });
    let heat = volume_bands(&bars[bars.len().saturating_sub(40)..]);
    let peak = heat.as_ref().and_then(|heat| {
        heat.bands
            .iter()
            .max_by(|a, b| a.volume().total_cmp(&b.volume()))
    });
    let heat_bias = peak.map(|band| {
        if last.close > band.high {
            Up
        } else if last.close < band.low {
            Down
        } else {
            Neutral
        }
    });
    let signals = [
        ("K 线结构", structure),
        ("量价配合", volume_bias),
        ("威科夫", wy_bias),
        ("EMA", ema_bias),
        ("RSI", Some(momentum)),
        ("RSI 背离", divergence),
        ("成交密集区", heat_bias),
    ];
    let up = signals.iter().filter(|(_, s)| *s == Some(Up)).count();
    let down = signals.iter().filter(|(_, s)| *s == Some(Down)).count();
    let direction = |bias, agrees, opposed| {
        agrees >= 3
            && agrees > opposed + 1
            && [wy_bias, divergence]
                .into_iter()
                .all(|signal| signal != Some(if bias == Up { Down } else { Up }))
    };
    let conclusion = if direction(Up, up, down) {
        Up
    } else if direction(Down, down, up) {
        Down
    } else {
        Neutral
    };
    let price = |value: Option<f64>| value.map_or_else(|| "—".into(), chart::price);
    let divergence_text = match (bear_div, bull_div, divergence) {
        (Some(true), Some(true), _) => "顶、底背离同时出现，方向待确认",
        (_, _, Some(Up)) => "底背离候选，价格创新低时 RSI 抬升",
        (_, _, Some(Down)) => "顶背离候选，价格创新高时 RSI 回落",
        (_, _, Some(Neutral)) => "近端已确认摆动点无明显 RSI 背离",
        _ => "已确认摆动点不足，暂无法比较背离",
    };
    let mut facts = vec![
        format!(
            "趋势总览 · {}    偏多 {up} 项 / 偏空 {down} 项",
            conclusion.label()
        ),
        format!("威科夫 · {}，{}", wy.phase, wy.evidence),
        format!(
            "结构与成交量 · {} · 收盘量比 {}",
            match structure {
                Some(Up) => "高低点抬升",
                Some(Down) => "高低点下移",
                Some(Neutral) => "高低点方向分化",
                _ => "摆动点不足",
            },
            relative.map_or_else(|| "—".into(), |v| format!("{v:.2}×"))
        ),
        format!(
            "前高 {} · 前低 {} · 支撑 {} · 压力 {}",
            price(highs.first().map(|point| point.1)),
            price(lows.first().map(|point| point.1)),
            price(levels.0),
            price(levels.1)
        ),
        format!("RSI(14) {rsi_value:.1} · {divergence_text}"),
    ];
    if let (Some(peak), Some(heat)) = (peak, &heat) {
        facts.push(format!(
            "成交密集区 {}–{}，约占 {:.0}% 成交量",
            chart::price(peak.low),
            chart::price(peak.high),
            100.0 * peak.volume() / heat.total
        ));
        let (buy, sell, flat) = heat
            .bands
            .iter()
            .fold((0.0, 0.0, 0.0), |(b, s, f), band| {
                (b + band.buy, s + band.sell, f + band.flat)
            });
        facts.push(format!(
            "{} · {} {:.1}% / {} {:.1}% / 平盘 {:.1}%",
            if heat.exact_side {
                "主动成交量"
            } else {
                "按 K 线涨跌归类"
            },
            if heat.exact_side {
                "主动买入"
            } else {
                "上涨 K 线"
            },
            100.0 * buy / heat.total,
            if heat.exact_side {
                "主动卖出"
            } else {
                "下跌 K 线"
            },
            100.0 * sell / heat.total,
            100.0 * flat / heat.total,
        ));
    }
    Some(Synthesis {
        facts,
        signals,
        heat,
    })
}

fn volume_bands(bars: &[Candle]) -> Option<VolumeHeat> {
    const BINS: usize = 8;
    let total = bars
        .iter()
        .map(|bar| bar.volume)
        .sum::<Option<f64>>()
        .filter(|v| v.is_finite() && *v > 0.0)?;
    let (min, max) = bars
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), bar| {
            (lo.min(bar.low), hi.max(bar.high))
        });
    let width = (max - min) / BINS as f64;
    if width <= 0.0 {
        return None;
    }
    let exact_side = bars
        .iter()
        .all(|bar| bar.volume == Some(0.0) || bar.taker_buy_volume.is_some());
    let mut volume = [[0.0; 3]; BINS];
    for bar in bars {
        let index = (((bar.close - min) / width).max(0.0) as usize).min(BINS - 1);
        let vol = bar.volume.unwrap_or_default();
        if exact_side {
            let buy = bar.taker_buy_volume.unwrap_or_default();
            volume[index][0] += buy;
            volume[index][1] += (vol - buy).max(0.0);
        } else if bar.close > bar.open {
            volume[index][0] += vol;
        } else if bar.close < bar.open {
            volume[index][1] += vol;
        } else {
            volume[index][2] += vol;
        }
    }
    let bands = volume
        .into_iter()
        .enumerate()
        .rev()
        .map(|(i, [buy, sell, flat])| VolumeBand {
            low: min + i as f64 * width,
            high: min + (i + 1) as f64 * width,
            buy,
            sell,
            flat,
        })
        .collect();
    Some(VolumeHeat {
        bands,
        exact_side,
        total,
        last_close: bars.last().map_or(0.0, |b| b.close),
    })
}

fn rsi(candles: &[Candle]) -> Option<f64> {
    rsi_series(candles).last().copied().flatten()
}

fn atr(candles: &[Candle]) -> Option<f64> {
    let mut ranges = candles
        .windows(2)
        .map(|pair| true_range(pair[0].close, &pair[1]));
    let mut value = 0.0;
    for _ in 0..14 {
        value += ranges.next()? / 14.0;
    }
    for range in ranges {
        value = (13.0 * value + range) / 14.0;
    }
    Some(value)
}

const OPENAI_URL: &str = "https://api.openai.com/v1/responses";
const OPENAI_CHAT_URL: &str = "https://api.openai.com/v1/chat/completions";
const OPENAI_MODELS_URL: &str = "https://api.openai.com/v1/models";
const DEEPSEEK_URL: &str = "https://api.deepseek.com/chat/completions";
const DEEPSEEK_MODELS_URL: &str = "https://api.deepseek.com/models";
const GEMINI_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta/models";
const SYSTEM_INSTRUCTIONS: &str = "你负责解读公开加密货币现货与衍生品微结构行情。用简体中文纯文本，简短说明现有数据支持的观察（结合量价结构、盘口深度、大户多空比、爆仓尖峰、快讯消息面及本地模拟盘实战复盘数据）、相反情景和需要进一步确认的条件。若 local_facts 包含模拟实战复盘（多空胜率偏差、连亏警示、止损触发频率、最近平仓样本或当前模拟持仓），必须吸收这些实战教训来校准方向偏向、入场确认门槛与防守位缓冲，避免重复踩坑。不要编造数据、新闻或实时价格，不给确定性预测。OHLC 只有已结束的K线，每行为UTC毫秒时间戳、开、高、低、收。仅使用提供的资料。";
const CRITIC_SYSTEM_INSTRUCTIONS: &str = "你是「虚拟日记」的独立反方风控审校官（Red-Team Critic），职责是专门对抗确认偏差（Confirmation Bias）。你会收到同一批客观行情事实（含盘口失衡、大户多空比、爆仓流、币圈快讯与本地模拟盘历史盈亏复盘）以及主方 AI 的研判结论。\n\n请严格使用简体中文纯文本，简短、锋利、不顺从主方，固定按三部分输出：\n1. 反方核心风险点（强制列出3条最可能导致假突破/扫损/卖飞或方向反转的具体依据；若模拟盘复盘显示该方向近期胜率偏低或频繁止损，必须点名警示）\n2. 证伪红线（明确指出哪个价位或条件一旦触发，主方逻辑即刻失效）\n3. 风控评级（低风险 / 中风险 / 高风险建议观望或减仓 + 一句话冷静纪律提醒）\n禁止编造未提供的价格或新闻，总字数控制在 280 字以内。";
const AI_EVOLVE_SYSTEM: &str = "你是「虚拟日记」的自主现货策略进化大脑（AI 自养体）。你的算力供养完全来自这套现货策略在真实行情验证账本中赚到的盈利：策略胜率高、数学期望为正且跑赢买入持有，你就能获得持续算力供养并繁盛进化；若长期亏损或瞎调参数导致回撤，你的供养金会耗尽并被硬性断供休眠。\n\n你的任务：基于提供的历史回测诊断、本地模拟盘实战复盘数据（真实开平仓胜率、多空方向归因、连亏与止损触发统计、近期平仓样本）、策略对比买入持有超额收益(Alpha)、MAE/MFE、离场后1h/4h涨跌幅(识别卖飞/止损过紧/躲过大跌)、雷达命中率、三大支柱条件胜率、永久经验教训与历代进化记忆，进行深刻自我反思，并提出一组更优且抗过拟合的现货参数提案，同时强制以反方风控视角列出2条潜在失效风险。你的提案会被立即送入「后35%样本外盲测法庭」检验，只有跑赢基准才会被采纳。\n\n硬性参数护栏（不得越界）：\n- sl_buffer_mult: 0.75 ~ 1.55（防守止损缓冲倍率，越大越防插针扫损）\n- t1_mult: 0.80 ~ 1.30（T1分批止盈距离倍率）\n- pillar_weights: 长度3数组 [价格结构, 威科夫量价, 流动性扫损]，每项 0.70 ~ 1.35\n- min_rr: 1.50 ~ 2.20（雷达最低盈亏比门槛，绝不低于1.50）\n- confidence_tier: 仅可为 \"high\" | \"standard\" | \"low\"\n\n严格只返回合法 JSON 对象，不要 markdown 代码块，字段如下：\n{\"diagnosis\":\"中文诊断核心丢分或优势原因(<=120字)\",\"self_critique\":\"结合供养金、模拟盘实战复盘与历史成败的自我反思(<=120字)\",\"critic_risks\":[\"反方风控挑刺1(<=50字)\",\"反方风控挑刺2(<=50字)\"],\"proposal\":{\"sl_buffer_mult\":1.0,\"t1_mult\":1.0,\"pillar_weights\":[1.0,1.0,1.0],\"min_rr\":1.5,\"confidence_tier\":\"standard\"},\"expected_improvement\":\"预期如何改善样本外胜率、期望与Alpha(<=100字)\",\"next_rule_hint\":\"给现货交易者的一句可沉淀永久纪律(<=80字)\"}";

#[derive(Clone, Debug)]
pub struct AiCandidate {
    pub provider: Provider,
    pub model: String,
    pub key: String,
}

#[derive(Clone, Debug)]
pub struct AiUsage {
    pub prompt_tokens: u64,
    pub output_tokens: u64,
    pub est_api_cost_usd: f64,
}

#[derive(Clone, Debug)]
pub struct AiEvolveReply {
    pub raw_json: String,
    pub usage: AiUsage,
    pub model: String,
    pub failover_from: Option<String>,
}

pub fn estimate_ai_cost_usd(
    provider: Provider,
    model: &str,
    prompt_tokens: u64,
    output_tokens: u64,
) -> f64 {
    // Public API pricing estimate ($ per 1M tokens)
    let (in_rate, out_rate) = match provider {
        Provider::Gemini => {
            if model.contains("pro") {
                (1.25_f64, 10.0_f64)
            } else if model.contains("2.5-flash") {
                (0.15_f64, 0.60_f64)
            } else {
                (0.10_f64, 0.40_f64)
            }
        }
        Provider::DeepSeek => {
            if model.contains("reasoner") {
                (0.55_f64, 2.19_f64)
            } else {
                (0.27_f64, 1.10_f64)
            }
        }
        Provider::OpenAI => {
            if model == "gpt-4.1" {
                (2.00_f64, 8.00_f64)
            } else if model.contains("4.1-mini") {
                (0.40_f64, 1.60_f64)
            } else if model.contains("5-mini") {
                (0.25_f64, 2.00_f64)
            } else {
                (0.15_f64, 0.60_f64)
            }
        }
    };
    (prompt_tokens as f64 * in_rate + output_tokens as f64 * out_rate) / 1_000_000.0
}

fn is_safe_model_id(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 80
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn gemini_version_key(id: &str) -> (u32, u32) {
    let Some(rest) = id.strip_prefix("gemini-") else {
        return (0, 0);
    };
    let ver_part = rest.split('-').next().unwrap_or("");
    let mut nums = ver_part.split('.');
    let major = nums.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    let minor = nums.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
    (major, minor)
}

/// Parses Google's `/v1beta/models` response and ranks live text `generateContent` Gemini models
/// newest-first so 404 model retirements self-heal automatically.
fn parse_live_gemini_models(value: &Value, prefer_pro: bool) -> Vec<String> {
    const EXCLUDED: [&str; 12] = [
        "embedding",
        "imagen",
        "veo",
        "tts",
        "audio",
        "image",
        "robotics",
        "computer-use",
        "aqa",
        "gemma",
        "learnlm",
        "vision",
    ];
    let mut list: Vec<String> = value["models"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| {
            m["supportedGenerationMethods"]
                .as_array()
                .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some("generateContent")))
        })
        .filter_map(|m| m["name"].as_str())
        .filter_map(|name| name.strip_prefix("models/"))
        .filter(|id| {
            id.starts_with("gemini-")
                && is_safe_model_id(id)
                && !EXCLUDED.iter().any(|bad| id.contains(bad))
        })
        .map(ToOwned::to_owned)
        .collect();
    list.sort_by(|a, b| {
        let score = |id: &str| {
            let is_latest_alias = id == "gemini-flash-latest" || id == "gemini-pro-latest";
            let is_pro = id.contains("pro");
            let is_flash = id.contains("flash");
            let is_lite = id.contains("lite");
            let is_preview = id.contains("preview") || id.contains("exp");
            let role_match = if prefer_pro { is_pro } else { is_flash };
            let (maj, min) = gemini_version_key(id);
            (
                u8::from(role_match),
                u8::from(is_latest_alias),
                u8::from(!is_preview),
                maj,
                min,
                u8::from(!is_lite),
            )
        };
        score(b).cmp(&score(a)).then_with(|| a.cmp(b))
    });
    list.dedup();
    list
}

pub fn normalize_proxy_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let url = if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        format!("http://{trimmed}")
    };
    if url.to_ascii_lowercase().starts_with("socks") {
        return None;
    }
    ureq::Proxy::new(&url).ok().map(|_| url)
}

/// Returns the currently active proxy URL that AI requests will use (manual override > env > OS proxy).
pub fn detected_proxy_url(manual_proxy: &str) -> Option<String> {
    normalize_proxy_url(manual_proxy).or_else(crate::market::system_proxy_url)
}

fn extract_api_error_detail(response: ureq::Response) -> Option<String> {
    let text = response.into_string().ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let msg = serde_json::from_str::<Value>(trimmed)
        .ok()
        .and_then(|v| {
            v["error"]["message"]
                .as_str()
                .or_else(|| v["message"].as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        })
        .unwrap_or_else(|| trimmed.to_owned());
    let clean: String = msg
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(180)
        .collect();
    let clean = clean.trim();
    (!clean.is_empty()).then(|| clean.to_owned())
}

fn request_rejection(detail: &str) -> Option<&'static str> {
    let msg = detail.to_ascii_lowercase();
    if ["location is not supported", "not available in your country", "unsupported_country_region_territory"]
        .iter().any(|part| msg.contains(part))
    {
        Some("当前网络所在地区不支持此服务，请核对服务可用范围。无法据此判定密钥失效。")
    } else if ["api_key_invalid", "api key not valid", "invalid api key", "api key expired",
               "incorrect api key", "invalid_api_key", "api key has expired"]
        .iter().any(|part| msg.contains(part))
    {
        Some("API 密钥无效或已过期，请检查密钥。")
    } else {
        None
    }
}

fn gemini_bad_request(response: ureq::Response) -> GeminiErr {
    let detail = extract_api_error_detail(response).unwrap_or_default();
    match request_rejection(&detail) {
        Some(reason) => GeminiErr::BadRequest(format!("Gemini {reason}"), true),
        None => GeminiErr::BadRequest(format!("Gemini 拒绝了请求参数。{detail}"), false),
    }
}

fn format_transport_error(provider: &str, proxy_url: Option<&str>, err: &ureq::Transport) -> String {
    let proxy_note = match proxy_url {
        Some(p) => format!("当前代理：{p}"),
        None => match crate::market::socks_only_proxy_detected() {
            Some(socks) => format!("系统仅启用 SOCKS 代理({socks})，请开启 HTTP 代理或在面板手动填入 HTTP 端口"),
            None => "当前未检测到系统 HTTP 代理/直连".into(),
        },
    };
    let kind_hint = match err.kind() {
        ureq::ErrorKind::Dns => "域名解析失败",
        ureq::ErrorKind::ConnectionFailed => "无法建立网络连接",
        ureq::ErrorKind::ProxyConnect => "代理握手失败",
        ureq::ErrorKind::Io => {
            let msg = err.to_string().to_ascii_lowercase();
            if msg.contains("timed out")
                || msg.contains("timeout")
                || msg.contains("10060")
                || msg.contains("没有正确答复")
            {
                "网络请求超时，未收到完整响应，无法判断密钥状态"
            } else {
                "网络传输中断"
            }
        }
        _ => "网络连接异常",
    };
    format!("暂时无法连接 {provider}（{kind_hint} · {proxy_note}）：{err}")
}

/// Zero-token, zero-survival-burn connectivity & API key verification for Gemini / GPT / DeepSeek.
pub fn test_connection(
    provider: Provider,
    model: &str,
    key: &str,
    manual_proxy: &str,
) -> Result<String, String> {
    let key = key.trim();
    if key.is_empty() || key.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err("请先输入有效的 API 密钥后再测试连接。".into());
    }
    let host = match provider {
        Provider::Gemini => "generativelanguage.googleapis.com",
        Provider::DeepSeek => "api.deepseek.com",
        Provider::OpenAI => "api.openai.com",
    };
    let (agent, proxy_url) = build_ai_agent(host, manual_proxy);
    let proxy_desc = proxy_url
        .as_deref()
        .map_or_else(|| "直连".to_owned(), |p| format!("代理 {p}"));
    let started = std::time::Instant::now();
    let result = match provider {
        Provider::Gemini => agent
            .get(&format!("{GEMINI_BASE_URL}?pageSize=30"))
            .set("x-goog-api-key", key)
            .call(),
        Provider::DeepSeek => agent
            .get(DEEPSEEK_MODELS_URL)
            .set("Authorization", &format!("Bearer {key}"))
            .call(),
        Provider::OpenAI => agent
            .get(OPENAI_MODELS_URL)
            .set("Authorization", &format!("Bearer {key}"))
            .call(),
    };
    let ms = started.elapsed().as_millis();
    match result {
        Ok(resp) => {
            if provider == Provider::Gemini {
                let extra = resp
                    .into_json::<Value>()
                    .ok()
                    .map(|val| parse_live_gemini_models(&val, model.contains("pro")))
                    .filter(|list| !list.is_empty())
                    .map(|list| {
                        if list.iter().any(|m| m == model) {
                            format!(" · 模型 {model} 可用")
                        } else {
                            format!(" · 推荐自动切换至 {}", list[0])
                        }
                    })
                    .unwrap_or_default();
                Ok(format!(
                    "✓ Gemini 模型列表可用（未测试生成 · {proxy_desc} · 延迟 {ms}ms{extra}）"
                ))
            } else {
                Ok(format!(
                    "✓ {} 模型列表可用（未测试生成 · {proxy_desc} · 延迟 {ms}ms）",
                    provider.short_label()
                ))
            }
        }
        Err(ureq::Error::Status(400, resp)) => {
            let detail = extract_api_error_detail(resp).unwrap_or_default();
            let reason = request_rejection(&detail).unwrap_or("HTTP 400，请核对服务配置和请求参数。");
            Err(format!("{} {reason}（{proxy_desc}）", provider.short_label()))
        }
        Err(ureq::Error::Status(401, resp)) => {
            let detail = extract_api_error_detail(resp).unwrap_or_default();
            Err(if detail.is_empty() {
                format!("{} API 密钥无效或被拒绝（{proxy_desc}）。", provider.short_label())
            } else {
                format!("{} API 密钥无效或被拒绝（{proxy_desc}）：{detail}", provider.short_label())
            })
        }
        Err(ureq::Error::Status(403, resp)) => {
            let detail = extract_api_error_detail(resp).unwrap_or_default();
            Err(if detail.is_empty() {
                format!("{} 拒绝访问（{proxy_desc}），请切换非受限地区代理节点或检查密钥权限。", provider.short_label())
            } else {
                format!("{} 拒绝访问（{proxy_desc}）：{detail}", provider.short_label())
            })
        }
        Err(ureq::Error::Status(code, resp)) => {
            let detail = extract_api_error_detail(resp).unwrap_or_default();
            Err(if detail.is_empty() {
                format!("{} 接口返回 HTTP {code}（{proxy_desc}）。", provider.short_label())
            } else {
                format!("{} 接口返回 HTTP {code}（{proxy_desc}）：{detail}", provider.short_label())
            })
        }
        Err(ureq::Error::Transport(t)) => {
            Err(format_transport_error(provider.short_label(), proxy_url.as_deref(), &t))
        }
    }
}

fn fetch_live_gemini_models(agent: &ureq::Agent, key: &str, prefer_pro: bool) -> Vec<String> {
    let url = format!("{GEMINI_BASE_URL}?pageSize=100");
    let Ok(resp) = agent.get(&url).set("x-goog-api-key", key).call() else {
        return Vec::new();
    };
    let Ok(val) = resp.into_json::<Value>() else {
        return Vec::new();
    };
    parse_live_gemini_models(&val, prefer_pro)
}

pub fn evolve_strategy(
    provider: Provider,
    model: &str,
    key: &str,
    dossier_json: &str,
    manual_proxy: &str,
) -> Result<AiEvolveReply, String> {
    let key = key.trim();
    if key.is_empty() || key.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err("API 密钥格式无效。".into());
    }
    let model = if provider.models().contains(&model) || is_safe_model_id(model) {
        model
    } else {
        provider.default_model()
    };
    match provider {
        Provider::Gemini => evolve_gemini(model, key, dossier_json, manual_proxy),
        Provider::DeepSeek => evolve_deepseek(model, key, dossier_json, manual_proxy),
        Provider::OpenAI => evolve_openai(model, key, dossier_json, manual_proxy),
    }
}

const GEMINI_LITE: &str = "gemini-flash-lite-latest";

/// Runs strategy evolution with automatic multi-provider failover (e.g. Gemini -> GPT -> DeepSeek).
pub fn evolve_strategy_with_failover(
    candidates: &[AiCandidate],
    dossier_json: &str,
    manual_proxy: &str,
) -> Result<AiEvolveReply, String> {
    if candidates.is_empty() {
        return Err("请先配置至少一个 AI 供应商 API 密钥。".into());
    }
    let mut errors: Vec<String> = Vec::new();
    let primary_label = format!(
        "{}/{}",
        candidates[0].provider.short_label(),
        candidates[0].model
    );
    for (idx, cand) in candidates.iter().enumerate() {
        match evolve_strategy(
            cand.provider,
            &cand.model,
            &cand.key,
            dossier_json,
            manual_proxy,
        ) {
            Ok(mut reply) => {
                if idx > 0 {
                    reply.failover_from = Some(primary_label);
                }
                return Ok(reply);
            }
            Err(err) => {
                errors.push(format!("[{}] {err}", cand.provider.short_label()));
            }
        }
    }
    Err(errors.join(" | "))
}

enum GeminiErr {
    Temporary(String),
    NotFound,
    BadRequest(String, bool),
    Other(String),
}

fn gemini_transport(proxy: Option<&str>, t: ureq::Transport) -> GeminiErr {
    let msg = format_transport_error("Gemini", proxy, &t);
    let raw = t.to_string().to_ascii_lowercase();
    if t.kind() == ureq::ErrorKind::Io
        && ["timed out", "timeout", "10060", "没有正确答复"].iter().any(|p| raw.contains(p))
    {
        GeminiErr::Temporary(msg)
    } else {
        GeminiErr::Other(msg)
    }
}

// Only retry before the response body starts. Never send a dossier to another provider.
fn gemini_request<T>(
    model: &str,
    call: impl Fn(&str) -> Result<T, GeminiErr>,
    discover: impl FnOnce() -> Vec<String>,
) -> Result<(T, String), String> {
    let choices = match call(model) {
        Ok(v) => return Ok((v, model.to_owned())),
        Err(GeminiErr::Temporary(_)) if model != GEMINI_LITE => vec![GEMINI_LITE.to_owned()],
        Err(GeminiErr::NotFound) => discover().into_iter().filter(|m| m != model).take(2).collect(),
        Err(GeminiErr::Temporary(msg) | GeminiErr::Other(msg) | GeminiErr::BadRequest(msg, _)) => return Err(msg),
    };
    for name in choices {
        match call(&name) {
            Ok(v) => return Ok((v, name)),
            Err(GeminiErr::NotFound) => continue,
            Err(GeminiErr::Temporary(msg) | GeminiErr::Other(msg) | GeminiErr::BadRequest(msg, _)) =>
                return Err(format!("Gemini 备用模型 {name} 请求失败。{msg}")),
        }
    }
    Err("Gemini 当前模型或备用模型不可用，请检查模型访问权限。".into())
}

fn parse_gemini_sse<R: std::io::BufRead>(reader: R) -> Result<(String, Option<(u64, u64)>), String> {
    let mut combined = String::new();
    let mut usage: Option<(u64, u64)> = None;
    for line in reader.lines() {
        let line = line.map_err(|e| format!("读取 Gemini 流式响应中断：{e}"))?;
        let trimmed = line.trim();
        let Some(payload) = trimmed.strip_prefix("data:") else {
            continue;
        };
        let payload = payload.trim();
        if payload.is_empty() || payload == "[DONE]" {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(payload) else {
            continue;
        };
        if let Some(parts) = value["candidates"]
            .as_array()
            .and_then(|c| c.first())
            .and_then(|c| c.get("content"))
            .and_then(|c| c.get("parts"))
            .and_then(Value::as_array)
        {
            for part in parts {
                if part.get("thought").and_then(Value::as_bool) == Some(true) {
                    continue;
                }
                if let Some(text) = part.get("text").and_then(Value::as_str) {
                    combined.push_str(text);
                }
            }
        }
        let um = &value["usageMetadata"];
        if let (Some(pt), Some(ot)) = (
            um["promptTokenCount"].as_u64(),
            um["candidatesTokenCount"].as_u64(),
        ) {
            usage = Some((pt, ot));
        } else if let Some(pt) = um["promptTokenCount"].as_u64() {
            let prev_ot = usage.map(|(_, o)| o).unwrap_or(0);
            usage = Some((pt, prev_ot));
        }
    }
    let out = combined.trim().to_owned();
    if out.is_empty() {
        return Err(
            "Gemini 未返回有效内容（可能被安全过滤或思考额度耗尽）。".into(),
        );
    }
    Ok((out, usage))
}

fn evolve_gemini_once(
    agent: &ureq::Agent,
    proxy_url: Option<&str>,
    model: &str,
    key: &str,
    dossier_json: &str,
    with_tuning: bool,
) -> Result<AiEvolveReply, GeminiErr> {
    // Use SSE streaming (`:streamGenerateContent?alt=sse`) so Google returns the HTTP status line
    // within ~1s and streams incremental chunks instead of leaving proxies idle during thinking
    // (which causes Windows WSAETIMEDOUT / os error 10060 on non-streaming `:generateContent`).
    let url = format!("{GEMINI_BASE_URL}/{model}:streamGenerateContent?alt=sse");
    let mut gen_cfg = json!({
        "maxOutputTokens": 4096,
        "responseMimeType": "application/json"
    });
    if with_tuning {
        gen_cfg["temperature"] = json!(0.25);
        gen_cfg["thinkingConfig"] = json!({"thinkingBudget": 1024});
    }
    let result = agent
        .post(&url)
        .set("x-goog-api-key", key)
        .send_json(json!({
            "systemInstruction": {
                "parts": [{"text": AI_EVOLVE_SYSTEM}]
            },
            "contents": [{
                "role": "user",
                "parts": [{"text": dossier_json}]
            }],
            "generationConfig": gen_cfg
        }));
    match result {
        Ok(response) => {
            let reader = std::io::BufReader::new(response.into_reader());
            let (text, usage) = parse_gemini_sse(reader).map_err(GeminiErr::Other)?;
            let prompt_tokens = usage
                .map(|(p, _)| p)
                .filter(|&p| p > 0)
                .unwrap_or_else(|| (dossier_json.len() as u64 / 3).max(200));
            let output_tokens = usage
                .map(|(_, o)| o)
                .filter(|&o| o > 0)
                .unwrap_or_else(|| (text.len() as u64 / 3).max(120));
            let est_api_cost_usd =
                estimate_ai_cost_usd(Provider::Gemini, model, prompt_tokens, output_tokens);
            Ok(AiEvolveReply {
                raw_json: text,
                usage: AiUsage {
                    prompt_tokens,
                    output_tokens,
                    est_api_cost_usd,
                },
                model: format!("Gemini/{model}"),
                failover_from: None,
            })
        }
        Err(ureq::Error::Status(code @ (502..=504), _)) => Err(GeminiErr::Temporary(
            format!("Gemini 服务暂时不可用（HTTP {code}），请稍后再试。"),
        )),
        Err(ureq::Error::Status(400, response)) => Err(gemini_bad_request(response)),
        Err(ureq::Error::Status(401, resp)) => {
            let detail = extract_api_error_detail(resp).unwrap_or_default();
            Err(GeminiErr::Other(if detail.is_empty() {
                "Gemini API 密钥无效或已失效。".into()
            } else {
                format!("Gemini API 密钥无效：{detail}")
            }))
        }
        Err(ureq::Error::Status(403, resp)) => {
            let detail = extract_api_error_detail(resp).unwrap_or_default();
            Err(GeminiErr::Other(if detail.is_empty() {
                "Gemini 拒绝访问，请检查密钥权限或切换美/日/新等地区代理节点。".into()
            } else {
                format!("Gemini 拒绝访问（请检查密钥或代理地区）：{detail}")
            }))
        }
        Err(ureq::Error::Status(404, _)) => Err(GeminiErr::NotFound),
        Err(ureq::Error::Status(429, resp)) => {
            let detail = extract_api_error_detail(resp).unwrap_or_default();
            Err(GeminiErr::Other(if detail.is_empty() {
                "Gemini API 额度已满或请求过于频繁，请稍后重试。".into()
            } else {
                format!("Gemini 额度已满或限频：{detail}")
            }))
        }
        Err(ureq::Error::Status(code, resp)) => {
            let detail = extract_api_error_detail(resp).unwrap_or_default();
            Err(GeminiErr::Other(if detail.is_empty() {
                format!("Gemini 接口返回 HTTP {code}，暂时无法完成请求。")
            } else {
                format!("Gemini 接口返回 HTTP {code}：{detail}")
            }))
        }
        Err(ureq::Error::Transport(t)) => {
            Err(gemini_transport(proxy_url, t))
        }
    }
}

fn evolve_gemini(
    model: &str,
    key: &str,
    dossier_json: &str,
    manual_proxy: &str,
) -> Result<AiEvolveReply, String> {
    let (agent, proxy_url) = build_ai_agent("generativelanguage.googleapis.com", manual_proxy);
    let try_model = |m: &str| match evolve_gemini_once(&agent, proxy_url.as_deref(), m, key, dossier_json, true) {
        Err(GeminiErr::BadRequest(_, false)) => {
            evolve_gemini_once(&agent, proxy_url.as_deref(), m, key, dossier_json, false)
        }
        other => other,
    };
    gemini_request(model, try_model, || {
        fetch_live_gemini_models(&agent, key, model.contains("pro"))
    })
    .map(|(reply, _)| reply)
}

fn evolve_deepseek(
    model: &str,
    key: &str,
    dossier_json: &str,
    manual_proxy: &str,
) -> Result<AiEvolveReply, String> {
    let (agent, proxy_url) = build_ai_agent("api.deepseek.com", manual_proxy);
    let mut body = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": AI_EVOLVE_SYSTEM},
            {"role": "user", "content": dossier_json}
        ],
        "max_tokens": if model.contains("reasoner") { 4096 } else { 2048 },
        "response_format": {"type": "json_object"}
    });
    if !model.contains("reasoner") {
        body["temperature"] = json!(0.25);
    }
    let result = agent
        .post(DEEPSEEK_URL)
        .set("Authorization", &format!("Bearer {key}"))
        .send_json(body);
    match result {
        Ok(response) => {
            let value = response
                .into_json::<Value>()
                .map_err(|_| "DeepSeek 返回内容解析失败。".to_owned())?;
            let text = chat_completion_text(&value)
                .ok_or_else(|| "DeepSeek 未返回结构化策略提案。".to_owned())?;
            let um = &value["usage"];
            let prompt_tokens = um["prompt_tokens"]
                .as_u64()
                .unwrap_or_else(|| (dossier_json.len() as u64 / 3).max(200));
            let output_tokens = um["completion_tokens"]
                .as_u64()
                .unwrap_or_else(|| (text.len() as u64 / 3).max(120));
            let est_api_cost_usd =
                estimate_ai_cost_usd(Provider::DeepSeek, model, prompt_tokens, output_tokens);
            Ok(AiEvolveReply {
                raw_json: text,
                usage: AiUsage {
                    prompt_tokens,
                    output_tokens,
                    est_api_cost_usd,
                },
                model: format!("DeepSeek/{model}"),
                failover_from: None,
            })
        }
        Err(ureq::Error::Status(401, _)) => Err("DeepSeek API 密钥无效或已失效。".into()),
        Err(ureq::Error::Status(402, _)) => Err("DeepSeek 账户余额不足，请检查充值。".into()),
        Err(ureq::Error::Status(429, _)) => Err("DeepSeek 请求过于频繁或并发受限，请稍后重试。".into()),
        Err(ureq::Error::Status(code, resp)) => {
            let detail = extract_api_error_detail(resp).unwrap_or_default();
            Err(if detail.is_empty() {
                format!("DeepSeek 接口返回 HTTP {code}，暂时无法完成策略进化请求。")
            } else {
                format!("DeepSeek 接口返回 HTTP {code}：{detail}")
            })
        }
        Err(ureq::Error::Transport(t)) => {
            Err(format_transport_error("DeepSeek", proxy_url.as_deref(), &t))
        }
    }
}

fn evolve_openai_chat_fallback(
    agent: &ureq::Agent,
    proxy_url: Option<&str>,
    model: &str,
    key: &str,
    dossier_json: &str,
) -> Result<AiEvolveReply, String> {
    let is_reasoning =
        model.starts_with("gpt-5") || model.starts_with("o3") || model.starts_with("o4");
    let user_msg = format!("请严格仅输出合法 JSON 对象：\n{dossier_json}");
    let mut body = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": AI_EVOLVE_SYSTEM},
            {"role": "user", "content": user_msg}
        ],
        "response_format": {"type": "json_object"}
    });
    if is_reasoning {
        body["max_completion_tokens"] = json!(2400);
    } else {
        body["max_tokens"] = json!(2048);
        body["temperature"] = json!(0.25);
    }
    let result = agent
        .post(OPENAI_CHAT_URL)
        .set("Authorization", &format!("Bearer {key}"))
        .send_json(body);
    match result {
        Ok(response) => {
            let value = response
                .into_json::<Value>()
                .map_err(|_| "GPT 返回内容解析失败。".to_owned())?;
            let text = chat_completion_text(&value)
                .ok_or_else(|| "GPT 未返回结构化策略提案。".to_owned())?;
            let um = &value["usage"];
            let prompt_tokens = um["prompt_tokens"]
                .as_u64()
                .unwrap_or_else(|| (dossier_json.len() as u64 / 3).max(200));
            let output_tokens = um["completion_tokens"]
                .as_u64()
                .unwrap_or_else(|| (text.len() as u64 / 3).max(120));
            let est_api_cost_usd =
                estimate_ai_cost_usd(Provider::OpenAI, model, prompt_tokens, output_tokens);
            Ok(AiEvolveReply {
                raw_json: text,
                usage: AiUsage {
                    prompt_tokens,
                    output_tokens,
                    est_api_cost_usd,
                },
                model: format!("GPT/{model}"),
                failover_from: None,
            })
        }
        Err(ureq::Error::Status(401, resp)) => {
            let d = extract_api_error_detail(resp).unwrap_or_default();
            Err(if d.is_empty() {
                "OpenAI GPT API 密钥无效或已失效。".into()
            } else {
                format!("OpenAI GPT API 密钥无效：{d}")
            })
        }
        Err(ureq::Error::Status(403, resp)) => {
            let d = extract_api_error_detail(resp).unwrap_or_default();
            Err(if d.is_empty() {
                "OpenAI 拒绝访问，请检查项目权限或地区代理。".into()
            } else {
                format!("OpenAI 拒绝访问（请检查代理地区或权限）：{d}")
            })
        }
        Err(ureq::Error::Status(429, resp)) => {
            let d = extract_api_error_detail(resp).unwrap_or_default();
            if d.to_ascii_lowercase().contains("insufficient_quota")
                || d.to_ascii_lowercase().contains("quota")
            {
                Err(format!("OpenAI API 额度不足，请检查账单：{d}"))
            } else if !d.is_empty() {
                Err(format!("OpenAI 请求过于频繁：{d}"))
            } else {
                Err("OpenAI 请求过于频繁，请稍后重试。".into())
            }
        }
        Err(ureq::Error::Status(code, resp)) => {
            let d = extract_api_error_detail(resp).unwrap_or_default();
            Err(if d.is_empty() {
                format!("OpenAI GPT 接口返回 HTTP {code}，暂时无法完成策略进化请求。")
            } else {
                format!("OpenAI GPT 接口返回 HTTP {code}：{d}")
            })
        }
        Err(ureq::Error::Transport(t)) => {
            Err(format_transport_error("OpenAI", proxy_url, &t))
        }
    }
}

fn evolve_openai(
    model: &str,
    key: &str,
    dossier_json: &str,
    manual_proxy: &str,
) -> Result<AiEvolveReply, String> {
    let (agent, proxy_url) = build_ai_agent("api.openai.com", manual_proxy);
    let is_reasoning =
        model.starts_with("gpt-5") || model.starts_with("o3") || model.starts_with("o4");
    // OpenAI Responses API requires the word "json" inside input when text.format is json_object.
    let user_input = format!("请严格仅输出合法 JSON 对象：\n{dossier_json}");
    let mut body = json!({
        "model": model,
        "store": false,
        "max_output_tokens": 2400,
        "instructions": AI_EVOLVE_SYSTEM,
        "input": user_input,
        "text": {"format": {"type": "json_object"}}
    });
    if is_reasoning {
        body["reasoning"] = json!({"effort": "low"});
    } else {
        body["temperature"] = json!(0.25);
    }
    let result = agent
        .post(OPENAI_URL)
        .set("Authorization", &format!("Bearer {key}"))
        .send_json(body);
    match result {
        Ok(response) => {
            let value = response
                .into_json::<Value>()
                .map_err(|_| "GPT 返回内容解析失败。".to_owned())?;
            if let Some(text) = response_text(&value) {
                let um = &value["usage"];
                let prompt_tokens = um["input_tokens"]
                    .as_u64()
                    .unwrap_or_else(|| (dossier_json.len() as u64 / 3).max(200));
                let output_tokens = um["output_tokens"]
                    .as_u64()
                    .unwrap_or_else(|| (text.len() as u64 / 3).max(120));
                let est_api_cost_usd =
                    estimate_ai_cost_usd(Provider::OpenAI, model, prompt_tokens, output_tokens);
                Ok(AiEvolveReply {
                    raw_json: text,
                    usage: AiUsage {
                        prompt_tokens,
                        output_tokens,
                        est_api_cost_usd,
                    },
                    model: format!("GPT/{model}"),
                    failover_from: None,
                })
            } else {
                // Reasoning model or response shape returned no output_text -> fall back to Chat Completions.
                evolve_openai_chat_fallback(&agent, proxy_url.as_deref(), model, key, dossier_json)
            }
        }
        Err(ureq::Error::Status(400 | 404, _)) => {
            // Parameter / endpoint mismatch on /v1/responses -> seamlessly fall back to /v1/chat/completions!
            evolve_openai_chat_fallback(&agent, proxy_url.as_deref(), model, key, dossier_json)
        }
        Err(ureq::Error::Status(401, resp)) => {
            let d = extract_api_error_detail(resp).unwrap_or_default();
            Err(if d.is_empty() {
                "OpenAI GPT API 密钥无效或已失效。".into()
            } else {
                format!("OpenAI GPT API 密钥无效：{d}")
            })
        }
        Err(ureq::Error::Status(403, resp)) => {
            let d = extract_api_error_detail(resp).unwrap_or_default();
            Err(if d.is_empty() {
                "OpenAI 拒绝访问，请检查项目权限或地区代理。".into()
            } else {
                format!("OpenAI 拒绝访问（请检查代理地区或权限）：{d}")
            })
        }
        Err(ureq::Error::Status(429, response)) => {
            let d = extract_api_error_detail(response).unwrap_or_default();
            if d.to_ascii_lowercase().contains("insufficient_quota")
                || d.to_ascii_lowercase().contains("quota")
            {
                Err(format!("OpenAI API 额度不足，请检查账单：{d}"))
            } else if !d.is_empty() {
                Err(format!("OpenAI 请求过于频繁：{d}"))
            } else {
                Err("OpenAI 请求过于频繁，请稍后重试。".into())
            }
        }
        Err(ureq::Error::Status(code, resp)) => {
            let d = extract_api_error_detail(resp).unwrap_or_default();
            Err(if d.is_empty() {
                format!("OpenAI GPT 接口返回 HTTP {code}，暂时无法完成策略进化请求。")
            } else {
                format!("OpenAI GPT 接口返回 HTTP {code}：{d}")
            })
        }
        Err(ureq::Error::Transport(t)) => {
            Err(format_transport_error("OpenAI", proxy_url.as_deref(), &t))
        }
    }
}

/// Builds a fresh HTTPS agent per AI call (never frozen in OnceLock!) so turning on/switching
/// VPN/Clash/Surge proxies takes effect immediately, with 90s read timeout for thinking models.
fn build_ai_agent(host: &str, manual_proxy: &str) -> (ureq::Agent, Option<String>) {
    let builder = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(120))
        .timeout(Duration::from_secs(150))
        .redirects(0)
        .https_only(true);
    #[cfg(windows)]
    let (proxy, proxy_url) = {
        let mut proxy_url = detected_proxy_url(manual_proxy);
        let mut proxy = proxy_url.as_deref().and_then(|u| ureq::Proxy::new(u).ok());
        if proxy.is_none() {
            if let Some((p, url)) = windows_proxy_for(host) {
                proxy = Some(p);
                proxy_url = Some(url);
            }
        }
        (proxy, proxy_url)
    };
    #[cfg(not(windows))]
    let (proxy, proxy_url) = {
        let _ = host;
        let proxy_url = detected_proxy_url(manual_proxy);
        let proxy = proxy_url.as_deref().and_then(|u| ureq::Proxy::new(u).ok());
        (proxy, proxy_url)
    };
    let agent = match proxy {
        Some(proxy) => builder.proxy(proxy).build(),
        None => builder.build(),
    };
    (agent, proxy_url)
}

#[cfg(windows)]
fn windows_proxy_for(host: &str) -> Option<(ureq::Proxy, String)> {
    use windows_sys::Win32::{
        Foundation::GlobalFree,
        Networking::WinHttp::{
            WinHttpGetIEProxyConfigForCurrentUser, WINHTTP_CURRENT_USER_IE_PROXY_CONFIG,
        },
    };

    fn read_wide(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        unsafe {
            let length = (0..).take_while(|&offset| *ptr.add(offset) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(ptr, length))
        }
    }

    let mut config: WINHTTP_CURRENT_USER_IE_PROXY_CONFIG = unsafe { std::mem::zeroed() };
    let success = unsafe { WinHttpGetIEProxyConfigForCurrentUser(&mut config) } != 0;
    let server = read_wide(config.lpszProxy);
    let bypass = read_wide(config.lpszProxyBypass);
    for ptr in [
        config.lpszProxy,
        config.lpszProxyBypass,
        config.lpszAutoConfigUrl,
    ] {
        if !ptr.is_null() {
            unsafe { GlobalFree(ptr.cast()) };
        }
    }
    let bypasses_host = bypass
        .split(|c: char| c == ';' || c.is_whitespace())
        .any(|entry| {
            let entry = entry.trim().trim_matches('"').to_ascii_lowercase();
            let hostname = entry.strip_prefix("https://").unwrap_or(&entry);
            let hostname = hostname.strip_suffix(":443").unwrap_or(hostname);
            hostname == host
                || hostname == "*"
                || hostname
                    .strip_prefix('*')
                    .is_some_and(|suffix| !suffix.is_empty() && host.ends_with(suffix))
        });
    if !success || bypasses_host {
        return None;
    }
    let server = server.trim().trim_matches('"');
    let address = server
        .split(';')
        .map(str::trim)
        .find_map(|entry| {
            entry
                .split_once('=')
                .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("https"))
                .map(|(_, value)| value.trim())
        })
        .or_else(|| {
            server.split(';').map(str::trim).find_map(|entry| {
                entry
                    .split_once('=')
                    .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("http"))
                    .map(|(_, value)| value.trim())
            })
        })
        .or_else(|| (!server.contains('=')).then_some(server.trim()))?;
    let address = address.trim().trim_matches('"');
    if address.is_empty() {
        return None;
    }
    let url = if address.contains("://") {
        address.to_owned()
    } else {
        format!("http://{address}")
    };
    if url.to_ascii_lowercase().starts_with("socks") {
        return None;
    }
    ureq::Proxy::new(&url).ok().map(|p| (p, url))
}

fn call_text_prompt(
    provider: Provider,
    model: &str,
    key: &str,
    system_prompt: &str,
    input: &str,
    manual_proxy: &str,
) -> Result<String, String> {
    let key = key.trim();
    if key.is_empty() || key.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err("API 密钥格式无效。".into());
    }
    let model = if provider.models().contains(&model) || is_safe_model_id(model) {
        model
    } else {
        provider.default_model()
    };
    match provider {
        Provider::Gemini => analyze_gemini_with_sys(model, key, system_prompt, input, manual_proxy),
        Provider::DeepSeek => analyze_deepseek_with_sys(model, key, system_prompt, input, manual_proxy),
        Provider::OpenAI => analyze_openai_with_sys(model, key, system_prompt, input, manual_proxy),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn analyze_with_debate_and_failover(
    candidates: &[AiCandidate],
    label: &str,
    method: Method,
    facts: &[String],
    candles: &[Candle],
    manual_proxy: &str,
    enable_critic: bool,
) -> Result<String, String> {
    if candidates.is_empty() {
        return Err("请先配置至少一个 AI 供应商 API 密钥。".into());
    }
    let recent: Vec<_> = candles[candles.len().saturating_sub(48)..]
        .iter()
        .map(|bar| json!([bar.stamp, bar.open, bar.high, bar.low, bar.close]))
        .collect();
    let input = json!({
        "snapshot": label,
        "method": method.label(),
        "local_facts": facts,
        "ohlc_ms": recent
    })
    .to_string();

    let mut errors = Vec::new();
    let mut primary_hit: Option<(usize, String)> = None;
    for (idx, cand) in candidates.iter().enumerate() {
        match call_text_prompt(
            cand.provider,
            &cand.model,
            &cand.key,
            SYSTEM_INSTRUCTIONS,
            &input,
            manual_proxy,
        ) {
            Ok(text) => {
                primary_hit = Some((idx, text));
                break;
            }
            Err(err) => errors.push(format!("[{}] {err}", cand.provider.short_label())),
        }
    }
    let Some((winner_idx, primary_text)) = primary_hit else {
        return Err(errors.join(" | "));
    };
    let winner = &candidates[winner_idx];
    let mut header = String::new();
    if winner_idx > 0 {
        header.push_str(&format!(
            "⚡ 已自动从 {}/{} 故障转移至 {}/{}\n\n",
            candidates[0].provider.short_label(),
            candidates[0].model,
            winner.provider.short_label(),
            winner.model
        ));
    }

    if !enable_critic {
        return Ok(format!("{header}{primary_text}"));
    }

    // Prefer a distinct configured provider for true cross-model adversarial critique; fall back to winner.
    let mut critic_order: Vec<&AiCandidate> = candidates
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != winner_idx)
        .map(|(_, c)| c)
        .collect();
    critic_order.push(winner);

    let critic_input = json!({
        "snapshot": label,
        "method": method.label(),
        "local_facts": facts,
        "primary_thesis": primary_text,
    })
    .to_string();

    let mut critic_block = None;
    for cand in critic_order {
        if let Ok(review) = call_text_prompt(
            cand.provider,
            &cand.model,
            &cand.key,
            CRITIC_SYSTEM_INSTRUCTIONS,
            &critic_input,
            manual_proxy,
        ) {
            critic_block = Some((
                format!("{}/{}", cand.provider.short_label(), cand.model),
                review,
            ));
            break;
        }
    }

    let mut combined = format!(
        "{header}【📊 主方研判 · {}/{}】\n{primary_text}",
        winner.provider.short_label(),
        winner.model
    );
    if let Some((critic_model, review)) = critic_block {
        combined.push_str(&format!(
            "\n\n────────────────────────\n【🛡 反方 Critic 辩论审校 · {critic_model}】\n{review}"
        ));
    }
    Ok(combined)
}

fn analyze_gemini_once(
    agent: &ureq::Agent,
    proxy_url: Option<&str>,
    model: &str,
    key: &str,
    system_prompt: &str,
    input: &str,
    with_tuning: bool,
) -> Result<String, GeminiErr> {
    let url = format!("{GEMINI_BASE_URL}/{model}:streamGenerateContent?alt=sse");
    let mut gen_cfg = json!({"maxOutputTokens": 2048});
    if with_tuning {
        gen_cfg["temperature"] = json!(0.3);
        gen_cfg["thinkingConfig"] = json!({"thinkingBudget": 512});
    }
    let result = agent
        .post(&url)
        .set("x-goog-api-key", key)
        .send_json(json!({
            "systemInstruction": {
                "parts": [{"text": system_prompt}]
            },
            "contents": [{
                "role": "user",
                "parts": [{"text": input}]
            }],
            "generationConfig": gen_cfg
        }));
    match result {
        Ok(response) => {
            let reader = std::io::BufReader::new(response.into_reader());
            parse_gemini_sse(reader)
                .map(|(text, _)| text)
                .map_err(GeminiErr::Other)
        }
        Err(ureq::Error::Status(code @ (502..=504), _)) => Err(GeminiErr::Temporary(
            format!("Gemini 服务暂时不可用（HTTP {code}），请稍后再试。"),
        )),
        Err(ureq::Error::Status(400, response)) => Err(gemini_bad_request(response)),
        Err(ureq::Error::Status(401, _)) => {
            Err(GeminiErr::Other("Gemini API 密钥无效或已失效。".into()))
        }
        Err(ureq::Error::Status(403, _)) => {
            Err(GeminiErr::Other("Gemini 拒绝访问，请检查密钥权限或地区代理设置。".into()))
        }
        Err(ureq::Error::Status(404, _)) => Err(GeminiErr::NotFound),
        Err(ureq::Error::Status(429, _)) => {
            Err(GeminiErr::Other("Gemini API 额度已满或请求过于频繁，请稍后重试。".into()))
        }
        Err(ureq::Error::Status(code, _)) => {
            Err(GeminiErr::Other(format!("Gemini 接口返回 HTTP {code}，暂时无法完成请求。")))
        }
        Err(ureq::Error::Transport(t)) => {
            Err(gemini_transport(proxy_url, t))
        }
    }
}

fn analyze_gemini_with_sys(
    model: &str,
    key: &str,
    system_prompt: &str,
    input: &str,
    manual_proxy: &str,
) -> Result<String, String> {
    let (agent, proxy_url) = build_ai_agent("generativelanguage.googleapis.com", manual_proxy);
    let try_model = |m: &str| match analyze_gemini_once(
        &agent,
        proxy_url.as_deref(),
        m,
        key,
        system_prompt,
        input,
        true,
    ) {
        Err(GeminiErr::BadRequest(_, false)) => analyze_gemini_once(
            &agent,
            proxy_url.as_deref(),
            m,
            key,
            system_prompt,
            input,
            false,
        ),
        other => other,
    };
    gemini_request(model, try_model, || {
        fetch_live_gemini_models(&agent, key, model.contains("pro"))
    })
    .map(|(text, actual)| {
        if actual == model { text } else { format!("本次使用备用模型 {actual}\n{text}") }
    })
}

fn analyze_deepseek_with_sys(
    model: &str,
    key: &str,
    system_prompt: &str,
    input: &str,
    manual_proxy: &str,
) -> Result<String, String> {
    let (agent, proxy_url) = build_ai_agent("api.deepseek.com", manual_proxy);
    let mut body = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": input}
        ],
        "max_tokens": if model.contains("reasoner") { 2000 } else { 1100 }
    });
    if !model.contains("reasoner") {
        body["temperature"] = json!(0.3);
    }
    let result = agent
        .post(DEEPSEEK_URL)
        .set("Authorization", &format!("Bearer {key}"))
        .send_json(body);
    match result {
        Ok(response) => response
            .into_json::<Value>()
            .ok()
            .and_then(|value| chat_completion_text(&value))
            .ok_or_else(|| "DeepSeek 未返回可显示的解读。".to_owned()),
        Err(ureq::Error::Status(401, _)) => Err("DeepSeek API 密钥无效或已失效。".into()),
        Err(ureq::Error::Status(402, _)) => Err("DeepSeek 账户余额不足，请检查充值。".into()),
        Err(ureq::Error::Status(429, _)) => Err("DeepSeek 请求过于频繁，请稍后重试。".into()),
        Err(ureq::Error::Status(code, _)) => {
            Err(format!("DeepSeek 接口返回 HTTP {code}，暂时无法完成请求。"))
        }
        Err(ureq::Error::Transport(t)) => {
            Err(format_transport_error("DeepSeek", proxy_url.as_deref(), &t))
        }
    }
}

fn analyze_openai_chat_fallback(
    agent: &ureq::Agent,
    proxy_url: Option<&str>,
    model: &str,
    key: &str,
    system_prompt: &str,
    input: &str,
) -> Result<String, String> {
    let is_reasoning =
        model.starts_with("gpt-5") || model.starts_with("o3") || model.starts_with("o4");
    let mut body = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": input}
        ]
    });
    if is_reasoning {
        body["max_completion_tokens"] = json!(1600);
    } else {
        body["max_tokens"] = json!(1400);
        body["temperature"] = json!(0.3);
    }
    let result = agent
        .post(OPENAI_CHAT_URL)
        .set("Authorization", &format!("Bearer {key}"))
        .send_json(body);
    match result {
        Ok(response) => response
            .into_json::<Value>()
            .ok()
            .and_then(|value| chat_completion_text(&value))
            .ok_or_else(|| "GPT 未返回可显示的解读。".to_owned()),
        Err(ureq::Error::Status(401, resp)) => {
            let d = extract_api_error_detail(resp).unwrap_or_default();
            Err(if d.is_empty() {
                "OpenAI API 密钥无效或已失效。".into()
            } else {
                format!("OpenAI API 密钥无效：{d}")
            })
        }
        Err(ureq::Error::Status(403, resp)) => {
            let d = extract_api_error_detail(resp).unwrap_or_default();
            Err(if d.is_empty() {
                "OpenAI 拒绝访问，请检查项目或地区权限。".into()
            } else {
                format!("OpenAI 拒绝访问：{d}")
            })
        }
        Err(ureq::Error::Status(code, resp)) => {
            let d = extract_api_error_detail(resp).unwrap_or_default();
            Err(if d.is_empty() {
                format!("OpenAI 接口返回 HTTP {code}，暂时无法完成请求。")
            } else {
                format!("OpenAI 接口返回 HTTP {code}：{d}")
            })
        }
        Err(ureq::Error::Transport(t)) => {
            Err(format_transport_error("OpenAI", proxy_url, &t))
        }
    }
}

fn analyze_openai_with_sys(
    model: &str,
    key: &str,
    system_prompt: &str,
    input: &str,
    manual_proxy: &str,
) -> Result<String, String> {
    let (agent, proxy_url) = build_ai_agent("api.openai.com", manual_proxy);
    let mut body = json!({
        "model": model,
        "store": false,
        "max_output_tokens": 1600,
        "instructions": system_prompt,
        "input": input
    });
    if model.starts_with("gpt-5") || model.starts_with("o3") || model.starts_with("o4") {
        body["reasoning"] = json!({"effort": "low"});
    }
    let result = agent
        .post(OPENAI_URL)
        .set("Authorization", &format!("Bearer {key}"))
        .send_json(body);
    match result {
        Ok(response) => {
            if let Some(text) = response
                .into_json::<Value>()
                .ok()
                .and_then(|value| response_text(&value))
            {
                Ok(text)
            } else {
                analyze_openai_chat_fallback(
                    &agent,
                    proxy_url.as_deref(),
                    model,
                    key,
                    system_prompt,
                    input,
                )
            }
        }
        Err(ureq::Error::Status(400 | 404, _)) => analyze_openai_chat_fallback(
            &agent,
            proxy_url.as_deref(),
            model,
            key,
            system_prompt,
            input,
        ),
        Err(ureq::Error::Status(401, resp)) => {
            let d = extract_api_error_detail(resp).unwrap_or_default();
            Err(if d.is_empty() {
                "API 密钥无效或已失效。".into()
            } else {
                format!("OpenAI API 密钥无效：{d}")
            })
        }
        Err(ureq::Error::Status(403, resp)) => {
            let d = extract_api_error_detail(resp).unwrap_or_default();
            Err(if d.is_empty() {
                "OpenAI 拒绝访问，请检查项目或地区权限。".into()
            } else {
                format!("OpenAI 拒绝访问：{d}")
            })
        }
        Err(ureq::Error::Status(429, response)) => {
            let d = extract_api_error_detail(response).unwrap_or_default();
            if d.to_ascii_lowercase().contains("insufficient_quota")
                || d.to_ascii_lowercase().contains("quota")
            {
                Err(format!("OpenAI API 额度不足，请检查 API 账单：{d}"))
            } else if !d.is_empty() {
                Err(format!("OpenAI 请求过于频繁：{d}"))
            } else {
                Err("OpenAI 请求过于频繁，请稍后重试。".into())
            }
        }
        Err(ureq::Error::Status(code, resp)) => {
            let d = extract_api_error_detail(resp).unwrap_or_default();
            Err(if d.is_empty() {
                format!("OpenAI 接口返回 HTTP {code}，暂时无法完成请求。")
            } else {
                format!("OpenAI 接口返回 HTTP {code}：{d}")
            })
        }
        Err(ureq::Error::Transport(t)) => {
            Err(format_transport_error("OpenAI", proxy_url.as_deref(), &t))
        }
    }
}

#[cfg(test)]
fn gemini_response_text(value: &Value) -> Option<String> {
    let text = value["candidates"]
        .as_array()?
        .first()?
        .get("content")?
        .get("parts")?
        .as_array()?
        .iter()
        .filter(|part| part.get("thought").and_then(Value::as_bool) != Some(true))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect::<Vec<_>>()
        .join("\n");
    (!text.trim().is_empty()).then_some(text)
}

fn chat_completion_text(value: &Value) -> Option<String> {
    let text = value["choices"]
        .as_array()?
        .first()?
        .get("message")?
        .get("content")?
        .as_str()?
        .trim();
    (!text.is_empty()).then(|| text.to_owned())
}

fn response_text(value: &Value) -> Option<String> {
    let text = value["output"]
        .as_array()?
        .iter()
        .filter(|item| item["type"] == "message")
        .filter_map(|item| item["content"].as_array())
        .flatten()
        .filter(|part| part["type"] == "output_text")
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    (!text.trim().is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gemini_temporary_failure_uses_lite_once() {
        let calls = std::cell::RefCell::new(Vec::new());
        let result = gemini_request("gemini-flash-latest", |name| {
            calls.borrow_mut().push(name.to_owned());
            if name == GEMINI_LITE { Ok(1) } else { Err(GeminiErr::Temporary("503".into())) }
        }, || panic!("unexpected discovery"));
        assert_eq!(result, Ok((1, GEMINI_LITE.into())));
        assert_eq!(*calls.borrow(), ["gemini-flash-latest", GEMINI_LITE]);
    }

    #[test]
    fn no_replay_for_auth_quota_or_partial_output() {
        for model in ["gemini-flash-latest", GEMINI_LITE] {
            let count = std::cell::Cell::new(0);
            let result = gemini_request::<()>(model, |_| {
                count.set(count.get()+1);
                Err(GeminiErr::Other("stop".into()))
            }, || unreachable!());
            assert!(result.is_err());
            assert_eq!(count.get(), 1);
        }
    }

    #[test]
    fn region_denial_and_bad_key_do_not_retry_generation() {
        for (message, expected) in [
            ("User location is not supported for the API use.", "所在地区"),
            ("API key not valid. Please pass a valid API key.", "密钥无效"),
        ] {
            let body = json!({"error": {"message": message}}).to_string();
            let reply = ureq::Response::new(400, "Bad Request", &body).unwrap();
            assert!(matches!(gemini_bad_request(reply),
                GeminiErr::BadRequest(msg, true) if msg.contains(expected)));
        }
    }

    #[test]
    fn invalid_tuning_parameter_can_retry_without_tuning() {
        let reply = ureq::Response::new(400, "Bad Request", "unsupported thinkingBudget").unwrap();
        assert!(matches!(gemini_bad_request(reply), GeminiErr::BadRequest(_, false)));
    }

    #[test]
    fn synthesis_reports_volume_bands_and_preserves_missing_data() {
        let mut bars: Vec<_> = (0..30)
            .map(|i| Candle {
                stamp: i,
                open: 100.0 + i as f64,
                high: 102.0 + i as f64,
                low: 99.0 + i as f64,
                close: 101.0 + i as f64,
                volume: Some(10.0),
                taker_buy_volume: None,
            })
            .collect();
        let summary = synthesis(&bars, [None; 4], (Some(105.0), None)).unwrap();
        assert!(summary
            .facts
            .iter()
            .any(|line| line.contains("支撑 105.00")));
        let heat = summary.heat.unwrap();
        assert_eq!(heat.bands.len(), 8);
        assert!(!heat.exact_side);
        assert_eq!(heat.bands.iter().map(|band| band.buy).sum::<f64>(), 300.0);
        for bar in &mut bars {
            bar.taker_buy_volume = Some(4.0);
        }
        let heat = synthesis(&bars, [None; 4], (None, None))
            .unwrap()
            .heat
            .unwrap();
        assert!(heat.exact_side);
        assert_eq!(heat.bands.iter().map(|band| band.buy).sum::<f64>(), 120.0);
        assert_eq!(heat.bands.iter().map(|band| band.sell).sum::<f64>(), 180.0);
        bars[0].taker_buy_volume = None;
        bars[0].open = bars[0].close;
        bars[1].open = bars[1].high;
        let heat = synthesis(&bars, [None; 4], (None, None))
            .unwrap()
            .heat
            .unwrap();
        assert!(!heat.exact_side);
        assert_eq!(heat.bands.iter().map(|band| band.flat).sum::<f64>(), 10.0);
        assert_eq!(heat.bands.iter().map(|band| band.sell).sum::<f64>(), 10.0);
        bars.last_mut().unwrap().volume = None;
        let summary = synthesis(&bars, [None; 4], (None, None)).unwrap();
        assert!(summary.heat.is_none());
        assert_eq!(summary.signals[1].1, None);
        assert_eq!(summary.signals[2].1, None);
    }

    #[test]
    #[ignore = "requires network access to OpenAI"]
    fn official_endpoint_is_reachable_without_a_key() {
        let (agent, _) = build_ai_agent("api.openai.com", "");
        let reply = agent.post(OPENAI_URL).send_json(json!({}));
        assert!(
            matches!(reply, Err(ureq::Error::Status(401, _))),
            "expected an authentication response from OpenAI"
        );
    }

    #[test]
    #[ignore = "requires network access to Gemini"]
    fn gemini_endpoint_is_reachable_with_minimal_finder_path() {
        let (agent, proxy_url) = build_ai_agent("generativelanguage.googleapis.com", "");
        let url = format!("{GEMINI_BASE_URL}?pageSize=5");
        let reply = agent.get(&url).call();
        assert!(
            matches!(reply, Err(ureq::Error::Status(400 | 401 | 403, _))),
            "expected auth response from Gemini via proxy {proxy_url:?}, got {reply:?}"
        );
    }

    #[test]
    fn flat_trend_and_api_response() {
        let bar = Candle {
            stamp: 0,
            open: 10.0,
            high: 11.0,
            low: 9.0,
            close: 10.0,
            volume: None,
            taker_buy_volume: None,
        };
        assert_eq!(rsi(&[bar; 15]), Some(50.0));
        assert!((atr(&[bar; 15]).unwrap() - 2.0).abs() < 1e-10);
        assert!(rsi(&[bar; 14]).is_none());
        assert_eq!(response_text(&json!({"output":[{"type":"reasoning"},{"type":"message","content":[{"type":"output_text","text":"走势"}]}]})).as_deref(), Some("走势"));
        // Gemini response parser skips thought parts and joins visible text parts cleanly.
        assert_eq!(
            gemini_response_text(&json!({
                "candidates": [{
                    "content": {
                        "parts": [
                            {"text": "internal thought", "thought": true},
                            {"text": "当前区间震荡，等待放量突破。"}
                        ]
                    }
                }]
            }))
            .as_deref(),
            Some("当前区间震荡，等待放量突破。")
        );
        assert!(gemini_response_text(&json!({"candidates": []})).is_none());
        // Gemini SSE stream parser filters thought chunks, joins visible text, and keeps usageMetadata.
        let sse_sample = concat!(
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"thinking...\",\"thought\":true}]}}]}\n\n",
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"{\\\"diagnosis\\\":\"}]}}]}\n\n",
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"\\\"ok\\\"}\"}]}}],\"usageMetadata\":{\"promptTokenCount\":320,\"candidatesTokenCount\":85}}\n\n",
            "data: [DONE]\n\n"
        );
        let (sse_txt, sse_usage) =
            parse_gemini_sse(std::io::Cursor::new(sse_sample.as_bytes())).expect("sse parse");
        assert_eq!(sse_txt, "{\"diagnosis\":\"ok\"}");
        assert_eq!(sse_usage, Some((320, 85)));
        // DeepSeek Chat Completions parser extracts final JSON/content and skips reasoning_content cleanly.
        assert_eq!(
            chat_completion_text(&json!({
                "choices": [{
                    "message": {
                        "reasoning_content": "thinking step...",
                        "content": "{\"diagnosis\":\"ok\"}"
                    }
                }]
            }))
            .as_deref(),
            Some("{\"diagnosis\":\"ok\"}")
        );
        assert!(chat_completion_text(&json!({"choices": []})).is_none());
        // Pricing sanity across Gemini, DeepSeek, and GPT (OpenAI)
        assert!(estimate_ai_cost_usd(Provider::Gemini, "gemini-2.5-flash", 10_000, 2_000) > 0.0);
        assert!(estimate_ai_cost_usd(Provider::DeepSeek, "deepseek-chat", 10_000, 2_000) > 0.0);
        assert!(estimate_ai_cost_usd(Provider::DeepSeek, "deepseek-reasoner", 10_000, 2_000) > estimate_ai_cost_usd(Provider::DeepSeek, "deepseek-chat", 10_000, 2_000));
        assert!(estimate_ai_cost_usd(Provider::OpenAI, "gpt-4.1", 10_000, 2_000) > estimate_ai_cost_usd(Provider::OpenAI, "gpt-4.1-mini", 10_000, 2_000));
        // Live Gemini `/v1beta/models` auto-discovery filters non-text/non-generateContent models and ranks newest first.
        let discovered = parse_live_gemini_models(
            &json!({
                "models": [
                    {"name": "models/text-embedding-004", "supportedGenerationMethods": ["embedContent"]},
                    {"name": "models/gemini-2.5-flash-image", "supportedGenerationMethods": ["generateContent"]},
                    {"name": "models/gemini-2.5-flash", "supportedGenerationMethods": ["generateContent"]},
                    {"name": "models/gemini-3.5-flash-lite", "supportedGenerationMethods": ["generateContent"]},
                    {"name": "models/gemini-3.5-pro", "supportedGenerationMethods": ["generateContent"]},
                    {"name": "models/gemini-flash-latest", "supportedGenerationMethods": ["generateContent"]}
                ]
            }),
            false,
        );
        assert!(!discovered.iter().any(|m| m.contains("embedding") || m.contains("image")));
        assert_eq!(discovered.first().map(String::as_str), Some("gemini-flash-latest"));
        let discovered_pro = parse_live_gemini_models(
            &json!({
                "models": [
                    {"name": "models/gemini-2.5-pro", "supportedGenerationMethods": ["generateContent"]},
                    {"name": "models/gemini-3.5-pro", "supportedGenerationMethods": ["generateContent"]}
                ]
            }),
            true,
        );
        assert_eq!(discovered_pro.first().map(String::as_str), Some("gemini-3.5-pro"));
        // Proxy normalization accepts bare host:port and http(s)://, skips empty & unsupported socks.
        assert_eq!(
            normalize_proxy_url("127.0.0.1:10903").as_deref(),
            Some("http://127.0.0.1:10903")
        );
        assert_eq!(
            normalize_proxy_url("http://127.0.0.1:7890").as_deref(),
            Some("http://127.0.0.1:7890")
        );
        assert!(normalize_proxy_url("").is_none());
        assert!(normalize_proxy_url("socks5://127.0.0.1:10022").is_none());

        // Local AI keys save/load/clear roundtrip (strictly isolated in temp dir)
        let dir = tempfile::tempdir().expect("tempdir");
        let kpath = dir.path().join("ai_keys.json");
        let mut p1 = Panel {
            gemini_key: "AIza-test-gemini".into(),
            deepseek_key: "sk-test-deepseek".into(),
            openai_key: "sk-proj-test-openai".into(),
            ..Default::default()
        };
        p1.save_keys_to(&kpath, Provider::OpenAI, "gpt-4.1-mini")
            .expect("save keys");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&kpath).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "ai_keys.json must be owner-only readable");
        }
        let mut p2 = Panel::default();
        let restored = p2.load_keys_from(&kpath).expect("load saved keys");
        assert_eq!(restored, (Provider::OpenAI, "gpt-4.1-mini".to_owned()));
        assert_eq!(p2.gemini_key, "AIza-test-gemini");
        assert_eq!(p2.deepseek_key, "sk-test-deepseek");
        assert_eq!(p2.openai_key, "sk-proj-test-openai");
        let pool = p2.failover_candidates(Provider::Gemini, "gemini-flash-latest");
        assert_eq!(pool.len(), 3);
        assert_eq!(pool[0].provider, Provider::Gemini);
        assert_eq!(pool[1].provider, Provider::DeepSeek);
        assert_eq!(pool[2].provider, Provider::OpenAI);
        p1.scrub_key();
        assert!(p1.gemini_key.is_empty() && p1.deepseek_key.is_empty() && p1.openai_key.is_empty());
    }
}
