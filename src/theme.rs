//! Tema modu, renk token paleti, Windows sistem koyu mod algılama ve WCAG kontrast yardımcıları.

use crate::types::Color;
use serde::{Deserialize, Serialize};

/// Kullanıcı tarafından seçilebilen arayüz tema modu.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeMode {
    /// Kalıcılık ve ayar anahtarı için kanonik İngilizce dize karşılığı.
    pub fn as_str(&self) -> &'static str {
        match self {
            ThemeMode::System => "system",
            ThemeMode::Light => "light",
            ThemeMode::Dark => "dark",
        }
    }

    /// Bilinmeyen veya esnek girdileri güvenli biçimde `ThemeMode`'a dönüştürür.
    pub fn from_str_lossy(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "light" | "acik" | "açık" => ThemeMode::Light,
            "dark" | "koyu" => ThemeMode::Dark,
            _ => ThemeMode::System,
        }
    }

    /// Arayüzde gösterilen Türkçe etiket.
    pub fn label_tr(&self) -> &'static str {
        match self {
            ThemeMode::System => "Sistem",
            ThemeMode::Light => "Açık",
            ThemeMode::Dark => "Koyu",
        }
    }
}

/// Tarayıcı chrome yüzeyi için tam renk token seti.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemePalette {
    pub is_dark: bool,
    pub tab_strip_bg: Color,
    pub active_tab_bg: Color,
    pub inactive_tab_hover: Color,
    pub tab_divider: Color,
    pub toolbar_bg: Color,
    pub toolbar_border: Color,
    pub url_bar_bg: Color,
    pub url_bar_border: Color,
    pub url_bar_focus_border: Color,
    pub text_primary: Color,
    pub text_secondary: Color,
    pub text_muted: Color,
    pub icon_default: Color,
    pub icon_muted: Color,
    pub accent: Color,
    pub accent_soft: Color,
    pub popup_bg: Color,
    pub popup_card_bg: Color,
    pub popup_border: Color,
    pub popup_hover_bg: Color,
    pub btn_hover_bg: Color,
    pub btn_pressed_bg: Color,
    pub danger: Color,
    pub success: Color,
    pub incognito_strip_bg: Color,
    pub incognito_tab_bg: Color,
}

impl ThemePalette {
    /// Açık (Windows 11 / Chrome Refresh uyumlu) renk paleti.
    pub const fn light() -> Self {
        Self {
            is_dark: false,
            tab_strip_bg: Color::new(223, 227, 235, 255),
            active_tab_bg: Color::new(255, 255, 255, 255),
            inactive_tab_hover: Color::new(209, 214, 224, 255),
            tab_divider: Color::new(188, 194, 204, 255),
            toolbar_bg: Color::new(255, 255, 255, 255),
            toolbar_border: Color::new(225, 227, 232, 255),
            url_bar_bg: Color::new(237, 242, 250, 255),
            url_bar_border: Color::new(216, 220, 227, 255),
            url_bar_focus_border: Color::new(26, 115, 232, 255),
            text_primary: Color::new(31, 31, 31, 255),
            text_secondary: Color::new(71, 75, 82, 255),
            text_muted: Color::new(95, 99, 104, 255),
            icon_default: Color::new(71, 75, 82, 255),
            icon_muted: Color::new(95, 99, 104, 255),
            accent: Color::new(26, 115, 232, 255),
            accent_soft: Color::new(232, 240, 254, 255),
            popup_bg: Color::new(248, 250, 253, 255),
            popup_card_bg: Color::new(255, 255, 255, 255),
            popup_border: Color::new(218, 220, 224, 255),
            popup_hover_bg: Color::new(237, 242, 250, 255),
            btn_hover_bg: Color::new(207, 212, 221, 255),
            btn_pressed_bg: Color::new(190, 197, 210, 255),
            danger: Color::new(217, 48, 37, 255),
            success: Color::new(30, 142, 62, 255),
            incognito_strip_bg: Color::new(27, 31, 39, 255),
            incognito_tab_bg: Color::new(43, 49, 60, 255),
        }
    }

    /// Koyu renk paleti.
    pub const fn dark() -> Self {
        Self {
            is_dark: true,
            tab_strip_bg: Color::new(32, 33, 36, 255),
            active_tab_bg: Color::new(53, 54, 58, 255),
            inactive_tab_hover: Color::new(45, 46, 49, 255),
            tab_divider: Color::new(74, 77, 82, 255),
            toolbar_bg: Color::new(53, 54, 58, 255),
            toolbar_border: Color::new(68, 71, 75, 255),
            url_bar_bg: Color::new(32, 33, 36, 255),
            url_bar_border: Color::new(74, 77, 82, 255),
            url_bar_focus_border: Color::new(138, 180, 248, 255),
            text_primary: Color::new(232, 234, 237, 255),
            text_secondary: Color::new(189, 193, 198, 255),
            text_muted: Color::new(154, 160, 166, 255),
            icon_default: Color::new(232, 234, 237, 255),
            icon_muted: Color::new(154, 160, 166, 255),
            accent: Color::new(138, 180, 248, 255),
            accent_soft: Color::new(43, 63, 94, 255),
            popup_bg: Color::new(36, 37, 40, 255),
            popup_card_bg: Color::new(47, 49, 54, 255),
            popup_border: Color::new(68, 71, 75, 255),
            popup_hover_bg: Color::new(60, 64, 67, 255),
            btn_hover_bg: Color::new(74, 77, 82, 255),
            btn_pressed_bg: Color::new(92, 96, 102, 255),
            danger: Color::new(242, 139, 130, 255),
            success: Color::new(129, 201, 149, 255),
            incognito_strip_bg: Color::new(27, 31, 39, 255),
            incognito_tab_bg: Color::new(43, 49, 60, 255),
        }
    }

    /// Seçilen tema modu ve gizli sekme durumuna göre nihai paleti çözümler.
    /// Gizli sekme açıkken her zaman koyu arduvaz/çivit tonlu gizli palet kullanılır.
    pub fn resolve(mode: ThemeMode, incognito: bool) -> Self {
        if incognito {
            let mut p = Self::dark();
            p.tab_strip_bg = p.incognito_strip_bg;
            p.active_tab_bg = p.incognito_tab_bg;
            p.inactive_tab_hover = Color::new(36, 41, 51, 255);
            p.tab_divider = Color::new(62, 70, 86, 255);
            p.toolbar_bg = p.incognito_tab_bg;
            p.toolbar_border = Color::new(60, 68, 84, 255);
            p.url_bar_bg = Color::new(23, 26, 33, 255);
            p.url_bar_border = Color::new(64, 72, 90, 255);
            p.url_bar_focus_border = Color::new(168, 199, 250, 255);
            p.accent = Color::new(168, 199, 250, 255);
            p.accent_soft = Color::new(44, 54, 78, 255);
            p.popup_bg = Color::new(25, 29, 36, 255);
            p.popup_card_bg = Color::new(36, 41, 51, 255);
            p.popup_border = Color::new(60, 68, 84, 255);
            p.popup_hover_bg = Color::new(50, 58, 72, 255);
            p.btn_hover_bg = Color::new(60, 69, 86, 255);
            p.btn_pressed_bg = Color::new(75, 86, 107, 255);
            return p;
        }
        match mode {
            ThemeMode::Light => Self::light(),
            ThemeMode::Dark => Self::dark(),
            ThemeMode::System => {
                if detect_system_dark_mode() {
                    Self::dark()
                } else {
                    Self::light()
                }
            }
        }
    }
}

/// İşletim sisteminin koyu uygulama teması tercihini salt-okunur sorgular.
/// Windows'ta `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme`
/// DWORD değerini `RegGetValueW` ile okur (kayıt defterine asla yazmaz).
pub fn detect_system_dark_mode() -> bool {
    #[cfg(windows)]
    {
        #[link(name = "advapi32")]
        extern "system" {
            fn RegGetValueW(
                hkey: *mut core::ffi::c_void,
                lp_sub_key: *const u16,
                lp_value: *const u16,
                dw_flags: u32,
                pdw_type: *mut u32,
                pv_data: *mut core::ffi::c_void,
                pcb_data: *mut u32,
            ) -> i32;
        }

        // Win64'te HKEY_CURRENT_USER = (HKEY)(LONG_PTR)(LONG)0x80000001 -> işaret uzatmalı olmalı.
        const HKEY_CURRENT_USER_RAW: isize = 0x8000_0001_u32 as i32 as isize;
        const RRF_RT_REG_DWORD: u32 = 0x0000_0010;
        const ERROR_SUCCESS: i32 = 0;

        let subkey: Vec<u16> =
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"
                .encode_utf16()
                .chain(core::iter::once(0))
                .collect();
        let value_name: Vec<u16> = "AppsUseLightTheme"
            .encode_utf16()
            .chain(core::iter::once(0))
            .collect();

        let mut data: u32 = 1;
        let mut size: u32 = core::mem::size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER_RAW as *mut core::ffi::c_void,
                subkey.as_ptr(),
                value_name.as_ptr(),
                RRF_RT_REG_DWORD,
                core::ptr::null_mut(),
                (&mut data as *mut u32).cast(),
                &mut size,
            )
        };
        if status == ERROR_SUCCESS && size == core::mem::size_of::<u32>() as u32 {
            return data == 0;
        }
        false
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn srgb_to_linear(channel: f32) -> f32 {
    let c = channel.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// WCAG 2.1 bağıl parlaklık (relative luminance) değeri (`0.0..=1.0`).
pub fn relative_luminance(c: Color) -> f32 {
    0.2126 * srgb_to_linear(c.r) + 0.7152 * srgb_to_linear(c.g) + 0.0722 * srgb_to_linear(c.b)
}

/// İki renk arasındaki WCAG 2.1 kontrast oranı (`1.0..=21.0`).
pub fn contrast_ratio(a: Color, b: Color) -> f32 {
    let la = relative_luminance(a);
    let lb = relative_luminance(b);
    let lighter = la.max(lb);
    let darker = la.min(lb);
    (lighter + 0.05) / (darker + 0.05)
}

/// Verilen arka plan üzerinde daha yüksek kontrast veren metin rengini (koyu/açık) seçer.
pub fn contrast_text_on(bg: Color) -> Color {
    let dark_ink = Color::new(20, 22, 26, 255);
    let light_ink = Color::WHITE;
    if contrast_ratio(dark_ink, bg) >= contrast_ratio(light_ink, bg) {
        dark_ink
    } else {
        light_ink
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_mode_default_and_serde_roundtrip() {
        assert_eq!(ThemeMode::default(), ThemeMode::System);
        for mode in [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark] {
            let json = serde_json::to_string(&mode).expect("serialize");
            let parsed: ThemeMode = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(parsed, mode);
        }
    }

    #[test]
    fn theme_mode_str_and_label_roundtrip() {
        assert_eq!(ThemeMode::System.as_str(), "system");
        assert_eq!(ThemeMode::Light.as_str(), "light");
        assert_eq!(ThemeMode::Dark.as_str(), "dark");

        assert_eq!(ThemeMode::System.label_tr(), "Sistem");
        assert_eq!(ThemeMode::Light.label_tr(), "Açık");
        assert_eq!(ThemeMode::Dark.label_tr(), "Koyu");

        for mode in [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark] {
            assert_eq!(ThemeMode::from_str_lossy(mode.as_str()), mode);
        }
        assert_eq!(ThemeMode::from_str_lossy("  DARK "), ThemeMode::Dark);
        assert_eq!(ThemeMode::from_str_lossy("koyu"), ThemeMode::Dark);
        assert_eq!(ThemeMode::from_str_lossy("Açık"), ThemeMode::Light);
        assert_eq!(ThemeMode::from_str_lossy("acik"), ThemeMode::Light);
        assert_eq!(ThemeMode::from_str_lossy("unknown-value"), ThemeMode::System);
    }

    #[test]
    fn wcag_contrast_helpers_match_extremes() {
        let ratio = contrast_ratio(Color::BLACK, Color::WHITE);
        assert!((ratio - 21.0).abs() < 0.01, "siyah-beyaz oran 21 olmalı: {ratio}");
        let same = contrast_ratio(Color::GRAY, Color::GRAY);
        assert!((same - 1.0).abs() < 0.001, "aynı renk oran 1 olmalı: {same}");
        assert!((relative_luminance(Color::BLACK)).abs() < 0.0001);
        assert!((relative_luminance(Color::WHITE) - 1.0).abs() < 0.0001);
    }

    #[test]
    fn palettes_meet_wcag_aa_contrast() {
        let cases = [
            ("light", ThemePalette::resolve(ThemeMode::Light, false)),
            ("dark", ThemePalette::resolve(ThemeMode::Dark, false)),
            ("incognito-light", ThemePalette::resolve(ThemeMode::Light, true)),
            ("incognito-dark", ThemePalette::resolve(ThemeMode::Dark, true)),
            ("incognito-system", ThemePalette::resolve(ThemeMode::System, true)),
        ];

        for (name, p) in cases {
            let r_toolbar = contrast_ratio(p.text_primary, p.toolbar_bg);
            let r_tab = contrast_ratio(p.text_primary, p.active_tab_bg);
            let r_popup = contrast_ratio(p.text_primary, p.popup_card_bg);
            assert!(
                r_toolbar >= 4.5,
                "{name}: text_primary vs toolbar_bg kontrastı {r_toolbar:.2} < 4.5"
            );
            assert!(
                r_tab >= 4.5,
                "{name}: text_primary vs active_tab_bg kontrastı {r_tab:.2} < 4.5"
            );
            assert!(
                r_popup >= 4.5,
                "{name}: text_primary vs popup_card_bg kontrastı {r_popup:.2} < 4.5"
            );
            let r_badge = contrast_ratio(contrast_text_on(p.accent), p.accent);
            assert!(
                r_badge >= 4.5,
                "{name}: accent rozet kontrastı {r_badge:.2} < 4.5"
            );
            let r_pressed = contrast_ratio(p.text_primary, p.btn_pressed_bg);
            assert!(
                r_pressed >= 4.5,
                "{name}: text_primary vs btn_pressed_bg kontrastı {r_pressed:.2} < 4.5"
            );
        }

        assert!(!ThemePalette::resolve(ThemeMode::Light, false).is_dark);
        assert!(ThemePalette::resolve(ThemeMode::Dark, false).is_dark);
        assert!(ThemePalette::resolve(ThemeMode::Light, true).is_dark);
    }
}
