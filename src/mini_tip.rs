use super::{egui, Vec2, BORDER_SUBTLE, DIM, ELEVATED, INK};

fn placement(bar: egui::Rect, work: egui::Rect, center: f32, size: Vec2) -> egui::Pos2 {
    let below = bar.bottom() + 6.0;
    let above = bar.top() - 6.0 - size.y;
    let y = if below + size.y <= work.bottom() || above < work.top() {
        below
    } else {
        above
    };
    egui::pos2(
        (center - size.x / 2.0).clamp(work.left(), (work.right() - size.x).max(work.left())),
        y.clamp(work.top(), (work.bottom() - size.y).max(work.top())),
    )
}

#[cfg(windows)]
fn work_area(point: egui::Pos2, scale: f32) -> Option<egui::Rect> {
    use windows_sys::Win32::{
        Foundation::POINT,
        Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST},
    };
    let point = POINT {
        x: (point.x * scale).round() as i32,
        y: (point.y * scale).round() as i32,
    };
    // SAFETY: MONITORINFO is plain integer data, sized and writable for the call.
    unsafe {
        let monitor = MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST);
        let mut info: MONITORINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(monitor, &mut info) == 0 {
            return None;
        }
        let r = info.rcWork;
        Some(egui::Rect::from_min_max(
            egui::pos2(r.left as f32 / scale, r.top as f32 / scale),
            egui::pos2(r.right as f32 / scale, r.bottom as f32 / scale),
        ))
    }
}

// The strip's native client area cannot fit a multi-line egui tooltip.
pub(super) fn mini_tip(ctx: &egui::Context, tile: egui::Rect, lines: &[String]) {
    let Some((bar, monitor)) = ctx.input(|i| {
        if i.pointer.any_down() || i.viewport().minimized == Some(true) {
            return None;
        }
        Some((i.viewport().inner_rect?, i.viewport().monitor_size?))
    }) else {
        return;
    };
    let anchor = bar.min + tile.center().to_vec2();
    let work = egui::Rect::from_min_size(egui::Pos2::ZERO, monitor);
    #[cfg(windows)]
    let work = work_area(anchor, ctx.pixels_per_point()).unwrap_or(work);
    let font = egui::FontId::proportional(13.0);
    let width = ctx.fonts(|f| {
        lines
            .iter()
            .map(|line| f.layout_no_wrap(line.clone(), font.clone(), INK).size().x)
            .fold(0.0, f32::max)
    });
    let size = Vec2::new(width.ceil() + 28.0, lines.len() as f32 * 21.0 + 16.0);
    let pos = placement(bar, work, anchor.x, size);
    let builder = egui::ViewportBuilder::default()
        .with_title("行情提示")
        .with_position(pos)
        .with_inner_size(size)
        .with_resizable(false)
        .with_decorations(false)
        .with_transparent(true)
        .with_taskbar(false)
        .with_active(false)
        .with_mouse_passthrough(true)
        .with_always_on_top();
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of("mini-tip"),
        builder,
        |ctx, class| {
            if class == egui::ViewportClass::Embedded {
                return;
            }
            let painter = ctx.layer_painter(egui::LayerId::background());
            painter.rect(
                ctx.screen_rect(),
                8.0,
                ELEVATED,
                egui::Stroke::new(1.0_f32, BORDER_SUBTLE),
                egui::StrokeKind::Inside,
            );
            for (i, line) in lines.iter().enumerate() {
                painter.text(
                    egui::pos2(13.0, 18.5 + i as f32 * 21.0),
                    egui::Align2::LEFT_CENTER,
                    line,
                    font.clone(),
                    if i > 0 && i + 1 == lines.len() {
                        DIM
                    } else {
                        INK
                    },
                );
            }
        },
    );
}

#[test]
fn tip_clears_strip_at_screen_edges() {
    let size = Vec2::new(220.0, 100.0);
    for x in [-1920.0, 0.0, 1920.0] {
        let work = egui::Rect::from_min_size(egui::pos2(x, 0.0), Vec2::new(1920.0, 1040.0));
        for y in [0.0, 500.0, 1000.0] {
            let bar = egui::Rect::from_min_size(egui::pos2(x, y), Vec2::new(1920.0, 40.0));
            for center in [bar.left(), bar.center().x, bar.right()] {
                let tip = egui::Rect::from_min_size(placement(bar, work, center, size), size);
                assert!(work.contains_rect(tip));
                assert!(!tip.intersects(bar));
            }
        }
    }
}
