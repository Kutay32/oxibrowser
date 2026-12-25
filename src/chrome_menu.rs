//! 3-Nokta Quick-Action Drawer ve Bookmarks Bar çizimi/hit-test modülü.

use crate::browser::Bookmark;
use crate::render::fill_rounded_rect;
use crate::types::{Color, TextAlign};
use tiny_skia::Pixmap;

pub const CHROME_MENU_HEIGHT: f32 = 42.0;
pub const BOOKMARKS_BAR_HEIGHT: f32 = 30.0;
const MAX_BOOKMARKS_BAR_ITEMS: usize = 8;

/// Bookmarks Bar için izinli URL şemaları (`javascript:` / `data:` engellenir).
pub fn is_safe_bookmark_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("about:")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuAction {
    NewTab,
    IncognitoTab,
    ReopenClosedTab,
    Vault,
    BookmarksBarToggle,
    History,
    Downloads,
    Find,
    ZoomOut,
    ZoomReset,
    ZoomIn,
    Security,
    Shield,
    Performance,
    Settings,
}

const MENU_ITEMS: &[(MenuAction, &str, f32)] = &[
    (MenuAction::NewTab, "+ Sekme", 66.0),
    (MenuAction::IncognitoTab, "Gizli", 48.0),
    (MenuAction::ReopenClosedTab, "Geri Aç", 60.0),
    (MenuAction::Vault, "Kasa", 48.0),
    (MenuAction::BookmarksBarToggle, "Çubuk", 54.0),
    (MenuAction::History, "Geçmiş", 60.0),
    (MenuAction::Downloads, "İndir", 48.0),
    (MenuAction::Find, "Bul", 42.0),
    (MenuAction::ZoomOut, "−", 28.0),
    (MenuAction::ZoomReset, "100%", 46.0),
    (MenuAction::ZoomIn, "+", 28.0),
    (MenuAction::Security, "Güvenlik", 66.0),
    (MenuAction::Shield, "Kalkan", 56.0),
    (MenuAction::Performance, "Performans", 70.0),
    (MenuAction::Settings, "Ayarlar", 58.0),
];

/// Quick-Action Drawer buton dikdörtgenlerini hesaplar (çizim ve hit-test tek kaynak).
pub fn menu_button_rects(
    bar_y: f32,
    logical_width: f32,
) -> Vec<(MenuAction, &'static str, f32, f32, f32, f32)> {
    let pad_x = 10.0;
    let gap = 6.0;
    let btn_h = 28.0;
    let btn_y = bar_y + (CHROME_MENU_HEIGHT - btn_h) * 0.5;
    let available = (logical_width - pad_x * 2.0).max(120.0);
    let total_base: f32 =
        MENU_ITEMS.iter().map(|(_, _, w)| *w).sum::<f32>() + gap * (MENU_ITEMS.len() - 1) as f32;
    let shrink = if total_base > available {
        let gap_total = 3.0 * (MENU_ITEMS.len() - 1) as f32;
        ((available - gap_total) / (total_base - gap * (MENU_ITEMS.len() - 1) as f32)).clamp(0.55, 1.0)
    } else {
        1.0
    };
    let effective_gap = if shrink < 1.0 { 3.0 } else { gap };

    let mut rects = Vec::with_capacity(MENU_ITEMS.len());
    let mut x = pad_x;
    for &(action, label, base_w) in MENU_ITEMS {
        let w = (base_w * shrink).max(20.0);
        if x + w > logical_width - pad_x + 0.5 {
            break;
        }
        rects.push((action, label, x, btn_y, w, btn_h));
        x += w + effective_gap;
    }
    rects
}

pub fn hit_test_menu(mx: f32, my: f32, bar_y: f32, logical_width: f32) -> Option<MenuAction> {
    if my < bar_y || my >= bar_y + CHROME_MENU_HEIGHT || mx < 0.0 || mx >= logical_width {
        return None;
    }
    for (action, _, x, y, w, h) in menu_button_rects(bar_y, logical_width) {
        if mx >= x && mx < x + w && my >= y && my < y + h {
            return Some(action);
        }
    }
    None
}

pub fn draw_chrome_menu(
    pixmap: &mut Pixmap,
    width: u32,
    bar_y: f32,
    hovered: Option<MenuAction>,
    bookmarks_bar_open: bool,
    scale: f32,
    logical_width: f32,
) {
    crate::render::fill_solid_rect(
        pixmap,
        0.0,
        bar_y * scale,
        width as f32,
        CHROME_MENU_HEIGHT * scale,
        Color::new(248, 249, 250, 255),
    );
    crate::render::fill_solid_rect(
        pixmap,
        0.0,
        (bar_y + CHROME_MENU_HEIGHT - 1.0) * scale,
        width as f32,
        1.0 * scale,
        Color::new(218, 220, 224, 255),
    );

    for (action, label, x, y, w, h) in menu_button_rects(bar_y, logical_width) {
        let is_hover = hovered == Some(action);
        let is_active_toggle = action == MenuAction::BookmarksBarToggle && bookmarks_bar_open;
        let bg = if is_active_toggle {
            Color::new(210, 227, 252, 255)
        } else if is_hover {
            Color::new(226, 229, 234, 255)
        } else {
            Color::new(238, 240, 244, 255)
        };
        let fg = if is_active_toggle {
            Color::new(26, 115, 232, 255)
        } else {
            Color::new(32, 33, 36, 255)
        };
        fill_rounded_rect(pixmap, x * scale, y * scale, w * scale, h * scale, 6.0 * scale, bg);
        crate::render::draw_ui_text(
            pixmap,
            label,
            x * scale,
            (y + 8.0) * scale,
            w * scale,
            11.0 * scale,
            fg,
            TextAlign::Center,
        );
    }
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

pub fn draw_bookmarks_bar(
    pixmap: &mut Pixmap,
    width: u32,
    bar_y: f32,
    bookmarks: &[Bookmark],
    hovered_url: Option<&str>,
    scale: f32,
    logical_width: f32,
) {
    crate::render::fill_solid_rect(
        pixmap,
        0.0,
        bar_y * scale,
        width as f32,
        BOOKMARKS_BAR_HEIGHT * scale,
        Color::new(255, 255, 255, 255),
    );
    crate::render::fill_solid_rect(
        pixmap,
        0.0,
        (bar_y + BOOKMARKS_BAR_HEIGHT - 1.0) * scale,
        width as f32,
        1.0 * scale,
        Color::new(218, 220, 224, 255),
    );

    for (label, url, x, y, w, h) in bookmarks_bar_items(bar_y, logical_width, bookmarks) {
        let is_hover = hovered_url == Some(url.as_str());
        let is_vault = url == "about:vault";
        let bg = if is_vault {
            if is_hover {
                Color::new(210, 227, 252, 255)
            } else {
                Color::new(232, 240, 254, 255)
            }
        } else if is_hover {
            Color::new(232, 234, 237, 255)
        } else {
            Color::new(255, 255, 255, 255)
        };
        let fg = if is_vault {
            Color::new(26, 115, 232, 255)
        } else {
            Color::new(60, 64, 67, 255)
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
    fn menu_buttons_do_not_overlap_at_1000_and_1200_px() {
        for width in [1000.0, 1200.0] {
            let rects = menu_button_rects(93.0, width);
            assert_eq!(rects.len(), MENU_ITEMS.len());
            for pair in rects.windows(2) {
                let (_, _, x1, _, w1, _) = pair[0];
                let (_, _, x2, _, _, _) = pair[1];
                assert!(x1 + w1 <= x2 + 0.01, "overlap at width={width}: {x1}+{w1} > {x2}");
            }
            let last = rects.last().unwrap();
            assert!(last.2 + last.4 <= width);
        }
    }

    #[test]
    fn hit_test_menu_returns_expected_actions() {
        let bar_y = 93.0;
        let rects = menu_button_rects(bar_y, 1200.0);
        for (action, _, x, y, w, h) in rects {
            assert_eq!(hit_test_menu(x + w * 0.5, y + h * 0.5, bar_y, 1200.0), Some(action));
        }
        assert_eq!(hit_test_menu(10.0, bar_y - 2.0, bar_y, 1200.0), None);
        assert_eq!(hit_test_menu(10.0, bar_y + CHROME_MENU_HEIGHT + 2.0, bar_y, 1200.0), None);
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
    fn menu_narrow_window_stays_inside_bounds() {
        let rects = menu_button_rects(93.0, 500.0);
        assert!(!rects.is_empty());
        for (_, _, x, _, w, _) in rects {
            assert!(x >= 0.0);
            assert!(x + w <= 500.0);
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
