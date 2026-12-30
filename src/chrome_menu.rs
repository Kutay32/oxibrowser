//! Chrome tarzı sağa hizalı açılır menü (floating popup) ve Bookmarks Bar modülü.

use crate::browser::Bookmark;
use crate::icons;
use crate::render::{fill_rounded_rect, fill_solid_rect, fit_text_exact, stroke_rounded_rect};
use crate::types::{Color, TextAlign};
use tiny_skia::Pixmap;

pub const POPUP_MENU_WIDTH: f32 = 304.0;
pub const BOOKMARKS_BAR_HEIGHT: f32 = 30.0;
const MAX_BOOKMARKS_BAR_ITEMS: usize = 8;

const PAD_X: f32 = 12.0;
const CARD_W: f32 = POPUP_MENU_WIDTH - PAD_X * 2.0;
const TILE_Y: f32 = 10.0;
const TILE_H: f32 = 52.0;
const TILE_GAP: f32 = 8.0;
const PROFILE_LABEL_Y: f32 = TILE_Y + TILE_H + 10.0;
const PROFILE_CARD_Y: f32 = PROFILE_LABEL_Y + 18.0;
const PROFILE_CARD_H: f32 = 44.0;
const GROUP1_Y: f32 = PROFILE_CARD_Y + PROFILE_CARD_H + 8.0;
const ROW_H: f32 = 31.0;
const GROUP1_H: f32 = 6.0 * ROW_H;
const TOOLS_LABEL_Y: f32 = GROUP1_Y + GROUP1_H + 10.0;
const ZOOM_CARD_Y: f32 = TOOLS_LABEL_Y + 18.0;
const ZOOM_CARD_H: f32 = 38.0;
const SNAP_ROW_Y: f32 = ZOOM_CARD_Y + ZOOM_CARD_H + 6.0;
const SNAP_ROW_H: f32 = 30.0;
const VIEW_ROW_Y: f32 = SNAP_ROW_Y + SNAP_ROW_H + 6.0;
const VIEW_ROW_H: f32 = 30.0;
const PALETTE_ROW_Y: f32 = VIEW_ROW_Y + VIEW_ROW_H + 6.0;
const PALETTE_ROW_H: f32 = 30.0;
const GROUP2_Y: f32 = PALETTE_ROW_Y + PALETTE_ROW_H + 6.0;
const GROUP2_H: f32 = 6.0 * ROW_H;
const FOOTER_DIVIDER_Y: f32 = GROUP2_Y + GROUP2_H + 8.0;
const FOOTER_Y: f32 = FOOTER_DIVIDER_Y + 4.0;
const FOOTER_H: f32 = 34.0;
pub const POPUP_MENU_HEIGHT: f32 = FOOTER_Y + FOOTER_H + 6.0;

/// Bookmarks Bar için izinli URL şemaları (`javascript:` / `data:` engellenir).
pub fn is_safe_bookmark_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("about:")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    NewTab,
    ReopenClosedTab,
    IncognitoTab,
    Profile,
    Vault,
    History,
    Downloads,
    BookmarksBarToggle,
    Extensions,
    ClearData,
    ZoomOut,
    ZoomReset,
    ZoomIn,
    Fullscreen,
    SnapLeft,
    SnapRight,
    ToggleTheme,
    ToggleVerticalTabs,
    ToggleSplitView,
    TogglePinTab,
    CommandPalette,
    Find,
    Security,
    Shield,
    Performance,
    Cookies,
    Exit,
    Settings,
    About,
}

#[derive(Debug, Clone)]
pub struct MenuPopupState {
    pub user_display_name: String,
    pub user_avatar_color: u32,
    pub user_signed_in: bool,
    pub zoom_percent: u16,
    pub bookmarks_bar_open: bool,
    pub theme_mode: crate::theme::ThemeMode,
    pub vertical_tabs: bool,
    pub split_view_active: bool,
    pub active_tab_pinned: bool,
    pub active_download_count: usize,
    pub overflow_quick_actions: Vec<crate::navbar::QuickAction>,
    pub hovered: Option<MenuAction>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MenuHitRect {
    pub action: MenuAction,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

const TOP_TILES: &[(MenuAction, &str, &str)] = &[
    (MenuAction::NewTab, "plus", "Yeni sekme"),
    (MenuAction::ReopenClosedTab, "restore", "Geri aç"),
    (MenuAction::IncognitoTab, "incognito", "Gizli mod"),
];

const GROUP1_ROWS: &[(MenuAction, &str, &str, &str, bool)] = &[
    (MenuAction::Vault, "key", "OxiVault Şifre Kasası", "", true),
    (MenuAction::History, "history", "Geçmiş", "Ctrl+Y", false),
    (MenuAction::Downloads, "download", "İndirilenler", "Ctrl+J", false),
    (MenuAction::BookmarksBarToggle, "star_outline", "Yer imleri çubuğu", "", false),
    (MenuAction::Extensions, "extension", "Uzantılar", "", true),
    (MenuAction::ClearData, "delete", "Tarama verilerini sil", "Ctrl+Alt+Del", false),
];

const GROUP2_ROWS: &[(MenuAction, &str, &str, &str, bool)] = &[
    (MenuAction::TogglePinTab, "pin", "Sekmeyi sabitle", "", false),
    (MenuAction::Find, "search", "Sayfada bul", "Ctrl+F", false),
    (MenuAction::Security, "lock", "Güvenlik ve TLS", "", true),
    (MenuAction::Shield, "shield", "OxiShield Kalkanı", "", true),
    (MenuAction::Performance, "speed", "Performans", "", true),
    (MenuAction::Cookies, "cookie", "Çerez yönetimi", "", true),
];

const FOOTER_ITEMS: &[(MenuAction, &str, &str)] = &[
    (MenuAction::Exit, "logout", "Çıkış"),
    (MenuAction::Settings, "settings", "Ayarlar"),
    (MenuAction::About, "info", "Hakkında"),
];

/// Açılır menüdeki tüm tıklanabilir bölgeleri (çizim ve hit-test tek kaynak) döndürür.
pub fn keyboard_action(current: Option<MenuAction>, forward: bool) -> Option<MenuAction> {
    let rects = popup_hit_rects();
    let len = rects.len();
    if len == 0 { return None; }
    let index = match rects.iter().position(|r| Some(r.action) == current) {
        Some(index) if forward => (index + 1) % len,
        Some(index) => (index + len - 1) % len,
        None if forward => 0,
        None => len - 1,
    };
    Some(rects[index].action)
}

pub fn popup_hit_rects() -> Vec<MenuHitRect> {
    let mut rects = Vec::with_capacity(24);

    // Üst 3 hızlı işlem kartı
    let tile_w = (CARD_W - TILE_GAP * 2.0) / 3.0;
    for (i, &(action, _, _)) in TOP_TILES.iter().enumerate() {
        rects.push(MenuHitRect {
            action,
            x: PAD_X + i as f32 * (tile_w + TILE_GAP),
            y: TILE_Y,
            w: tile_w,
            h: TILE_H,
        });
    }

    // Profil kartı
    rects.push(MenuHitRect {
        action: MenuAction::Profile,
        x: PAD_X,
        y: PROFILE_CARD_Y,
        w: CARD_W,
        h: PROFILE_CARD_H,
    });

    // Grup 1 (Şifreler, Geçmiş, İndirilenler, Yer imleri, Uzantılar, Temizle)
    for (i, &(action, _, _, _, _)) in GROUP1_ROWS.iter().enumerate() {
        rects.push(MenuHitRect {
            action,
            x: PAD_X,
            y: GROUP1_Y + i as f32 * ROW_H,
            w: CARD_W,
            h: ROW_H,
        });
    }

    // Yakınlaştır satırı (−, %100, +, tam ekran)
    let zoom_btn_y = ZOOM_CARD_Y + (ZOOM_CARD_H - 28.0) * 0.5;
    let zoom_btn_h = 28.0;
    let fs_x = PAD_X + CARD_W - 10.0 - 28.0;
    let plus_x = fs_x - 6.0 - 28.0;
    let pct_w = 46.0;
    let pct_x = plus_x - 2.0 - pct_w;
    let minus_x = pct_x - 2.0 - 28.0;
    rects.push(MenuHitRect {
        action: MenuAction::ZoomOut,
        x: minus_x,
        y: zoom_btn_y,
        w: 28.0,
        h: zoom_btn_h,
    });
    rects.push(MenuHitRect {
        action: MenuAction::ZoomReset,
        x: pct_x,
        y: zoom_btn_y,
        w: pct_w,
        h: zoom_btn_h,
    });
    rects.push(MenuHitRect {
        action: MenuAction::ZoomIn,
        x: plus_x,
        y: zoom_btn_y,
        w: 28.0,
        h: zoom_btn_h,
    });
    rects.push(MenuHitRect {
        action: MenuAction::Fullscreen,
        x: fs_x,
        y: zoom_btn_y,
        w: 28.0,
        h: zoom_btn_h,
    });

    // Pencereyi sola / sağa yasla (görev çubuğunu kapatmadan)
    let snap_gap = 6.0;
    let snap_w = (CARD_W - snap_gap) * 0.5;
    rects.push(MenuHitRect {
        action: MenuAction::SnapLeft,
        x: PAD_X,
        y: SNAP_ROW_Y,
        w: snap_w,
        h: SNAP_ROW_H,
    });
    rects.push(MenuHitRect {
        action: MenuAction::SnapRight,
        x: PAD_X + snap_w + snap_gap,
        y: SNAP_ROW_Y,
        w: snap_w,
        h: SNAP_ROW_H,
    });

    // Görünüm hızlı satırı (Tema + Dikey sekmeler)
    rects.push(MenuHitRect {
        action: MenuAction::ToggleTheme,
        x: PAD_X,
        y: VIEW_ROW_Y,
        w: snap_w,
        h: VIEW_ROW_H,
    });
    rects.push(MenuHitRect {
        action: MenuAction::ToggleVerticalTabs,
        x: PAD_X + snap_w + snap_gap,
        y: VIEW_ROW_Y,
        w: snap_w,
        h: VIEW_ROW_H,
    });

    // Bölünmüş görünüm + Komut paleti satırı
    rects.push(MenuHitRect {
        action: MenuAction::ToggleSplitView,
        x: PAD_X,
        y: PALETTE_ROW_Y,
        w: snap_w,
        h: PALETTE_ROW_H,
    });
    rects.push(MenuHitRect {
        action: MenuAction::CommandPalette,
        x: PAD_X + snap_w + snap_gap,
        y: PALETTE_ROW_Y,
        w: snap_w,
        h: PALETTE_ROW_H,
    });

    // Grup 2 (Bul, Güvenlik, Kalkan, Performans, Çerezler)
    for (i, &(action, _, _, _, _)) in GROUP2_ROWS.iter().enumerate() {
        rects.push(MenuHitRect {
            action,
            x: PAD_X,
            y: GROUP2_Y + i as f32 * ROW_H,
            w: CARD_W,
            h: ROW_H,
        });
    }

    // Alt çubuk (Çıkış, Ayarlar, Hakkında)
    let footer_w = CARD_W / 3.0;
    for (i, &(action, _, _)) in FOOTER_ITEMS.iter().enumerate() {
        rects.push(MenuHitRect {
            action,
            x: PAD_X + i as f32 * footer_w,
            y: FOOTER_Y,
            w: footer_w,
            h: FOOTER_H,
        });
    }

    rects
}

pub fn hit_test_popup(mx: f32, my: f32) -> Option<MenuAction> {
    if mx < 0.0 || my < 0.0 || mx >= POPUP_MENU_WIDTH || my >= POPUP_MENU_HEIGHT {
        return None;
    }
    popup_hit_rects()
        .into_iter()
        .find(|r| mx >= r.x && mx < r.x + r.w && my >= r.y && my < r.y + r.h)
        .map(|r| r.action)
}

fn color_from_rgb_u32(rgb: u32) -> Color {
    Color::new(
        ((rgb >> 16) & 0xFF) as u8,
        ((rgb >> 8) & 0xFF) as u8,
        (rgb & 0xFF) as u8,
        255,
    )
}

#[allow(clippy::too_many_arguments)]
fn draw_card(
    pixmap: &mut Pixmap,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    scale: f32,
    palette: &crate::theme::ThemePalette,
) {
    fill_rounded_rect(
        pixmap,
        x * scale,
        y * scale,
        w * scale,
        h * scale,
        radius * scale,
        palette.popup_card_bg,
    );
    stroke_rounded_rect(
        pixmap,
        x * scale,
        y * scale,
        w * scale,
        h * scale,
        radius * scale,
        1.0 * scale,
        palette.popup_border,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_row_icon_and_text(
    pixmap: &mut Pixmap,
    y: f32,
    icon_name: &str,
    label: &str,
    shortcut: &str,
    has_chevron: bool,
    is_hover: bool,
    toggle_pill: Option<bool>,
    scale: f32,
    palette: &crate::theme::ThemePalette,
) {
    let icon_color = palette.icon_default;
    let text_color = palette.text_primary;
    let muted_color = palette.text_muted;

    if is_hover {
        fill_rounded_rect(
            pixmap,
            (PAD_X + 4.0) * scale,
            (y + 3.0) * scale,
            (CARD_W - 8.0) * scale,
            (ROW_H - 6.0) * scale,
            8.0 * scale,
            palette.popup_hover_bg,
        );
        stroke_rounded_rect(
            pixmap,
            (PAD_X + 4.0) * scale,
            (y + 3.0) * scale,
            (CARD_W - 8.0) * scale,
            (ROW_H - 6.0) * scale,
            8.0 * scale,
            1.5 * scale,
            palette.url_bar_focus_border,
        );
    }

    if icon_name == "pin" {
        let cx = (PAD_X + 20.5) * scale;
        let cy = (y + ROW_H * 0.5) * scale;
        fill_rounded_rect(
            pixmap,
            cx - 4.5 * scale,
            cy - 5.5 * scale,
            9.0 * scale,
            3.0 * scale,
            1.5 * scale,
            icon_color,
        );
        fill_rounded_rect(
            pixmap,
            cx - 3.0 * scale,
            cy - 2.5 * scale,
            6.0 * scale,
            4.5 * scale,
            1.0 * scale,
            icon_color,
        );
        fill_rounded_rect(
            pixmap,
            cx - 0.9 * scale,
            cy + 2.0 * scale,
            1.8 * scale,
            4.5 * scale,
            0.9 * scale,
            icon_color,
        );
    } else {
        icons::draw_icon(
            pixmap,
            icon_name,
            (PAD_X + 12.0) * scale,
            (y + (ROW_H - 17.0) * 0.5) * scale,
            17.0 * scale,
            icon_color,
        );
    }

    let label_max_w = if toggle_pill.is_some() {
        165.0
    } else if !shortcut.is_empty() {
        148.0
    } else {
        210.0
    };
    let fitted = fit_text_exact(label, 12.0 * scale, label_max_w * scale);
    crate::render::draw_ui_text(
        pixmap,
        &fitted,
        (PAD_X + 39.0) * scale,
        (y + (ROW_H - 12.0) * 0.5) * scale,
        label_max_w * scale,
        12.0 * scale,
        text_color,
        TextAlign::Left,
    );

    if let Some(enabled) = toggle_pill {
        let pill_w = 46.0;
        let pill_h = 20.0;
        let pill_x = PAD_X + CARD_W - 12.0 - pill_w;
        let pill_y = y + (ROW_H - pill_h) * 0.5;
        let (bg, fg, txt) = if enabled {
            (palette.accent_soft, palette.accent, "Açık")
        } else {
            (palette.popup_hover_bg, muted_color, "Kapalı")
        };
        fill_rounded_rect(
            pixmap,
            pill_x * scale,
            pill_y * scale,
            pill_w * scale,
            pill_h * scale,
            10.0 * scale,
            bg,
        );
        crate::render::draw_ui_text(
            pixmap,
            txt,
            pill_x * scale,
            (pill_y + 4.5) * scale,
            pill_w * scale,
            10.5 * scale,
            fg,
            TextAlign::Center,
        );
    } else if !shortcut.is_empty() {
        crate::render::draw_ui_text(
            pixmap,
            shortcut,
            (PAD_X + CARD_W - 96.0) * scale,
            (y + (ROW_H - 10.5) * 0.5) * scale,
            84.0 * scale,
            10.5 * scale,
            muted_color,
            TextAlign::Right,
        );
    } else if has_chevron {
        icons::draw_icon(
            pixmap,
            "chevron_right",
            (PAD_X + CARD_W - 26.0) * scale,
            (y + (ROW_H - 16.0) * 0.5) * scale,
            16.0 * scale,
            muted_color,
        );
    }
}

/// Chrome tarzı sağa hizalı açılır menüyü çizer.
pub fn draw_popup_menu(
    pixmap: &mut Pixmap,
    width: u32,
    height: u32,
    state: &MenuPopupState,
    scale: f32,
    palette: &crate::theme::ThemePalette,
) {
    let bg_surface = palette.popup_bg;
    let border_outer = palette.popup_border;
    let section_color = palette.text_secondary;
    let text_color = palette.text_primary;
    let muted_color = palette.text_muted;

    fill_solid_rect(pixmap, 0.0, 0.0, width as f32, height as f32, bg_surface);

    // 1. Üst hızlı işlem kartları
    let tile_w = (CARD_W - TILE_GAP * 2.0) / 3.0;
    for (i, &(action, icon_name, label)) in TOP_TILES.iter().enumerate() {
        let tx = PAD_X + i as f32 * (tile_w + TILE_GAP);
        let is_hover = state.hovered == Some(action);
        fill_rounded_rect(
            pixmap,
            tx * scale,
            TILE_Y * scale,
            tile_w * scale,
            TILE_H * scale,
            11.0 * scale,
            if is_hover {
                palette.accent_soft
            } else {
                palette.popup_card_bg
            },
        );
        stroke_rounded_rect(
            pixmap,
            tx * scale,
            TILE_Y * scale,
            tile_w * scale,
            TILE_H * scale,
            11.0 * scale,
            1.0 * scale,
            if is_hover {
                palette.accent
            } else {
                palette.popup_border
            },
        );
        icons::draw_icon(
            pixmap,
            icon_name,
            (tx + (tile_w - 19.0) * 0.5) * scale,
            (TILE_Y + 10.0) * scale,
            19.0 * scale,
            text_color,
        );
        crate::render::draw_ui_text(
            pixmap,
            label,
            tx * scale,
            (TILE_Y + 34.0) * scale,
            tile_w * scale,
            10.5 * scale,
            text_color,
            TextAlign::Center,
        );
    }

    // 2. Profiliniz
    crate::render::draw_ui_text(
        pixmap,
        "Profiliniz",
        (PAD_X + 4.0) * scale,
        PROFILE_LABEL_Y * scale,
        CARD_W * scale,
        11.0 * scale,
        section_color,
        TextAlign::Left,
    );
    draw_card(pixmap, PAD_X, PROFILE_CARD_Y, CARD_W, PROFILE_CARD_H, 12.0, scale, palette);
    if state.hovered == Some(MenuAction::Profile) {
        fill_rounded_rect(
            pixmap,
            (PAD_X + 4.0) * scale,
            (PROFILE_CARD_Y + 4.0) * scale,
            (CARD_W - 8.0) * scale,
            (PROFILE_CARD_H - 8.0) * scale,
            9.0 * scale,
            palette.popup_hover_bg,
        );
    }
    let avatar_d = 26.0;
    let avatar_x = PAD_X + 12.0;
    let avatar_y = PROFILE_CARD_Y + (PROFILE_CARD_H - avatar_d) * 0.5;
    fill_rounded_rect(
        pixmap,
        avatar_x * scale,
        avatar_y * scale,
        avatar_d * scale,
        avatar_d * scale,
        (avatar_d * 0.5) * scale,
        color_from_rgb_u32(state.user_avatar_color),
    );
    let initial = state
        .user_display_name
        .chars()
        .next()
        .unwrap_or('K')
        .to_uppercase()
        .to_string();
    crate::render::draw_ui_text(
        pixmap,
        &initial,
        avatar_x * scale,
        (avatar_y + 7.0) * scale,
        avatar_d * scale,
        12.0 * scale,
        Color::new(255, 255, 255, 255),
        TextAlign::Center,
    );
    let disp_name = fit_text_exact(&state.user_display_name, 12.5 * scale, 108.0 * scale);
    crate::render::draw_ui_text(
        pixmap,
        &disp_name,
        (PAD_X + 46.0) * scale,
        (PROFILE_CARD_Y + 16.0) * scale,
        110.0 * scale,
        12.5 * scale,
        text_color,
        TextAlign::Left,
    );
    let (pill_txt, pill_bg, pill_fg, pill_w) = if state.user_signed_in {
        ("Oturum açıldı", palette.accent_soft, palette.accent, 82.0)
    } else {
        ("Misafir", palette.popup_hover_bg, muted_color, 54.0)
    };
    let pill_h = 20.0;
    let pill_x = PAD_X + CARD_W - 28.0 - pill_w;
    let pill_y = PROFILE_CARD_Y + (PROFILE_CARD_H - pill_h) * 0.5;
    fill_rounded_rect(
        pixmap,
        pill_x * scale,
        pill_y * scale,
        pill_w * scale,
        pill_h * scale,
        10.0 * scale,
        pill_bg,
    );
    crate::render::draw_ui_text(
        pixmap,
        pill_txt,
        pill_x * scale,
        (pill_y + 4.5) * scale,
        pill_w * scale,
        10.0 * scale,
        pill_fg,
        TextAlign::Center,
    );
    icons::draw_icon(
        pixmap,
        "chevron_right",
        (PAD_X + CARD_W - 24.0) * scale,
        (PROFILE_CARD_Y + 15.0) * scale,
        16.0 * scale,
        muted_color,
    );

    // 3. Grup 1 kartı
    let group1_h = GROUP1_H;
    draw_card(pixmap, PAD_X, GROUP1_Y, CARD_W, group1_h, 12.0, scale, palette);
    for (i, &(action, icon_name, label, shortcut, has_chevron)) in GROUP1_ROWS.iter().enumerate() {
        let toggle = if action == MenuAction::BookmarksBarToggle {
            Some(state.bookmarks_bar_open)
        } else {
            None
        };
        let dynamic_shortcut;
        let is_overflow = match action {
            MenuAction::Downloads => state
                .overflow_quick_actions
                .contains(&crate::navbar::QuickAction::Downloads),
            MenuAction::History => state
                .overflow_quick_actions
                .contains(&crate::navbar::QuickAction::History),
            _ => false,
        };
        let shown_shortcut = if action == MenuAction::Downloads && state.active_download_count > 0 {
            dynamic_shortcut = if is_overflow {
                format!("• {} aktif", state.active_download_count)
            } else {
                format!("{} aktif", state.active_download_count)
            };
            dynamic_shortcut.as_str()
        } else if is_overflow && !shortcut.is_empty() {
            dynamic_shortcut = format!("• {shortcut}");
            dynamic_shortcut.as_str()
        } else {
            shortcut
        };
        draw_row_icon_and_text(
            pixmap,
            GROUP1_Y + i as f32 * ROW_H,
            icon_name,
            label,
            shown_shortcut,
            has_chevron,
            state.hovered == Some(action),
            toggle,
            scale,
            palette,
        );
    }

    // 4. Araçlar ve işlemler
    crate::render::draw_ui_text(
        pixmap,
        "Araçlar ve işlemler",
        (PAD_X + 4.0) * scale,
        TOOLS_LABEL_Y * scale,
        CARD_W * scale,
        11.0 * scale,
        section_color,
        TextAlign::Left,
    );
    draw_card(pixmap, PAD_X, ZOOM_CARD_Y, CARD_W, ZOOM_CARD_H, 12.0, scale, palette);
    icons::draw_icon(
        pixmap,
        "search",
        (PAD_X + 12.0) * scale,
        (ZOOM_CARD_Y + (ZOOM_CARD_H - 17.0) * 0.5) * scale,
        17.0 * scale,
        section_color,
    );
    crate::render::draw_ui_text(
        pixmap,
        "Yakınlaştır",
        (PAD_X + 39.0) * scale,
        (ZOOM_CARD_Y + (ZOOM_CARD_H - 12.0) * 0.5) * scale,
        110.0 * scale,
        12.0 * scale,
        text_color,
        TextAlign::Left,
    );
    let zoom_btn_y = ZOOM_CARD_Y + (ZOOM_CARD_H - 28.0) * 0.5;
    let zoom_btn_h = 28.0;
    let fs_x = PAD_X + CARD_W - 10.0 - 28.0;
    let plus_x = fs_x - 6.0 - 28.0;
    let pct_w = 46.0;
    let pct_x = plus_x - 2.0 - pct_w;
    let minus_x = pct_x - 2.0 - 28.0;
    for (bx, action, icon_name) in [
        (minus_x, MenuAction::ZoomOut, "minus"),
        (plus_x, MenuAction::ZoomIn, "plus"),
        (fs_x, MenuAction::Fullscreen, "fullscreen"),
    ] {
        let hovered = state.hovered == Some(action);
        fill_rounded_rect(
            pixmap,
            bx * scale,
            zoom_btn_y * scale,
            28.0 * scale,
            zoom_btn_h * scale,
            14.0 * scale,
            if hovered {
                palette.btn_hover_bg
            } else {
                palette.popup_hover_bg
            },
        );
        icons::draw_icon(
            pixmap,
            icon_name,
            (bx + 6.0) * scale,
            (zoom_btn_y + 6.0) * scale,
            16.0 * scale,
            text_color,
        );
    }
    if state.hovered == Some(MenuAction::ZoomReset) {
        fill_rounded_rect(
            pixmap,
            pct_x * scale,
            zoom_btn_y * scale,
            pct_w * scale,
            zoom_btn_h * scale,
            8.0 * scale,
            palette.popup_hover_bg,
        );
    }
    crate::render::draw_ui_text(
        pixmap,
        &format!("%{}", state.zoom_percent),
        pct_x * scale,
        (zoom_btn_y + 8.0) * scale,
        pct_w * scale,
        11.5 * scale,
        text_color,
        TextAlign::Center,
    );

    // 4b. Pencereyi sola / sağa yasla, Tema/Dikey sekmeler ve Bölünmüş görünüm/Komut paleti
    let snap_gap = 6.0;
    let snap_w = (CARD_W - snap_gap) * 0.5;
    let theme_icon = if palette.is_dark { "dark_mode" } else { "light_mode" };
    let theme_label = format!("Tema: {}", state.theme_mode.label_tr());
    let quick_rows: &[(f32, f32, MenuAction, &str, &str, bool)] = &[
        (PAD_X, SNAP_ROW_Y, MenuAction::SnapLeft, "dock_left", "Sola yasla", false),
        (PAD_X + snap_w + snap_gap, SNAP_ROW_Y, MenuAction::SnapRight, "dock_right", "Sağa yasla", false),
        (PAD_X, VIEW_ROW_Y, MenuAction::ToggleTheme, theme_icon, theme_label.as_str(), false),
        (PAD_X + snap_w + snap_gap, VIEW_ROW_Y, MenuAction::ToggleVerticalTabs, "view_sidebar", "Dikey sekmeler", state.vertical_tabs),
        (PAD_X, PALETTE_ROW_Y, MenuAction::ToggleSplitView, "splitscreen", "Bölünmüş görünüm", state.split_view_active),
        (
            PAD_X + snap_w + snap_gap,
            PALETTE_ROW_Y,
            MenuAction::CommandPalette,
            "tab_search",
            if state
                .overflow_quick_actions
                .contains(&crate::navbar::QuickAction::TabSearch)
            {
                "• Sekme arama"
            } else {
                "Sekme arama"
            },
            state
                .overflow_quick_actions
                .contains(&crate::navbar::QuickAction::TabSearch),
        ),
    ];
    for &(sx, sy, action, icon_name, label, active) in quick_rows {
        let hovered = state.hovered == Some(action);
        fill_rounded_rect(
            pixmap,
            sx * scale,
            sy * scale,
            snap_w * scale,
            SNAP_ROW_H * scale,
            9.0 * scale,
            if hovered || active {
                palette.accent_soft
            } else {
                palette.popup_card_bg
            },
        );
        stroke_rounded_rect(
            pixmap,
            sx * scale,
            sy * scale,
            snap_w * scale,
            SNAP_ROW_H * scale,
            9.0 * scale,
            if hovered { 1.5 * scale } else { 1.0 * scale },
            if hovered {
                palette.url_bar_focus_border
            } else if active {
                palette.accent
            } else {
                palette.popup_border
            },
        );
        icons::draw_icon(
            pixmap,
            icon_name,
            (sx + 10.0) * scale,
            (sy + 7.5) * scale,
            15.0 * scale,
            if active { palette.accent } else { section_color },
        );
        let fitted = fit_text_exact(label, 11.0 * scale, (snap_w - 34.0) * scale);
        crate::render::draw_ui_text(
            pixmap,
            &fitted,
            (sx + 29.0) * scale,
            (sy + 9.0) * scale,
            (snap_w - 34.0) * scale,
            11.0 * scale,
            if active { palette.accent } else { text_color },
            TextAlign::Left,
        );
    }

    // 5. Grup 2 kartı
    let group2_h = GROUP2_H;
    draw_card(pixmap, PAD_X, GROUP2_Y, CARD_W, group2_h, 12.0, scale, palette);
    for (i, &(action, icon_name, label, shortcut, has_chevron)) in GROUP2_ROWS.iter().enumerate() {
        let toggle = if action == MenuAction::TogglePinTab {
            Some(state.active_tab_pinned)
        } else {
            None
        };
        draw_row_icon_and_text(
            pixmap,
            GROUP2_Y + i as f32 * ROW_H,
            icon_name,
            label,
            shortcut,
            has_chevron,
            state.hovered == Some(action),
            toggle,
            scale,
            palette,
        );
    }

    // 6. Alt çubuk (Çıkış | Ayarlar | Hakkında)
    fill_solid_rect(
        pixmap,
        0.0,
        FOOTER_DIVIDER_Y * scale,
        width as f32,
        1.0 * scale,
        palette.toolbar_border,
    );
    let footer_w = CARD_W / 3.0;
    for (i, &(action, icon_name, label)) in FOOTER_ITEMS.iter().enumerate() {
        let fx = PAD_X + i as f32 * footer_w;
        let is_hover = state.hovered == Some(action);
        let is_overflow_settings = action == MenuAction::Settings
            && state
                .overflow_quick_actions
                .contains(&crate::navbar::QuickAction::Settings);
        if is_hover || is_overflow_settings {
            fill_rounded_rect(
                pixmap,
                (fx + 2.0) * scale,
                (FOOTER_Y + 2.0) * scale,
                (footer_w - 4.0) * scale,
                (FOOTER_H - 4.0) * scale,
                8.0 * scale,
                if is_hover {
                    palette.popup_hover_bg
                } else {
                    palette.accent_soft
                },
            );
            stroke_rounded_rect(
                pixmap,
                (fx + 2.0) * scale,
                (FOOTER_Y + 2.0) * scale,
                (footer_w - 4.0) * scale,
                (FOOTER_H - 4.0) * scale,
                8.0 * scale,
                if is_hover { 1.5 * scale } else { 1.0 * scale },
                if is_hover {
                    palette.url_bar_focus_border
                } else {
                    palette.accent
                },
            );
        }
        let icon_x = fx + 10.0;
        icons::draw_icon(
            pixmap,
            icon_name,
            icon_x * scale,
            (FOOTER_Y + 9.0) * scale,
            16.0 * scale,
            section_color,
        );
        crate::render::draw_ui_text(
            pixmap,
            label,
            (icon_x + 20.0) * scale,
            (FOOTER_Y + 11.0) * scale,
            (footer_w - 32.0) * scale,
            11.5 * scale,
            text_color,
            TextAlign::Left,
        );
    }

    // İnce dış çerçeve
    stroke_rounded_rect(
        pixmap,
        0.5 * scale,
        0.5 * scale,
        (POPUP_MENU_WIDTH - 1.0) * scale,
        (POPUP_MENU_HEIGHT - 1.0) * scale,
        10.0 * scale,
        1.0 * scale,
        border_outer,
    );
}

/// Bookmarks Bar çip yerleşimini hesaplar: sabit `OxiVault` + en fazla 8 yer imi.
pub fn bookmarks_bar_items(
    bar_y: f32,
    logical_width: f32,
    bookmarks: &[Bookmark],
) -> Vec<(String, String, f32, f32, f32, f32)> {
    let pad_x = 12.0;
    let gap = 6.0;
    let chip_h = 22.0;
    let chip_y = bar_y + (BOOKMARKS_BAR_HEIGHT - chip_h) * 0.5;
    let right_limit = (logical_width - pad_x).max(pad_x + 40.0);

    let mut items: Vec<(String, String, f32, f32, f32, f32)> = Vec::new();
    let mut x = pad_x;

    // Sabit hızlı OxiVault çipi
    let vault_w = 78.0;
    if x + vault_w <= right_limit {
        items.push((
            "OxiVault".to_string(),
            "about:vault".to_string(),
            x,
            chip_y,
            vault_w,
            chip_h,
        ));
        x += vault_w + gap;
    }

    for bm in bookmarks
        .iter()
        .filter(|b| is_safe_bookmark_url(&b.url))
        .take(MAX_BOOKMARKS_BAR_ITEMS)
    {
        let label = if bm.title.trim().is_empty() {
            bm.url.trim().to_string()
        } else {
            bm.title.trim().to_string()
        };
        let char_count = label.chars().count().min(18) as f32;
        let w = (char_count * 7.0 + 18.0).clamp(52.0, 146.0);
        if x + w > right_limit {
            break;
        }
        items.push((label, bm.url.clone(), x, chip_y, w, chip_h));
        x += w + gap;
    }

    items
}

pub fn hit_test_bookmarks_bar(
    mx: f32,
    my: f32,
    bar_y: f32,
    logical_width: f32,
    bookmarks: &[Bookmark],
) -> Option<String> {
    if my < bar_y || my >= bar_y + BOOKMARKS_BAR_HEIGHT || mx < 0.0 || mx >= logical_width {
        return None;
    }
    for (_, url, x, y, w, h) in bookmarks_bar_items(bar_y, logical_width, bookmarks) {
        if mx >= x && mx < x + w && my >= y && my < y + h {
            return Some(url);
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
pub fn draw_bookmarks_bar(
    pixmap: &mut Pixmap,
    width: u32,
    bar_y: f32,
    bookmarks: &[Bookmark],
    hovered_url: Option<&str>,
    scale: f32,
    logical_width: f32,
    palette: &crate::theme::ThemePalette,
) {
    fill_solid_rect(
        pixmap,
        0.0,
        bar_y * scale,
        width as f32,
        BOOKMARKS_BAR_HEIGHT * scale,
        palette.toolbar_bg,
    );
    fill_solid_rect(
        pixmap,
        0.0,
        (bar_y + BOOKMARKS_BAR_HEIGHT - 1.0) * scale,
        width as f32,
        1.0 * scale,
        palette.toolbar_border,
    );

    for (label, url, x, y, w, h) in bookmarks_bar_items(bar_y, logical_width, bookmarks) {
        let is_hover = hovered_url == Some(url.as_str());
        let is_vault = url == "about:vault";
        let bg = if is_vault {
            if is_hover {
                palette.btn_hover_bg
            } else {
                palette.accent_soft
            }
        } else if is_hover {
            palette.popup_hover_bg
        } else {
            palette.toolbar_bg
        };
        let fg = if is_vault {
            palette.accent
        } else {
            palette.text_secondary
        };
        fill_rounded_rect(pixmap, x * scale, y * scale, w * scale, h * scale, 11.0 * scale, bg);
        crate::render::draw_ui_text(
            pixmap,
            &label,
            (x + 8.0) * scale,
            (y + 5.0) * scale,
            (w - 16.0).max(16.0) * scale,
            11.0 * scale,
            fg,
            TextAlign::Left,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bm(title: &str, url: &str) -> Bookmark {
        Bookmark {
            title: title.to_string(),
            url: url.to_string(),
            created_at: 1,
        }
    }

    #[test]
    fn popup_hit_rects_do_not_overlap_and_fit_inside_bounds() {
        let rects = popup_hit_rects();
        assert_eq!(rects.len(), 29);
        for (i, a) in rects.iter().enumerate() {
            assert!(a.x >= 0.0 && a.y >= 0.0);
            assert!(a.x + a.w <= POPUP_MENU_WIDTH + 0.01);
            assert!(a.y + a.h <= POPUP_MENU_HEIGHT + 0.01);
            for b in rects.iter().skip(i + 1) {
                let separated = a.x + a.w <= b.x + 0.01
                    || b.x + b.w <= a.x + 0.01
                    || a.y + a.h <= b.y + 0.01
                    || b.y + b.h <= a.y + 0.01;
                assert!(separated, "overlap between {:?} and {:?}", a.action, b.action);
            }
        }
    }

    #[test]
    fn keyboard_navigation_can_reach_zoom_and_wraps() {
        let first = keyboard_action(None, true);
        let mut selected = first;
        let mut zoom = false;
        for _ in popup_hit_rects() {
            zoom |= selected == Some(MenuAction::ZoomIn);
            selected = keyboard_action(selected, true);
        }
        assert!(zoom);
        assert_eq!(selected, first);
        assert_eq!(keyboard_action(first, false), keyboard_action(None, false));
    }

    #[test]
    fn hit_test_popup_returns_every_menu_action() {
        for r in popup_hit_rects() {
            assert_eq!(hit_test_popup(r.x + r.w * 0.5, r.y + r.h * 0.5), Some(r.action));
        }
        assert_eq!(hit_test_popup(-1.0, 10.0), None);
        assert_eq!(hit_test_popup(POPUP_MENU_WIDTH + 1.0, 10.0), None);
        assert_eq!(hit_test_popup(10.0, POPUP_MENU_HEIGHT + 1.0), None);
    }

    #[test]
    fn draw_popup_menu_renders_pixels() {
        let mut pixmap = Pixmap::new(POPUP_MENU_WIDTH as u32, POPUP_MENU_HEIGHT as u32).unwrap();
        let state = MenuPopupState {
            user_display_name: "Kutay".to_string(),
            user_avatar_color: 0x4285F4,
            user_signed_in: true,
            zoom_percent: 100,
            bookmarks_bar_open: true,
            theme_mode: crate::theme::ThemeMode::Light,
            vertical_tabs: false,
            split_view_active: false,
            active_tab_pinned: false,
            active_download_count: 1,
            overflow_quick_actions: vec![crate::navbar::QuickAction::TabSearch],
            hovered: Some(MenuAction::History),
        };
        let light = crate::theme::ThemePalette::light();
        draw_popup_menu(
            &mut pixmap,
            POPUP_MENU_WIDTH as u32,
            POPUP_MENU_HEIGHT as u32,
            &state,
            1.0,
            &light,
        );
        let non_bg = pixmap
            .pixels()
            .iter()
            .filter(|p| p.red() != 248 || p.green() != 250 || p.blue() != 253)
            .count();
        assert!(non_bg > 5000);

        let dark = crate::theme::ThemePalette::dark();
        draw_popup_menu(
            &mut pixmap,
            POPUP_MENU_WIDTH as u32,
            POPUP_MENU_HEIGHT as u32,
            &state,
            1.0,
            &dark,
        );
        assert!(pixmap.pixel(10, 10).unwrap().red() < 80);
    }

    #[test]
    fn toggle_pin_tab_action_is_reachable_via_hit_test_and_keyboard() {
        let rects = popup_hit_rects();
        let pin_rect = rects
            .iter()
            .find(|r| r.action == MenuAction::TogglePinTab)
            .expect("TogglePinTab menüde bulunmalı");
        assert_eq!(
            hit_test_popup(pin_rect.x + pin_rect.w * 0.5, pin_rect.y + pin_rect.h * 0.5),
            Some(MenuAction::TogglePinTab)
        );
        let mut cursor = keyboard_action(None, true);
        let mut seen = false;
        for _ in 0..rects.len() {
            if cursor == Some(MenuAction::TogglePinTab) {
                seen = true;
                break;
            }
            cursor = keyboard_action(cursor, true);
        }
        assert!(seen);
    }

    #[test]
    fn empty_bookmarks_bar_still_has_oxivault_chip() {
        let bar_y = 93.0;
        let items = bookmarks_bar_items(bar_y, 1200.0, &[]);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].1, "about:vault");
        assert_eq!(
            hit_test_bookmarks_bar(20.0, bar_y + 15.0, bar_y, 1200.0, &[]),
            Some("about:vault".to_string())
        );
    }

    #[test]
    fn populated_bookmarks_bar_returns_clicked_url() {
        let bar_y = 93.0;
        let bookmarks = vec![
            bm("Rust", "https://rust-lang.org"),
            bm("GitHub", "https://github.com"),
        ];
        let items = bookmarks_bar_items(bar_y, 1200.0, &bookmarks);
        assert_eq!(items.len(), 3);
        let (_, url, x, y, w, h) = &items[2];
        assert_eq!(url, "https://github.com");
        assert_eq!(
            hit_test_bookmarks_bar(x + w * 0.5, y + h * 0.5, bar_y, 1200.0, &bookmarks),
            Some("https://github.com".to_string())
        );
    }

    #[test]
    fn bookmarks_bar_caps_at_8_items_plus_vault_and_clips_narrow_window() {
        let bookmarks: Vec<Bookmark> = (0..15)
            .map(|i| bm(&format!("Site {i}"), &format!("https://s{i}.example")))
            .collect();
        let wide = bookmarks_bar_items(93.0, 2000.0, &bookmarks);
        assert_eq!(wide.len(), MAX_BOOKMARKS_BAR_ITEMS + 1);

        let narrow = bookmarks_bar_items(93.0, 260.0, &bookmarks);
        assert!(narrow.len() < wide.len());
        for (_, _, x, _, w, _) in narrow {
            assert!(x + w <= 260.0);
        }
    }

    #[test]
    fn bookmarks_bar_rejects_unsafe_url_schemes() {
        let bookmarks = vec![
            bm("Evil JS", "javascript:alert(1)"),
            bm("Evil Data", "data:text/html,<script>alert(1)</script>"),
            bm("Good HTTPS", "https://example.com"),
            bm("Good HTTP", "http://localhost:8080"),
            bm("Good About", "about:security"),
        ];
        let items = bookmarks_bar_items(93.0, 1200.0, &bookmarks);
        let urls: Vec<&str> = items.iter().map(|(_, u, _, _, _, _)| u.as_str()).collect();
        assert_eq!(
            urls,
            vec![
                "about:vault",
                "https://example.com",
                "http://localhost:8080",
                "about:security",
            ]
        );
    }
}
