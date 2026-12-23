use eframe::egui::{Color32, Context, CornerRadius, Frame, Stroke, Theme, Ui, vec2};

/// Follows the light or dark setting of the system.
pub fn apply(ctx: &Context) {
    ctx.all_styles_mut(|s| {
        s.spacing.button_padding = vec2(10.0, 5.0);
        s.spacing.item_spacing = vec2(8.0, 8.0);
        let w = &mut s.visuals.widgets;
        for v in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active] {
            v.corner_radius = CornerRadius::same(6);
        }
    });
    ctx.style_mut_of(Theme::Light, |s| {
        s.visuals.panel_fill = Color32::from_rgb(246, 247, 249);
        s.visuals.selection.bg_fill = Color32::from_rgb(15, 118, 110);
        s.visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    });
    ctx.style_mut_of(Theme::Dark, |s| {
        s.visuals.selection.bg_fill = Color32::from_rgb(17, 94, 89);
        s.visuals.selection.stroke = Stroke::new(1.0, Color32::WHITE);
    });
}

pub fn accent(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(94, 201, 178)
    } else {
        Color32::from_rgb(15, 118, 110)
    }
}

pub fn alarm(ui: &Ui) -> Color32 {
    if ui.visuals().dark_mode {
        Color32::from_rgb(239, 118, 113)
    } else {
        Color32::from_rgb(192, 57, 51)
    }
}

pub fn card(ui: &Ui) -> Frame {
    Frame::new()
        .fill(ui.visuals().extreme_bg_color)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(8)
        .inner_margin(10)
}
