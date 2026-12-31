//! Chrome tarzı sağa hizalı açılır menü (floating popup) ve Bookmarks Bar modülü.

use crate::browser::Bookmark;
use crate::icons;
use crate::render::{fill_rounded_rect, fill_solid_rect, fit_text_exact, stroke_rounded_rect};
use crate::types::{Color, TextAlign};
use tiny_skia::Pixmap;

pub const POPUP_MENU_WIDTH: f32 = 304.0;
pub const BOOKMARKS_BAR_HEIGHT: f32 = 30.0;
pub const BOOKMARKS_OVERFLOW_SENTINEL: &str = "__oxi_bookmarks_overflow__";
pub const OVERFLOW_MENU_WIDTH: f32 = 280.0;
pub const OVERFLOW_ROW_H: f32 = 30.0;
pub const OVERFLOW_HEADER_H: f32 = 26.0;
pub const OVERFLOW_FOOTER_H: f32 = 34.0;
pub const OVERFLOW_MAX_VISIBLE_ROWS: usize = 20;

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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

/// Menü eylemi için yerleşim sırasından bağımsız kararlı kimlik numarası döndürür.
pub const fn menu_action_index(action: MenuAction) -> u64 {
    match action {
        MenuAction::NewTab => 1,
        MenuAction::ReopenClosedTab => 2,
        MenuAction::IncognitoTab => 3,
        MenuAction::Profile => 4,
        MenuAction::Vault => 5,
        MenuAction::History => 6,
        MenuAction::Downloads => 7,
        MenuAction::BookmarksBarToggle => 8,
        MenuAction::Extensions => 9,
        MenuAction::ClearData => 10,
        MenuAction::ZoomOut => 11,
        MenuAction::ZoomReset => 12,
        MenuAction::ZoomIn => 13,
        MenuAction::Fullscreen => 14,
        MenuAction::SnapLeft => 15,
        MenuAction::SnapRight => 16,
        MenuAction::ToggleTheme => 17,
        MenuAction::ToggleVerticalTabs => 18,
        MenuAction::ToggleSplitView => 19,
        MenuAction::TogglePinTab => 20,
        MenuAction::CommandPalette => 21,
        MenuAction::Find => 22,
        MenuAction::Security => 23,
        MenuAction::Shield => 24,
        MenuAction::Performance => 25,
        MenuAction::Cookies => 26,
        MenuAction::Exit => 27,
        MenuAction::Settings => 28,
        MenuAction::About => 29,
    }
}

/// Çizim ve erişilebilirlik için tek kaynak menü etiketi, kısayolu ve açık/kapalı durumu üretir.
pub fn menu_action_meta(action: MenuAction, state: &MenuPopupState) -> (String, String, Option<bool>) {
    if let Some(&(_, _, label)) = TOP_TILES.iter().find(|&&(a, _, _)| a == action) {
        let shortcut = match action {
            MenuAction::NewTab => "Ctrl+T",
            MenuAction::ReopenClosedTab => "Ctrl+Shift+T",
            MenuAction::IncognitoTab => "Ctrl+Shift+N",
            _ => "",
        };
        return (label.to_string(), shortcut.to_string(), None);
    }
    if let Some(&(_, _, label, shortcut, _)) = GROUP1_ROWS.iter().find(|&&(a, _, _, _, _)| a == action) {
        let toggle = (action == MenuAction::BookmarksBarToggle).then_some(state.bookmarks_bar_open);
        let full_label = if action == MenuAction::Downloads && state.active_download_count > 0 {
            format!("{label} ({} aktif)", state.active_download_count)
        } else {
            label.to_string()
        };
        return (full_label, shortcut.to_string(), toggle);
    }
    if let Some(&(_, _, label, shortcut, _)) = GROUP2_ROWS.iter().find(|&&(a, _, _, _, _)| a == action) {
        let toggle = (action == MenuAction::TogglePinTab).then_some(state.active_tab_pinned);
        return (label.to_string(), shortcut.to_string(), toggle);
    }
    if let Some(&(_, _, label)) = FOOTER_ITEMS.iter().find(|&&(a, _, _)| a == action) {
        let shortcut = if action == MenuAction::Settings { "Ctrl+," } else { "" };
        return (label.to_string(), shortcut.to_string(), None);
    }
    match action {
        MenuAction::Profile => {
            let status = if state.user_signed_in {
                "Oturum açıldı"
            } else {
                "Misafir"
            };
            (
                format!("Profil: {} ({status})", state.user_display_name),
                String::new(),
                None,
            )
        }
        MenuAction::ZoomOut => ("Uzaklaştır".to_string(), "Ctrl+-".to_string(), None),
        MenuAction::ZoomReset => (
            format!("Yakınlaştırmayı sıfırla (%{})", state.zoom_percent),
            "Ctrl+0".to_string(),
            None,
        ),
        MenuAction::ZoomIn => ("Yakınlaştır".to_string(), "Ctrl++".to_string(), None),
        MenuAction::Fullscreen => ("Tam ekran".to_string(), "F11".to_string(), None),
        MenuAction::SnapLeft => ("Sola yasla".to_string(), String::new(), None),
        MenuAction::SnapRight => ("Sağa yasla".to_string(), String::new(), None),
        MenuAction::ToggleTheme => (
            format!("Tema: {}", state.theme_mode.label_tr()),
            String::new(),
            None,
        ),
        MenuAction::ToggleVerticalTabs => (
            "Dikey sekmeler".to_string(),
            String::new(),
            Some(state.vertical_tabs),
        ),
        MenuAction::ToggleSplitView => (
            "Bölünmüş görünüm".to_string(),
            String::new(),
            Some(state.split_view_active),
        ),
        MenuAction::CommandPalette => ("Sekme arama".to_string(), "Ctrl+Shift+K".to_string(), None),
        _ => (String::new(), String::new(), None),
    }
}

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

#[derive(Debug, Clone, PartialEq)]
pub struct BookmarksBarChip {
    pub label: String,
    pub url: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub is_overflow: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VisibleBookmarksBar {
    pub chips: Vec<BookmarksBarChip>,
    /// İlk taşan kaydın kaynak `bookmarks` dilimindeki indeksi; taşma yoksa `None`.
    pub overflow_start: Option<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BookmarksBarLayout {
    pub chips: Vec<BookmarksBarChip>,
    pub overflow: Vec<Bookmark>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BookmarksBarHit {
    Url(String),
    Overflow { anchor_x: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverflowMenuHit {
    Bookmark(usize),
    ManageAll,
}

fn bookmark_bar_label_and_width(bm: &Bookmark) -> (String, f32) {
    let label = if bm.title.trim().is_empty() {
        bm.url.trim().to_string()
    } else {
        bm.title.trim().to_string()
    };
    let char_count = label.chars().count().min(18) as f32;
    let w = (char_count * 7.0 + 18.0).clamp(52.0, 146.0);
    (label, w)
}

/// Bookmarks Bar görünür çip yerleşimini ilk taşmada durarak hesaplar.
/// Taşan yer imlerini asla klonlamaz; taşma varsa kaynak dilimdeki başlangıç indeksini döndürür.
pub fn layout_bookmarks_bar_visible(
    bar_y: f32,
    logical_width: f32,
    bookmarks: &[Bookmark],
) -> VisibleBookmarksBar {
    let pad_x = 12.0;
    let gap = 6.0;
    let chip_h = 22.0;
    let chip_y = bar_y + (BOOKMARKS_BAR_HEIGHT - chip_h) * 0.5;
    let right_limit = (logical_width - pad_x).max(pad_x + 1.0);

    let (overflow_label, overflow_w) = if logical_width < 460.0 {
        ("Diğer ▾".to_string(), 68.0)
    } else {
        ("Diğer yer imleri ▾".to_string(), 132.0)
    };

    let mut chips: Vec<BookmarksBarChip> = Vec::new();
    let mut x = pad_x;

    let first_safe = bookmarks
        .iter()
        .enumerate()
        .find(|(_, b)| is_safe_bookmark_url(&b.url));

    // Sabit hızlı OxiVault çipi; dar genişlikte taşma düğmesiyle çakışmaması için yer bırak.
    let vault_w = 78.0;
    if x + vault_w <= right_limit {
        let skip_vault_for_overflow = match first_safe {
            None => false,
            Some((first_idx, first_bm)) => {
                let has_second = bookmarks[first_idx + 1..]
                    .iter()
                    .any(|b| is_safe_bookmark_url(&b.url));
                if has_second {
                    x + vault_w + gap + overflow_w > right_limit
                } else {
                    let (_, fw) = bookmark_bar_label_and_width(first_bm);
                    x + vault_w + gap + fw > right_limit
                        && x + vault_w + gap + overflow_w > right_limit
                }
            }
        };
        if !skip_vault_for_overflow {
            chips.push(BookmarksBarChip {
                label: "OxiVault".to_string(),
                url: "about:vault".to_string(),
                x,
                y: chip_y,
                w: vault_w,
                h: chip_h,
                is_overflow: false,
            });
            x += vault_w + gap;
        }
    }

    let mut overflow_start: Option<usize> = None;
    if let Some((start_idx, _)) = first_safe {
        for (idx, bm) in bookmarks.iter().enumerate().skip(start_idx) {
            if !is_safe_bookmark_url(&bm.url) || chips.iter().any(|chip| chip.url == bm.url) {
                continue;
            }
            let (label, w) = bookmark_bar_label_and_width(bm);
            let has_more_safe = bookmarks[idx + 1..]
                .iter()
                .any(|b| is_safe_bookmark_url(&b.url));
            let needed_right = if has_more_safe {
                x + w + gap + overflow_w
            } else {
                x + w
            };
            if needed_right > right_limit {
                overflow_start = Some(idx);
                break;
            }
            chips.push(BookmarksBarChip {
                label,
                url: bm.url.clone(),
                x,
                y: chip_y,
                w,
                h: chip_h,
                is_overflow: false,
            });
            x += w + gap;
        }
    }

    if overflow_start.is_some() {
        let avail = (right_limit - x).max(0.0);
        let ow = if avail >= 1.0 {
            overflow_w.min(avail)
        } else {
            // Hiçbir çip sığmadığında bile önceki çipin üzerine taşma düğmesini çekme.
            0.0
        };
        if ow >= 1.0 {
            chips.push(BookmarksBarChip {
                label: overflow_label,
                url: BOOKMARKS_OVERFLOW_SENTINEL.to_string(),
                x,
                y: chip_y,
                w: ow,
                h: chip_h,
                is_overflow: true,
            });
        }
    }

    VisibleBookmarksBar {
        chips,
        overflow_start,
    }
}

/// Taşma açılır menüsü için yalnızca `overflow_start` sonrasında kalan güvenli yer imlerini kopyalar.
pub fn bookmarks_bar_overflow_from_start(
    bookmarks: &[Bookmark],
    overflow_start: Option<usize>,
) -> Vec<Bookmark> {
    let Some(start) = overflow_start else {
        return Vec::new();
    };
    if start >= bookmarks.len() {
        return Vec::new();
    }
    bookmarks[start..]
        .iter()
        .filter(|b| is_safe_bookmark_url(&b.url))
        .cloned()
        .collect()
}

/// Bookmarks Bar yerleşimini ortak genişlik hesabıyla üretir:
/// sabit `OxiVault` çipi + sığan güvenli yer imleri + gerekirse taşma düğmesi (`Diğer yer imleri`).
/// Görünen ve taşan öğeler aynı filtrelenmiş listeden üretilir.
pub fn layout_bookmarks_bar(
    bar_y: f32,
    logical_width: f32,
    bookmarks: &[Bookmark],
) -> BookmarksBarLayout {
    let visible = layout_bookmarks_bar_visible(bar_y, logical_width, bookmarks);
    let overflow = bookmarks_bar_overflow_from_start(bookmarks, visible.overflow_start);
    BookmarksBarLayout {
        chips: visible.chips,
        overflow,
    }
}

pub fn hit_test_bookmarks_bar_chips(
    mx: f32,
    my: f32,
    bar_y: f32,
    logical_width: f32,
    chips: &[BookmarksBarChip],
) -> Option<BookmarksBarHit> {
    if my < bar_y || my >= bar_y + BOOKMARKS_BAR_HEIGHT || mx < 0.0 || mx >= logical_width {
        return None;
    }
    for chip in chips {
        if mx >= chip.x && mx < chip.x + chip.w && my >= chip.y && my < chip.y + chip.h {
            if chip.is_overflow {
                return Some(BookmarksBarHit::Overflow { anchor_x: chip.x });
            }
            return Some(BookmarksBarHit::Url(chip.url.clone()));
        }
    }
    None
}

/// Bookmarks Bar çip yerleşimini döndürür (görünen öğeler + gerekiyorsa taşma düğmesi).
pub fn bookmarks_bar_items(
    bar_y: f32,
    logical_width: f32,
    bookmarks: &[Bookmark],
) -> Vec<(String, String, f32, f32, f32, f32)> {
    layout_bookmarks_bar(bar_y, logical_width, bookmarks)
        .chips
        .into_iter()
        .map(|c| (c.label, c.url, c.x, c.y, c.w, c.h))
        .collect()
}

pub fn hit_test_bookmarks_bar_action(
    mx: f32,
    my: f32,
    bar_y: f32,
    logical_width: f32,
    bookmarks: &[Bookmark],
) -> Option<BookmarksBarHit> {
    if my < bar_y || my >= bar_y + BOOKMARKS_BAR_HEIGHT || mx < 0.0 || mx >= logical_width {
        return None;
    }
    let visible = layout_bookmarks_bar_visible(bar_y, logical_width, bookmarks);
    hit_test_bookmarks_bar_chips(mx, my, bar_y, logical_width, &visible.chips)
}

pub fn hit_test_bookmarks_bar(
    mx: f32,
    my: f32,
    bar_y: f32,
    logical_width: f32,
    bookmarks: &[Bookmark],
) -> Option<String> {
    match hit_test_bookmarks_bar_action(mx, my, bar_y, logical_width, bookmarks) {
        Some(BookmarksBarHit::Url(url)) => Some(url),
        Some(BookmarksBarHit::Overflow { .. }) | None => None,
    }
}

pub fn overflow_menu_visible_rows(total_items: usize, max_visible_rows: usize) -> usize {
    total_items.min(max_visible_rows.max(1))
}

pub fn overflow_menu_height(total_items: usize, max_visible_rows: usize) -> f32 {
    let rows = overflow_menu_visible_rows(total_items, max_visible_rows).max(1) as f32;
    OVERFLOW_HEADER_H + rows * OVERFLOW_ROW_H + 5.0 + OVERFLOW_FOOTER_H + 6.0
}

pub fn overflow_menu_row_hit(
    mx: f32,
    my: f32,
    total_items: usize,
    scroll: usize,
    max_visible_rows: usize,
) -> Option<OverflowMenuHit> {
    let height = overflow_menu_height(total_items, max_visible_rows);
    if mx < 0.0 || my < 0.0 || mx >= OVERFLOW_MENU_WIDTH || my >= height {
        return None;
    }
    let visible = overflow_menu_visible_rows(total_items, max_visible_rows);
    let max_scroll = total_items.saturating_sub(visible);
    let scroll = scroll.min(max_scroll);

    let list_top = OVERFLOW_HEADER_H;
    let list_bottom = list_top + visible.max(1) as f32 * OVERFLOW_ROW_H;
    if my >= list_top && my < list_bottom && mx >= 6.0 && mx < OVERFLOW_MENU_WIDTH - 6.0 {
        let row = ((my - list_top) / OVERFLOW_ROW_H) as usize;
        let idx = scroll + row;
        if idx < total_items {
            return Some(OverflowMenuHit::Bookmark(idx));
        }
    }

    let footer_top = list_bottom + 5.0;
    if my >= footer_top && my < footer_top + OVERFLOW_FOOTER_H {
        return Some(OverflowMenuHit::ManageAll);
    }
    None
}

/// Taşma menüsündeki görünür bir yer imi satırının yerel mantıksal dikdörtgenini döndürür.
pub fn overflow_item_rect(
    idx: usize,
    total_items: usize,
    scroll: usize,
    max_visible_rows: usize,
) -> Option<(f32, f32, f32, f32)> {
    if idx >= total_items {
        return None;
    }
    let visible = overflow_menu_visible_rows(total_items, max_visible_rows);
    let max_scroll = total_items.saturating_sub(visible);
    let scroll = scroll.min(max_scroll);
    if idx < scroll || idx >= scroll + visible {
        return None;
    }
    let row = idx - scroll;
    let ry = OVERFLOW_HEADER_H + row as f32 * OVERFLOW_ROW_H;
    Some((6.0, ry + 2.0, OVERFLOW_MENU_WIDTH - 12.0, OVERFLOW_ROW_H - 4.0))
}

/// Taşma menüsündeki "Tüm yer imlerini yönet..." alt düğmesinin yerel dikdörtgenini döndürür.
pub fn overflow_manage_all_rect(total_items: usize, max_visible_rows: usize) -> (f32, f32, f32, f32) {
    let visible = overflow_menu_visible_rows(total_items, max_visible_rows);
    let list_bottom = OVERFLOW_HEADER_H + visible.max(1) as f32 * OVERFLOW_ROW_H;
    let footer_y = list_bottom + 5.0;
    (6.0, footer_y + 2.0, OVERFLOW_MENU_WIDTH - 12.0, OVERFLOW_FOOTER_H - 4.0)
}

/// Taşma menüsü klavye gezinmesi (yer imleri + son satırda "Tüm yer imlerini yönet...").
pub fn keyboard_overflow_step(current: Option<usize>, total_items: usize, forward: bool) -> Option<usize> {
    let count = total_items.checked_add(1)?;
    Some(match current {
        Some(i) if forward => (i.min(count - 1) + 1) % count,
        Some(i) => (i.min(count - 1) + count - 1) % count,
        None if forward => 0,
        None => count - 1,
    })
}

#[allow(clippy::too_many_arguments)]
pub fn draw_bookmarks_overflow_menu(
    pixmap: &mut Pixmap,
    width: u32,
    height: u32,
    items: &[Bookmark],
    scroll: usize,
    selected: Option<usize>,
    max_visible_rows: usize,
    scale: f32,
    palette: &crate::theme::ThemePalette,
) {
    fill_solid_rect(pixmap, 0.0, 0.0, width as f32, height as f32, palette.popup_bg);

    let visible = overflow_menu_visible_rows(items.len(), max_visible_rows);
    let max_scroll = items.len().saturating_sub(visible);
    let scroll = scroll.min(max_scroll);

    let header_text = if items.len() > visible {
        format!(
            "Diğer yer imleri ({}-{} / {})",
            scroll + 1,
            (scroll + visible).min(items.len()),
            items.len()
        )
    } else {
        format!("Diğer yer imleri ({})", items.len())
    };
    crate::render::draw_ui_text(
        pixmap,
        &header_text,
        12.0 * scale,
        8.0 * scale,
        (OVERFLOW_MENU_WIDTH - 24.0) * scale,
        11.0 * scale,
        palette.text_secondary,
        TextAlign::Left,
    );

    let list_top = OVERFLOW_HEADER_H;
    for row in 0..visible {
        let idx = scroll + row;
        let Some(bm) = items.get(idx) else { break };
        let ry = list_top + row as f32 * OVERFLOW_ROW_H;
        let is_selected = selected == Some(idx);
        if is_selected {
            fill_rounded_rect(
                pixmap,
                6.0 * scale,
                (ry + 2.0) * scale,
                (OVERFLOW_MENU_WIDTH - 12.0) * scale,
                (OVERFLOW_ROW_H - 4.0) * scale,
                7.0 * scale,
                palette.popup_hover_bg,
            );
            stroke_rounded_rect(
                pixmap,
                6.0 * scale,
                (ry + 2.0) * scale,
                (OVERFLOW_MENU_WIDTH - 12.0) * scale,
                (OVERFLOW_ROW_H - 4.0) * scale,
                7.0 * scale,
                1.2 * scale,
                palette.url_bar_focus_border,
            );
        }
        icons::draw_icon(
            pixmap,
            "star_outline",
            12.0 * scale,
            (ry + (OVERFLOW_ROW_H - 14.0) * 0.5) * scale,
            14.0 * scale,
            palette.icon_default,
        );
        let label = if bm.title.trim().is_empty() {
            bm.url.trim()
        } else {
            bm.title.trim()
        };
        let has_folder = !bm.folder.trim().is_empty();
        let text_max_w = if has_folder { 166.0 } else { 232.0 };
        let fitted = fit_text_exact(label, 12.0 * scale, text_max_w * scale);
        crate::render::draw_ui_text(
            pixmap,
            &fitted,
            32.0 * scale,
            (ry + (OVERFLOW_ROW_H - 12.0) * 0.5) * scale,
            text_max_w * scale,
            12.0 * scale,
            palette.text_primary,
            TextAlign::Left,
        );
        if has_folder {
            let folder_txt = fit_text_exact(bm.folder.trim(), 10.0 * scale, 66.0 * scale);
            crate::render::draw_ui_text(
                pixmap,
                &folder_txt,
                (OVERFLOW_MENU_WIDTH - 78.0) * scale,
                (ry + (OVERFLOW_ROW_H - 10.0) * 0.5) * scale,
                66.0 * scale,
                10.0 * scale,
                palette.text_muted,
                TextAlign::Right,
            );
        }
    }

    let list_bottom = list_top + visible.max(1) as f32 * OVERFLOW_ROW_H;
    fill_solid_rect(
        pixmap,
        0.0,
        (list_bottom + 2.0) * scale,
        width as f32,
        1.0 * scale,
        palette.toolbar_border,
    );
    let footer_y = list_bottom + 5.0;
    let manage_selected = selected == Some(items.len());
    if manage_selected {
        fill_rounded_rect(
            pixmap,
            6.0 * scale,
            (footer_y + 2.0) * scale,
            (OVERFLOW_MENU_WIDTH - 12.0) * scale,
            (OVERFLOW_FOOTER_H - 4.0) * scale,
            7.0 * scale,
            palette.popup_hover_bg,
        );
    }
    crate::render::draw_ui_text(
        pixmap,
        "Tüm yer imlerini yönet...",
        14.0 * scale,
        (footer_y + (OVERFLOW_FOOTER_H - 11.5) * 0.5) * scale,
        (OVERFLOW_MENU_WIDTH - 28.0) * scale,
        11.5 * scale,
        palette.accent,
        TextAlign::Left,
    );

    let logical_h = overflow_menu_height(items.len(), max_visible_rows);
    stroke_rounded_rect(
        pixmap,
        0.5 * scale,
        0.5 * scale,
        (OVERFLOW_MENU_WIDTH - 1.0) * scale,
        (logical_h - 1.0) * scale,
        10.0 * scale,
        1.0 * scale,
        palette.popup_border,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn draw_bookmarks_bar_chips(
    pixmap: &mut Pixmap,
    width: u32,
    bar_y: f32,
    chips: &[BookmarksBarChip],
    hovered_url: Option<&str>,
    scale: f32,
    palette: &crate::theme::ThemePalette,
) {
    draw_bookmarks_bar_chips_with_focus(
        pixmap,
        width,
        bar_y,
        chips,
        hovered_url,
        None,
        scale,
        palette,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn draw_bookmarks_bar_chips_with_focus(
    pixmap: &mut Pixmap,
    width: u32,
    bar_y: f32,
    chips: &[BookmarksBarChip],
    hovered_url: Option<&str>,
    focused_url: Option<&str>,
    scale: f32,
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

    for chip in chips {
        let is_hover = hovered_url == Some(chip.url.as_str());
        let is_focus = focused_url == Some(chip.url.as_str());
        let is_vault = chip.url == "about:vault";
        let bg = if is_vault || chip.is_overflow {
            if is_hover || is_focus {
                palette.btn_hover_bg
            } else if is_vault {
                palette.accent_soft
            } else {
                palette.popup_hover_bg
            }
        } else if is_hover || is_focus {
            palette.popup_hover_bg
        } else {
            palette.toolbar_bg
        };
        let fg = if is_vault || chip.is_overflow {
            palette.accent
        } else {
            palette.text_secondary
        };
        fill_rounded_rect(
            pixmap,
            chip.x * scale,
            chip.y * scale,
            chip.w * scale,
            chip.h * scale,
            11.0 * scale,
            bg,
        );
        if is_focus {
            stroke_rounded_rect(
                pixmap,
                chip.x * scale,
                chip.y * scale,
                chip.w * scale,
                chip.h * scale,
                11.0 * scale,
                1.5 * scale,
                palette.url_bar_focus_border,
            );
        }
        crate::render::draw_ui_text(
            pixmap,
            &chip.label,
            (chip.x + 8.0) * scale,
            (chip.y + 5.0) * scale,
            (chip.w - 16.0).max(16.0) * scale,
            11.0 * scale,
            fg,
            if chip.is_overflow {
                TextAlign::Center
            } else {
                TextAlign::Left
            },
        );
    }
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
    let visible = layout_bookmarks_bar_visible(bar_y, logical_width, bookmarks);
    draw_bookmarks_bar_chips(pixmap, width, bar_y, &visible.chips, hovered_url, scale, palette);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bm(title: &str, url: &str) -> Bookmark {
        Bookmark {
            id: 0,
            title: title.to_string(),
            url: url.to_string(),
            folder: String::new(),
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
    fn menu_action_ids_and_overflow_rects_match_hit_testing() {
        use std::collections::HashSet;
        let rects = popup_hit_rects();
        let ids: HashSet<u64> = rects.iter().map(|r| menu_action_index(r.action)).collect();
        assert_eq!(ids.len(), rects.len());

        let state = MenuPopupState {
            user_display_name: "Kutay".to_string(),
            user_avatar_color: 0x4285F4,
            user_signed_in: true,
            zoom_percent: 150,
            bookmarks_bar_open: true,
            theme_mode: crate::theme::ThemeMode::Dark,
            vertical_tabs: true,
            split_view_active: false,
            active_tab_pinned: true,
            active_download_count: 3,
            overflow_quick_actions: Vec::new(),
            hovered: None,
        };
        let (dl_label, dl_sc, dl_toggle) = menu_action_meta(MenuAction::Downloads, &state);
        assert!(dl_label.contains("3 aktif"));
        assert_eq!(dl_sc, "Ctrl+J");
        assert_eq!(dl_toggle, None);
        assert_eq!(menu_action_meta(MenuAction::BookmarksBarToggle, &state).2, Some(true));
        assert_eq!(menu_action_meta(MenuAction::TogglePinTab, &state).2, Some(true));
        assert_eq!(menu_action_meta(MenuAction::ToggleVerticalTabs, &state).2, Some(true));
        assert_eq!(menu_action_meta(MenuAction::ToggleSplitView, &state).2, Some(false));

        let (rx, ry, rw, rh) = overflow_item_rect(2, 5, 1, 3).unwrap();
        assert_eq!(
            overflow_menu_row_hit(rx + rw * 0.5, ry + rh * 0.5, 5, 1, 3),
            Some(OverflowMenuHit::Bookmark(2))
        );
        assert!(overflow_item_rect(0, 5, 1, 3).is_none());
        let (mx, my, mw, mh) = overflow_manage_all_rect(5, 3);
        assert_eq!(
            overflow_menu_row_hit(mx + mw * 0.5, my + mh * 0.5, 5, 1, 3),
            Some(OverflowMenuHit::ManageAll)
        );
        assert_eq!(keyboard_overflow_step(None, 3, true), Some(0));
        assert_eq!(keyboard_overflow_step(None, 3, false), Some(3));
        assert_eq!(keyboard_overflow_step(Some(3), 3, true), Some(0));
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
    fn duplicate_bookmark_urls_have_one_visible_focus_target() {
        let url = "https://rust-lang.org";
        let bookmarks = [bm("Rust", url), bm("Rust (copy)", url)];
        let items = bookmarks_bar_items(93.0, 1200.0, &bookmarks);
        assert_eq!(items.iter().filter(|item| item.1 == url).count(), 1);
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
    fn bookmarks_bar_overflow_reaches_all_20_items_at_800_1024_1366_within_two_clicks() {
        let bookmarks: Vec<Bookmark> = (0..20)
            .map(|i| bm(&format!("Site {i}"), &format!("https://s{i}.example")))
            .collect();

        for width in [800.0_f32, 1024.0_f32, 1366.0_f32] {
            let bar_y = 93.0;
            let layout = layout_bookmarks_bar(bar_y, width, &bookmarks);

            // Çipler sınır içinde kalmalı ve çakışmamalı.
            for (i, a) in layout.chips.iter().enumerate() {
                assert!(a.x + a.w <= width - 12.0 + 0.01, "width={width} chip={a:?}");
                for b in layout.chips.iter().skip(i + 1) {
                    assert!(a.x + a.w <= b.x + 0.01, "overlap at width={width}");
                }
            }

            let visible_urls: Vec<String> = layout
                .chips
                .iter()
                .filter(|c| !c.is_overflow && c.url != "about:vault")
                .map(|c| c.url.clone())
                .collect();
            let overflow_urls: Vec<String> =
                layout.overflow.iter().map(|b| b.url.clone()).collect();
            assert_eq!(visible_urls.len() + overflow_urls.len(), 20);

            let mut all_reachable = visible_urls.clone();
            if !overflow_urls.is_empty() {
                let ov_chip = layout
                    .chips
                    .iter()
                    .find(|c| c.is_overflow)
                    .expect("taşma düğmesi ayrılmalı");
                // 1. tıklama: taşma düğmesi
                let hit = hit_test_bookmarks_bar_action(
                    ov_chip.x + ov_chip.w * 0.5,
                    ov_chip.y + ov_chip.h * 0.5,
                    bar_y,
                    width,
                    &bookmarks,
                );
                assert!(matches!(hit, Some(BookmarksBarHit::Overflow { .. })));

                // 2. tıklama: taşan menüdeki her kayıt tıklanabilir
                let max_rows = OVERFLOW_MAX_VISIBLE_ROWS;
                for idx in 0..overflow_urls.len() {
                    let row_y = OVERFLOW_HEADER_H + idx as f32 * OVERFLOW_ROW_H + OVERFLOW_ROW_H * 0.5;
                    assert_eq!(
                        overflow_menu_row_hit(60.0, row_y, overflow_urls.len(), 0, max_rows),
                        Some(OverflowMenuHit::Bookmark(idx))
                    );
                }
                all_reachable.extend(overflow_urls);
            }

            let expected: Vec<String> = bookmarks.iter().map(|b| b.url.clone()).collect();
            assert_eq!(all_reachable, expected, "width={width}");
        }

        // Geniş ekranda 20 öğenin tamamı taşmadan sığmalı
        let wide = layout_bookmarks_bar(93.0, 3200.0, &bookmarks);
        assert!(wide.overflow.is_empty());
        assert_eq!(wide.chips.len(), 21);

        // Çok dar ekranlarda çipler asla çakışmamalı ve sınır içinde kalmalı
        for narrow_w in [80.0_f32, 100.0, 120.0, 150.0, 200.0, 260.0, 459.0, 460.0] {
            let narrow = layout_bookmarks_bar(93.0, narrow_w, &bookmarks);
            assert!(!narrow.overflow.is_empty(), "narrow_w={narrow_w}");
            for (i, a) in narrow.chips.iter().enumerate() {
                assert!(
                    a.x >= 12.0 - 0.01 && a.x + a.w <= narrow_w - 12.0 + 0.01,
                    "bounds narrow_w={narrow_w} chip={a:?}"
                );
                for b in narrow.chips.iter().skip(i + 1) {
                    assert!(
                        a.x + a.w <= b.x + 0.01,
                        "overlap narrow_w={narrow_w} a={a:?} b={b:?}"
                    );
                }
            }
            let vis = layout_bookmarks_bar_visible(93.0, narrow_w, &bookmarks);
            assert_eq!(vis.chips, narrow.chips);
            assert_eq!(
                bookmarks_bar_overflow_from_start(&bookmarks, vis.overflow_start),
                narrow.overflow
            );
        }
    }

    #[test]
    fn visible_split_skips_unsafe_urls_and_matches_full_overflow_list() {
        let bookmarks = vec![
            bm("Bad1", "javascript:alert(1)"),
            bm("Good1", "https://one.example"),
            bm("Bad2", "data:text/html,hi"),
            bm("Good2", "https://two.example"),
            bm("Good3", "https://three.example"),
            bm("Good4", "https://four.example"),
        ];
        let bar_y = 93.0;
        let width = 320.0;
        let vis = layout_bookmarks_bar_visible(bar_y, width, &bookmarks);
        let ov = bookmarks_bar_overflow_from_start(&bookmarks, vis.overflow_start);
        let full = layout_bookmarks_bar(bar_y, width, &bookmarks);
        assert_eq!(vis.chips, full.chips);
        assert_eq!(ov, full.overflow);
        assert!(ov.iter().all(|b| is_safe_bookmark_url(&b.url)));
        let visible_safe: usize = vis
            .chips
            .iter()
            .filter(|c| !c.is_overflow && c.url != "about:vault")
            .count();
        assert_eq!(visible_safe + ov.len(), 4);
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
