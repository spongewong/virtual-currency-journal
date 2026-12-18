use super::{
    egui, Color32, DashboardTab, Stroke, Vec2, ACCENT_LAVENDER, BORDER_SUBTLE, DIM, ELEVATED, INK,
};
use egui::{pos2, Rect};

fn icon(p: &egui::Painter, center: egui::Pos2, tab: Option<DashboardTab>, color: Color32) {
    let at = |x: f32, y: f32| center + Vec2::new(x, y);
    let pen = Stroke::new(1.45_f32, color);
    let line = |points: &[(f32, f32)]| {
        p.add(egui::Shape::line(
            points.iter().map(|&(x, y)| at(x, y)).collect(),
            pen,
        ));
    };
    match tab {
        Some(DashboardTab::Holdings) => {
            p.rect_stroke(
                Rect::from_min_max(at(-7.5, -4.), at(7.5, 6.)),
                2.4,
                pen,
                egui::StrokeKind::Middle,
            );
            line(&[(-7.5, -1.), (-7.5, -5.), (4., -7.5), (4., -4.)]);
            line(&[(7.5, -1.), (3., -1.), (3., 3.), (7.5, 3.)]);
            p.circle_filled(at(5.2, 1.), 0.8, color);
        }
        Some(DashboardTab::Chart) => {
            for (x, y, h) in [(-6., 1., 6.), (0., -2., 7.), (6., 2., 5.)] {
                line(&[(x, y - h / 2. - 2.), (x, y + h / 2. + 2.)]);
                p.rect_filled(
                    Rect::from_center_size(at(x, y), Vec2::new(3.5, h)),
                    0.8,
                    color,
                );
            }
        }
        Some(DashboardTab::Rebuy) => {
            line(&[(-7., -1.), (-7., -2.), (-4., -5.), (6., -5.)]);
            line(&[(3., -8.), (6., -5.), (3., -2.)]);
            line(&[(7., 1.), (7., 2.), (4., 5.), (-6., 5.)]);
            line(&[(-3., 2.), (-6., 5.), (-3., 8.)]);
        }
        Some(DashboardTab::Live) => {
            line(&[(-8., 5.), (-2., -1.), (1.5, 2.5), (8., -5.)]);
            line(&[(2., -5.), (8., -5.), (8., 1.)]);
        }
        None => {
            let contour = (0..48)
                .map(|i| {
                    let angle = std::f32::consts::TAU * i as f32 / 48.;
                    let radius = if matches!(i % 6, 1..=3) { 9. } else { 6.9 };
                    center + Vec2::angled(angle) * radius
                })
                .collect();
            p.add(egui::Shape::closed_line(contour, pen));
            p.circle_stroke(center, 3.0, pen);
        }
    }
}

pub(super) fn button(
    ui: &mut egui::Ui,
    rect: Rect,
    tab: Option<DashboardTab>,
    active: bool,
) -> egui::Response {
    let label = match tab {
        Some(DashboardTab::Holdings) => "现货持仓",
        Some(t) => t.label(),
        None => "设置",
    };
    let response = ui.interact(
        rect,
        ui.id().with(("navigation", label)),
        egui::Sense::click(),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
    let p = ui.painter();
    let hover = response.hovered() || response.has_focus();
    let fill = if active {
        ELEVATED
    } else {
        Color32::from_white_alpha(if hover { 21 } else { 6 })
    };
    let edge = if active || response.has_focus() {
        ACCENT_LAVENDER.gamma_multiply(0.55)
    } else {
        BORDER_SUBTLE
    };
    p.rect(
        rect,
        10.,
        fill,
        Stroke::new(1.0_f32, edge),
        egui::StrokeKind::Inside,
    );
    let y = rect.center().y;
    let color = if active || hover {
        ACCENT_LAVENDER
    } else {
        DIM
    };
    if tab.is_some() {
        if active {
            p.rect_filled(
                Rect::from_center_size(pos2(rect.left() + 2., y), Vec2::new(2.5, 16.)),
                2.,
                ACCENT_LAVENDER,
            );
        }
        icon(p, pos2(rect.left() + 18., y), tab, color);
        let text = if tab == Some(DashboardTab::Rebuy) {
            "回买测算"
        } else {
            label
        };
        p.text(
            pos2(rect.left() + 33., y),
            egui::Align2::LEFT_CENTER,
            text,
            egui::FontId::proportional(12.5),
            if active || hover {
                INK
            } else {
                Color32::from_rgb(208, 206, 221)
            },
        );
    } else {
        icon(p, rect.center(), None, color);
    }
    response
}

#[test]
fn navigation_labels_and_icon_only_settings() {
    let ctx = egui::Context::default();
    let output = ctx.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            for (i, tab) in DashboardTab::ALL.into_iter().enumerate() {
                let rect =
                    Rect::from_min_size(pos2(18., 73. + 46. * i as f32), Vec2::new(98., 38.));
                button(ui, rect, Some(tab), tab == DashboardTab::Chart);
            }
            button(
                ui,
                Rect::from_min_size(pos2(47., 272.), Vec2::splat(38.)),
                None,
                false,
            );
        });
    });
    let labels: Vec<_> = output
        .shapes
        .iter()
        .filter_map(|shape| {
            if let egui::Shape::Text(t) = &shape.shape {
                Some(t.galley.text())
            } else {
                None
            }
        })
        .collect();
    assert_eq!(labels, ["现货持仓", "K 线行情", "回买测算", "实盘交易"]);
}
