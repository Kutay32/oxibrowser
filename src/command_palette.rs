//! Komut paleti (Command Palette) mantığı, arama/puanlama ve tiny-skia çizimi.
//!
//! `theme` modülüne bağımlı değildir; renkler `is_dark` bayrağına göre doğrudan üretilir.

use std::collections::HashSet;

use crate::render::{draw_ui_text, fill_rounded_rect, fit_text_exact, stroke_rounded_rect};
use crate::types::{Color, TextAlign};

pub const PALETTE_WIDTH: f32 = 520.0;
pub const PALETTE_INPUT_HEIGHT: f32 = 46.0;
pub const PALETTE_ROW_HEIGHT: f32 = 38.0;
pub const PALETTE_MAX_ITEMS: usize = 8;

const PALETTE_PAD: f32 = 8.0;
const PALETTE_DIVIDER: f32 = 1.0;
const MAX_QUERY_CHARS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandAction {
    SwitchTab(u32),
    Navigate(String),
    NewTab,
    IncognitoTab,
    ToggleTheme,
    ToggleVerticalTabs,
    ToggleSplitView,
    SnapLeft,
    SnapRight,
    ToggleFullscreen,
    TogglePinActiveTab,
    GroupActiveTab,
    AssignGroup(Option<u32>),
    RenameGroup(String),
    ColorGroup(crate::tab_groups::TabGroupColor),
    OpenSettings,
    OpenHistory,
    OpenDownloads,
    OpenVault,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandItem {
    pub title: String,
    pub subtitle: String,
    pub shortcut: String,
    pub badge: String,
    pub action: CommandAction,
    pub score: u16,
}

/// Komut paletinin mantıksal piksel yüksekliğini hesaplar.
/// Liste en fazla `PALETTE_MAX_ITEMS` satırla sınırlandırılır.
pub fn palette_height(item_count: usize) -> f32 {
    let visible = item_count.min(PALETTE_MAX_ITEMS);
    if visible == 0 {
        PALETTE_INPUT_HEIGHT
    } else {
        PALETTE_INPUT_HEIGHT + PALETTE_DIVIDER + PALETTE_PAD + (visible as f32) * PALETTE_ROW_HEIGHT + PALETTE_PAD
    }
}

/// İlk `max_chars` Unicode karakterini UTF-8 güvenli biçimde döndürür.
fn truncate_chars(s: &str, max_chars: usize) -> &str {
    match s.char_indices().nth(max_chars) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

pub fn group_commands(query: &str, groups: &[crate::tab_groups::TabGroup], current: Option<u32>) -> Vec<CommandItem> {
    use crate::tab_groups::TabGroupColor::*;
    let mut items = Vec::new();
    let mut push = |title: String, action| items.push(CommandItem {
        title, subtitle: "grup ekle · grup ad <isim> · grup renk · grup çıkar".into(),
        shortcut: String::new(), badge: "Grup".into(), action, score: 100,
    });
    let query = query.trim();
    let q = query.to_lowercase();
    if !q.starts_with("grup") { return items; }
    if current.is_some() {
        if let Some(name) = query.get(8..).filter(|s| q.starts_with("grup ad ") && !s.trim().is_empty()) {
            push(format!("Grup adını değiştir — {}", name.trim()), CommandAction::RenameGroup(name.trim().to_string()));
        }
        if q == "grup" || q.starts_with("grup ç") {
            push("Gruptan çıkar".into(), CommandAction::AssignGroup(None));
        }
        if q == "grup" || q.starts_with("grup r") {
            for color in [Blue, Teal, Amber, Rose, Purple, Slate] {
                let label = format!("Grup rengi — {}", color.label_tr());
                if q.split_whitespace().nth(2).is_none_or(|part| color.label_tr().to_lowercase().contains(part)) {
                    push(label, CommandAction::ColorGroup(color));
                }
            }
        }
    }
    for g in groups {
        let part = q.strip_prefix("grup ekle").unwrap_or(&q[4..]).trim();
        if Some(g.id) != current && g.title.to_lowercase().contains(part) {
            push(format!("Gruba ekle — {} (#{})", g.title, g.id), CommandAction::AssignGroup(Some(g.id)));
        }
    }
    items
}

fn quick_actions() -> Vec<CommandItem> {
    vec![
        CommandItem {
            title: "Yeni sekme".to_string(),
            subtitle: "Boş bir sekme aç".to_string(),
            shortcut: "Ctrl+T".to_string(),
            badge: "Komut".to_string(),
            action: CommandAction::NewTab,
            score: 100,
        },
        CommandItem {
            title: "Gizli pencere/sekme".to_string(),
            subtitle: "Geçmiş tutmayan gizli sekme aç".to_string(),
            shortcut: "Ctrl+Shift+N".to_string(),
            badge: "Komut".to_string(),
            action: CommandAction::IncognitoTab,
            score: 95,
        },
        CommandItem {
            title: "Temayı değiştir".to_string(),
            subtitle: "Açık ve koyu tema arasında geçiş yap".to_string(),
            shortcut: String::new(),
            badge: "Görünüm".to_string(),
            action: CommandAction::ToggleTheme,
            score: 92,
        },
        CommandItem {
            title: "Dikey sekmeler".to_string(),
            subtitle: "Sol kenar dikey sekme şeridini aç/kapat".to_string(),
            shortcut: String::new(),
            badge: "Görünüm".to_string(),
            action: CommandAction::ToggleVerticalTabs,
            score: 90,
        },
        CommandItem {
            title: "Bölünmüş görünüm".to_string(),
            subtitle: "İki sekmeyi yan yana görüntüle".to_string(),
            shortcut: String::new(),
            badge: "Görünüm".to_string(),
            action: CommandAction::ToggleSplitView,
            score: 88,
        },
        CommandItem {
            title: "Sola yasla".to_string(),
            subtitle: "Pencereyi ekranın sol yarısına yasla".to_string(),
            shortcut: String::new(),
            badge: "Pencere".to_string(),
            action: CommandAction::SnapLeft,
            score: 84,
        },
        CommandItem {
            title: "Sağa yasla".to_string(),
            subtitle: "Pencereyi ekranın sağ yarısına yasla".to_string(),
            shortcut: String::new(),
            badge: "Pencere".to_string(),
            action: CommandAction::SnapRight,
            score: 83,
        },
        CommandItem {
            title: "Tam ekran".to_string(),
            subtitle: "Tam ekran modunu aç/kapat".to_string(),
            shortcut: "F11".to_string(),
            badge: "Pencere".to_string(),
            action: CommandAction::ToggleFullscreen,
            score: 82,
        },
        CommandItem {
            title: "Sekmeyi sabitle / kaldır".to_string(),
            subtitle: "Aktif sekmeyi sabitle veya sabitlemeyi kaldır (pin/unpin)".to_string(),
            shortcut: String::new(),
            badge: "Sekme".to_string(),
            action: CommandAction::TogglePinActiveTab,
            score: 81,
        },
        CommandItem {
            title: "Aktif sekmeyi grupla".to_string(),
            subtitle: "Grup oluştur veya daralt · grup ekle · grup ad <isim> · grup renk".to_string(),
            shortcut: String::new(),
            badge: "Sekme".to_string(),
            action: CommandAction::GroupActiveTab,
            score: 80,
        },
        CommandItem {
            title: "Ayarlar".to_string(),
            subtitle: "Tarayıcı ayarlarını aç".to_string(),
            shortcut: String::new(),
            badge: "Sayfa".to_string(),
            action: CommandAction::OpenSettings,
            score: 78,
        },
        CommandItem {
            title: "Geçmiş".to_string(),
            subtitle: "Gezinme geçmişini aç".to_string(),
            shortcut: "Ctrl+H".to_string(),
            badge: "Sayfa".to_string(),
            action: CommandAction::OpenHistory,
            score: 76,
        },
        CommandItem {
            title: "İndirilenler".to_string(),
            subtitle: "İndirme listesini görüntüle".to_string(),
            shortcut: "Ctrl+J".to_string(),
            badge: "Sayfa".to_string(),
            action: CommandAction::OpenDownloads,
            score: 74,
        },
        CommandItem {
            title: "OxiVault".to_string(),
            subtitle: "Şifreli parola kasasını aç".to_string(),
            shortcut: "Ctrl+Shift+L".to_string(),
            badge: "Güvenlik".to_string(),
            action: CommandAction::OpenVault,
            score: 72,
        },
    ]
}

/// Türkçe büyük/küçük harf kurallarına uygun küçük harfe çevirme (`İ` -> `i`, `I` -> `ı`).
fn tr_lowercase(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            'İ' => out.push('i'),
            'I' => out.push('ı'),
            _ => {
                for lc in ch.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
    out
}

fn match_score(needle: &str, title: &str, secondary: &str, base_bonus: u16) -> Option<u16> {
    if needle.is_empty() {
        return Some(base_bonus);
    }
    let title_l = tr_lowercase(title);
    let sec_l = tr_lowercase(secondary);

    if title_l == needle {
        return Some(base_bonus.saturating_add(400));
    }
    if title_l.starts_with(needle) {
        return Some(base_bonus.saturating_add(300));
    }
    if title_l.contains(needle) {
        return Some(base_bonus.saturating_add(200));
    }
    if sec_l.contains(needle) {
        return Some(base_bonus.saturating_add(100));
    }
    None
}

/// Sorgu metnine göre hızlı komutlar, açık sekmeler, yer imleri ve geçmişi filtreler.
///
/// - `@sekme` veya `@tab` önekiyle başladığında yalnız açık sekmeler aranır.
/// - Boş sorguda hızlı komutlar ve açık sekmeler listelenir.
/// - Yer imleri ve geçmiş arasında URL tekilleştirmesi yapılır.
/// - Güvenlik/fuzz dayanıklılığı için taranan sorgu uzunluğu 256 karakterle sınırlıdır.
pub fn filter_commands(
    query: &str,
    open_tabs: &[(u32, String, String)],
    bookmarks: &[(String, String)],
    history: &[(String, String)],
    limit: usize,
) -> Vec<CommandItem> {
    let cap = limit.min(PALETTE_MAX_ITEMS);
    if cap == 0 {
        return Vec::new();
    }

    let trimmed = truncate_chars(query.trim(), MAX_QUERY_CHARS);
    let lowered = tr_lowercase(trimmed);

    // `@sekme` veya `@tab` öneki yalnızca tam eşleşme veya hemen ardından boşluk varsa tetiklenir
    let (tabs_only, needle) = if lowered == "@sekme" || lowered == "@tab" {
        (true, "")
    } else if let Some(rest) = lowered.strip_prefix("@sekme") {
        if rest.starts_with(char::is_whitespace) {
            (true, rest.trim())
        } else {
            (false, lowered.as_str())
        }
    } else if let Some(rest) = lowered.strip_prefix("@tab") {
        if rest.starts_with(char::is_whitespace) {
            (true, rest.trim())
        } else {
            (false, lowered.as_str())
        }
    } else {
        (false, lowered.as_str())
    };

    let mut results: Vec<CommandItem> = Vec::new();

    if tabs_only {
        for (id, title, url) in open_tabs {
            let display_title = if title.trim().is_empty() { url.as_str() } else { title.as_str() };
            if let Some(score) = match_score(needle, display_title, url, 150) {
                results.push(CommandItem {
                    title: display_title.to_string(),
                    subtitle: url.clone(),
                    shortcut: String::new(),
                    badge: "Sekme".to_string(),
                    action: CommandAction::SwitchTab(*id),
                    score,
                });
            }
        }
    } else if needle.is_empty() {
        results.extend(quick_actions());
        for (id, title, url) in open_tabs {
            let display_title = if title.trim().is_empty() { url.as_str() } else { title.as_str() };
            results.push(CommandItem {
                title: display_title.to_string(),
                subtitle: url.clone(),
                shortcut: String::new(),
                badge: "Sekme".to_string(),
                action: CommandAction::SwitchTab(*id),
                score: 60,
            });
        }
    } else {
        // 1) Hızlı komutlar
        for mut action_item in quick_actions() {
            if let Some(score) = match_score(needle, &action_item.title, &action_item.subtitle, 160) {
                action_item.score = score;
                results.push(action_item);
            }
        }

        // 2) Açık sekmeler
        for (id, title, url) in open_tabs {
            let display_title = if title.trim().is_empty() { url.as_str() } else { title.as_str() };
            if let Some(score) = match_score(needle, display_title, url, 140) {
                results.push(CommandItem {
                    title: display_title.to_string(),
                    subtitle: url.clone(),
                    shortcut: String::new(),
                    badge: "Sekme".to_string(),
                    action: CommandAction::SwitchTab(*id),
                    score,
                });
            }
        }

        // 3) Yer imleri ve geçmiş (URL tekilleştirilmiş)
        let mut seen_urls: HashSet<String> = HashSet::new();
        for (title, url) in bookmarks {
            let key = tr_lowercase(url.trim());
            if key.is_empty() || !seen_urls.insert(key) {
                continue;
            }
            let display_title = if title.trim().is_empty() { url.as_str() } else { title.as_str() };
            if let Some(score) = match_score(needle, display_title, url, 110) {
                results.push(CommandItem {
                    title: display_title.to_string(),
                    subtitle: url.clone(),
                    shortcut: String::new(),
                    badge: "Yer İmi".to_string(),
                    action: CommandAction::Navigate(url.clone()),
                    score,
                });
            }
        }

        for (title, url) in history {
            let key = tr_lowercase(url.trim());
            if key.is_empty() || !seen_urls.insert(key) {
                continue;
            }
            let display_title = if title.trim().is_empty() { url.as_str() } else { title.as_str() };
            if let Some(score) = match_score(needle, display_title, url, 80) {
                results.push(CommandItem {
                    title: display_title.to_string(),
                    subtitle: url.clone(),
                    shortcut: String::new(),
                    badge: "Geçmiş".to_string(),
                    action: CommandAction::Navigate(url.clone()),
                    score,
                });
            }
        }
    }

    results.sort_by(|a, b| b.score.cmp(&a.score));
    results.truncate(cap);
    results
}

/// Komut paletini verilen `pixmap` üzerine çizer.
pub fn draw_command_palette(
    pixmap: &mut tiny_skia::Pixmap,
    query: &str,
    items: &[CommandItem],
    selected: Option<usize>,
    is_dark: bool,
    scale: f32,
) {
    let s = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let visible = items.len().min(PALETTE_MAX_ITEMS);
    let w = PALETTE_WIDTH * s;
    let h = palette_height(visible) * s;

    let (bg, border, divider, row_hover, text_primary, text_secondary, badge_bg, badge_fg, accent) =
        if is_dark {
            (
                Color::new(30, 32, 38, 250),
                Color::new(68, 72, 84, 255),
                Color::new(52, 56, 66, 255),
                Color::new(50, 56, 70, 255),
                Color::new(236, 240, 246, 255),
                Color::new(158, 166, 180, 255),
                Color::new(46, 52, 64, 255),
                Color::new(188, 198, 214, 255),
                Color::new(96, 165, 250, 255),
            )
        } else {
            (
                Color::new(255, 255, 255, 252),
                Color::new(212, 218, 228, 255),
                Color::new(228, 232, 238, 255),
                Color::new(236, 243, 254, 255),
                Color::new(28, 32, 40, 255),
                Color::new(104, 114, 130, 255),
                Color::new(241, 245, 249, 255),
                Color::new(71, 85, 105, 255),
                Color::new(37, 99, 235, 255),
            )
        };

    // Panel gövdesi
    fill_rounded_rect(pixmap, 0.0, 0.0, w, h, 12.0 * s, bg);
    stroke_rounded_rect(pixmap, 0.5 * s, 0.5 * s, w - s, h - s, 12.0 * s, 1.0 * s, border);

    // Giriş alanı metni
    let input_font = 14.0 * s;
    let input_text = if query.is_empty() {
        "Komut yazın veya @sekme ile arayın…"
    } else {
        query
    };
    let input_color = if query.is_empty() {
        text_secondary
    } else {
        text_primary
    };
    let fitted_input = fit_text_exact(input_text, input_font, (PALETTE_WIDTH - 36.0) * s);
    draw_ui_text(
        pixmap,
        &fitted_input,
        16.0 * s,
        (PALETTE_INPUT_HEIGHT - 18.0) * 0.5 * s,
        (PALETTE_WIDTH - 36.0) * s,
        input_font,
        input_color,
        TextAlign::Left,
    );

    if visible == 0 {
        return;
    }

    // Ayırıcı çizgi
    fill_rounded_rect(
        pixmap,
        12.0 * s,
        PALETTE_INPUT_HEIGHT * s,
        (PALETTE_WIDTH - 24.0) * s,
        PALETTE_DIVIDER * s,
        0.0,
        divider,
    );

    let list_top = (PALETTE_INPUT_HEIGHT + PALETTE_DIVIDER + PALETTE_PAD) * s;
    let row_h = PALETTE_ROW_HEIGHT * s;

    for (idx, item) in items.iter().take(visible).enumerate() {
        let ry = list_top + (idx as f32) * row_h;
        let is_selected = selected == Some(idx);

        if is_selected {
            fill_rounded_rect(
                pixmap,
                PALETTE_PAD * s,
                ry,
                (PALETTE_WIDTH - PALETTE_PAD * 2.0) * s,
                row_h - 2.0 * s,
                8.0 * s,
                row_hover,
            );
            fill_rounded_rect(
                pixmap,
                PALETTE_PAD * s,
                ry + 6.0 * s,
                3.0 * s,
                row_h - 14.0 * s,
                1.5 * s,
                accent,
            );
        }

        // Rozet (badge)
        let badge_w = 56.0 * s;
        let badge_x = 18.0 * s;
        let badge_y = ry + (row_h - 20.0 * s) * 0.5;
        fill_rounded_rect(pixmap, badge_x, badge_y, badge_w, 18.0 * s, 5.0 * s, badge_bg);
        let fitted_badge = fit_text_exact(&item.badge, 10.0 * s, badge_w - 6.0 * s);
        draw_ui_text(
            pixmap,
            &fitted_badge,
            badge_x,
            badge_y + 3.0 * s,
            badge_w,
            10.0 * s,
            badge_fg,
            TextAlign::Center,
        );

        // Başlık + kısayol
        let title_x = badge_x + badge_w + 10.0 * s;
        let shortcut_w = if item.shortcut.is_empty() { 0.0 } else { 90.0 * s };
        let title_max_w = (PALETTE_WIDTH * s - title_x - shortcut_w - 18.0 * s).max(40.0 * s);
        let fitted_title = fit_text_exact(&item.title, 12.5 * s, title_max_w);
        draw_ui_text(
            pixmap,
            &fitted_title,
            title_x,
            ry + 5.0 * s,
            title_max_w,
            12.5 * s,
            text_primary,
            TextAlign::Left,
        );

        if !item.subtitle.is_empty() {
            let fitted_sub = fit_text_exact(&item.subtitle, 10.5 * s, title_max_w);
            draw_ui_text(
                pixmap,
                &fitted_sub,
                title_x,
                ry + 20.0 * s,
                title_max_w,
                10.5 * s,
                text_secondary,
                TextAlign::Left,
            );
        }

        if !item.shortcut.is_empty() {
            let sx = PALETTE_WIDTH * s - shortcut_w - 16.0 * s;
            let fitted_sc = fit_text_exact(&item.shortcut, 10.5 * s, shortcut_w);
            draw_ui_text(
                pixmap,
                &fitted_sc,
                sx,
                ry + 11.0 * s,
                shortcut_w,
                10.5 * s,
                text_secondary,
                TextAlign::Right,
            );
        }
    }
}

/// Palet içi yerel mantıksal koordinatlar için satır hit-test'i.
pub fn hit_test_command_palette(mx: f32, my: f32, item_count: usize) -> Option<usize> {
    if !mx.is_finite() || !my.is_finite() || item_count == 0 {
        return None;
    }
    if mx < 0.0 || mx > PALETTE_WIDTH {
        return None;
    }
    let visible = item_count.min(PALETTE_MAX_ITEMS);
    let list_top = PALETTE_INPUT_HEIGHT + PALETTE_DIVIDER + PALETTE_PAD;
    let list_bottom = list_top + (visible as f32) * PALETTE_ROW_HEIGHT;
    if my < list_top || my >= list_bottom {
        return None;
    }
    let idx = ((my - list_top) / PALETTE_ROW_HEIGHT).floor() as usize;
    (idx < visible).then_some(idx)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tabs() -> Vec<(u32, String, String)> {
        vec![
            (1, "Rust Programlama Dili".to_string(), "https://www.rust-lang.org".to_string()),
            (2, "İstanbul Hava Durumu".to_string(), "https://hava.example.com".to_string()),
            (3, "GitHub Depolarım".to_string(), "https://github.com/Kutay32/oxibrowser".to_string()),
        ]
    }

    #[test]
    fn palette_height_caps_at_max_items() {
        let h0 = palette_height(0);
        let h3 = palette_height(3);
        let h8 = palette_height(8);
        let h50 = palette_height(50);

        assert_eq!(h0, PALETTE_INPUT_HEIGHT);
        assert!(h3 > h0);
        assert!(h8 > h3);
        assert_eq!(h8, h50);
    }

    #[test]
    fn group_palette_handles_turkish_titles_and_membership() {
        let mut r = crate::tab_groups::TabGroupRegistry::default();
        let id = r.create_group("Araştırma", crate::tab_groups::TabGroupColor::Blue);
        assert_eq!(group_commands("grup ekle araştır", r.groups(), None)[0].action, CommandAction::AssignGroup(Some(id)));
        assert_eq!(group_commands("grup ad Çalışma", r.groups(), Some(id))[0].action, CommandAction::RenameGroup("Çalışma".into()));
        assert_eq!(group_commands("grup renk mor", r.groups(), Some(id))[0].action, CommandAction::ColorGroup(crate::tab_groups::TabGroupColor::Purple));
        assert_eq!(group_commands("grup çıkar", r.groups(), Some(id))[0].action, CommandAction::AssignGroup(None));
    }

    #[test]
    fn empty_query_returns_quick_actions_and_tabs_capped() {
        let tabs = sample_tabs();
        let all = filter_commands("", &tabs, &[], &[], 100);
        assert_eq!(all.len(), PALETTE_MAX_ITEMS);
        assert_eq!(all[0].action, CommandAction::NewTab);
        assert_eq!(all[1].action, CommandAction::IncognitoTab);
    }

    #[test]
    fn tab_prefix_filters_only_open_tabs() {
        let tabs = sample_tabs();
        let bookmarks = vec![("Rust Kitabı".to_string(), "https://doc.rust-lang.org/book/".to_string())];
        let res_tr = filter_commands("@sekme rust", &tabs, &bookmarks, &[], 8);
        assert_eq!(res_tr.len(), 1);
        assert_eq!(res_tr[0].action, CommandAction::SwitchTab(1));

        let res_en = filter_commands("@TAB github", &tabs, &bookmarks, &[], 8);
        assert_eq!(res_en.len(), 1);
        assert_eq!(res_en[0].action, CommandAction::SwitchTab(3));

        let all_tabs = filter_commands("@sekme", &tabs, &bookmarks, &[], 8);
        assert_eq!(all_tabs.len(), 3);

        // `@sekmefoo` sekme modu olarak tetiklenmemeli
        let not_tab_mode = filter_commands("@sekmefoo", &tabs, &bookmarks, &[], 8);
        assert!(not_tab_mode.is_empty());
    }

    #[test]
    fn turkish_dotted_i_lowercase_matches_istanbul_and_indirilenler() {
        let tabs = sample_tabs();
        let ist = filter_commands("istanbul", &tabs, &[], &[], 8);
        assert_eq!(ist.len(), 1);
        assert_eq!(ist[0].action, CommandAction::SwitchTab(2));

        let ind = filter_commands("indirilenler", &tabs, &[], &[], 8);
        assert_eq!(ind.len(), 1);
        assert_eq!(ind[0].action, CommandAction::OpenDownloads);
    }

    #[test]
    fn pin_and_unpin_queries_match_toggle_pin_command() {
        for q in ["sabitle", "pin", "unpin", "SABİTLE"] {
            let res = filter_commands(q, &[], &[], &[], 8);
            assert!(
                res.iter().any(|item| item.action == CommandAction::TogglePinActiveTab),
                "query {q:?} TogglePinActiveTab döndürmeli"
            );
        }
    }

    #[test]
    fn turkish_lowercase_and_url_deduplication_work() {
        let bookmarks = vec![
            ("Örnek Site".to_string(), "https://ornek.example.com/sayfa".to_string()),
            ("İndeks".to_string(), "https://idx.example.com".to_string()),
        ];
        let history = vec![
            ("Örnek Site Tekrar".to_string(), "HTTPS://ORNEK.EXAMPLE.COM/SAYFA".to_string()),
            ("Özel Araçlar".to_string(), "https://ozel.example.com".to_string()),
        ];

        let res = filter_commands("ÖRNEK", &[], &bookmarks, &history, 8);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].badge, "Yer İmi");
        assert_eq!(res[0].action, CommandAction::Navigate("https://ornek.example.com/sayfa".to_string()));
    }

    #[test]
    fn fuzz_long_utf8_query_does_not_panic() {
        let long_q = "şğıöüçŞĞİÖÜÇ🚀".repeat(80);
        let res = filter_commands(&long_q, &sample_tabs(), &[], &[], 8);
        assert!(res.len() <= PALETTE_MAX_ITEMS);
        assert_eq!(filter_commands("a", &sample_tabs(), &[], &[], 0).len(), 0);
    }

    #[test]
    fn hit_test_checks_bounds_and_non_finite() {
        let list_top = PALETTE_INPUT_HEIGHT + PALETTE_DIVIDER + PALETTE_PAD;
        assert_eq!(hit_test_command_palette(100.0, list_top + 1.0, 4), Some(0));
        assert_eq!(hit_test_command_palette(100.0, list_top + PALETTE_ROW_HEIGHT + 5.0, 4), Some(1));
        assert_eq!(hit_test_command_palette(100.0, list_top + 4.0 * PALETTE_ROW_HEIGHT, 4), None);
        assert_eq!(hit_test_command_palette(-1.0, list_top + 10.0, 4), None);
        assert_eq!(hit_test_command_palette(PALETTE_WIDTH + 1.0, list_top + 10.0, 4), None);
        assert_eq!(hit_test_command_palette(f32::NAN, list_top + 10.0, 4), None);
        assert_eq!(hit_test_command_palette(10.0, f32::INFINITY, 4), None);
        assert_eq!(hit_test_command_palette(10.0, list_top + 5.0, 0), None);
    }

    #[test]
    fn draw_command_palette_renders_both_themes_and_guards_scale() {
        let items = filter_commands("", &sample_tabs(), &[], &[], 4);
        let h = palette_height(items.len()).ceil() as u32;
        let mut pixmap = tiny_skia::Pixmap::new(PALETTE_WIDTH as u32, h).unwrap();

        draw_command_palette(&mut pixmap, "rust", &items, Some(0), true, 1.0);
        assert!(pixmap.pixel(20, 20).unwrap().alpha() > 0);

        draw_command_palette(&mut pixmap, "", &items, Some(1), false, f32::NAN);
        assert!(pixmap.pixel(20, 20).unwrap().alpha() > 0);
    }
}
