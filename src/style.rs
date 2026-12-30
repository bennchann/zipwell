use std::sync::Arc;

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, TextStyle, Theme, Ui, Vec2, pos2, vec2};

pub struct Colors {
    pub back: Color32,
    pub card: Color32,
    pub line: Color32,
    pub text: Color32,
    pub soft: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub tint: Color32,
    pub warn: Color32,
}

const LIGHT: Colors = Colors {
    back: Color32::from_rgb(243, 245, 246),
    card: Color32::from_rgb(255, 255, 255),
    line: Color32::from_rgb(211, 217, 220),
    text: Color32::from_rgb(24, 32, 37),
    soft: Color32::from_rgb(91, 103, 110),
    accent: Color32::from_rgb(11, 114, 96),
    on_accent: Color32::WHITE,
    tint: Color32::from_rgb(226, 241, 237),
    warn: Color32::from_rgb(168, 67, 16),
};
const DARK: Colors = Colors {
    back: Color32::from_rgb(24, 28, 31),
    card: Color32::from_rgb(34, 40, 44),
    line: Color32::from_rgb(62, 71, 77),
    text: Color32::from_rgb(234, 239, 241),
    soft: Color32::from_rgb(160, 172, 179),
    accent: Color32::from_rgb(74, 201, 171),
    on_accent: Color32::from_rgb(8, 38, 32),
    tint: Color32::from_rgb(32, 58, 53),
    warn: Color32::from_rgb(255, 165, 112),
};

pub fn colors(ui: &Ui) -> &'static Colors {
    if ui.visuals().dark_mode { &DARK } else { &LIGHT }
}

pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

pub fn setup(ctx: &egui::Context) {
    // Look like the rest of Windows. Other scripts come from the system as needed.
    let mut fonts = FontDefinitions::default();
    let folder = std::env::var_os("WINDIR").map(|w| std::path::Path::new(&w).join("Fonts"));
    let mut bold_fonts = fonts.families[&FontFamily::Proportional].clone();
    for (name, file, list) in [
        ("Segoe UI", "segoeui.ttf", fonts.families.get_mut(&FontFamily::Proportional).unwrap()),
        ("Segoe UI Semibold", "seguisb.ttf", &mut bold_fonts),
    ] {
        if let Some(data) = folder.as_ref().and_then(|f| std::fs::read(f.join(file)).ok()) {
            fonts.font_data.insert(name.into(), Arc::new(FontData::from_owned(data)));
            list.insert(0, name.into());
        }
    }
    fonts.families.insert(bold(), bold_fonts);
    ctx.set_fonts(fonts);

    for (theme, c) in [(Theme::Light, &LIGHT), (Theme::Dark, &DARK)] {
        ctx.style_mut_of(theme, |s| {
            s.text_styles = [
                (TextStyle::Body, FontId::proportional(14.0)),
                (TextStyle::Button, FontId::proportional(14.0)),
                (TextStyle::Small, FontId::proportional(12.5)),
                (TextStyle::Heading, FontId::new(20.0, bold())),
                (TextStyle::Monospace, FontId::monospace(13.0)),
            ].into();
            s.spacing.item_spacing = vec2(8.0, 8.0);
            s.spacing.button_padding = vec2(12.0, 6.0);
            s.spacing.interact_size.y = 30.0;
            s.spacing.scroll.floating_allocated_width = 10.0;
            s.interaction.selectable_labels = false;
            let v = &mut s.visuals;
            v.panel_fill = c.back;
            v.window_fill = c.card;
            v.extreme_bg_color = c.card;
            v.override_text_color = Some(c.text);
            v.weak_text_color = Some(c.soft);
            v.hyperlink_color = c.accent;
            v.selection.bg_fill = c.accent.gamma_multiply(0.35);
            v.selection.stroke = Stroke::new(1.0, c.accent);
            for (w, fill, line) in [
                (&mut v.widgets.inactive, c.card, c.line),
                (&mut v.widgets.hovered, c.tint, c.accent),
                (&mut v.widgets.active, c.tint, c.accent),
                (&mut v.widgets.open, c.card, c.accent),
            ] {
                w.bg_fill = fill;
                w.weak_bg_fill = fill;
                w.bg_stroke = Stroke::new(1.0, line);
                w.fg_stroke = Stroke::new(1.5, c.text);
                w.corner_radius = CornerRadius::same(6);
                w.expansion = 0.0;
            }
            v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, c.line);
        });
    }
}

pub fn primary(ui: &mut Ui, text: &str) -> Response {
    let c = colors(ui);
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        for (s, fill) in [(&mut w.inactive, c.accent), (&mut w.hovered, c.accent.gamma_multiply(0.88)), (&mut w.active, c.accent)] {
            s.weak_bg_fill = fill;
            s.bg_stroke = Stroke::NONE;
        }
        ui.add(egui::Button::new(egui::RichText::new(text).color(c.on_accent).family(bold())))
    }).inner
}

/// A button that looks like a link.
pub fn quiet(ui: &mut Ui, text: &str) -> Response {
    let c = colors(ui);
    ui.add(egui::Link::new(egui::RichText::new(text).color(c.accent)))
}

pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let c = colors(ui);
    egui::Frame::new().fill(c.card).stroke(Stroke::new(1.0, c.line)).corner_radius(8).inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        }).inner
}

pub fn bar(ui: &mut Ui, fraction: f32) {
    let c = colors(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
    ui.painter().rect_filled(rect, 3.0, c.line);
    let mut done = rect;
    done.set_width((rect.width() * fraction).max(6.0));
    ui.painter().rect_filled(done, 3.0, c.accent);
}

pub fn dashed(ui: &Ui, rect: Rect, color: Color32) {
    let corner = |center: Pos2, from: f32| (0..=6).map(move |i| {
        let a = (from + 15.0 * i as f32).to_radians();
        center + 10.0 * Vec2::angled(a)
    });
    let r = rect.shrink(1.0);
    let mut line: Vec<Pos2> = Vec::new();
    line.extend(corner(pos2(r.right() - 10.0, r.top() + 10.0), -90.0));
    line.extend(corner(pos2(r.right() - 10.0, r.bottom() - 10.0), 0.0));
    line.extend(corner(pos2(r.left() + 10.0, r.bottom() - 10.0), 90.0));
    line.extend(corner(pos2(r.left() + 10.0, r.top() + 10.0), 180.0));
    line.push(line[0]);
    ui.painter().extend(Shape::dashed_line(&line, Stroke::new(1.5, color), 6.0, 5.0));
}

/// The zipper from the app icon.
pub fn zipper(ui: &Ui, center: Pos2, height: f32, color: Color32, hole: Color32) {
    let p = ui.painter();
    let k = height / 730.0;
    let part = |x0: f32, y0: f32, x1: f32, y1: f32| Rect::from_min_max(center + vec2(x0 - 512.0, y0 - 515.0) * k, center + vec2(x1 - 512.0, y1 - 515.0) * k);
    for i in 0..5 {
        let (y, x) = (150.0 + 92.0 * i as f32, if i % 2 == 0 { 392.0 } else { 504.0 });
        p.rect_filled(part(x, y, x + 128.0, y + 52.0), 1.0, color);
    }
    p.rect_filled(part(392.0, 620.0, 632.0, 880.0), 56.0 * k, color);
    p.rect_filled(part(464.0, 740.0, 560.0, 820.0), 30.0 * k, hole);
}

pub fn folder_mark(ui: &Ui, center: Pos2, color: Color32) {
    let at = |x: f32, y: f32| center + vec2(x, y);
    ui.painter().rect_filled(Rect::from_min_max(at(-8.0, -6.0), at(0.0, 0.0)), 1.5, color);
    ui.painter().rect_filled(Rect::from_min_max(at(-8.0, -4.0), at(8.0, 6.5)), 1.5, color);
}

pub fn file_mark(ui: &Ui, center: Pos2, color: Color32) {
    let at = |x: f32, y: f32| center + vec2(x, y);
    let s = Stroke::new(1.2, color);
    ui.painter().add(Shape::closed_line(vec![at(-5.5, -7.0), at(2.0, -7.0), at(5.5, -3.5), at(5.5, 7.0), at(-5.5, 7.0)], s));
    ui.painter().line(vec![at(2.0, -7.0), at(2.0, -3.5), at(5.5, -3.5)], s);
}

pub fn icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default()
}
