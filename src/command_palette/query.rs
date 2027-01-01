use super::{MAX_QUERY_CHARS, PALETTE_MAX_ITEMS};
use crate::render::measure_ui_text_width;
use std::borrow::Cow;
use unicode_segmentation::UnicodeSegmentation;

/// Keyboard, clipboard and AccessKit share the same limit as the search index.
pub(crate) fn append(query: &mut String, text: &str) -> bool {
    let mut room = MAX_QUERY_CHARS.saturating_sub(query.chars().count());
    let before = query.len();
    for cluster in text.graphemes(true) {
        if room == 0 {
            break;
        }
        if cluster
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        {
            continue;
        }
        let size = cluster.chars().count();
        if size > room {
            break;
        }
        query.push_str(cluster);
        room -= size;
    }
    query.len() != before
}

pub(crate) fn backspace(query: &mut String, word: bool) -> bool {
    let Some((last, _)) = query.grapheme_indices(true).next_back() else {
        return false;
    };
    let cut = if word {
        let mut end = query.grapheme_indices(true).rev();
        let space = |g: &str| g.chars().next().is_some_and(char::is_whitespace);
        end.find(|(_, g)| !space(g));
        end.find(|(_, g)| space(g)).map_or(0, |(i, g)| i + g.len())
    } else {
        last
    };
    query.truncate(cut);
    true
}

pub(crate) fn page(selected: Option<usize>, count: usize, down: bool) -> Option<usize> {
    let last = count.checked_sub(1)?;
    let current = selected.unwrap_or_default().min(last);
    Some(if down {
        current.saturating_add(PALETTE_MAX_ITEMS).min(last)
    } else {
        current.saturating_sub(PALETTE_MAX_ITEMS)
    })
}

/// Only elide the display value. Keep the original query for matching and accessibility.
pub(super) fn visible(text: &str, size: f32, width: f32) -> Cow<'_, str> {
    if !width.is_finite() || width <= 0.0 {
        return Cow::Borrowed("");
    }
    if measure_ui_text_width(text, size) <= width {
        return Cow::Borrowed(text);
    }
    if measure_ui_text_width("…", size) > width {
        return Cow::Borrowed("");
    }
    let trimmed = text.trim_start();
    let mut lowered = String::new();
    let mut prefix = "";
    let mut body = text;
    if super::parse_query_mode(trimmed, &mut lowered).0 {
        if let Some(i) = trimmed.find(char::is_whitespace) {
            let rest = trimmed[i..].trim_start();
            let scope = &trimmed[..trimmed.len() - rest.len()];
            let last = rest.graphemes(true).next_back().unwrap_or_default();
            if measure_ui_text_width(&format!("{scope}…{last}"), size) <= width {
                prefix = scope;
                body = rest;
            }
        }
    }
    let starts: Vec<_> = body.grapheme_indices(true).map(|(i, _)| i).collect();
    let first = starts.partition_point(|&i| {
        measure_ui_text_width(&format!("{prefix}…{}", &body[i..]), size) > width
    });
    let start = starts.get(first).copied().unwrap_or(body.len());
    Cow::Owned(format!("{prefix}…{}", &body[start..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_filters_controls_and_never_splits_a_cluster_at_the_limit() {
        let mut q = String::new();
        assert!(append(&mut q, "İz\r\nmir\t\0\u{2028}"));
        assert_eq!(q, "İzmir");
        q = "ç".repeat(MAX_QUERY_CHARS - 1);
        assert!(!append(&mut q, "a\u{301}"));
        assert!(append(&mut q, "ğextra"));
        assert_eq!(q.chars().count(), MAX_QUERY_CHARS);
        assert!(q.ends_with('ğ'));
        assert!(!append(&mut q, "x"));
    }

    #[test]
    fn delete_clusters_and_words_without_splitting_unicode() {
        let mut q = String::from("@sekme İzmir a\u{301}👩‍💻");
        assert!(backspace(&mut q, false));
        assert!(backspace(&mut q, false));
        assert_eq!(q, "@sekme İzmir ");
        assert!(backspace(&mut q, true));
        assert_eq!(q, "@sekme ");
        assert!(backspace(&mut q, true));
        assert!(!backspace(&mut q, true));
    }

    #[test]
    fn visible_tail_fits_at_both_scales_with_and_without_counter() {
        let text = format!("{}İzmir", "a\u{301}ş".repeat(65));
        for scale in [1.0, 1.5] {
            let size = 14.0 * scale;
            for width in [484.0 * scale, 420.0 * scale] {
                let fit = visible(&text, size, width);
                assert!(fit.starts_with('…') && fit.ends_with("İzmir"));
                assert_ne!(fit.chars().nth(1), Some('\u{301}'));
                assert!(measure_ui_text_width(&fit, size) <= width);
                assert_eq!(visible("İzmir", size, width), "İzmir");
                for scope in ["@sekme ", "@TAB "] {
                    let scoped = format!("{scope}{text}");
                    let display = visible(&scoped, size, width);
                    assert!(display.starts_with(&format!("{scope}…")));
                    assert!(display.ends_with("İzmir"));
                    assert!(measure_ui_text_width(&display, size) <= width);
                }
            }
            assert_eq!(visible("abc", size, 0.01), "");
        }
    }

    #[test]
    fn invalid_or_tiny_widths_never_cut_into_a_grapheme() {
        for width in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            assert_eq!(visible("@sekme", 14.0, width), "");
        }
        let width = measure_ui_text_width("…a", 14.0) + 0.1;
        let result = visible("@sekme deneme a", 14.0, width);
        assert!(result.starts_with('…') && result.ends_with('a'));
        assert!(measure_ui_text_width(&result, 14.0) <= width);
        assert!(visible("@sekme", 14.0, width).starts_with('…'));
    }

    #[test]
    fn page_navigation_clamps_and_selection_remains_visible() {
        assert_eq!(page(None, 0, true), None);
        assert_eq!(page(Some(6), 50, true), Some(14));
        assert_eq!(page(Some(6), 50, false), Some(0));
        assert_eq!(page(Some(46), 50, true), Some(49));
        for count in 1..=128 {
            for index in 0..count {
                for down in [true, false] {
                    let selected = page(Some(index), count, down).unwrap();
                    let scroll =
                        super::super::tab_result_scroll_for_selection(count, Some(selected), index);
                    assert!(
                        selected < count
                            && (scroll..scroll + PALETTE_MAX_ITEMS).contains(&selected)
                    );
                }
            }
        }
    }
}
