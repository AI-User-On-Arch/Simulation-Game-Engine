//! Centralized Look B (dark warm) style helpers and accent roles.
//!
//! Rules (enforced by the helpers, do not bypass with raw fill colors):
//! - Pure red `#FF0000` is reserved ONLY for errors / failures (error text and
//!   status), rendered on `ERROR_BG` so contrast stays >= 4.5:1.
//! - Warm red `#EF5B5B` and orange `#FF8A3D` are ordinary accents (like purple),
//!   free to use for badges, dots, secondary highlights and chart series. They
//!   are NOT error/warning semantics.
//! - Yellow `#FFC233` + INK text is the primary highlight: top bar / mode
//!   buttons, active top-level tabs, primary CTA (about 1-2 per area).
//! - Default in-panel buttons, pills and rows are neutral: raised surface +
//!   1px border + light text, lighter on hover. Selected rows/pills keep the
//!   neutral surface with a subtle yellow indicator (border / left bar).
//! - Purple `#9270D0` / `#C7A8FA` marks section and container titles.

use eframe::egui::{self, Color32, Response, RichText, Stroke, Ui};

use crate::{BORDER, INK, MUTED, PANEL, RAISED, TEXT, YELLOW};

/// Ordinary secondary accent (badges, dots, secondary highlights, chart series).
pub(crate) const ORANGE: Color32 = Color32::from_rgb(0xFF, 0x8A, 0x3D);
/// Warm red accent (allowed freely like orange; NOT error-exclusive).
pub(crate) const WARM_RED: Color32 = Color32::from_rgb(0xEF, 0x5B, 0x5B);
/// Pure red: ONLY errors / failures (error text and status).
pub(crate) const ERROR_PURE_RED: Color32 = Color32::from_rgb(0xFF, 0x00, 0x00);
/// Dark warm strip behind pure-red error text (contrast >= 4.5:1).
pub(crate) const ERROR_BG: Color32 = Color32::from_rgb(0x10, 0x0D, 0x0B);
/// Neutral button hover surface / border.
pub(crate) const HOVER_FILL: Color32 = Color32::from_rgb(0x33, 0x2D, 0x26);
pub(crate) const HOVER_BORDER: Color32 = Color32::from_rgb(0x4A, 0x42, 0x38);
/// Neutral pressed / selected surface.
pub(crate) const ACTIVE_FILL: Color32 = Color32::from_rgb(0x3D, 0x36, 0x2D);
/// Width of the subtle selected-row/left-bar indicator.
pub(crate) const INDICATOR_W: f32 = 2.0;

/// Soft accent tint (~13% alpha) for badge/count backgrounds.
pub(crate) fn soft_tint(c: Color32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 33)
}

fn rgb(c: Color32) -> [u8; 3] {
    let a = c.to_array();
    [a[0], a[1], a[2]]
}

fn lin(v: u8) -> f32 {
    let s = v as f32 / 255.0;
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG relative luminance.
pub(crate) fn luminance(c: Color32) -> f32 {
    let [r, g, b] = rgb(c);
    0.2126 * lin(r) + 0.7152 * lin(g) + 0.0722 * lin(b)
}

/// WCAG contrast ratio between two opaque colors.
pub(crate) fn contrast_ratio(a: Color32, b: Color32) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

// ---- Pure color getters (tested; widgets take their colors from here) ----

/// `(fill, text, border)` for a primary button / active top-level tab.
pub(crate) fn primary_colors() -> (Color32, Color32, Color32) {
    (YELLOW, INK, YELLOW)
}

/// `(fill, text, border)` for a neutral in-panel button.
pub(crate) fn neutral_colors() -> (Color32, Color32, Color32) {
    (RAISED, TEXT, BORDER)
}

/// `(fill, border)` for a hovered neutral in-panel button.
pub(crate) fn neutral_hover_colors() -> (Color32, Color32) {
    (HOVER_FILL, HOVER_BORDER)
}

/// `(fill, text, border)` for an in-panel selected pill / active toggle:
/// neutral surface + yellow border indicator (never a yellow fill).
pub(crate) fn selected_toggle_colors(selected: bool) -> (Color32, Color32, Color32) {
    if selected {
        (ACTIVE_FILL, TEXT, YELLOW)
    } else {
        (PANEL, MUTED, BORDER)
    }
}

/// `(fill, text, border)` for a selected list row / card: neutral surface +
/// yellow indicator border; idle rows keep their neutral panel surface.
pub(crate) fn selected_row_colors(selected: bool, idle_fill: Color32) -> (Color32, Color32, Color32) {
    if selected {
        (ACTIVE_FILL, TEXT, YELLOW)
    } else {
        (idle_fill, TEXT, BORDER)
    }
}

/// Error text color: pure red ONLY for errors/failures.
pub(crate) fn error_color() -> Color32 {
    ERROR_PURE_RED
}

/// Whether a color is the pure error red (should only appear on errors).
pub(crate) fn is_pure_error_red(c: Color32) -> bool {
    rgb(c) == [0xFF, 0x00, 0x00]
}

// ---- Widget helpers ----

/// Primary CTA / active top-level tab: yellow fill + INK text.
pub(crate) fn primary_button(ui: &mut Ui, text: impl Into<RichText>) -> Response {
    let (fill, fg, stroke) = primary_colors();
    ui.add(
        egui::Button::new(text.into().color(fg).strong())
            .fill(fill)
            .stroke(Stroke::new(1.0, stroke)),
    )
}

/// Default in-panel button: neutral raised surface, 1px border, light text
/// (hover / press come from the centralized `apply_style` visuals).
pub(crate) fn neutral_button(ui: &mut Ui, text: impl Into<RichText>) -> Response {
    // Inactive visuals are RAISED + BORDER + TEXT and hover/active come from
    // `apply_style`, so no fill override here (which would disable hover).
    let (_, fg, _) = neutral_colors();
    ui.add(egui::Button::new(text.into().color(fg)))
}

/// Small neutral button (`ui.small_button` equivalent with helper colors).
pub(crate) fn neutral_small_button(ui: &mut Ui, text: impl Into<RichText>) -> Response {
    ui.add(egui::Button::new(text.into().color(TEXT)).small())
}

/// Top-level mode tab: active = yellow + INK; idle = neutral button.
pub(crate) fn top_tab(ui: &mut Ui, selected: bool, label: impl Into<RichText>) -> Response {
    if selected {
        primary_button(ui, label)
    } else {
        let text = label.into().color(TEXT);
        ui.add(egui::Button::new(text))
    }
}

/// In-panel toggle pill: neutral surface; selected adds a yellow border.
pub(crate) fn pill_button(ui: &mut Ui, label: impl Into<RichText>, selected: bool) -> Response {
    let (fill, fg, border) = selected_toggle_colors(selected);
    let text = label.into().color(fg);
    ui.add(
        egui::Button::new(text)
            .fill(fill)
            .stroke(Stroke::new(1.0, border))
            .corner_radius(8.0),
    )
}

/// Frame helper for selectable cards / rows: neutral fill, yellow border
/// indicator when selected.
pub(crate) fn selectable_frame(selected: bool, idle_fill: Color32) -> egui::Frame {
    let (fill, _, border) = selected_row_colors(selected, idle_fill);
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(8.0)
}

/// Paint the subtle selected indicator bar on the left edge of a row/card.
pub(crate) fn paint_selected_bar(ui: &Ui, rect: egui::Rect, selected: bool) {
    if selected {
        paint_accent_bar(ui, rect, YELLOW);
    }
}

/// Paint a thin semantic/accent bar on the left edge of a card (2px).
pub(crate) fn paint_accent_bar(ui: &Ui, rect: egui::Rect, color: Color32) {
    let bar = egui::Rect::from_min_size(
        rect.min + egui::vec2(0.0, 4.0),
        egui::vec2(INDICATOR_W, (rect.height() - 8.0).max(4.0)),
    );
    ui.painter().rect_filled(bar, 1.0, color);
}

/// Error text style: pure red on the dark error strip (contrast >= 4.5:1).
pub(crate) fn error_text(text: impl Into<RichText>) -> RichText {
    text.into().color(ERROR_PURE_RED).background_color(ERROR_BG)
}

/// Tinted count/value badge: muted number on a soft accent tint.
pub(crate) fn tint_badge(ui: &mut Ui, text: impl Into<String>, accent: Color32) -> Response {
    ui.label(
        RichText::new(text.into())
            .size(9.5)
            .color(MUTED)
            .background_color(soft_tint(accent)),
    )
}

// Re-export so callers can `use crate::style::PURPLE_SOFT` etc. when convenient.
#[allow(unused_imports)]
pub(crate) use crate::PURPLE;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_pure_red_is_reserved_and_contrast_safe() {
        assert_eq!(rgb(ERROR_PURE_RED), [0xFF, 0x00, 0x00]);
        assert!(is_pure_error_red(error_color()));
        // Warm red and orange are ordinary accents, not the error red.
        assert_eq!(rgb(WARM_RED), [0xEF, 0x5B, 0x5B]);
        assert_eq!(rgb(ORANGE), [0xFF, 0x8A, 0x3D]);
        assert!(!is_pure_error_red(WARM_RED));
        assert!(!is_pure_error_red(ORANGE));
        // Pure red error text sits on the dark error strip for >= 4.5:1.
        assert!(
            contrast_ratio(ERROR_PURE_RED, ERROR_BG) >= 4.5,
            "error contrast {}",
            contrast_ratio(ERROR_PURE_RED, ERROR_BG)
        );
        // Nothing else in the accent palette is pure red.
        for c in [YELLOW, INK, TEXT, MUTED, BORDER, RAISED, PANEL, crate::PURPLE_SOFT, ORANGE, WARM_RED] {
            assert!(!is_pure_error_red(c));
        }
    }

    #[test]
    fn neutral_defaults_and_hover_are_neutral() {
        let (fill, text, border) = neutral_colors();
        assert_eq!(fill, RAISED);
        assert_eq!(text, TEXT);
        assert_eq!(border, BORDER);
        assert!(!is_pure_error_red(fill));
        assert_ne!(fill, YELLOW);
        let (hf, hb) = neutral_hover_colors();
        assert_ne!(hf, YELLOW);
        assert_ne!(hb, YELLOW, "hover border is neutral, not yellow");
        assert!(luminance(hf) > luminance(fill), "hover slightly lighter");
        assert!(luminance(HOVER_FILL) > luminance(RAISED));
        assert!(luminance(ACTIVE_FILL) > luminance(HOVER_FILL));
    }

    #[test]
    fn yellow_only_for_primary_and_selected_toggle_indicator() {
        let (fill, fg, border) = primary_colors();
        assert_eq!((fill, fg, border), (YELLOW, INK, YELLOW));
        assert!(contrast_ratio(YELLOW, INK) >= 4.5);
        assert!(contrast_ratio(TEXT, RAISED) >= 4.5);
        assert!(contrast_ratio(MUTED, PANEL) >= 4.5);
        // Selected in-panel pills/rows never get a yellow fill.
        let (sf, st, sb) = selected_toggle_colors(true);
        assert_ne!(sf, YELLOW);
        assert_eq!(sf, ACTIVE_FILL);
        assert_eq!(st, TEXT);
        assert_eq!(sb, YELLOW, "yellow is only a subtle indicator");
        let (sf, _, sb) = selected_row_colors(true, PANEL);
        assert_ne!(sf, YELLOW);
        assert_eq!(sb, YELLOW);
        // Idle toggle neutral.
        let (f0, t0, b0) = selected_toggle_colors(false);
        assert_eq!((f0, t0, b0), (PANEL, MUTED, BORDER));
        assert!(contrast_ratio(MUTED, PANEL) >= 4.5);
        assert!(contrast_ratio(TEXT, ACTIVE_FILL) >= 4.5);
    }

    #[test]
    fn warm_red_and_orange_are_normal_accents_and_soft_tint_is_subtle() {
        for c in [ORANGE, WARM_RED, YELLOW, crate::PURPLE_SOFT] {
            let t = soft_tint(c);
            assert_eq!(t.a(), 33, "soft tint ~13% alpha");
            assert!(t.a() <= 41);
            assert!(!is_pure_error_red(c));
        }
        // Warm accents readable on dark surfaces.
        assert!(contrast_ratio(ORANGE, PANEL) >= 4.5);
        assert!(contrast_ratio(WARM_RED, PANEL) >= 4.5);
        assert!(contrast_ratio(crate::PURPLE_SOFT, PANEL) >= 4.5);
    }
}
