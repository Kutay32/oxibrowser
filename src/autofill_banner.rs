use crate::icons;
use crate::render::{
    draw_ui_text, fill_rounded_rect, fill_solid_rect, fit_text_exact, stroke_rounded_rect,
};
use crate::types::{Color, TextAlign};
use tiny_skia::Pixmap;

pub const AUTOFILL_BANNER_HEIGHT: f32 = 38.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutofillBannerMode {
    PromptCredentials {
        tab_id: u32,
        origin: String,
        username_preview: String,
        credential_count: usize,
    },
    PromptUnlockVault {
        tab_id: u32,
        origin: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutofillBannerHit {
    PrimaryAction,
    Dismiss,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutofillBannerRects {
    pub primary_x: f32,
    pub primary_y: f32,
    pub primary_w: f32,
    pub primary_h: f32,
    pub dismiss_x: f32,
    pub dismiss_y: f32,
    pub dismiss_w: f32,
    pub dismiss_h: f32,
}

impl AutofillBannerRects {
    pub fn compute(logical_width: f32, banner_y: f32) -> Self {
        let btn_h = 26.0;
        let btn_y = banner_y + (AUTOFILL_BANNER_HEIGHT - btn_h) * 0.5;
        let right_pad = 12.0_f32;
        let gap = 8.0_f32;
        let default_dismiss_w = 72.0_f32;
        let default_primary_w = 92.0_f32;
        let needed = right_pad + default_primary_w + gap + default_dismiss_w;

        let (primary_w, dismiss_w, pad, g) = if logical_width >= needed || logical_width <= 0.0 {
            (default_primary_w, default_dismiss_w, right_pad, gap)
        } else {
            let g = (logical_width * 0.04).min(gap);
            let pad = (logical_width * 0.04).min(right_pad);
            let avail = (logical_width - pad - g).max(0.0);
            let ratio = default_primary_w / (default_primary_w + default_dismiss_w);
            let pw = avail * ratio;
            let dw = avail - pw;
            (pw, dw, pad, g)
        };

        let dismiss_x = (logical_width - pad - dismiss_w).max(0.0);
        let primary_x = (dismiss_x - g - primary_w).max(0.0);

        Self {
            primary_x,
            primary_y: btn_y,
            primary_w,
            primary_h: btn_h,
            dismiss_x,
            dismiss_y: btn_y,
            dismiss_w,
            dismiss_h: btn_h,
        }
    }
}

pub fn hit_test(
    mx: f32,
    my: f32,
    logical_width: f32,
    banner_y: f32,
) -> Option<AutofillBannerHit> {
    if my < banner_y || my >= banner_y + AUTOFILL_BANNER_HEIGHT || mx < 0.0 || mx > logical_width {
        return None;
    }
    let rects = AutofillBannerRects::compute(logical_width, banner_y);
    if mx >= rects.primary_x
        && mx <= rects.primary_x + rects.primary_w
        && my >= rects.primary_y
        && my <= rects.primary_y + rects.primary_h
    {
        return Some(AutofillBannerHit::PrimaryAction);
    }
    if mx >= rects.dismiss_x
        && mx <= rects.dismiss_x + rects.dismiss_w
        && my >= rects.dismiss_y
        && my <= rects.dismiss_y + rects.dismiss_h
    {
        return Some(AutofillBannerHit::Dismiss);
    }
    None
}

pub fn format_banner_message(mode: &AutofillBannerMode) -> String {
    match mode {
        AutofillBannerMode::PromptCredentials {
            origin,
            username_preview,
            credential_count,
            ..
        } => {
            format!("OxiVault: {origin} — {username_preview} ({credential_count} kayıt)")
        }
        AutofillBannerMode::PromptUnlockVault { origin, .. } => {
            format!("Kasa kilitli — {origin} için şifre kasasını açın")
        }
    }
}

pub fn fit_text_to_width(text: &str, font_size: f32, max_width: f32) -> String {
    fit_text_exact(text, font_size, max_width)
}

#[allow(clippy::too_many_arguments)]
pub fn draw_autofill_banner(
    pixmap: &mut Pixmap,
    width: u32,
    banner_y: f32,
    mode: &AutofillBannerMode,
    hovered_hit: Option<AutofillBannerHit>,
    scale: f32,
    logical_width: f32,
    palette: &crate::theme::ThemePalette,
) {
    let by = banner_y * scale;
    let bh = AUTOFILL_BANNER_HEIGHT * scale;
    let w_px = width as f32;

    // Açıkta teal (#f0fdfa), koyuda koyu teal yüzey
    let (bg, teal, border_bottom, text_color, dismiss_bg, dismiss_hover, dismiss_border, dismiss_fg) =
        if palette.is_dark {
            (
                Color::new(17, 42, 42, 255),
                Color::new(45, 212, 191, 255),
                Color::new(19, 78, 74, 255),
                palette.text_primary,
                palette.popup_card_bg,
                palette.popup_hover_bg,
                palette.popup_border,
                palette.text_primary,
            )
        } else {
            (
                Color::new(240, 253, 250, 255),
                Color::new(15, 118, 110, 255),
                Color::new(153, 246, 228, 255),
                Color::new(19, 78, 74, 255),
                Color::new(255, 255, 255, 255),
                Color::new(226, 232, 240, 255),
                Color::new(148, 163, 184, 255),
                Color::new(51, 65, 85, 255),
            )
        };
    fill_solid_rect(pixmap, 0.0, by, w_px, bh, bg);

    // Solda 3px vurgu çizgisi
    fill_solid_rect(pixmap, 0.0, by, 3.0 * scale, bh, teal);

    // Altta 1px ayırıcı
    fill_solid_rect(pixmap, 0.0, by + bh - 1.0 * scale, w_px, 1.0 * scale, border_bottom);

    let (icon_name, icon_color, primary_label, dismiss_label, primary_bg, primary_hover_bg, primary_fg) =
        match mode {
            AutofillBannerMode::PromptCredentials { .. } => {
                if palette.is_dark {
                    (
                        "key",
                        teal,
                        "Doldur",
                        "Reddet",
                        Color::new(15, 118, 110, 255),
                        Color::new(13, 148, 136, 255),
                        Color::WHITE,
                    )
                } else {
                    (
                        "key",
                        teal,
                        "Doldur",
                        "Reddet",
                        teal,
                        Color::new(17, 94, 89, 255),
                        Color::WHITE,
                    )
                }
            }
            AutofillBannerMode::PromptUnlockVault { .. } => (
                "lock",
                if palette.is_dark {
                    Color::new(251, 191, 36, 255)
                } else {
                    Color::new(180, 83, 9, 255)
                },
                "Kasayı Aç",
                "Kapat",
                Color::new(217, 119, 6, 255),
                Color::new(180, 83, 9, 255),
                Color::WHITE,
            ),
        };

    // Sol vektör ikonu
    let icon_size = 16.0 * scale;
    let icon_x = 14.0 * scale;
    let icon_y = by + (bh - icon_size) * 0.5;
    icons::draw_icon(pixmap, icon_name, icon_x, icon_y, icon_size, icon_color);

    // Sağ buton geometrileri
    let rects = AutofillBannerRects::compute(logical_width, banner_y);

    // Sol mesaj metni (ikon ile buton arasında sığdırılır)
    let text_x_logical = 38.0;
    let text_max_w_logical = (rects.primary_x - text_x_logical - 12.0).max(0.0);
    let font_size_logical = 12.5;
    let raw_msg = format_banner_message(mode);
    let fitted_msg = fit_text_to_width(&raw_msg, font_size_logical, text_max_w_logical);
    let text_y = by + (bh - 16.0 * scale) * 0.5;
    draw_ui_text(
        pixmap,
        &fitted_msg,
        text_x_logical * scale,
        text_y,
        text_max_w_logical * scale,
        font_size_logical * scale,
        text_color,
        TextAlign::Left,
    );

    // Primary buton ("Doldur" / "Kasayı Aç")
    let px = rects.primary_x * scale;
    let py = rects.primary_y * scale;
    let pw = rects.primary_w * scale;
    let ph = rects.primary_h * scale;
    let btn_r = 6.0 * scale;
    let p_fill = if hovered_hit == Some(AutofillBannerHit::PrimaryAction) {
        primary_hover_bg
    } else {
        primary_bg
    };
    fill_rounded_rect(pixmap, px, py, pw, ph, btn_r, p_fill);
    draw_ui_text(
        pixmap,
        primary_label,
        px,
        py + (ph - 14.0 * scale) * 0.5,
        pw,
        12.0 * scale,
        primary_fg,
        TextAlign::Center,
    );

    // Dismiss buton ("Reddet" / "Kapat")
    let dx = rects.dismiss_x * scale;
    let dy = rects.dismiss_y * scale;
    let dw = rects.dismiss_w * scale;
    let dh = rects.dismiss_h * scale;
    let d_fill = if hovered_hit == Some(AutofillBannerHit::Dismiss) {
        dismiss_hover
    } else {
        dismiss_bg
    };
    fill_rounded_rect(pixmap, dx, dy, dw, dh, btn_r, d_fill);
    stroke_rounded_rect(pixmap, dx, dy, dw, dh, btn_r, 1.0 * scale, dismiss_border);
    draw_ui_text(
        pixmap,
        dismiss_label,
        dx,
        dy + (dh - 14.0 * scale) * 0.5,
        dw,
        12.0 * scale,
        dismiss_fg,
        TextAlign::Center,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rects_do_not_overlap_at_800px_and_1200px() {
        for width in [800.0, 1200.0] {
            let rects = AutofillBannerRects::compute(width, 93.0);
            assert!(rects.primary_x >= 0.0);
            assert!(rects.primary_x + rects.primary_w < rects.dismiss_x);
            assert!(rects.dismiss_x + rects.dismiss_w <= width);
            assert!(rects.primary_y >= 93.0);
            assert!(rects.primary_y + rects.primary_h <= 93.0 + AUTOFILL_BANNER_HEIGHT);
            assert!(rects.dismiss_y >= 93.0);
            assert!(rects.dismiss_y + rects.dismiss_h <= 93.0 + AUTOFILL_BANNER_HEIGHT);
        }
    }

    #[test]
    fn rects_do_not_overlap_on_narrow_widths() {
        for width in [100.0, 120.0, 160.0, 183.0] {
            let rects = AutofillBannerRects::compute(width, 93.0);
            assert!(
                rects.primary_x >= 0.0,
                "width={width}: primary_x={}",
                rects.primary_x
            );
            assert!(
                rects.primary_x + rects.primary_w < rects.dismiss_x,
                "width={width}: primary right {} overlaps dismiss_x {}",
                rects.primary_x + rects.primary_w,
                rects.dismiss_x
            );
            assert!(
                rects.dismiss_x + rects.dismiss_w <= width + 0.01,
                "width={width}: dismiss right {} exceeds width",
                rects.dismiss_x + rects.dismiss_w
            );
        }
    }

    #[test]
    fn hit_test_detects_primary_dismiss_and_none() {
        let width = 1000.0;
        let banner_y = 93.0;
        let rects = AutofillBannerRects::compute(width, banner_y);

        assert_eq!(
            hit_test(
                rects.primary_x + rects.primary_w * 0.5,
                rects.primary_y + rects.primary_h * 0.5,
                width,
                banner_y
            ),
            Some(AutofillBannerHit::PrimaryAction)
        );
        assert_eq!(
            hit_test(
                rects.dismiss_x + rects.dismiss_w * 0.5,
                rects.dismiss_y + rects.dismiss_h * 0.5,
                width,
                banner_y
            ),
            Some(AutofillBannerHit::Dismiss)
        );
        // Metin alanı / boş alan
        assert_eq!(hit_test(120.0, banner_y + 18.0, width, banner_y), None);
        // Banner dışı (üst / alt)
        assert_eq!(
            hit_test(rects.primary_x + 5.0, banner_y - 1.0, width, banner_y),
            None
        );
        assert_eq!(
            hit_test(
                rects.primary_x + 5.0,
                banner_y + AUTOFILL_BANNER_HEIGHT + 1.0,
                width,
                banner_y
            ),
            None
        );
    }

    #[test]
    fn draw_autofill_banner_renders_prompt_credentials_pixels() {
        let mut pixmap = Pixmap::new(800, 140).expect("pixmap");
        let mode = AutofillBannerMode::PromptCredentials {
            tab_id: 1,
            origin: "https://example.com".to_string(),
            username_preview: "kutay@example.com".to_string(),
            credential_count: 2,
        };
        draw_autofill_banner(
            &mut pixmap,
            800,
            93.0,
            &mode,
            Some(AutofillBannerHit::PrimaryAction),
            1.0,
            800.0,
            &crate::theme::ThemePalette::light(),
        );
        let non_transparent = pixmap.data().chunks_exact(4).filter(|p| p[3] > 0).count();
        assert!(
            non_transparent > 800 * 30,
            "expected banner to fill pixels, got {non_transparent}"
        );
        // Soldaki 3px teal vurgu şeridi (#0f766e)
        let idx = (100 * 800 + 1) * 4;
        assert_eq!(pixmap.data()[idx], 15);
        assert_eq!(pixmap.data()[idx + 1], 118);
        assert_eq!(pixmap.data()[idx + 2], 110);
    }

    #[test]
    fn draw_autofill_banner_renders_unlock_vault_pixels() {
        let mut pixmap = Pixmap::new(800, 140).expect("pixmap");
        let mode = AutofillBannerMode::PromptUnlockVault {
            tab_id: 2,
            origin: "https://bank.example".to_string(),
        };
        draw_autofill_banner(
            &mut pixmap,
            800,
            93.0,
            &mode,
            Some(AutofillBannerHit::Dismiss),
            1.0,
            800.0,
            &crate::theme::ThemePalette::dark(),
        );
        let non_transparent = pixmap.data().chunks_exact(4).filter(|p| p[3] > 0).count();
        assert!(
            non_transparent > 800 * 30,
            "expected unlock banner to fill pixels, got {non_transparent}"
        );
    }

    #[test]
    fn fit_text_to_width_truncates_long_message_with_ellipsis() {
        let long = "OxiVault: https://very-long-subdomain.example.com — very.long.username@example.com (12 kayıt)";
        let fitted = fit_text_to_width(long, 12.5, 160.0);
        assert!(fitted.ends_with('…'));
        assert!(crate::render::measure_ui_text_width(&fitted, 12.5) <= 160.0 + 1.0);
    }

    #[test]
    fn fit_text_to_width_keeps_short_message_intact() {
        let short = "OxiVault: https://a.com";
        let fitted = fit_text_to_width(short, 12.5, 600.0);
        assert_eq!(fitted, short);
    }
}
