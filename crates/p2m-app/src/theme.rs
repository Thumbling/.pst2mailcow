//! Central colour palette and egui theme.
//!
//! Every colour used by the application lives here. `contrast_tests` checks
//! each text role against the surfaces it is painted on and fails below 4.5:1.

use eframe::egui;

pub(crate) const BG: egui::Color32 = egui::Color32::from_rgb(14, 17, 21);
pub(crate) const CARD: egui::Color32 = egui::Color32::from_rgb(25, 29, 36);
pub(crate) const STAT_BG: egui::Color32 = egui::Color32::from_rgb(19, 22, 27);
pub(crate) const INPUT_BG: egui::Color32 = egui::Color32::from_rgb(10, 12, 16);
pub(crate) const BORDER: egui::Color32 = egui::Color32::from_rgb(52, 58, 69);

pub(crate) const BUTTON_BG: egui::Color32 = egui::Color32::from_rgb(38, 43, 52);
pub(crate) const BUTTON_HOVER: egui::Color32 = egui::Color32::from_rgb(49, 55, 67);
pub(crate) const BUTTON_ACTIVE: egui::Color32 = egui::Color32::from_rgb(31, 89, 140);
pub(crate) const BUTTON_OPEN: egui::Color32 = egui::Color32::from_rgb(45, 51, 62);

pub(crate) const TEXT: egui::Color32 = egui::Color32::from_rgb(235, 239, 245);
pub(crate) const MUTED: egui::Color32 = egui::Color32::from_rgb(168, 176, 188);
pub(crate) const ACCENT: egui::Color32 = egui::Color32::from_rgb(96, 190, 255);
pub(crate) const ON_ACCENT: egui::Color32 = egui::Color32::from_rgb(12, 16, 22);
pub(crate) const LINK: egui::Color32 = egui::Color32::from_rgb(126, 204, 255);
pub(crate) const CODE_BG: egui::Color32 = egui::Color32::from_rgb(20, 24, 30);

pub(crate) const OK: egui::Color32 = egui::Color32::from_rgb(118, 214, 156);
pub(crate) const WARN: egui::Color32 = egui::Color32::from_rgb(244, 199, 106);
pub(crate) const BAD: egui::Color32 = egui::Color32::from_rgb(255, 130, 130);

pub(crate) const BANNER_ALPHA: f32 = 0.14;
pub(crate) const BANNER_STROKE_ALPHA: f32 = 0.5;

pub(crate) fn configure(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.dark_mode = true;
    visuals.panel_fill = BG;
    visuals.window_fill = BG;
    visuals.window_stroke = egui::Stroke::new(1.0, BORDER);
    visuals.extreme_bg_color = INPUT_BG;
    visuals.text_edit_bg_color = Some(INPUT_BG);
    visuals.faint_bg_color = CARD;
    visuals.override_text_color = Some(TEXT);
    visuals.weak_text_color = Some(MUTED);
    visuals.hyperlink_color = LINK;
    visuals.code_bg_color = CODE_BG;
    visuals.warn_fg_color = WARN;
    visuals.error_fg_color = BAD;
    visuals.selection.bg_fill = ACCENT;
    // Selected text is painted on top of ACCENT, so it needs the dark
    // foreground rather than the normal light text colour.
    visuals.selection.stroke = egui::Stroke::new(1.0, ON_ACCENT);

    let noninteractive = &mut visuals.widgets.noninteractive;
    noninteractive.bg_fill = CARD;
    noninteractive.weak_bg_fill = CARD;
    noninteractive.bg_stroke = egui::Stroke::new(1.0, BORDER);
    noninteractive.fg_stroke = egui::Stroke::new(1.0, TEXT);

    let inactive = &mut visuals.widgets.inactive;
    inactive.bg_fill = BUTTON_BG;
    inactive.weak_bg_fill = BUTTON_BG;
    inactive.bg_stroke = egui::Stroke::new(1.0, BORDER);
    inactive.fg_stroke = egui::Stroke::new(1.0, TEXT);

    let hovered = &mut visuals.widgets.hovered;
    hovered.bg_fill = BUTTON_HOVER;
    hovered.weak_bg_fill = BUTTON_HOVER;
    hovered.bg_stroke = egui::Stroke::new(1.0, ACCENT);
    hovered.fg_stroke = egui::Stroke::new(1.0, TEXT);

    // `strong_text_color()` is derived from the active widget colour. This
    // must stay light or every `.strong()` heading turns black.
    let active = &mut visuals.widgets.active;
    active.bg_fill = BUTTON_ACTIVE;
    active.weak_bg_fill = BUTTON_ACTIVE;
    active.bg_stroke = egui::Stroke::new(1.0, ACCENT);
    active.fg_stroke = egui::Stroke::new(1.0, TEXT);

    let open = &mut visuals.widgets.open;
    open.bg_fill = BUTTON_OPEN;
    open.weak_bg_fill = BUTTON_OPEN;
    open.bg_stroke = egui::Stroke::new(1.0, BORDER);
    open.fg_stroke = egui::Stroke::new(1.0, TEXT);

    visuals.window_corner_radius = egui::CornerRadius::same(12);

    // Never follow the Windows light theme: the custom palette is always dark.
    ctx.set_theme(egui::ThemePreference::Dark);

    ctx.all_styles_mut(|style| {
        // eframe can swap or restore a style after startup (for example when
        // the operating system theme changes). Pin the complete visuals to
        // both theme slots so no inherited light-mode widget can paint dark
        // text on our dark palette.
        style.visuals = visuals.clone();
        style.spacing.item_spacing = egui::vec2(10.0, 9.0);
        style.spacing.button_padding = egui::vec2(14.0, 8.0);
        style.spacing.interact_size.y = 30.0;
        style.text_styles.insert(
            egui::TextStyle::Heading,
            egui::FontId::new(22.0, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Body,
            egui::FontId::new(14.0, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Button,
            egui::FontId::new(14.0, egui::FontFamily::Proportional),
        );
        style.text_styles.insert(
            egui::TextStyle::Small,
            egui::FontId::new(11.0, egui::FontFamily::Proportional),
        );
    });
}

pub(crate) fn banner_fill(color: egui::Color32, parent: egui::Color32) -> egui::Color32 {
    blend(color.gamma_multiply(BANNER_ALPHA), parent)
}

fn blend(top: egui::Color32, bottom: egui::Color32) -> egui::Color32 {
    let a = f32::from(top.a()) / 255.0;
    let mix = |t: u8, b: u8| ((f32::from(t) * a) + (f32::from(b) * (1.0 - a))).round() as u8;
    egui::Color32::from_rgb(
        mix(top.r(), bottom.r()),
        mix(top.g(), bottom.g()),
        mix(top.b(), bottom.b()),
    )
}

/// WCAG 2.x relative luminance of an opaque sRGB colour.
#[cfg(test)]
pub(crate) fn relative_luminance(color: egui::Color32) -> f64 {
    fn channel(value: u8) -> f64 {
        let c = f64::from(value) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    0.2126 * channel(color.r()) + 0.7152 * channel(color.g()) + 0.0722 * channel(color.b())
}

#[cfg(test)]
pub(crate) fn contrast_ratio(foreground: egui::Color32, background: egui::Color32) -> f64 {
    let a = relative_luminance(foreground);
    let b = relative_luminance(background);
    let (lighter, darker) = if a >= b { (a, b) } else { (b, a) };
    (lighter + 0.05) / (darker + 0.05)
}

#[cfg(test)]
mod contrast_tests {
    use super::*;

    const MIN: f64 = 4.5;

    fn check(role: &str, foreground: egui::Color32, background: egui::Color32) {
        let ratio = contrast_ratio(foreground, background);
        assert!(
            ratio >= MIN,
            "{role}: {foreground:?} auf {background:?} hat nur {ratio:.2}:1 (< {MIN}:1)"
        );
    }

    fn check_on_surfaces(
        role: &str,
        foreground: egui::Color32,
        surfaces: &[(&str, egui::Color32)],
    ) {
        for (surface_name, surface) in surfaces {
            check(&format!("{role} auf {surface_name}"), foreground, *surface);
        }
    }

    #[test]
    fn every_text_role_is_readable() {
        let ctx = egui::Context::default();
        configure(&ctx);
        let visuals = ctx.style_of(egui::Theme::Dark).visuals.clone();

        let surfaces = [
            ("Fenster/Panel", visuals.panel_fill),
            ("Card", CARD),
            ("Statistikfläche", STAT_BG),
        ];
        check_on_surfaces("Überschrift/strong", visuals.strong_text_color(), &surfaces);
        check_on_surfaces("normaler Text", visuals.text_color(), &surfaces);
        check_on_surfaces("schwacher Text", visuals.weak_text_color(), &surfaces);
        check_on_surfaces("Hyperlink", visuals.hyperlink_color, &surfaces);
        check_on_surfaces("Akzenttext", ACCENT, &surfaces);
        check_on_surfaces("Erfolgstext", OK, &surfaces);
        check_on_surfaces("Warntext", visuals.warn_fg_color, &surfaces);
        check_on_surfaces("Fehlertext", visuals.error_fg_color, &surfaces);

        for (name, state) in [
            ("Button inaktiv", &visuals.widgets.inactive),
            ("Button hover", &visuals.widgets.hovered),
            ("Button aktiv/fokussiert", &visuals.widgets.active),
            ("Button/ComboBox offen", &visuals.widgets.open),
            ("nicht interaktiv", &visuals.widgets.noninteractive),
        ] {
            check(name, state.fg_stroke.color, state.bg_fill);
            check(
                &format!("{name} (weak_bg)"),
                state.fg_stroke.color,
                state.weak_bg_fill,
            );
        }

        check(
            "TextEdit-Inhalt",
            visuals.text_color(),
            visuals.text_edit_bg_color(),
        );
        check(
            "TextEdit-Platzhalter",
            visuals.weak_text_color(),
            visuals.text_edit_bg_color(),
        );
        check("Code", visuals.text_color(), visuals.code_bg_color);
        check(
            "ausgewählter Text/Zeile/Tab",
            visuals.selection.stroke.color,
            visuals.selection.bg_fill,
        );
        check("Tab unausgewählt", visuals.text_color(), visuals.panel_fill);
        check(
            "Tabelle gestreift",
            visuals.text_color(),
            visuals.faint_bg_color,
        );

        for (name, parent) in [("Fenster", visuals.panel_fill), ("Card", CARD)] {
            check(
                &format!("Warnbanner auf {name}"),
                WARN,
                banner_fill(WARN, parent),
            );
            check(
                &format!("Fehlerbanner auf {name}"),
                BAD,
                banner_fill(BAD, parent),
            );
            check(
                &format!("Erfolgsbanner auf {name}"),
                OK,
                banner_fill(OK, parent),
            );
        }
    }

    #[test]
    fn black_on_dark_is_rejected() {
        let black = egui::Color32::BLACK;
        let ratio = contrast_ratio(black, BG);
        assert!(
            ratio < MIN,
            "Schwarz auf Dunkel muss als Fehler erkannt werden"
        );
        assert!(
            std::panic::catch_unwind(|| check("schwarz auf dunkel", black, BG)).is_err(),
            "Der Kontrasttest akzeptiert schwarzen Text auf dunklem Grund"
        );
    }
}
