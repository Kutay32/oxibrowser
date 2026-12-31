//! Hızlı O(n) Omnibox (adres çubuğu) öneri motoru ve çizimi.

use crate::browser::{Bookmark, HistoryEntry};
use crate::render::fill_rounded_rect;
use crate::types::{Color, TextAlign};
use std::collections::VecDeque;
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

const fn build_byte_mask_lut() -> [u64; 256] {
    let mut lut = [0u64; 256];
    let mut b = 0usize;
    while b < 256 {
        let mut m = match b as u8 {
            b'a'..=b'z' => 1u64 << (b - b'a' as usize),
            b'0'..=b'9' => 1u64 << (26 + (b - b'0' as usize)),
            b' ' => 1u64 << 36,
            b'-' => 1u64 << 37,
            b'_' => 1u64 << 38,
            b'.' => 1u64 << 39,
            b'/' => 1u64 << 40,
            b':' => 1u64 << 41,
            b'?' => 1u64 << 42,
            b'&' => 1u64 << 43,
            b'=' => 1u64 << 44,
            b'#' => 1u64 << 45,
            b'%' => 1u64 << 46,
            _ => 1u64 << (47 + (b & 15)),
        };
        if b >= 0x80 {
            m |= 1u64 << 63;
        }
        lut[b] = m;
        b += 1;
    }
    lut
}

const BYTE_MASK_LUT: [u64; 256] = build_byte_mask_lut();

const fn build_ascii_ci_byte_mask_lut() -> [u64; 256] {
    let mut lut = build_byte_mask_lut();
    let mut b = b'A' as usize;
    while b <= b'Z' as usize {
        lut[b] = lut[b + 32];
        b += 1;
    }
    lut
}

pub(crate) const ASCII_CI_BYTE_MASK_LUT: [u64; 256] = build_ascii_ci_byte_mask_lut();

#[inline]
pub(crate) fn byte_mask(bytes: &[u8]) -> u64 {
    let mut mask = 0u64;
    for &b in bytes {
        mask |= BYTE_MASK_LUT[b as usize];
    }
    mask
}

#[inline]
fn contains_fast(haystack: &str, needle: &str, needle_bytes: &[u8]) -> bool {
    if needle_bytes.len() == 1 {
        haystack.as_bytes().contains(&needle_bytes[0])
    } else {
        haystack.contains(needle)
    }
}

fn lowercase_and_mask_append_std_unicode(s: &str, out: &mut String) -> (usize, usize, u64) {
    let start = out.len();
    if s.contains('Σ') {
        out.push_str(&s.to_lowercase());
    } else {
        out.reserve(s.len());
        for ch in s.chars() {
            if ch.is_ascii() {
                out.push(ch.to_ascii_lowercase());
            } else {
                for lc in ch.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
    let end = out.len();
    let mask = byte_mask(&out.as_bytes()[start..end]);
    (start, end, mask)
}

fn lowercase_and_mask_append_std(s: &str, out: &mut String) -> (usize, usize, u64) {
    let bytes = s.as_bytes();
    let mut mask = 0u64;
    let mut non_ascii = 0u8;
    let mut has_upper = false;
    for &b in bytes {
        non_ascii |= b;
        has_upper |= b.wrapping_sub(b'A') < 26;
        mask |= ASCII_CI_BYTE_MASK_LUT[b as usize];
    }
    if non_ascii >= 0x80 {
        return lowercase_and_mask_append_std_unicode(s, out);
    }
    let start = out.len();
    out.push_str(s);
    if has_upper {
        out[start..].make_ascii_lowercase();
    }
    (start, out.len(), mask)
}

fn lowercase_query_std(query: &str, out: &mut String) {
    out.clear();
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return;
    }
    if trimmed.is_ascii() {
        out.push_str(trimmed);
        out.make_ascii_lowercase();
    } else {
        out.push_str(&trimmed.to_lowercase());
    }
}

#[derive(Debug, Clone, Copy)]
struct OmniboxEntry {
    title_mask: u64,
    url_mask: u64,
    title_start: usize,
    title_len: usize,
    url_start: usize,
    url_len: usize,
}

#[inline]
fn score_indexed_pair(
    arena: &str,
    entry: &OmniboxEntry,
    q: &str,
    q_bytes: &[u8],
    url_may: bool,
    title_may: bool,
    prefix_only: bool,
) -> u16 {
    let mut url_score = 0u16;
    if url_may {
        let url_start = entry.url_start;
        let url_lc = &arena[url_start..url_start + entry.url_len];
        if url_lc.starts_with(q) {
            return 100;
        }
        if !prefix_only && contains_fast(url_lc, q, q_bytes) {
            url_score = 60;
        }
    }
    if title_may {
        let title_start = entry.title_start;
        let title_lc = &arena[title_start..title_start + entry.title_len];
        if title_lc.starts_with(q) {
            return 100;
        }
        if !prefix_only && url_score == 0 && contains_fast(title_lc, q, q_bytes) {
            return 60;
        }
    }
    url_score
}

#[inline]
fn history_recency_bonus(idx: usize, hist_len: usize) -> u16 {
    if hist_len <= 1 {
        15
    } else {
        ((idx as f32 / (hist_len - 1) as f32) * 15.0).round() as u16
    }
}

#[inline]
fn push_entry(arena: &mut String, title: &str, url: &str) -> OmniboxEntry {
    let (url_start, url_end, url_mask) = lowercase_and_mask_append_std(url, arena);
    let (title_start, title_end, title_mask) = if title == url {
        (url_start, url_end, url_mask)
    } else {
        lowercase_and_mask_append_std(title, arena)
    };
    OmniboxEntry {
        title_mask,
        url_mask,
        title_start,
        title_len: title_end - title_start,
        url_start,
        url_len: url_end - url_start,
    }
}

#[inline]
fn entry_owned_bytes(entry: &OmniboxEntry) -> usize {
    if entry.title_start == entry.url_start && entry.url_len > 0 {
        entry.url_len
    } else {
        entry.url_len.saturating_add(entry.title_len)
    }
}

fn compute_history_bucket_ranges(hist_len: usize) -> [(usize, usize); 16] {
    let mut ranges = [(0usize, 0usize); 16];
    if hist_len == 0 {
        return ranges;
    }
    let mut cursor = 0usize;
    for (bonus, range) in ranges.iter_mut().enumerate() {
        let b = bonus as u16;
        if cursor >= hist_len || history_recency_bonus(cursor, hist_len) > b {
            continue;
        }
        let mut lo = cursor;
        let mut hi = hist_len;
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if history_recency_bonus(mid, hist_len) <= b {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo > cursor {
            *range = (cursor, lo);
            cursor = lo;
        }
    }
    ranges
}

/// Yer imleri için bitişik ön-küçültülmüş arena ve bitmask tabanlı dizin.
#[derive(Debug, Clone, Default)]
struct OmniboxBookmarkIndex {
    arena: String,
    entries: Vec<OmniboxEntry>,
    pair_masks: Vec<u64>,
    all_mask: u64,
}

impl OmniboxBookmarkIndex {
    fn rebuild_into(&mut self, bookmarks: &[Bookmark]) {
        self.arena.clear();
        self.entries.clear();
        self.pair_masks.clear();
        self.arena.reserve(bookmarks.len().saturating_mul(96));
        self.entries.reserve(bookmarks.len());
        self.pair_masks.reserve(bookmarks.len());
        let mut all_mask = 0u64;
        for bm in bookmarks {
            let entry = push_entry(&mut self.arena, &bm.title, &bm.url);
            let pm = entry.title_mask | entry.url_mask;
            all_mask |= pm;
            self.entries.push(entry);
            self.pair_masks.push(pm);
        }
        self.all_mask = all_mask;
    }
}

/// Geçmiş için artımlı ekleme/rollover destekli bitişik arena ve bitmask tabanlı dizin.
#[derive(Debug, Clone, Default)]
struct OmniboxHistoryIndex {
    arena: String,
    entries: VecDeque<OmniboxEntry>,
    pair_masks: VecDeque<u64>,
    bucket_ranges: [(usize, usize); 16],
    bucket_masks: [u64; 16],
    all_mask: u64,
    arena_dead_bytes: usize,
}

impl OmniboxHistoryIndex {
    fn rebuild_into(&mut self, history: &[HistoryEntry]) {
        self.arena.clear();
        self.entries.clear();
        self.pair_masks.clear();
        self.arena_dead_bytes = 0;
        let hist_len = history.len();
        self.arena.reserve(hist_len.saturating_mul(96));
        self.entries.reserve(hist_len);
        self.pair_masks.reserve(hist_len);
        self.bucket_ranges = compute_history_bucket_ranges(hist_len);
        let mut all_mask = 0u64;
        let mut bucket_masks = [0u64; 16];
        let mut bonus = 0usize;
        for (idx, entry) in history.iter().enumerate() {
            while bonus < 16 && idx >= self.bucket_ranges[bonus].1 {
                bonus += 1;
            }
            let indexed = push_entry(&mut self.arena, &entry.title, &entry.url);
            let pm = indexed.title_mask | indexed.url_mask;
            all_mask |= pm;
            if bonus < 16 {
                bucket_masks[bonus] |= pm;
            }
            self.entries.push_back(indexed);
            self.pair_masks.push_back(pm);
        }
        self.all_mask = all_mask;
        self.bucket_masks = bucket_masks;
    }

    fn apply_single_append(&mut self, history: &[HistoryEntry], evicted: usize) -> bool {
        if evicted > 1
            || self.entries.len() != self.pair_masks.len()
            || self
                .entries
                .len()
                .saturating_sub(evicted)
                .saturating_add(1)
                != history.len()
        {
            return false;
        }
        let Some(last) = history.last() else {
            return false;
        };
        if evicted == 1 {
            let Some(old) = self.entries.front() else {
                return false;
            };
            let next_dead = self.arena_dead_bytes.saturating_add(entry_owned_bytes(old));
            if next_dead > self.arena.len() / 2 && next_dead > 64 * 1024 {
                return false;
            }
            self.arena_dead_bytes = next_dead;
        }
        let new_entry = push_entry(&mut self.arena, &last.title, &last.url);
        let new_pm = new_entry.title_mask | new_entry.url_mask;
        self.all_mask |= new_pm;
        if evicted == 1 {
            // After a one-row shift each bucket receives only the previous
            // bucket's next row. Stale bits can cause extra scans, never misses.
            let hist_len = history.len();
            for (bonus, &(start, end)) in self.bucket_ranges.iter().enumerate() {
                if start == end {
                    continue;
                }
                if end < hist_len {
                    self.bucket_masks[bonus] |= self.pair_masks[end];
                } else {
                    self.bucket_masks[bonus] |= new_pm;
                }
            }
            self.entries.pop_front();
            self.pair_masks.pop_front();
        } else {
            self.bucket_ranges = compute_history_bucket_ranges(history.len());
            // Growth moves all the boundaries. Use a conservative mask until rebuild.
            self.bucket_masks = [self.all_mask; 16];
        }
        self.entries.push_back(new_entry);
        self.pair_masks.push_back(new_pm);
        true
    }
}

fn suggest_lowered<'a>(
    bookmark_index: &OmniboxBookmarkIndex,
    history_index: &OmniboxHistoryIndex,
    q: &str,
    bookmarks: &'a [Bookmark],
    history: &'a [HistoryEntry],
    max_items: usize,
) -> Vec<OmniboxSuggestion> {
    if q.is_empty() || max_items == 0 {
        return Vec::new();
    }
    let q_bytes = q.as_bytes();
    let q_len = q.len();
    let q_mask = byte_mask(q_bytes);
    let mut top: Vec<CandidateRef<'a>> = Vec::with_capacity(max_items);

    if (bookmark_index.all_mask & q_mask) == q_mask {
        let bm_arena = bookmark_index.arena.as_str();
        let bm_masks = bookmark_index.pair_masks.as_slice();
        let bm_entries = bookmark_index.entries.as_slice();
        let bm_len = bm_masks.len().min(bm_entries.len()).min(bookmarks.len());
        let mut idx = 0usize;
        for &pm in &bm_masks[..bm_len] {
            if (pm & q_mask) == q_mask {
                let entry = &bm_entries[idx];
                let url_may =
                    entry.url_len >= q_len && (entry.url_mask & q_mask) == q_mask;
                let title_may =
                    entry.title_len >= q_len && (entry.title_mask & q_mask) == q_mask;
                if url_may || title_may {
                    let bm = &bookmarks[idx];
                    if can_enter_top(&top, max_items, 125, bm.url.as_str()) {
                        let prefix_only = !can_enter_top(&top, max_items, 85, bm.url.as_str());
                        let base = score_indexed_pair(
                            bm_arena,
                            entry,
                            q,
                            q_bytes,
                            url_may,
                            title_may,
                            prefix_only,
                        );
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
                }
            }
            idx += 1;
        }
    }

    if (history_index.all_mask & q_mask) == q_mask {
        let (mask_s1, mask_s2) = history_index.pair_masks.as_slices();
        let mask_s1_len = mask_s1.len();
        let hist_arena = history_index.arena.as_str();

        'buckets: for bonus in (0u16..=15).rev() {
            if (history_index.bucket_masks[bonus as usize] & q_mask) != q_mask {
                continue;
            }
            let (start, end) = history_index.bucket_ranges[bonus as usize];
            if start == end {
                continue;
            }
            let max_score = 100u16.saturating_add(bonus);
            if top.len() >= max_items && top.last().is_some_and(|w| w.score > max_score) {
                break;
            }
            let sub_score = 60u16.saturating_add(bonus);
            // The ring may wrap inside a bucket. Keep a single logical index
            // across both slices and touch full entries only for mask hits.
            let mut next_idx = start;
            for masks in [
                &mask_s1[start.min(mask_s1_len)..end.min(mask_s1_len)],
                &mask_s2[start.saturating_sub(mask_s1_len)..end.saturating_sub(mask_s1_len)],
            ] {
                for &mask in masks {
                    let hist_idx = next_idx;
                    next_idx += 1;
                    if mask & q_mask != q_mask {
                        continue;
                    }
                    let entry = &history_index.entries[hist_idx];
                    let url_may = entry.url_len >= q_len && (entry.url_mask & q_mask) == q_mask;
                    let title_may = entry.title_len >= q_len && (entry.title_mask & q_mask) == q_mask;
                    if !url_may && !title_may {
                        continue;
                    }
                    let prefix_only = if top.len() < max_items {
                        false
                    } else if let Some(worst) = top.last() {
                        if worst.score > max_score {
                            break 'buckets;
                        }
                        let candidate_url = history[hist_idx].url.as_str();
                        if worst.score == max_score && candidate_url >= worst.url {
                            continue;
                        }
                        worst.score > sub_score || (worst.score == sub_score && candidate_url >= worst.url)
                    } else {
                        false
                    };
                    let base = score_indexed_pair(hist_arena, entry, q, q_bytes, url_may, title_may, prefix_only);
                    if base > 0 {
                        let h = &history[hist_idx];
                        insert_top(
                            &mut top,
                            max_items,
                            CandidateRef {
                                title: &h.title,
                                url: &h.url,
                                kind: SuggestionKind::History,
                                score: base.saturating_add(bonus),
                            },
                        );
                    }
                }
            }
        }
    }

    if top.len() < max_items || top.last().is_none_or(|w| w.score <= 100) {
        let mut scratch = String::new();
        for &(title, url) in USER_PAGES {
            if !can_enter_top(&top, max_items, 100, url) {
                continue;
            }
            let base = score_pair(title, url, q, &mut scratch);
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
                let base = score_pair(title, url, q, &mut scratch);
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

/// Revizyon takipli, yeniden kullanılabilir Omnibox öneri önbelleği (gerçek UI yolu).
///
/// İç UI sözleşmesi: yalnız tüm mutasyonların `Browser` arama verisi revizyonlarını
/// artırdığı dahili yolda kullanılır; doğrudan alan mutasyonlarını yakalamak isteyen
/// dış çağrılar `suggest` referans API'sini kullanmalıdır.
#[derive(Debug, Clone, Default)]
pub(crate) struct OmniboxCache {
    bookmark_index: OmniboxBookmarkIndex,
    history_index: OmniboxHistoryIndex,
    has_bookmarks: bool,
    has_history: bool,
    browser_id: Option<u64>,
    bookmarks_rev: u64,
    history_rev: u64,
    bookmarks_len: usize,
    history_len: usize,
    query_buf: String,
    #[cfg(test)]
    build_count: u64,
    #[cfg(test)]
    bookmark_build_count: u64,
    #[cfg(test)]
    history_build_count: u64,
    #[cfg(test)]
    history_incremental_count: u64,
}

impl OmniboxCache {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    #[cfg(test)]
    pub(crate) fn build_count(&self) -> u64 {
        self.build_count
    }

    #[cfg(test)]
    pub(crate) fn bookmark_build_count(&self) -> u64 {
        self.bookmark_build_count
    }

    #[cfg(test)]
    pub(crate) fn history_build_count(&self) -> u64 {
        self.history_build_count
    }

    #[cfg(test)]
    pub(crate) fn history_incremental_count(&self) -> u64 {
        self.history_incremental_count
    }

    #[allow(clippy::too_many_arguments)]
    fn suggest_inner(
        &mut self,
        query: &str,
        owner_id: Option<u64>,
        bookmarks: &[Bookmark],
        bookmarks_rev: u64,
        history: &[HistoryEntry],
        history_rev: u64,
        last_history_append: Option<(u64, usize)>,
        limit: usize,
    ) -> Vec<OmniboxSuggestion> {
        let max_items = limit.min(OMNIBOX_MAX_ITEMS);
        if max_items == 0 {
            return Vec::new();
        }
        lowercase_query_std(query, &mut self.query_buf);
        if self.query_buf.is_empty() {
            return Vec::new();
        }
        let owner_changed = self.browser_id != owner_id;
        let bm_rebuild = owner_changed
            || !self.has_bookmarks
            || self.bookmarks_rev != bookmarks_rev
            || self.bookmarks_len != bookmarks.len();
        let hist_changed = owner_changed
            || !self.has_history
            || self.history_rev != history_rev
            || self.history_len != history.len();

        if bm_rebuild {
            self.bookmark_index.rebuild_into(bookmarks);
            self.has_bookmarks = true;
            self.bookmarks_rev = bookmarks_rev;
            self.bookmarks_len = bookmarks.len();
            #[cfg(test)]
            {
                self.bookmark_build_count = self.bookmark_build_count.saturating_add(1);
            }
        }
        if hist_changed {
            let can_incremental = !owner_changed
                && self.has_history
                && self.history_rev.wrapping_add(1) == history_rev
                && matches!(last_history_append, Some((rev, _)) if rev == history_rev);
            let applied_inc = if can_incremental {
                let evicted = last_history_append.map_or(0, |(_, e)| e);
                self.history_index.apply_single_append(history, evicted)
            } else {
                false
            };
            if applied_inc {
                #[cfg(test)]
                {
                    self.history_incremental_count =
                        self.history_incremental_count.saturating_add(1);
                }
            } else {
                self.history_index.rebuild_into(history);
                #[cfg(test)]
                {
                    self.history_build_count = self.history_build_count.saturating_add(1);
                }
            }
            self.has_history = true;
            self.history_rev = history_rev;
            self.history_len = history.len();
        }
        if owner_changed {
            self.browser_id = owner_id;
        }
        #[cfg(test)]
        if bm_rebuild || hist_changed {
            self.build_count = self.build_count.saturating_add(1);
        }
        suggest_lowered(
            &self.bookmark_index,
            &self.history_index,
            &self.query_buf,
            bookmarks,
            history,
            max_items,
        )
    }

    pub(crate) fn suggest_for_browser(
        &mut self,
        query: &str,
        browser: &crate::browser::Browser,
        limit: usize,
    ) -> Vec<OmniboxSuggestion> {
        let (bookmarks_rev, history_rev) = browser.search_data_revision();
        self.suggest_inner(
            query,
            Some(browser.search_data_owner_id()),
            &browser.profile.data.bookmarks,
            bookmarks_rev,
            &browser.profile.data.history,
            history_rev,
            browser.last_history_append(),
            limit,
        )
    }

    #[cfg(test)]
    fn suggest_with_revision(
        &mut self,
        query: &str,
        bookmarks: &[Bookmark],
        bookmarks_rev: u64,
        history: &[HistoryEntry],
        history_rev: u64,
        limit: usize,
    ) -> Vec<OmniboxSuggestion> {
        self.suggest_inner(
            query,
            None,
            bookmarks,
            bookmarks_rev,
            history,
            history_rev,
            None,
            limit,
        )
    }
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
            id: 0,
            title: title.to_string(),
            url: url.to_string(),
            folder: String::new(),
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

    #[test]
    fn omnibox_cache_matches_suggest_unicode_sigma_ties_duplicates_and_long_inputs() {
        let long_title = format!("Uzun {} başlık", "x".repeat(400));
        let long_url = format!("https://long.example/{}", "a".repeat(2048));
        let bookmarks = vec![
            bm("Rehber ilk", "https://dup.example/a"),
            bm("Rehber ikinci", "https://dup.example/a"),
            bm("Rehber B", "https://b.example"),
            bm("Diğer rehber", "https://upgrade.example"),
            bm("Çağrı Merkezi", "https://cagri.example"),
            bm("İstanbul Haber", "https://ist.example"),
            bm("Şifre Kasa", "https://sifre.example"),
            bm("Yunan ΑΒΣ", "https://sigma.example/upper"),
            bm("Yunan αβς", "https://sigma.example/final"),
            bm("Işık Ilıman", "https://turk-i.example"),
            bm(&long_title, &long_url),
            bm("https://same-title-url.example/path", "https://same-title-url.example/path"),
        ];
        // Aynı URL, farklı başlık, eşit recency_bonus (0 ve 15) senaryosu dahil (len=32).
        let mut history = vec![
            hist("Ortak ilk", "https://same-bonus-zero.example/", 1),
            hist("Ortak ikinci", "https://same-bonus-zero.example/", 2),
            hist("Rehber çok eski", "https://dup.example/a", 3),
            hist("Rehber yükseltme", "https://upgrade.example", 4),
            hist("Rehber Z", "https://z.example", 5),
            hist("Rehber D", "https://d.example", 6),
            hist("İndex İstanbul", "https://ist-hist.example", 7),
        ];
        for i in 7..30 {
            history.push(hist(&format!("Ara Kayıt {i}"), &format!("https://mid-{i}.example/"), i as u64 + 1));
        }
        history.push(hist("Son eşit ilk", "https://tail-dup.example/", 31));
        history.push(hist("Son eşit ikinci", "https://tail-dup.example/", 32));
        assert_eq!(history.len(), 32);
        assert_eq!(history_recency_bonus(0, 32), history_recency_bonus(1, 32));
        assert_eq!(history_recency_bonus(30, 32), history_recency_bonus(31, 32));

        let mut cache = OmniboxCache::new();
        assert_eq!(cache.build_count(), 0);
        // Boş sorgu ve limit 0 indeks kurmamalı.
        assert!(cache.suggest_with_revision("", &bookmarks, 0, &history, 0, 5).is_empty());
        assert!(cache.suggest_with_revision("   ", &bookmarks, 0, &history, 0, 5).is_empty());
        assert!(cache.suggest_with_revision("rehber", &bookmarks, 0, &history, 0, 0).is_empty());
        assert_eq!(cache.build_count(), 0);

        let long_query = "şğıöüç".repeat(80);
        for query in [
            "",
            "   ",
            "rehber",
            "REHBER",
            "çağrı",
            "ğ",
            "İstanbul",
            "istanbul",
            "İ",
            "I",
            "ışık",
            "şifre",
            "ΑΒΣ",
            "αβς",
            "Σ",
            "ortak",
            "son eşit",
            "same-title-url",
            "about:s",
            "about:g",
            "yok-boyle-bir-sorgu",
            long_query.as_str(),
        ] {
            for limit in 0..=10 {
                assert_eq!(
                    cache.suggest_with_revision(query, &bookmarks, 0, &history, 0, limit),
                    suggest(query, &bookmarks, &history, limit),
                    "cache vs suggest farkı: query={query:?}, limit={limit}"
                );
            }
        }
        assert_eq!(cache.build_count(), 1);

        // Aynı URL ve eşit recency_bonus durumunda ileri indeks sırası korunmalı.
        let bonus_ties_zero = cache.suggest_with_revision("ortak", &bookmarks, 0, &history, 0, 5);
        assert_eq!(bonus_ties_zero.len(), 1);
        assert_eq!(bonus_ties_zero[0].title, "Ortak ilk");

        let bonus_ties_top = cache.suggest_with_revision("son eşit", &bookmarks, 0, &history, 0, 5);
        assert_eq!(bonus_ties_top.len(), 1);
        assert_eq!(bonus_ties_top[0].title, "Son eşit ilk");

        // Doğrudan dilim mutasyonunda standalone `suggest` hemen yeni veriyi yansıtmalı.
        let mut live_bm = bookmarks.clone();
        live_bm[0] = bm("Değişen Başlık", "https://degisen.example/");
        assert!(suggest("degisen", &live_bm, &history, 5)
            .iter()
            .any(|s| s.url == "https://degisen.example/"));

        // Eşit uzunlukta revizyon artışı önbelleği deterministik yenilemeli.
        let live_res = cache.suggest_with_revision("degisen", &live_bm, 1, &history, 0, 5);
        assert_eq!(cache.build_count(), 2);
        assert!(live_res.iter().any(|s| s.url == "https://degisen.example/"));
    }

    #[test]
    fn omnibox_cache_matches_suggest_with_full_history_bucket_tie_breaks() {
        // 10k geçmiş benzeri kova dağılımında aynı skorlu (100+bonus / 60+bonus)
        // ve düşük kova prefix yükseltme senaryolarını doğrula.
        let mut history = Vec::with_capacity(200);
        for i in 0..200 {
            let (title, url) = if i == 10 {
                ("Ortak URL prefix".to_string(), "https://dup-upgrade.example/".to_string())
            } else if i == 195 {
                ("İçeride ortak URL".to_string(), "https://dup-upgrade.example/".to_string())
            } else if i % 2 == 0 {
                (format!("Ortak eski {i}"), format!("https://z-{i:03}.example/"))
            } else {
                (format!("Ortak yeni {i}"), format!("https://a-{i:03}.example/"))
            };
            history.push(hist(&title, &url, i as u64));
        }
        let mut cache = OmniboxCache::new();
        for q in ["ortak", "dup-upgrade", "a-19", "z-00", "ORTAK URL"] {
            for limit in [1, 2, 5, 8] {
                assert_eq!(
                    cache.suggest_with_revision(q, &[], 0, &history, 0, limit),
                    suggest(q, &[], &history, limit),
                    "bucket tie-break farkı: q={q:?}, limit={limit}"
                );
            }
        }
    }

    #[test]
    fn lowercase_and_mask_fast_path_and_bucket_ranges_match_reference() {
        for sample in [
            "",
            "https://example.com/path?a=1",
            "HTTPS://EXAMPLE.COM/Index?Q=Value",
            "İstanbul Işık",
            "Yunan ΑΒΣ αβς Σ",
            "ŞĞÜÖÇıİ",
            "a\x7f\n\tZ",
        ] {
            let mut out = String::from("pfx:");
            let (start, end, mask) = lowercase_and_mask_append_std(sample, &mut out);
            let expected = sample.to_lowercase();
            assert_eq!(&out[start..end], expected.as_str(), "sample={sample:?}");
            assert_eq!(mask, byte_mask(expected.as_bytes()), "mask sample={sample:?}");
        }

        for hist_len in [0usize, 1, 2, 3, 15, 16, 17, 31, 32, 33, 100, 10_000] {
            let mut expected = [(0usize, 0usize); 16];
            for idx in 0..hist_len {
                let bonus = history_recency_bonus(idx, hist_len).min(15) as usize;
                let range = &mut expected[bonus];
                if range.0 == range.1 {
                    range.0 = idx;
                }
                range.1 = idx + 1;
            }
            assert_eq!(
                compute_history_bucket_ranges(hist_len),
                expected,
                "hist_len={hist_len}"
            );
        }
    }

    #[test]
    fn rolling_history_compacts_and_rebuilds_after_missed_revisions() {
        // A small synthetic window exercises both slices of the ring many times.
        let mut history: Vec<_> = (0..64)
            .map(|i| hist("Σίσυφος", &format!("https://test/{i}"), i))
            .collect();
        history[0].url.clear();
        history[0].title = "İ".repeat(40_000);
        let mut cache = OmniboxCache::new();
        for rev in 0..90 {
            if rev > 0 {
                history.remove(0);
                let url = format!("https://test/{}", 63 + rev);
                history.push(hist(&url, &url, rev));
            }
            if rev == 42 {
                continue; // Two visits between queries invalidate the single-append hint.
            }
            for query in ["test/", "σί", "test/5"] {
                assert_eq!(
                    cache.suggest_inner(query, Some(1), &[], 0, &history, rev, Some((rev, 1)), 5),
                    suggest(query, &[], &history, 5),
                    "query={query} revision={rev}"
                );
            }
            if rev == 1 {
                assert_eq!(cache.history_index.arena_dead_bytes, 0);
                assert!(cache.history_index.arena.len() < 4096);
            }
        }
        // Initial build, compaction of the large first entry, then a revision gap.
        assert_eq!(cache.history_build_count(), 3);
        assert_eq!(cache.bookmark_build_count(), 1);
    }

    #[test]
    fn omnibox_cache_splits_bookmark_history_and_isolates_profiles() {
        use crate::browser::{Browser, ProfileStore};
        use std::sync::atomic::{AtomicU64, Ordering};

        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "oxibrowser-omni-split-test-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let bookmarks = vec![bm("Rust Kitap", "https://doc.rust-lang.org/")];
        let mut history = vec![hist("İlk", "https://first.example/", 1)];
        let mut cache = OmniboxCache::new();
        assert_eq!(cache.suggest_with_revision("rust", &bookmarks, 0, &history, 0, 5).len(), 1);
        assert_eq!(cache.bookmark_build_count(), 1);
        assert_eq!(cache.history_build_count(), 1);

        // Yalnızca geçmiş değiştiğinde yer imi indeksini yeniden kurmamalı.
        history.push(hist("İkinci", "https://second.example/", 2));
        let res = cache.suggest_with_revision("second", &bookmarks, 0, &history, 1, 5);
        assert_eq!(res.len(), 1);
        assert_eq!(cache.bookmark_build_count(), 1);
        assert_eq!(cache.history_build_count(), 2);

        // Yalnızca yer imleri değiştiğinde geçmiş indeksini yeniden kurmamalı.
        let mut bookmarks2 = bookmarks.clone();
        bookmarks2[0] = bm("Yeni Kitap", "https://new-book.example/");
        let res_bm = cache.suggest_with_revision("new-book", &bookmarks2, 1, &history, 1, 5);
        assert_eq!(res_bm.len(), 1);
        assert_eq!(cache.bookmark_build_count(), 2);
        assert_eq!(cache.history_build_count(), 2);

        // Aynı revizyon ve uzunlukta farklı Browser profilleri birbirine sızmamalı.
        let mut b1 = Browser::with_profile(ProfileStore::load_from_path(dir.join("p1.json")));
        let mut b2 = Browser::with_profile(ProfileStore::load_from_path(dir.join("p2.json")));
        b1.profile.data.bookmarks.push(bm("Profil Bir", "https://one.example/"));
        b1.profile.data.history.push(hist("Geçmiş Bir", "https://h1.example/", 1));
        b2.profile.data.bookmarks.push(bm("Profil İki", "https://two.example/"));
        b2.profile.data.history.push(hist("Geçmiş İki", "https://h2.example/", 1));
        assert_eq!(b1.search_data_revision(), b2.search_data_revision());

        assert!(cache.suggest_for_browser("one.example", &b1, 5).iter().any(|s| s.url == "https://one.example/"));
        let bm_before = cache.bookmark_build_count();
        let h_before = cache.history_build_count();
        assert!(cache.suggest_for_browser("one.example", &b2, 5).is_empty());
        assert!(cache.suggest_for_browser("two.example", &b2, 5).iter().any(|s| s.url == "https://two.example/"));
        assert!(cache.suggest_for_browser("h2.example", &b2, 5).iter().any(|s| s.url == "https://h2.example/"));
        assert_eq!(cache.bookmark_build_count(), bm_before + 1);
        assert_eq!(cache.history_build_count(), h_before + 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
