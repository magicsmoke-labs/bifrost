use eframe::egui::{
    self, Align, Color32, FontData, FontDefinitions, FontFamily, FontId, Frame, Layout, Margin,
    Pos2, Response, RichText, Rounding, Sense, Stroke, TextStyle, Ui, Vec2,
};
use std::path::Path;

// ============================================================================
// Apple / HyperOS-Inspired Obsidian Dark Palette
// ============================================================================

/// Deep obsidian primary canvas (`#0D0F14`)
pub const BG_WINDOW: Color32 = Color32::from_rgb(0x0D, 0x0F, 0x14);
/// Subtle darker sidebar rail (`#10131A`)
pub const BG_SIDEBAR: Color32 = Color32::from_rgb(0x10, 0x13, 0x1A);
/// Translucent-feel elevated card surface (`#161A22`)
pub const BG_CARD: Color32 = Color32::from_rgb(0x16, 0x1A, 0x22);
/// Secondary / interactive surface (`#1C212C`)
pub const BG_CARD_ALT: Color32 = Color32::from_rgb(0x1C, 0x21, 0x2C);
/// Subtle 1px hairline border (`#FFFFFF12`)
pub const BORDER_SUBTLE: Color32 = Color32::from_rgba_premultiplied(0x12, 0x12, 0x12, 0x12);
/// Hover hairline border (`#FFFFFF24`)
pub const BORDER_HOVER: Color32 = Color32::from_rgba_premultiplied(0x24, 0x24, 0x24, 0x24);

/// Primary crisp foreground text (`#F3F5F9`)
pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(0xF3, 0xF5, 0xF9);
/// Muted secondary caption text (`#8E98AA`)
pub const TEXT_MUTED: Color32 = Color32::from_rgb(0x8E, 0x98, 0xAA);

/// Accent blue (`#3B82F6`)
pub const ACCENT: Color32 = Color32::from_rgb(0x3B, 0x82, 0xF6);
/// Active sidebar pill fill (`#3B82F626`)
pub const NAV_ACTIVE_FILL: Color32 = Color32::from_rgba_premultiplied(0x09, 0x13, 0x25, 0x26);
/// Active sidebar pill text & icon (`#60A5FA`)
pub const NAV_ACTIVE_TEXT: Color32 = Color32::from_rgb(0x60, 0xA5, 0xFA);
/// Inactive sidebar hover fill (`#FFFFFF0C`)
pub const NAV_HOVER_FILL: Color32 = Color32::from_rgba_premultiplied(0x0C, 0x0C, 0x0C, 0x0C);

pub const ACCENT_GREEN: Color32 = Color32::from_rgb(0x22, 0xC5, 0x5E);
pub const ACCENT_AMBER: Color32 = Color32::from_rgb(0xF5, 0x9E, 0x0B);
pub const ACCENT_RED: Color32 = Color32::from_rgb(0xEF, 0x44, 0x44);
pub const ACCENT_PURPLE: Color32 = Color32::from_rgb(0xA8, 0x55, 0xF7);

/// Installs clean system sans-serif fonts (`Segoe UI Variable` / `Segoe UI` on Windows,
/// Inter / Noto Sans / Ubuntu / DejaVu Sans on Linux) at the front of the proportional family,
/// preserving `egui`'s built-in fallback fonts for Unicode glyphs.
pub fn install_system_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    #[cfg(target_os = "windows")]
    let candidates: &[&str] = &[
        r"C:\Windows\Fonts\SegUIVar.ttf",
        r"C:\Windows\Fonts\segoeui.ttf",
    ];

    #[cfg(target_os = "linux")]
    let candidates: &[&str] = &[
        "/usr/share/fonts/truetype/inter/Inter-Regular.ttf",
        "/usr/share/fonts/TTF/Inter-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/ubuntu/Ubuntu-R.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    ];

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    let candidates: &[&str] = &[];

    for path_str in candidates {
        let path = Path::new(path_str);
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("system_sans".to_owned(), FontData::from_owned(bytes));
            if let Some(family) = fonts.families.get_mut(&FontFamily::Proportional) {
                family.insert(0, "system_sans".to_owned());
            }
            break;
        }
    }

    ctx.set_fonts(fonts);
}

/// Applies the refined Obsidian / HyperOS dark visuals, rounded controls, and typographic hierarchy.
pub fn apply_hyperos_theme(ctx: &egui::Context) {
    install_system_fonts(ctx);

    let mut style = (*ctx.style()).clone();
    style.text_styles = [
        (TextStyle::Heading, FontId::new(21.0, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(13.5, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(13.0, FontFamily::Proportional)),
        (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
        (TextStyle::Monospace, FontId::new(12.5, FontFamily::Monospace)),
    ]
    .into();

    style.spacing.item_spacing = Vec2::new(8.0, 8.0);
    style.spacing.button_padding = Vec2::new(12.0, 7.0);
    style.spacing.combo_width = 160.0;
    style.spacing.interact_size = Vec2::new(40.0, 30.0);

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_WINDOW;
    visuals.window_fill = BG_CARD;
    visuals.window_rounding = Rounding::same(14.0);
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.menu_rounding = Rounding::same(10.0);
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: Vec2::new(0.0, 8.0),
        blur: 20.0,
        spread: 0.0,
        color: Color32::from_black_alpha(110),
    };
    visuals.extreme_bg_color = Color32::from_rgb(0x0A, 0x0C, 0x10);
    visuals.faint_bg_color = BG_CARD_ALT;
    visuals.selection.bg_fill = NAV_ACTIVE_FILL;
    visuals.selection.stroke = Stroke::new(1.0_f32, NAV_ACTIVE_TEXT);

    let widget_round = Rounding::same(9.0);
    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.noninteractive.weak_bg_fill = BG_CARD;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.noninteractive.rounding = widget_round;

    visuals.widgets.inactive.bg_fill = BG_CARD_ALT;
    visuals.widgets.inactive.weak_bg_fill = BG_CARD_ALT;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.rounding = widget_round;

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x25, 0x2B, 0x39);
    visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x25, 0x2B, 0x39);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, BORDER_HOVER);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.hovered.rounding = widget_round;

    visuals.widgets.active.bg_fill = ACCENT;
    visuals.widgets.active.weak_bg_fill = ACCENT;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, NAV_ACTIVE_TEXT);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    visuals.widgets.active.rounding = widget_round;

    visuals.widgets.open.bg_fill = Color32::from_rgb(0x22, 0x28, 0x36);
    visuals.widgets.open.weak_bg_fill = Color32::from_rgb(0x22, 0x28, 0x36);
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, BORDER_HOVER);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.open.rounding = widget_round;

    style.visuals = visuals;
    ctx.set_style(style);
}

/// Elevated translucent-feel card with `1px` hairline border, `14px` rounding, and `16px` padding.
pub fn card_frame() -> Frame {
    Frame::none()
        .fill(BG_CARD)
        .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
        .rounding(Rounding::same(14.0))
        .inner_margin(Margin::same(16.0))
}

/// Compact pill badge for transport, battery, or count indicators.
pub fn pill_badge(ui: &mut Ui, text: &str, fill: Color32, fg: Color32) {
    Frame::none()
        .fill(fill)
        .rounding(Rounding::same(999.0))
        .inner_margin(Margin::symmetric(9.0, 3.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(11.0).strong().color(fg));
        });
}

/// Renders a glowing green (active + online) or amber (paused / waiting) status indicator dot.
pub fn paint_glowing_status_dot(ui: &mut Ui, online: bool, paused: bool) {
    let (core, halo) = if online && !paused {
        (
            ACCENT_GREEN,
            Color32::from_rgba_unmultiplied(0x22, 0xC5, 0x5E, 0x38),
        )
    } else {
        (
            ACCENT_AMBER,
            Color32::from_rgba_unmultiplied(0xF5, 0x9E, 0x0B, 0x38),
        )
    };
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
    let center = rect.center();
    let painter = ui.painter();
    painter.circle_filled(center, 7.0, halo);
    painter.circle_filled(center, 3.8, core);
}

/// Pill-shaped sidebar navigation item with subtle `#3B82F626` active fill and `#60A5FA` accent text.
pub fn sidebar_nav_pill(
    ui: &mut Ui,
    icon: &str,
    label: &str,
    badge: Option<usize>,
    active: bool,
) -> Response {
    let desired = Vec2::new(ui.available_width(), 38.0);
    let (rect, response) = ui.allocate_exact_size(desired, Sense::click());

    let fill = if active {
        NAV_ACTIVE_FILL
    } else if response.hovered() {
        NAV_HOVER_FILL
    } else {
        Color32::TRANSPARENT
    };
    let text_color = if active {
        NAV_ACTIVE_TEXT
    } else if response.hovered() {
        TEXT_PRIMARY
    } else {
        TEXT_MUTED
    };

    let painter = ui.painter();
    if fill != Color32::TRANSPARENT {
        painter.rect_filled(rect, Rounding::same(10.0), fill);
    }
    if active {
        painter.rect_stroke(
            rect,
            Rounding::same(10.0),
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0x60, 0xA5, 0xFA, 0x35)),
        );
    }

    let text_pos = Pos2::new(rect.min.x + 12.0, rect.center().y);
    let icon_font = FontId::proportional(14.0);
    painter.text(
        text_pos,
        egui::Align2::LEFT_CENTER,
        icon,
        icon_font,
        text_color,
    );

    let label_pos = Pos2::new(rect.min.x + 34.0, rect.center().y);
    let label_font = FontId::proportional(13.5);
    painter.text(
        label_pos,
        egui::Align2::LEFT_CENTER,
        label,
        label_font,
        text_color,
    );

    if let Some(count) = badge.filter(|&c| c > 0) {
        let badge_text = count.to_string();
        let badge_rect = egui::Rect::from_center_size(
            Pos2::new(rect.max.x - 18.0, rect.center().y),
            Vec2::new(22.0, 18.0),
        );
        painter.rect_filled(
            badge_rect,
            Rounding::same(9.0),
            if active {
                Color32::from_rgba_unmultiplied(0x60, 0xA5, 0xFA, 0x30)
            } else {
                BG_CARD_ALT
            },
        );
        painter.text(
            badge_rect.center(),
            egui::Align2::CENTER_CENTER,
            badge_text,
            FontId::proportional(11.0),
            if active { NAV_ACTIVE_TEXT } else { TEXT_PRIMARY },
        );
    }

    response
}

/// Centered Apple/HyperOS-style empty state card with circular icon badge and clean typography.
pub fn empty_state_card(ui: &mut Ui, glyph: &str, title: &str, subtitle: &str) {
    card_frame().show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.vertical_centered(|ui| {
            ui.add_space(22.0);
            let (circle_rect, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
            let painter = ui.painter();
            painter.circle_filled(
                circle_rect.center(),
                24.0,
                Color32::from_rgba_unmultiplied(0x3B, 0x82, 0xF6, 0x1A),
            );
            painter.circle_stroke(
                circle_rect.center(),
                24.0,
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(0x60, 0xA5, 0xFA, 0x28)),
            );
            painter.text(
                circle_rect.center(),
                egui::Align2::CENTER_CENTER,
                glyph,
                FontId::proportional(20.0),
                NAV_ACTIVE_TEXT,
            );
            ui.add_space(12.0);
            ui.label(
                RichText::new(title)
                    .size(15.5)
                    .strong()
                    .color(TEXT_PRIMARY),
            );
            ui.add_space(4.0);
            ui.label(RichText::new(subtitle).size(12.5).color(TEXT_MUTED));
            ui.add_space(22.0);
        });
    });
}

/// Consistent bold page header with muted secondary subtitle.
pub fn page_header(ui: &mut Ui, title: &str, subtitle: &str, right_content: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title)
                .font(FontId::proportional(21.0))
                .strong()
                .color(TEXT_PRIMARY),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), right_content);
    });
    if !subtitle.is_empty() {
        ui.add_space(2.0);
        ui.label(RichText::new(subtitle).size(12.5).color(TEXT_MUTED));
    }
    ui.add_space(12.0);
}
