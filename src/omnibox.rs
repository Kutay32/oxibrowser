//! Hızlı O(n) Omnibox (adres çubuğu) öneri motoru ve çizimi.

use crate::browser::{Bookmark, HistoryEntry};
use crate::render::fill_rounded_rect;
use crate::types::{Color, TextAlign};
use tiny_skia::Pixmap;

pub const OMNIBOX_ROW_HEIGHT: f32 = 28.0;
pub const OMNIBOX_MAX_ITEMS: usize = 5;

const USER_PAGES: &[(&str, &str)] = &[
    ("Ayarlar", "about:settings"),
    ("Geçmiş", "about:history"),
    ("İndirilenler", "about:downloads"),
    ("Yer İmleri", "about:bookmarks"),
    ("Hesap", "about:account"),
    ("OxiVault — Şifre Kasası", "about:vault"),
    ("Chrome/Edge'den İçe Aktar", "about:import"),
];

const ADVANCED_PAGES: &[(&str, &str)] = &[
    ("Güvenlik ve TLS", "about:security"),
    ("OxiShield — Koruma", "about:shield"),
    ("Performans ve Hızlandırma", "about:performance"),
    ("Şifreler", "about:passwords"),
    ("Cookie'ler", "about:cookies"),
    ("Sync", "about:sync"),
    ("Uzantılar", "about:extensions"),
    ("DevTools", "about:devtools"),
    ("Sürüm Bilgisi", "about:version"),
    ("Profil", "about:profile"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SuggestionKind {
    Bookmark,
    History,
    InternalPage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OmniboxSuggestion {
    pub title: String,
    pub url: String,
    pub kind: SuggestionKind,
    pub score: u16,
}

/// Şerit toplam mantıksal yüksekliği.
pub fn omnibox_height(count: usize) -> f32 {
    if count == 0 {
        0.0
    } else {
        count as f32 * OMNIBOX_ROW_HEIGHT + 4.0
    }
}

struct CandidateRef<'a> {
    title: &'a str,
    url: &'a str,
    kind: SuggestionKind,
    score: u16,
}

fn score_ascii_ci(haystack: &[u8], needle_lc: &[u8]) -> u16 {
    if needle_lc.is_empty() || haystack.len() < needle_lc.len() {
        return 0;
    }
    if haystack[..needle_lc.len()]
        .iter()
        .zip(needle_lc.iter())
        .all(|(h, n)| h.to_ascii_lowercase() == *n)
    {
        return 100;
    }
    if haystack
        .windows(needle_lc.len())
        .skip(1)
        .any(|win| win.iter().zip(needle_lc.iter()).all(|(h, n)| h.to_ascii_lowercase() == *n))
    {
        60
    } else {
        0
    }
}

fn score_candidate_field(haystack_lc: &str, needle_lc: &str) -> u16 {
    if haystack_lc.starts_with(needle_lc) {
        100
    } else if haystack_lc.contains(needle_lc) {
        60
    } else {
        0
    }
}

fn score_field(haystack: &str, needle_lc: &str, scratch: &mut String) -> u16 {
    if haystack.is_ascii() {
        if !needle_lc.is_ascii() {
            return 0;
        }
        return score_ascii_ci(haystack.as_bytes(), needle_lc.as_bytes());
    }
    if haystack.contains('Σ') {
        return score_candidate_field(&haystack.to_lowercase(), needle_lc);
    }
    scratch.clear();
    for ch in haystack.chars() {
        for lc in ch.to_lowercase() {
            scratch.push(lc);
        }
    }
    score_candidate_field(scratch, needle_lc)
}

fn score_pair(title: &str, url: &str, needle_lc: &str, scratch: &mut String) -> u16 {
    let url_score = score_field(url, needle_lc, scratch);
    if url_score == 100 {
        return 100;
    }
    let title_score = score_field(title, needle_lc, scratch);
    url_score.max(title_score)
}

fn can_enter_top(top: &[CandidateRef<'_>], max_items: usize, score: u16, url: &str) -> bool {
    if top.len() < max_items {
        return true;
    }
    let Some(worst) = top.last() else {
        return true;
    };
    score > worst.score || (score == worst.score && url < worst.url)
}

fn insert_top<'a>(
    top: &mut Vec<CandidateRef<'a>>,
    max_items: usize,
    candidate: CandidateRef<'a>,
) {
    if let Some(pos) = top.iter().position(|item| item.url == candidate.url) {
        if candidate.score <= top[pos].score {
            return;
        }
        top.remove(pos);
    } else if !can_enter_top(top, max_items, candidate.score, candidate.url) {
        return;
    } else if top.len() >= max_items {
        top.pop();
    }

    let insert_at = top
        .iter()
        .position(|item| {
            candidate.score > item.score
                || (candidate.score == item.score && candidate.url < item.url)
        })
        .unwrap_or(top.len());
    top.insert(insert_at, candidate);
}

/// Tek geçişli puanlama ve URL tekilleştirme ile sınırlı öneri listesi üretir.
pub fn suggest(
    query: &str,
    bookmarks: &[Bookmark],
    history: &[HistoryEntry],
    limit: usize,
) -> Vec<OmniboxSuggestion> {
    let q = query.trim().to_lowercase();
    let max_items = limit.min(OMNIBOX_MAX_ITEMS);
    if q.is_empty() || max_items == 0 {
        return Vec::new();
    }

    let mut top: Vec<CandidateRef<'_>> = Vec::with_capacity(max_items);
    let mut scratch = String::new();

    for bm in bookmarks {
        if !can_enter_top(&top, max_items, 125, bm.url.as_str()) {
            continue;
        }
        let base = score_pair(&bm.title, &bm.url, &q, &mut scratch);
        if base > 0 {
            insert_top(
                &mut top,
                max_items,
                CandidateRef {
                    title: &bm.title,
                    url: &bm.url,
                    kind: SuggestionKind::Bookmark,
                    score: base.saturating_add(25),
                },
            );
        }
    }

    let hist_len = history.len();
    if top.len() < max_items || top.last().is_none_or(|w| w.score <= 115) {
        for (idx, entry) in history.iter().enumerate() {
            // Daha yeni geçmiş kayıtlarına küçük yakınlık bonusu (0..=15)
            let recency_bonus = if hist_len <= 1 {
                15
            } else {
                ((idx as f32 / (hist_len - 1) as f32) * 15.0).round() as u16
            };
            let max_score = 100u16.saturating_add(recency_bonus);
            if !can_enter_top(&top, max_items, max_score, entry.url.as_str()) {
                continue;
            }
            let base = score_pair(&entry.title, &entry.url, &q, &mut scratch);
            if base > 0 {
                insert_top(
                    &mut top,
                    max_items,
                    CandidateRef {
                        title: &entry.title,
                        url: &entry.url,
                        kind: SuggestionKind::History,
                        score: base.saturating_add(recency_bonus),
                    },
                );
            }
        }
    }

    if top.len() < max_items || top.last().is_none_or(|w| w.score <= 100) {
        for &(title, url) in USER_PAGES {
            if !can_enter_top(&top, max_items, 100, url) {
                continue;
            }
            let base = score_pair(title, url, &q, &mut scratch);
            if base > 0 {
                insert_top(
                    &mut top,
                    max_items,
                    CandidateRef {
                        title,
                        url,
                        kind: SuggestionKind::InternalPage,
                        score: base,
                    },
                );
            }
        }

        if q.starts_with("about:") {
            for &(title, url) in ADVANCED_PAGES {
                if !can_enter_top(&top, max_items, 100, url) {
                    continue;
                }
                let base = score_pair(title, url, &q, &mut scratch);
                if base > 0 {
                    insert_top(
                        &mut top,
                        max_items,
                        CandidateRef {
                            title,
                            url,
                            kind: SuggestionKind::InternalPage,
                            score: base,
                        },
                    );
                }
            }
        }
    }

    top.into_iter()
        .map(|item| OmniboxSuggestion {
            title: item.title.to_string(),
            url: item.url.to_string(),
            kind: item.kind,
            score: item.score,
        })
        .collect()
}

/// Verilen mantıksal koordinatta hangi öneri satırına denk geldiğini döndürür.
pub fn hit_test(
    mx: f32,
    my: f32,
    bar_y: f32,
    logical_width: f32,
    count: usize,
) -> Option<usize> {
    if count == 0 || mx < 0.0 || mx >= logical_width {
        return None;
    }
    let start_y = bar_y + 2.0;
    let total_h = count as f32 * OMNIBOX_ROW_HEIGHT;
    if my < start_y || my >= start_y + total_h {
        return None;
    }
    let idx = ((my - start_y) / OMNIBOX_ROW_HEIGHT) as usize;
    if idx < count {
        Some(idx)
    } else {
        None
    }
}

/// Omnibox öneri şeridini `pixmap` üzerine çizer.
#[allow(clippy::too_many_arguments)]
pub fn draw_omnibox(
    pixmap: &mut Pixmap,
    width: u32,
    bar_y: f32,
    suggestions: &[OmniboxSuggestion],
    selected: Option<usize>,
    hovered: Option<usize>,
    scale: f32,
    logical_width: f32,
    palette: &crate::theme::ThemePalette,
) {
    if suggestions.is_empty() {
        return;
    }
    let h = omnibox_height(suggestions.len());

    // Arka plan & dış çerçeve
    crate::render::fill_solid_rect(
        pixmap,
        0.0,
        bar_y * scale,
        width as f32,
        h * scale,
        palette.popup_card_bg,
    );
    crate::render::stroke_rounded_rect(
        pixmap,
        0.5 * scale,
        (bar_y + 0.5) * scale,
        (width as f32 - 1.0 * scale).max(0.0),
        (h - 1.0).max(0.0) * scale,
        8.0 * scale,
        1.0 * scale,
        palette.popup_border,
    );

    for (idx, item) in suggestions.iter().enumerate() {
        let row_y = bar_y + 2.0 + idx as f32 * OMNIBOX_ROW_HEIGHT;
        let is_selected = selected == Some(idx);
        let is_hovered = hovered == Some(idx);

        if is_selected || is_hovered {
            let bg = if is_selected {
                palette.accent_soft
            } else {
                palette.popup_hover_bg
            };
            fill_rounded_rect(
                pixmap,
                8.0 * scale,
                (row_y + 1.0) * scale,
                (logical_width - 16.0).max(40.0) * scale,
                (OMNIBOX_ROW_HEIGHT - 2.0) * scale,
                6.0 * scale,
                bg,
            );
        }

        let (icon_name, badge_color) = match item.kind {
            SuggestionKind::Bookmark => ("star", Color::new(249, 171, 0, 255)),
            SuggestionKind::History => ("history", palette.icon_muted),
            SuggestionKind::InternalPage => ("settings", palette.accent),
        };
        crate::icons::draw_icon(
            pixmap,
            icon_name,
            16.0 * scale,
            (row_y + 6.0) * scale,
            16.0 * scale,
            badge_color,
        );

        let title_x = 40.0;
        let max_title_w = (logical_width * 0.42).clamp(120.0, 420.0);
        let title_text = if item.title.trim().is_empty() {
            item.url.as_str()
        } else {
            item.title.as_str()
        };
        crate::render::draw_ui_text(
            pixmap,
            title_text,
            title_x * scale,
            (row_y + 7.0) * scale,
            max_title_w * scale,
            12.0 * scale,
            palette.text_primary,
            TextAlign::Left,
        );

        let url_x = title_x + max_title_w + 16.0;
        let url_max_w = (logical_width - url_x - 20.0).max(40.0);
        crate::render::draw_ui_text(
            pixmap,
            &item.url,
            url_x * scale,
            (row_y + 7.0) * scale,
            url_max_w * scale,
            11.5 * scale,
            palette.accent,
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

    fn hist(title: &str, url: &str, at: u64) -> HistoryEntry {
        HistoryEntry {
            title: title.to_string(),
            url: url.to_string(),
            visited_at: at,
        }
    }

    #[test]
    fn empty_query_returns_no_suggestions() {
        let bookmarks = vec![bm("Rust", "https://rust-lang.org")];
        let history = vec![hist("GitHub", "https://github.com", 10)];
        assert!(suggest("", &bookmarks, &history, 5).is_empty());
        assert!(suggest("   ", &bookmarks, &history, 5).is_empty());
        assert_eq!(omnibox_height(0), 0.0);
    }

    #[test]
    fn prefix_match_ranks_above_substring_match() {
        let history = vec![
            hist("Learn Rust Guide", "https://docs.example/learn-rust", 1),
            hist("Rust Lang", "https://rust-lang.org", 2),
        ];
        let res = suggest("rust", &[], &history, 5);
        assert_eq!(res.len(), 2);
        assert_eq!(res[0].url, "https://rust-lang.org");
        assert!(res[0].score > res[1].score);
    }

    #[test]
    fn deduplicates_by_url_keeping_highest_score() {
        let bookmarks = vec![bm("GitHub", "https://github.com")];
        let history = vec![hist("GitHub", "https://github.com", 50)];
        let res = suggest("github", &bookmarks, &history, 5);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].kind, SuggestionKind::Bookmark);
        assert_eq!(res[0].score, 125);
    }

    #[test]
    fn handles_turkish_utf8_queries_and_internal_pages() {
        let bookmarks = vec![bm("Şifrelerim Notu", "https://not.example/sifre")];
        let res = suggest("şifre", &bookmarks, &[], 5);
        assert!(!res.is_empty());
        assert_eq!(res[0].url, "https://not.example/sifre");

        let internal = suggest("about:va", &[], &[], 5);
        assert_eq!(internal.len(), 1);
        assert_eq!(internal[0].url, "about:vault");
        assert_eq!(internal[0].kind, SuggestionKind::InternalPage);
    }

    #[test]
    fn hides_advanced_about_pages_unless_about_prefix_typed() {
        let plain = suggest("sec", &[], &[], 5);
        assert!(plain.iter().all(|s| s.url != "about:security"));

        let explicit = suggest("about:sec", &[], &[], 5);
        assert!(explicit.iter().any(|s| s.url == "about:security"));
    }

    #[test]
    fn hit_test_maps_rows_and_rejects_outside() {
        let bar_y = 93.0;
        assert_eq!(hit_test(100.0, bar_y + 3.0, bar_y, 1200.0, 3), Some(0));
        assert_eq!(hit_test(100.0, bar_y + 2.0 + OMNIBOX_ROW_HEIGHT + 5.0, bar_y, 1200.0, 3), Some(1));
        assert_eq!(hit_test(100.0, bar_y + 2.0 + OMNIBOX_ROW_HEIGHT * 2.0 + 5.0, bar_y, 1200.0, 3), Some(2));
        assert_eq!(hit_test(100.0, bar_y - 1.0, bar_y, 1200.0, 3), None);
        assert_eq!(hit_test(100.0, bar_y + omnibox_height(3) + 1.0, bar_y, 1200.0, 3), None);
        assert_eq!(hit_test(-5.0, bar_y + 10.0, bar_y, 1200.0, 3), None);
        assert_eq!(hit_test(100.0, bar_y + 10.0, bar_y, 1200.0, 0), None);
    }

    #[test]
    fn limit_is_capped_at_omnibox_max_items() {
        let history: Vec<HistoryEntry> = (0..12)
            .map(|i| hist(&format!("Site {i}"), &format!("https://site{i}.example"), i as u64))
            .collect();
        let res = suggest("site", &[], &history, 50);
        assert_eq!(res.len(), OMNIBOX_MAX_ITEMS);
        assert_eq!(suggest("site", &[], &history, 2).len(), 2);
    }

    #[test]
    fn bounded_top_preserves_duplicates_tie_order_and_turkish_matching() {
        use std::collections::HashSet;

        fn naive_suggest(
            query: &str,
            bookmarks: &[Bookmark],
            history: &[HistoryEntry],
            limit: usize,
        ) -> Vec<OmniboxSuggestion> {
            let q = query.trim().to_lowercase();
            let max_items = limit.min(OMNIBOX_MAX_ITEMS);
            if q.is_empty() || max_items == 0 {
                return Vec::new();
            }
            let score = |title: &str, url: &str| -> u16 {
                let tl = title.to_lowercase();
                let ul = url.to_lowercase();
                if ul.starts_with(&q) || tl.starts_with(&q) {
                    100
                } else if ul.contains(&q) || tl.contains(&q) {
                    60
                } else {
                    0
                }
            };
            let mut candidates = Vec::new();
            for bm in bookmarks {
                let base = score(&bm.title, &bm.url);
                if base > 0 {
                    candidates.push(OmniboxSuggestion {
                        title: bm.title.clone(),
                        url: bm.url.clone(),
                        kind: SuggestionKind::Bookmark,
                        score: base.saturating_add(25),
                    });
                }
            }
            let hist_len = history.len();
            for (idx, entry) in history.iter().enumerate() {
                let base = score(&entry.title, &entry.url);
                if base > 0 {
                    let recency = if hist_len <= 1 {
                        15
                    } else {
                        ((idx as f32 / (hist_len - 1) as f32) * 15.0).round() as u16
                    };
                    candidates.push(OmniboxSuggestion {
                        title: entry.title.clone(),
                        url: entry.url.clone(),
                        kind: SuggestionKind::History,
                        score: base.saturating_add(recency),
                    });
                }
            }
            for &(title, url) in USER_PAGES {
                let base = score(title, url);
                if base > 0 {
                    candidates.push(OmniboxSuggestion {
                        title: title.to_string(),
                        url: url.to_string(),
                        kind: SuggestionKind::InternalPage,
                        score: base,
                    });
                }
            }
            if q.starts_with("about:") {
                for &(title, url) in ADVANCED_PAGES {
                    let base = score(title, url);
                    if base > 0 {
                        candidates.push(OmniboxSuggestion {
                            title: title.to_string(),
                            url: url.to_string(),
                            kind: SuggestionKind::InternalPage,
                            score: base,
                        });
                    }
                }
            }
            candidates.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.url.cmp(&b.url)));
            let mut seen = HashSet::new();
            let mut out = Vec::with_capacity(max_items);
            for item in candidates {
                if seen.insert(item.url.clone()) {
                    out.push(item);
                    if out.len() >= max_items {
                        break;
                    }
                }
            }
            out
        }

        let bookmarks = vec![
            bm("Rehber ilk", "https://dup.example/a"),
            bm("Rehber ikinci", "https://dup.example/a"),
            bm("Rehber B", "https://b.example"),
            bm("Diğer rehber", "https://upgrade.example"),
            bm("Çağrı Merkezi", "https://cagri.example"),
            bm("İstanbul Haber", "https://ist.example"),
            bm("Şifre Kasa", "https://sifre.example"),
        ];
        let history = vec![
            hist("Rehber çok eski", "https://dup.example/a", 1),
            hist("Rehber X", "https://x.example", 2),
            hist("Rehber C", "https://c.example", 3),
            hist("Rehber yükseltme", "https://upgrade.example", 4),
            hist("Rehber Z", "https://z.example", 5),
            hist("Rehber D", "https://d.example", 6),
        ];

        for query in [
            "rehber",
            "REHBER",
            "çağrı",
            "İstanbul",
            "şifre",
            "about:s",
            "about:g",
            "yok",
        ] {
            for limit in [0, 1, 2, 5, 10] {
                assert_eq!(
                    suggest(query, &bookmarks, &history, limit),
                    naive_suggest(query, &bookmarks, &history, limit),
                    "fark bulundu: query={query:?}, limit={limit}"
                );
            }
        }

        // Aynı yüksek skorlu URL'nin tekrarı daha düşük skorlu ayrı URL'leri itmemeli.
        let dup_res = suggest("rehber", &bookmarks[..2], &history[..1], 5);
        assert_eq!(dup_res.len(), 1);
        assert_eq!(dup_res[0].title, "Rehber ilk");
        assert_eq!(dup_res[0].score, 125);

        let mixed = suggest("rehber", &bookmarks, &history, 5);
        assert_eq!(mixed[0].url, "https://b.example");
        assert_eq!(mixed[1].url, "https://dup.example/a");
        assert_eq!(mixed[1].title, "Rehber ilk");
        assert!(mixed.iter().any(|s| s.url == "https://upgrade.example" && s.kind == SuggestionKind::History));
    }
}
