use eframe::egui::{self, Color32, Pos2, Rect, Shape, Stroke, Vec2};
use std::f32::consts::TAU;

fn with_alpha(c: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        mix(a.a(), b.a()),
    )
}

/// Normalize ticker strings like "btc", "BTC/USDT", "eth-usdt" -> "BTC", "ETH".
pub fn normalize_symbol(asset: &str) -> String {
    let trimmed = asset.trim();
    let base = trimmed
        .split(['/', '-', '_', ' '])
        .next()
        .unwrap_or(trimmed);
    base.to_ascii_uppercase()
}

/// Official brand accent colors for 33+ mainstream crypto assets,
/// with a deterministic jewel-toned palette fallback for long-tail tickers.
pub fn accent(asset: &str) -> Color32 {
    let sym = normalize_symbol(asset);
    match sym.as_str() {
        "BTC" => Color32::from_rgb(247, 147, 26),
        "ETH" => Color32::from_rgb(112, 134, 255),
        "SOL" => Color32::from_rgb(153, 102, 255),
        "BNB" => Color32::from_rgb(243, 186, 47),
        "USDT" => Color32::from_rgb(38, 186, 144),
        "USDC" => Color32::from_rgb(56, 138, 240),
        "XRP" => Color32::from_rgb(86, 188, 248),
        "DOGE" => Color32::from_rgb(232, 190, 68),
        "ADA" => Color32::from_rgb(76, 138, 255),
        "AVAX" => Color32::from_rgb(236, 78, 82),
        "DOT" => Color32::from_rgb(236, 56, 144),
        "LTC" => Color32::from_rgb(156, 178, 206),
        "LINK" => Color32::from_rgb(74, 120, 246),
        "UNI" => Color32::from_rgb(255, 56, 148),
        "SUI" => Color32::from_rgb(78, 168, 255),
        "TON" => Color32::from_rgb(38, 172, 242),
        "TRX" => Color32::from_rgb(242, 62, 82),
        "ARB" => Color32::from_rgb(58, 168, 248),
        "OP" => Color32::from_rgb(255, 58, 72),
        "MATIC" | "POL" => Color32::from_rgb(152, 98, 252),
        "NEAR" => Color32::from_rgb(46, 224, 162),
        "WLD" => Color32::from_rgb(226, 152, 206),
        "BCH" => Color32::from_rgb(34, 204, 146),
        "OKB" => Color32::from_rgb(186, 198, 224),
        "GT" => Color32::from_rgb(42, 222, 168),
        "APT" => Color32::from_rgb(66, 222, 196),
        "ATOM" => Color32::from_rgb(142, 154, 224),
        "XLM" => Color32::from_rgb(184, 200, 220),
        "AAVE" => Color32::from_rgb(184, 102, 204),
        "FIL" => Color32::from_rgb(48, 164, 255),
        "HYPE" => Color32::from_rgb(80, 227, 194),
        "PEPE" => Color32::from_rgb(88, 208, 102),
        "SHIB" => Color32::from_rgb(252, 156, 56),
        _ => {
            const PALETTE: [Color32; 6] = [
                Color32::from_rgb(142, 118, 252),
                Color32::from_rgb(236, 114, 168),
                Color32::from_rgb(72, 200, 240),
                Color32::from_rgb(66, 208, 156),
                Color32::from_rgb(244, 178, 72),
                Color32::from_rgb(112, 156, 252),
            ];
            let hash = sym
                .bytes()
                .fold(0usize, |acc, b| acc.wrapping_mul(31).wrapping_add(b as usize));
            PALETTE[hash % PALETTE.len()]
        }
    }
}

/// Returns true if the symbol has a dedicated vector logo glyph.
#[cfg(test)]
pub fn has_custom_logo(asset: &str) -> bool {
    matches!(
        normalize_symbol(asset).as_str(),
        "BTC"
            | "ETH"
            | "SOL"
            | "BNB"
            | "USDT"
            | "USDC"
            | "XRP"
            | "DOGE"
            | "ADA"
            | "AVAX"
            | "DOT"
            | "LTC"
            | "LINK"
            | "UNI"
            | "SUI"
            | "TON"
            | "TRX"
            | "ARB"
            | "OP"
            | "MATIC"
            | "POL"
            | "NEAR"
            | "WLD"
            | "BCH"
            | "OKB"
            | "GT"
            | "APT"
            | "ATOM"
            | "XLM"
            | "AAVE"
            | "FIL"
            | "HYPE"
            | "PEPE"
            | "SHIB"
    )
}

/// Paint a frosted jewel-toned coin medallion with a crisp, scale-independent vector logo.
pub fn paint(
    painter: &egui::Painter,
    center: Pos2,
    radius: f32,
    asset: &str,
    well: Color32,
    subcard: Color32,
    ink: Color32,
) {
    let sym = normalize_symbol(asset);
    let col = accent(&sym);

    // Outer ambient glow + recessed dark ring + jewel-tinted glass fill + crisp rim.
    painter.circle_filled(center, radius * 1.24, with_alpha(col, 24));
    painter.circle_filled(center, radius * 1.08, well);
    painter.circle_filled(center, radius, lerp_color(subcard, col, 0.28));
    // Subtle upper specular sheen arc for machined glass feel.
    let sheen: Vec<Pos2> = (0..=10)
        .map(|i| {
            let angle = std::f32::consts::PI * (1.18 + 0.64 * (i as f32 / 10.0));
            center + Vec2::new(angle.cos(), angle.sin()) * (radius * 0.86)
        })
        .collect();
    painter.add(Shape::line(
        sheen,
        Stroke::new((radius * 0.08).max(0.8), with_alpha(Color32::WHITE, 46)),
    ));
    painter.circle_stroke(
        center,
        radius * 1.01,
        Stroke::new((radius * 0.095).max(0.95), with_alpha(col, 185)),
    );

    // Inner logo coordinate space: normalized [-1.0, 1.0] mapped to `s`.
    let s = radius * 0.62;
    let pt = |x: f32, y: f32| center + Vec2::new(x * s, y * s);
    let sw = |factor: f32| (s * factor).max(1.0);

    let poly = |coords: &[(f32, f32)], fill: Color32| {
        painter.add(Shape::convex_polygon(
            coords.iter().map(|&(x, y)| pt(x, y)).collect(),
            fill,
            Stroke::NONE,
        ));
    };
    let stroke_path = |coords: &[(f32, f32)], width: f32, color: Color32| {
        painter.add(Shape::line(
            coords.iter().map(|&(x, y)| pt(x, y)).collect(),
            Stroke::new(width, color),
        ));
    };
    let closed_path = |coords: &[(f32, f32)], width: f32, color: Color32| {
        painter.add(Shape::closed_line(
            coords.iter().map(|&(x, y)| pt(x, y)).collect(),
            Stroke::new(width, color),
        ));
    };

    match sym.as_str() {
        "BTC" | "BCH" => {
            // Crisp vector Bitcoin / Bitcoin Cash 'B' with double top & bottom bars.
            let tilt = if sym == "BCH" { -0.18_f32 } else { 0.14_f32 };
            let (st, ct) = tilt.sin_cos();
            let rpt = |x: f32, y: f32| pt(x * ct - y * st, x * st + y * ct);
            let rline = |pts: &[(f32, f32)], w: f32| {
                painter.add(Shape::line(
                    pts.iter().map(|&(x, y)| rpt(x, y)).collect(),
                    Stroke::new(w, ink),
                ));
            };
            let w = sw(0.22);
            // Vertical spine + left serifs.
            rline(&[(-0.34, -0.66), (-0.34, 0.66)], w);
            rline(&[(-0.50, -0.66), (-0.30, -0.66)], sw(0.18));
            rline(&[(-0.50, 0.66), (-0.30, 0.66)], sw(0.18));
            // Upper bowl.
            rline(
                &[
                    (-0.34, -0.66),
                    (0.16, -0.66),
                    (0.38, -0.56),
                    (0.45, -0.36),
                    (0.38, -0.14),
                    (0.16, -0.04),
                    (-0.34, -0.04),
                ],
                w,
            );
            // Lower bowl (slightly wider).
            rline(
                &[
                    (-0.34, -0.04),
                    (0.24, -0.04),
                    (0.48, 0.08),
                    (0.55, 0.32),
                    (0.46, 0.56),
                    (0.22, 0.66),
                    (-0.34, 0.66),
                ],
                w,
            );
            // Double top & bottom vertical bars.
            let bw = sw(0.17);
            rline(&[(-0.14, -0.94), (-0.14, -0.66)], bw);
            rline(&[(0.16, -0.94), (0.16, -0.66)], bw);
            rline(&[(-0.14, 0.66), (-0.14, 0.94)], bw);
            rline(&[(0.16, 0.66), (0.16, 0.94)], bw);
        }
        "ETH" => {
            // Iconic 4-facet Ethereum diamond with upper/lower shading.
            poly(&[(0.0, -0.98), (-0.60, 0.02), (0.0, 0.34)], ink);
            poly(
                &[(0.0, -0.98), (0.60, 0.02), (0.0, 0.34)],
                with_alpha(ink, 190),
            );
            poly(
                &[(-0.60, 0.20), (0.0, 0.54), (0.0, 0.98)],
                with_alpha(ink, 230),
            );
            poly(
                &[(0.60, 0.20), (0.0, 0.54), (0.0, 0.98)],
                with_alpha(ink, 155),
            );
        }
        "SOL" => {
            // Iconic 3 slanted Solana bars with subtle mint-to-lavender tint.
            let top = Color32::from_rgb(138, 250, 212);
            let bot = Color32::from_rgb(206, 174, 255);
            poly(
                &[(-0.48, -0.34), (-0.72, -0.64), (0.48, -0.64), (0.72, -0.34)],
                top,
            );
            poly(
                &[(-0.72, -0.15), (-0.48, 0.15), (0.72, 0.15), (0.48, -0.15)],
                ink,
            );
            poly(
                &[(-0.48, 0.64), (-0.72, 0.34), (0.48, 0.34), (0.72, 0.64)],
                bot,
            );
        }
        "BNB" => {
            // Binance 5-diamond emblem.
            for dx in [-0.70_f32, 0.0, 0.70] {
                let d = 0.22;
                poly(
                    &[(dx, -d), (dx + d, 0.0), (dx, d), (dx - d, 0.0)],
                    ink,
                );
            }
            stroke_path(&[(-0.46, -0.24), (0.0, -0.70), (0.46, -0.24)], sw(0.22), ink);
            stroke_path(&[(-0.46, 0.24), (0.0, 0.70), (0.46, 0.24)], sw(0.22), ink);
        }
        "USDT" => {
            // Tether T + signature horizontal elliptical ring.
            stroke_path(&[(-0.62, -0.58), (0.62, -0.58)], sw(0.25), ink);
            stroke_path(&[(0.0, -0.58), (0.0, 0.74)], sw(0.24), ink);
            let ring: Vec<Pos2> = (0..=20)
                .map(|i| {
                    let a = TAU * (i as f32 / 20.0);
                    pt(a.cos() * 0.74, -0.06 + a.sin() * 0.22)
                })
                .collect();
            painter.add(Shape::line(ring, Stroke::new(sw(0.15), with_alpha(ink, 230))));
        }
        "USDC" => {
            // USD Coin opposing curved brackets + crisp vector '$'.
            for &(start, end) in &[(2.18_f32, 4.10_f32), (-0.96_f32, 0.96_f32)] {
                let arc: Vec<Pos2> = (0..=12)
                    .map(|i| {
                        let a = start + (end - start) * (i as f32 / 12.0);
                        pt(a.cos() * 0.80, a.sin() * 0.80)
                    })
                    .collect();
                painter.add(Shape::line(arc, Stroke::new(sw(0.18), with_alpha(ink, 220))));
            }
            stroke_path(&[(0.0, -0.66), (0.0, 0.66)], sw(0.16), ink);
            stroke_path(
                &[
                    (0.28, -0.34),
                    (0.12, -0.46),
                    (-0.14, -0.46),
                    (-0.28, -0.28),
                    (-0.16, -0.06),
                    (0.18, 0.06),
                    (0.30, 0.26),
                    (0.14, 0.46),
                    (-0.14, 0.46),
                    (-0.30, 0.32),
                ],
                sw(0.18),
                ink,
            );
        }
        "XRP" => {
            // Ripple opposing rounded V-arcs.
            stroke_path(
                &[
                    (-0.66, -0.58),
                    (-0.22, -0.18),
                    (0.0, -0.12),
                    (0.22, -0.18),
                    (0.66, -0.58),
                ],
                sw(0.24),
                ink,
            );
            stroke_path(
                &[
                    (-0.66, 0.58),
                    (-0.22, 0.18),
                    (0.0, 0.12),
                    (0.22, 0.18),
                    (0.66, 0.58),
                ],
                sw(0.24),
                ink,
            );
        }
        "DOGE" => {
            // Dogecoin 'Ð': bold D with horizontal crossbar.
            stroke_path(&[(-0.36, -0.64), (-0.36, 0.64)], sw(0.24), ink);
            stroke_path(
                &[
                    (-0.36, -0.64),
                    (0.10, -0.64),
                    (0.42, -0.42),
                    (0.52, 0.0),
                    (0.42, 0.42),
                    (0.10, 0.64),
                    (-0.36, 0.64),
                ],
                sw(0.24),
                ink,
            );
            stroke_path(&[(-0.62, 0.0), (0.16, 0.0)], sw(0.20), ink);
        }
        "ADA" => {
            // Cardano concentric starburst dots.
            for i in 0..6 {
                let a = TAU * (i as f32 / 6.0);
                painter.circle_filled(pt(a.cos() * 0.34, a.sin() * 0.34), (s * 0.14).max(1.1), ink);
                painter.circle_filled(
                    pt(a.cos() * 0.72, a.sin() * 0.72),
                    (s * 0.095).max(0.9),
                    with_alpha(ink, 215),
                );
                let a2 = a + TAU / 12.0;
                painter.circle_filled(
                    pt(a2.cos() * 0.64, a2.sin() * 0.64),
                    (s * 0.075).max(0.8),
                    with_alpha(ink, 175),
                );
            }
        }
        "AVAX" => {
            // Avalanche split-peak mountain emblem.
            poly(&[(-0.78, 0.58), (-0.08, -0.76), (0.30, 0.58)], ink);
            poly(
                &[(0.24, 0.58), (0.54, 0.02), (0.82, 0.58)],
                with_alpha(ink, 235),
            );
        }
        "DOT" => {
            // Polkadot 6-dot hexagonal ring.
            for i in 0..6 {
                let a = TAU * (i as f32 / 6.0) + TAU / 12.0;
                painter.circle_filled(
                    pt(a.cos() * 0.60, a.sin() * 0.60),
                    (s * 0.20).max(1.3),
                    ink,
                );
            }
        }
        "LTC" => {
            // Litecoin 'Ł': slanted L with diagonal crossbar.
            stroke_path(&[(-0.18, -0.68), (-0.42, 0.58), (0.50, 0.58)], sw(0.26), ink);
            stroke_path(&[(-0.56, 0.04), (0.28, -0.24)], sw(0.18), ink);
        }
        "LINK" => {
            // Chainlink bold hollow hexagon.
            let hex: Vec<(f32, f32)> = (0..6)
                .map(|i| {
                    let a = TAU * (i as f32 / 6.0) - std::f32::consts::FRAC_PI_2;
                    (a.cos() * 0.74, a.sin() * 0.74)
                })
                .collect();
            closed_path(&hex, sw(0.25), ink);
        }
        "UNI" => {
            // Uniswap stylized unicorn horn + curved silhouette.
            stroke_path(&[(-0.18, -0.20), (-0.64, -0.78)], sw(0.20), ink);
            stroke_path(
                &[
                    (-0.50, 0.54),
                    (-0.32, 0.10),
                    (-0.08, -0.22),
                    (0.30, -0.18),
                    (0.56, 0.06),
                    (0.46, 0.42),
                    (0.12, 0.62),
                ],
                sw(0.22),
                ink,
            );
            painter.circle_filled(pt(0.16, -0.02), (s * 0.09).max(0.8), ink);
        }
        "SUI" => {
            // Sui water droplet with inner wave.
            let drop: Vec<(f32, f32)> = vec![
                (0.0, -0.84),
                (0.48, -0.12),
                (0.56, 0.28),
                (0.36, 0.66),
                (0.0, 0.78),
                (-0.36, 0.66),
                (-0.56, 0.28),
                (-0.48, -0.12),
            ];
            closed_path(&drop, sw(0.20), ink);
            stroke_path(
                &[(-0.36, 0.20), (-0.08, 0.04), (0.14, 0.28), (0.38, 0.16)],
                sw(0.16),
                with_alpha(ink, 225),
            );
        }
        "TON" => {
            // Toncoin inverted crystal triangle with vertical spine.
            closed_path(&[(-0.68, -0.44), (0.68, -0.44), (0.0, 0.76)], sw(0.22), ink);
            stroke_path(&[(0.0, -0.44), (0.0, 0.76)], sw(0.18), ink);
        }
        "TRX" => {
            // TRON faceted angular prism.
            closed_path(&[(-0.68, -0.58), (0.72, -0.24), (-0.08, 0.78)], sw(0.20), ink);
            stroke_path(&[(-0.68, -0.58), (0.14, -0.04), (0.72, -0.24)], sw(0.15), ink);
            stroke_path(&[(0.14, -0.04), (-0.08, 0.78)], sw(0.15), ink);
        }
        "ARB" => {
            // Arbitrum hexagonal shield with slanted A-bars.
            let hex: Vec<(f32, f32)> = (0..6)
                .map(|i| {
                    let a = TAU * (i as f32 / 6.0) - std::f32::consts::FRAC_PI_2;
                    (a.cos() * 0.80, a.sin() * 0.80)
                })
                .collect();
            closed_path(&hex, sw(0.16), with_alpha(ink, 195));
            stroke_path(&[(-0.34, 0.42), (0.02, -0.44), (0.34, 0.42)], sw(0.20), ink);
            stroke_path(&[(0.12, -0.08), (0.36, 0.42)], sw(0.16), Color32::from_rgb(138, 214, 255));
        }
        "OP" => {
            // Optimism bold italic 'OP'.
            let oval: Vec<Pos2> = (0..=16)
                .map(|i| {
                    let a = TAU * (i as f32 / 16.0);
                    pt(-0.36 + a.cos() * 0.30 - a.sin() * 0.06, a.sin() * 0.40)
                })
                .collect();
            painter.add(Shape::line(oval, Stroke::new(sw(0.20), ink)));
            stroke_path(&[(0.18, 0.44), (0.30, -0.40)], sw(0.20), ink);
            stroke_path(
                &[(0.30, -0.40), (0.62, -0.40), (0.66, -0.14), (0.52, 0.04), (0.24, 0.04)],
                sw(0.20),
                ink,
            );
        }
        "MATIC" | "POL" => {
            // Polygon interlocking dual open hexagons.
            stroke_path(
                &[
                    (-0.18, -0.16),
                    (-0.48, -0.34),
                    (-0.74, -0.16),
                    (-0.74, 0.24),
                    (-0.46, 0.44),
                    (-0.16, 0.26),
                    (0.16, -0.26),
                    (0.46, -0.44),
                    (0.74, -0.24),
                    (0.74, 0.16),
                    (0.48, 0.34),
                    (0.18, 0.16),
                ],
                sw(0.21),
                ink,
            );
        }
        "NEAR" => {
            // NEAR Protocol stylized N.
            stroke_path(
                &[
                    (-0.62, 0.56),
                    (-0.62, -0.60),
                    (0.62, 0.60),
                    (0.62, -0.56),
                    (0.20, -0.16),
                ],
                sw(0.22),
                ink,
            );
        }
        "WLD" => {
            // Worldcoin split-circle globe emblem.
            painter.circle_stroke(center, s * 0.78, Stroke::new(sw(0.19), ink));
            stroke_path(&[(-0.78, 0.0), (0.78, 0.0)], sw(0.17), ink);
            stroke_path(&[(-0.18, -0.42), (-0.18, 0.42)], sw(0.17), ink);
            stroke_path(&[(-0.18, -0.42), (0.66, -0.42)], sw(0.16), ink);
            stroke_path(&[(-0.18, 0.42), (0.66, 0.42)], sw(0.16), ink);
        }
        "OKB" => {
            // OKX 5-square checkerboard mark.
            let half = s * 0.22;
            for &(cx, cy) in &[
                (-0.46_f32, -0.46_f32),
                (0.46, -0.46),
                (0.0, 0.0),
                (-0.46, 0.46),
                (0.46, 0.46),
            ] {
                let p = pt(cx, cy);
                painter.rect_filled(
                    Rect::from_center_size(p, Vec2::splat(half * 2.0)),
                    (s * 0.06).max(0.6),
                    ink,
                );
            }
        }
        "GT" => {
            // Gate.io open G ring + inner top-right accent square.
            let arc: Vec<Pos2> = (0..=18)
                .map(|i| {
                    let a = 0.0 + (std::f32::consts::PI * 1.5) * (i as f32 / 18.0);
                    pt(a.cos() * 0.68, a.sin() * 0.68)
                })
                .collect();
            painter.add(Shape::line(arc, Stroke::new(sw(0.24), ink)));
            let sq = pt(0.32, -0.32);
            painter.rect_filled(
                Rect::from_center_size(sq, Vec2::splat(s * 0.44)),
                (s * 0.06).max(0.6),
                Color32::from_rgb(76, 236, 178),
            );
        }
        "APT" => {
            // Aptos 3 horizontal stepped wave bars.
            stroke_path(&[(-0.72, -0.44), (-0.14, -0.44), (0.04, -0.60), (0.72, -0.60)], sw(0.20), ink);
            stroke_path(&[(-0.78, 0.04), (0.06, 0.04), (0.24, -0.12), (0.78, -0.12)], sw(0.20), ink);
            stroke_path(&[(-0.68, 0.52), (-0.04, 0.52), (0.14, 0.36), (0.68, 0.36)], sw(0.20), ink);
        }
        "ATOM" => {
            // Cosmos 3 intersecting orbital ellipses + nucleus.
            for rot_deg in [0.0_f32, 60.0, 120.0] {
                let rad = rot_deg.to_radians();
                let (sr, cr) = rad.sin_cos();
                let orbit: Vec<Pos2> = (0..=20)
                    .map(|i| {
                        let a = TAU * (i as f32 / 20.0);
                        let ox = a.cos() * 0.80;
                        let oy = a.sin() * 0.32;
                        pt(ox * cr - oy * sr, ox * sr + oy * cr)
                    })
                    .collect();
                painter.add(Shape::line(
                    orbit,
                    Stroke::new(sw(0.13), with_alpha(ink, 215)),
                ));
            }
            painter.circle_filled(center, (s * 0.16).max(1.2), ink);
        }
        "XLM" => {
            // Stellar planet + twin diagonal orbit rings.
            painter.circle_stroke(center, s * 0.50, Stroke::new(sw(0.18), ink));
            stroke_path(&[(-0.82, 0.30), (0.72, -0.48)], sw(0.17), ink);
            stroke_path(&[(-0.72, 0.52), (0.82, -0.26)], sw(0.17), ink);
        }
        "AAVE" => {
            // Aave ghost arch + eyes.
            stroke_path(
                &[
                    (-0.48, 0.64),
                    (-0.34, -0.28),
                    (0.0, -0.68),
                    (0.34, -0.28),
                    (0.48, 0.64),
                ],
                sw(0.22),
                ink,
            );
            stroke_path(&[(-0.56, 0.04), (0.56, 0.04)], sw(0.18), ink);
        }
        "FIL" => {
            // Filecoin stylized double-crossed 'f'.
            stroke_path(
                &[
                    (0.44, -0.64),
                    (0.16, -0.64),
                    (0.0, -0.34),
                    (-0.14, 0.38),
                    (-0.36, 0.66),
                    (-0.56, 0.66),
                ],
                sw(0.22),
                ink,
            );
            stroke_path(&[(-0.44, -0.18), (0.44, -0.10)], sw(0.17), ink);
            stroke_path(&[(-0.48, 0.14), (0.38, 0.22)], sw(0.17), ink);
        }
        "HYPE" => {
            // Hyperliquid organic twin-lobe infinity mark.
            let curve: Vec<Pos2> = (0..=24)
                .map(|i| {
                    let a = TAU * (i as f32 / 24.0);
                    let denom = 1.0 + a.sin().powi(2);
                    let x = 0.80 * a.cos() / denom;
                    let y = 0.72 * a.sin() * a.cos() / denom;
                    pt(x, y)
                })
                .collect();
            painter.add(Shape::line(curve, Stroke::new(sw(0.24), ink)));
        }
        "PEPE" => {
            // Frog silhouette: twin eye bumps + wide smile.
            painter.circle_stroke(pt(-0.32, -0.34), s * 0.26, Stroke::new(sw(0.17), ink));
            painter.circle_stroke(pt(0.32, -0.34), s * 0.26, Stroke::new(sw(0.17), ink));
            painter.circle_filled(pt(-0.32, -0.34), (s * 0.09).max(0.8), ink);
            painter.circle_filled(pt(0.32, -0.34), (s * 0.09).max(0.8), ink);
            stroke_path(
                &[(-0.62, 0.20), (-0.28, 0.48), (0.28, 0.48), (0.62, 0.20)],
                sw(0.20),
                ink,
            );
        }
        "SHIB" => {
            // Shiba Inu pointed ears + mask.
            closed_path(
                &[
                    (-0.56, -0.68),
                    (-0.18, -0.32),
                    (0.18, -0.32),
                    (0.56, -0.68),
                    (0.62, 0.14),
                    (0.0, 0.70),
                    (-0.62, 0.14),
                ],
                sw(0.19),
                ink,
            );
            painter.circle_filled(pt(0.0, 0.28), (s * 0.12).max(1.0), ink);
        }
        _ => {
            // Polished monogram fallback for any long-tail coin (2–3 crisp chars + inner ring).
            painter.circle_stroke(
                center,
                radius * 0.76,
                Stroke::new((radius * 0.06).max(0.7), with_alpha(col, 95)),
            );
            let label: String = if sym.len() <= 3 {
                sym.clone()
            } else {
                sym.chars().take(2).collect()
            };
            let font_size = match label.len() {
                0 | 1 => radius * 0.96,
                2 => radius * 0.76,
                _ => radius * 0.62,
            };
            painter.text(
                center,
                egui::Align2::CENTER_CENTER,
                label,
                egui::FontId::proportional(font_size),
                ink,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_pairs_and_lowercase() {
        assert_eq!(normalize_symbol("btc"), "BTC");
        assert_eq!(normalize_symbol("ETH/USDT"), "ETH");
        assert_eq!(normalize_symbol(" sol-usdt "), "SOL");
    }

    #[test]
    fn custom_logos_cover_major_assets() {
        for sym in [
            "BTC", "ETH", "SOL", "BNB", "USDT", "USDC", "XRP", "DOGE", "ADA", "AVAX", "DOT",
            "LTC", "LINK", "UNI", "SUI", "TON", "TRX", "ARB", "OP", "MATIC", "POL", "NEAR",
            "WLD", "BCH", "OKB", "GT", "APT", "ATOM", "XLM", "AAVE", "FIL", "HYPE", "PEPE",
            "SHIB",
        ] {
            assert!(has_custom_logo(sym), "missing logo for {sym}");
        }
    }

    #[test]
    fn brand_accents_are_distinct_for_key_coins() {
        assert_ne!(accent("BTC"), accent("ETH"));
        assert_ne!(accent("USDT"), accent("USDC"));
        assert_ne!(accent("SOL"), accent("BNB"));
    }
}
