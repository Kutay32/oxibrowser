//! Komut paleti (Command Palette) mantığı, arama/puanlama ve tiny-skia çizimi.
//!
//! `theme` modülüne bağımlı değildir; renkler `is_dark` bayrağına göre doğrudan üretilir.

use std::borrow::Cow;
use std::collections::hash_map::{DefaultHasher, Entry, RandomState};
use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, BuildHasherDefault, Hash, Hasher};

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
    if !query.starts_with(['g', 'G']) { return items; }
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

#[derive(Clone, Copy)]
enum QuickActionKind {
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
    OpenSettings,
    OpenHistory,
    OpenDownloads,
    OpenVault,
}

impl QuickActionKind {
    fn into_action(self) -> CommandAction {
        match self {
            QuickActionKind::NewTab => CommandAction::NewTab,
            QuickActionKind::IncognitoTab => CommandAction::IncognitoTab,
            QuickActionKind::ToggleTheme => CommandAction::ToggleTheme,
            QuickActionKind::ToggleVerticalTabs => CommandAction::ToggleVerticalTabs,
            QuickActionKind::ToggleSplitView => CommandAction::ToggleSplitView,
            QuickActionKind::SnapLeft => CommandAction::SnapLeft,
            QuickActionKind::SnapRight => CommandAction::SnapRight,
            QuickActionKind::ToggleFullscreen => CommandAction::ToggleFullscreen,
            QuickActionKind::TogglePinActiveTab => CommandAction::TogglePinActiveTab,
            QuickActionKind::GroupActiveTab => CommandAction::GroupActiveTab,
            QuickActionKind::OpenSettings => CommandAction::OpenSettings,
            QuickActionKind::OpenHistory => CommandAction::OpenHistory,
            QuickActionKind::OpenDownloads => CommandAction::OpenDownloads,
            QuickActionKind::OpenVault => CommandAction::OpenVault,
        }
    }
}

struct QuickActionDef {
    title: &'static str,
    title_lower: &'static str,
    subtitle: &'static str,
    subtitle_lower: &'static str,
    shortcut: &'static str,
    badge: &'static str,
    kind: QuickActionKind,
    score: u16,
}

impl QuickActionDef {
    fn to_item(&self, score: u16) -> CommandItem {
        CommandItem {
            title: self.title.to_string(),
            subtitle: self.subtitle.to_string(),
            shortcut: self.shortcut.to_string(),
            badge: self.badge.to_string(),
            action: self.kind.into_action(),
            score,
        }
    }
}

const QUICK_ACTIONS: &[QuickActionDef] = &[
    QuickActionDef {
        title: "Yeni sekme",
        title_lower: "yeni sekme",
        subtitle: "Boş bir sekme aç",
        subtitle_lower: "boş bir sekme aç",
        shortcut: "Ctrl+T",
        badge: "Komut",
        kind: QuickActionKind::NewTab,
        score: 100,
    },
    QuickActionDef {
        title: "Gizli pencere/sekme",
        title_lower: "gizli pencere/sekme",
        subtitle: "Geçmiş tutmayan gizli sekme aç",
        subtitle_lower: "geçmiş tutmayan gizli sekme aç",
        shortcut: "Ctrl+Shift+N",
        badge: "Komut",
        kind: QuickActionKind::IncognitoTab,
        score: 95,
    },
    QuickActionDef {
        title: "Temayı değiştir",
        title_lower: "temayı değiştir",
        subtitle: "Açık ve koyu tema arasında geçiş yap",
        subtitle_lower: "açık ve koyu tema arasında geçiş yap",
        shortcut: "",
        badge: "Görünüm",
        kind: QuickActionKind::ToggleTheme,
        score: 92,
    },
    QuickActionDef {
        title: "Dikey sekmeler",
        title_lower: "dikey sekmeler",
        subtitle: "Sol kenar dikey sekme şeridini aç/kapat",
        subtitle_lower: "sol kenar dikey sekme şeridini aç/kapat",
        shortcut: "",
        badge: "Görünüm",
        kind: QuickActionKind::ToggleVerticalTabs,
        score: 90,
    },
    QuickActionDef {
        title: "Bölünmüş görünüm",
        title_lower: "bölünmüş görünüm",
        subtitle: "İki sekmeyi yan yana görüntüle",
        subtitle_lower: "iki sekmeyi yan yana görüntüle",
        shortcut: "",
        badge: "Görünüm",
        kind: QuickActionKind::ToggleSplitView,
        score: 88,
    },
    QuickActionDef {
        title: "Sola yasla",
        title_lower: "sola yasla",
        subtitle: "Pencereyi ekranın sol yarısına yasla",
        subtitle_lower: "pencereyi ekranın sol yarısına yasla",
        shortcut: "",
        badge: "Pencere",
        kind: QuickActionKind::SnapLeft,
        score: 84,
    },
    QuickActionDef {
        title: "Sağa yasla",
        title_lower: "sağa yasla",
        subtitle: "Pencereyi ekranın sağ yarısına yasla",
        subtitle_lower: "pencereyi ekranın sağ yarısına yasla",
        shortcut: "",
        badge: "Pencere",
        kind: QuickActionKind::SnapRight,
        score: 83,
    },
    QuickActionDef {
        title: "Tam ekran",
        title_lower: "tam ekran",
        subtitle: "Tam ekran modunu aç/kapat",
        subtitle_lower: "tam ekran modunu aç/kapat",
        shortcut: "F11",
        badge: "Pencere",
        kind: QuickActionKind::ToggleFullscreen,
        score: 82,
    },
    QuickActionDef {
        title: "Sekmeyi sabitle / kaldır",
        title_lower: "sekmeyi sabitle / kaldır",
        subtitle: "Aktif sekmeyi sabitle veya sabitlemeyi kaldır (pin/unpin)",
        subtitle_lower: "aktif sekmeyi sabitle veya sabitlemeyi kaldır (pin/unpin)",
        shortcut: "",
        badge: "Sekme",
        kind: QuickActionKind::TogglePinActiveTab,
        score: 81,
    },
    QuickActionDef {
        title: "Aktif sekmeyi grupla",
        title_lower: "aktif sekmeyi grupla",
        subtitle: "Grup oluştur veya daralt · grup ekle · grup ad <isim> · grup renk",
        subtitle_lower: "grup oluştur veya daralt · grup ekle · grup ad <isim> · grup renk",
        shortcut: "",
        badge: "Sekme",
        kind: QuickActionKind::GroupActiveTab,
        score: 80,
    },
    QuickActionDef {
        title: "Ayarlar",
        title_lower: "ayarlar",
        subtitle: "Tarayıcı ayarlarını aç",
        subtitle_lower: "tarayıcı ayarlarını aç",
        shortcut: "",
        badge: "Sayfa",
        kind: QuickActionKind::OpenSettings,
        score: 78,
    },
    QuickActionDef {
        title: "Geçmiş",
        title_lower: "geçmiş",
        subtitle: "Gezinme geçmişini aç",
        subtitle_lower: "gezinme geçmişini aç",
        shortcut: "Ctrl+H",
        badge: "Sayfa",
        kind: QuickActionKind::OpenHistory,
        score: 76,
    },
    QuickActionDef {
        title: "İndirilenler",
        title_lower: "indirilenler",
        subtitle: "İndirme listesini görüntüle",
        subtitle_lower: "indirme listesini görüntüle",
        shortcut: "Ctrl+J",
        badge: "Sayfa",
        kind: QuickActionKind::OpenDownloads,
        score: 74,
    },
    QuickActionDef {
        title: "OxiVault",
        title_lower: "oxivault",
        subtitle: "Şifreli parola kasasını aç",
        subtitle_lower: "şifreli parola kasasını aç",
        shortcut: "Ctrl+Shift+L",
        badge: "Güvenlik",
        kind: QuickActionKind::OpenVault,
        score: 72,
    },
];

/// Türkçe büyük/küçük harf kurallarına uygun küçük harfe çevirme (`İ` -> `i`, `I` -> `ı`).
fn tr_lowercase_append_slow(s: &str, out: &mut String) -> (usize, usize) {
    let start = out.len();
    if s.is_ascii() {
        out.reserve(s.len());
        let mut parts = s.split('I');
        if let Some(first) = parts.next() {
            if !first.is_empty() {
                let seg_start = out.len();
                out.push_str(first);
                out[seg_start..].make_ascii_lowercase();
            }
            for part in parts {
                out.push('ı');
                if !part.is_empty() {
                    let seg_start = out.len();
                    out.push_str(part);
                    out[seg_start..].make_ascii_lowercase();
                }
            }
        }
        return (start, out.len());
    }
    out.reserve(s.len());
    for ch in s.chars() {
        match ch {
            'İ' => out.push('i'),
            'I' => out.push('ı'),
            _ if ch.is_ascii() => out.push(ch.to_ascii_lowercase()),
            _ => {
                for lc in ch.to_lowercase() {
                    out.push(lc);
                }
            }
        }
    }
    (start, out.len())
}

fn tr_lowercase_append(s: &str, out: &mut String) -> (usize, usize) {
    if !s.is_ascii() || s.as_bytes().contains(&b'I') {
        return tr_lowercase_append_slow(s, out);
    }
    let start = out.len();
    out.push_str(s);
    out[start..].make_ascii_lowercase();
    (start, out.len())
}

fn tr_lowercase_and_mask_append(s: &str, out: &mut String) -> (usize, usize, u64) {
    let bytes = s.as_bytes();
    let mut mask = 0u64;
    let mut has_upper = false;
    for &b in bytes {
        if b >= 0x80 || b == b'I' {
            let (start, end) = tr_lowercase_append_slow(s, out);
            let m = crate::omnibox::byte_mask(&out.as_bytes()[start..end]);
            return (start, end, m);
        }
        has_upper |= b.wrapping_sub(b'A') < 26;
        mask |= crate::omnibox::ASCII_CI_BYTE_MASK_LUT[b as usize];
    }
    let start = out.len();
    out.push_str(s);
    if has_upper {
        out[start..].make_ascii_lowercase();
    }
    (start, out.len(), mask)
}

fn tr_lowercase_into(s: &str, out: &mut String) {
    out.clear();
    tr_lowercase_append(s, out);
}

#[cfg(test)]
fn tr_lowercase(s: &str) -> String {
    let mut out = String::new();
    tr_lowercase_into(s, &mut out);
    out
}

fn is_valid_url_scheme(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

/// URL tekilleştirme anahtarı: şema ve host ASCII küçük harfe indirgenir,
/// userinfo/path/query/fragment büyük-küçük harf duyarlı korunur (`/Doc` != `/doc`).
pub fn url_dedup_key(raw: &str) -> Cow<'_, str> {
    let raw_bytes = raw.as_bytes();
    let trimmed = if raw_bytes.len() >= 2
        && matches!(raw_bytes[0], 0x21..=0x7e)
        && matches!(raw_bytes[raw_bytes.len() - 1], 0x21..=0x7e)
    {
        raw
    } else {
        let t = raw.trim();
        if t.is_empty() {
            return Cow::Borrowed("");
        }
        t
    };
    // Lowercase HTTP(S) schemes need no validation. Keep the same authority
    // boundaries for other schemes, including userinfo with embedded '@'.
    let hierarchical = if trimmed.starts_with("https://") {
        Some((5, false))
    } else if trimmed.starts_with("http://") {
        Some((4, false))
    } else if let Some(end) = trimmed.find("://") {
        let scheme = &trimmed[..end];
        if !is_valid_url_scheme(scheme) {
            return Cow::Borrowed(trimmed);
        }
        Some((end, scheme.bytes().any(|b| b.is_ascii_uppercase())))
    } else {
        None
    };
    if let Some((scheme_end, fold_scheme)) = hierarchical {
        let start = scheme_end + 3;
        let rest = &trimmed.as_bytes()[start..];
        let end = start + rest.iter()
            .position(|&b| matches!(b, b'/' | b'?' | b'#'))
            .unwrap_or(rest.len());
        let host = trimmed.as_bytes()[start..end].iter()
            .rposition(|&b| b == b'@')
            .map_or(start, |at| start + at + 1);
        if !fold_scheme && !trimmed[host..end].bytes().any(|b| b.is_ascii_uppercase()) {
            return Cow::Borrowed(trimmed);
        }
        let mut out = trimmed.to_owned();
        out[..scheme_end].make_ascii_lowercase();
        out[host..end].make_ascii_lowercase();
        return Cow::Owned(out);
    } else if let Some(colon) = trimmed.find(':') {
        let scheme = &trimmed[..colon];
        if !scheme.contains(['/', '?', '#']) && is_valid_url_scheme(scheme) {
            if !scheme.bytes().any(|b| b.is_ascii_uppercase()) {
                return Cow::Borrowed(trimmed);
            }
            let mut out = String::with_capacity(trimmed.len());
            out.push_str(scheme);
            out[..scheme.len()].make_ascii_lowercase();
            out.push_str(&trimmed[colon..]);
            return Cow::Owned(out);
        }
    }
    Cow::Borrowed(trimmed)
}

fn parse_query_mode<'a>(trimmed: &str, lowered_buf: &'a mut String) -> (bool, &'a str) {
    let truncated = truncate_chars(trimmed, MAX_QUERY_CHARS);
    tr_lowercase_into(truncated, lowered_buf);
    let lowered = lowered_buf.as_str();
    // `@sekme` veya `@tab` öneki yalnızca tam eşleşme veya hemen ardından boşluk varsa tetiklenir
    if lowered == "@sekme" || lowered == "@tab" {
        (true, "")
    } else if let Some(rest) = lowered.strip_prefix("@sekme") {
        if rest.starts_with(char::is_whitespace) {
            (true, rest.trim())
        } else {
            (false, lowered)
        }
    } else if let Some(rest) = lowered.strip_prefix("@tab") {
        if rest.starts_with(char::is_whitespace) {
            (true, rest.trim())
        } else {
            (false, lowered)
        }
    } else {
        (false, lowered)
    }
}

/// Sorgu yer imleri ve geçmiş taramasını gerektiriyorsa `true` döndürür.
pub fn query_needs_history_and_bookmarks(query: &str) -> bool {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return false;
    }
    let mut lowered_buf = String::new();
    let (tabs_only, needle) = parse_query_mode(trimmed, &mut lowered_buf);
    !tabs_only && !needle.is_empty()
}

#[inline]
fn contains_fast(haystack: &str, needle: &str, needle_bytes: &[u8]) -> bool {
    if needle_bytes.len() == 1 {
        haystack.as_bytes().contains(&needle_bytes[0])
    } else {
        haystack.contains(needle)
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn match_score_precomputed(
    needle: &str,
    needle_bytes: &[u8],
    needle_first: u8,
    title_lower: &str,
    title_first: u8,
    sec_lower: &str,
    base_bonus: u16,
    can_exact: bool,
    can_prefix: bool,
    can_title: bool,
    can_sec: bool,
) -> Option<u16> {
    if needle.is_empty() {
        return Some(base_bonus);
    }
    if !can_exact {
        return None;
    }
    if title_first == needle_first && title_lower.len() == needle.len() && title_lower == needle {
        return Some(base_bonus.saturating_add(400));
    }
    if can_prefix && title_first == needle_first && title_lower.starts_with(needle) {
        return Some(base_bonus.saturating_add(300));
    }
    if can_title && contains_fast(title_lower, needle, needle_bytes) {
        return Some(base_bonus.saturating_add(200));
    }
    if can_sec && contains_fast(sec_lower, needle, needle_bytes) {
        return Some(base_bonus.saturating_add(100));
    }
    None
}

/// Sabit boyutlu, kararlı (eşit puanda geliş sırasını koruyan) en yüksek puanlı sonuç toplayıcı.
struct TopMatches<T> {
    cap: usize,
    items: Vec<(u16, T)>,
}

impl<T> TopMatches<T> {
    fn new(cap: usize) -> Self {
        Self {
            cap,
            items: Vec::with_capacity(cap),
        }
    }

    #[inline]
    fn can_accept(&self, score: u16) -> bool {
        self.items.len() < self.cap || score > self.items[self.cap - 1].0
    }

    #[inline]
    fn push(&mut self, score: u16, value: T) {
        if self.cap == 0 || !self.can_accept(score) {
            return;
        }
        let pos = self.items.partition_point(|(s, _)| *s >= score);
        if self.items.len() == self.cap {
            self.items.pop();
        }
        self.items.insert(pos, (score, value));
    }
}

#[derive(Debug, Clone, Copy)]
struct IndexedEntry {
    source_idx: usize,
    title_start: usize,
    title_len: usize,
    url_start: usize,
    url_len: usize,
    title_first: u8,
    title_mask: u64,
    url_mask: u64,
}

fn full_collection_sig<'a, F>(len: usize, get: &F) -> u64
where
    F: Fn(usize) -> (&'a str, &'a str),
{
    let mut hasher = DefaultHasher::new();
    len.hash(&mut hasher);
    for idx in 0..len {
        let (title, url) = get(idx);
        title.hash(&mut hasher);
        url.hash(&mut hasher);
    }
    hasher.finish()
}

// Only used with u64 keys already hashed by the per-index RandomState.
#[derive(Default)]
struct PrehashedU64(u64);

impl Hasher for PrehashedU64 {
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = DefaultHasher::new();
        h.write(bytes);
        self.0 = h.finish();
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = i;
    }
}

// Keep source indices instead of duplicating every URL string in the cache.
// Equal hashes still require exact key comparison, including the overflow list.
#[derive(Debug, Clone, Default)]
struct BookmarkUrlSet {
    state: RandomState,
    primary: HashMap<u64, usize, BuildHasherDefault<PrehashedU64>>,
    overflow: Vec<(u64, usize)>,
}

impl BookmarkUrlSet {
    fn reset_and_reserve(&mut self, cap: usize) {
        self.primary.clear();
        self.overflow.clear();
        self.primary.reserve(cap);
    }

    #[inline]
    fn insert_new<'a, B>(&mut self, idx: usize, key: &str, bookmark_at: &B) -> bool
    where
        B: Fn(usize) -> (&'a str, &'a str),
    {
        let hash = self.state.hash_one(key);
        match self.primary.entry(hash) {
            Entry::Vacant(slot) => {
                slot.insert(idx);
                true
            }
            Entry::Occupied(slot) => {
                if url_dedup_key(bookmark_at(*slot.get()).1).as_ref() == key {
                    return false;
                }
                for &(oh, oidx) in &self.overflow {
                    if oh == hash && url_dedup_key(bookmark_at(oidx).1).as_ref() == key {
                        return false;
                    }
                }
                self.overflow.push((hash, idx));
                true
            }
        }
    }

    #[inline]
    fn contains<'a, B>(&self, key: &str, bookmark_at: &B) -> bool
    where
        B: Fn(usize) -> (&'a str, &'a str),
    {
        let hash = self.state.hash_one(key);
        let Some(&existing_idx) = self.primary.get(&hash) else {
            return false;
        };
        if url_dedup_key(bookmark_at(existing_idx).1).as_ref() == key {
            return true;
        }
        for &(oh, oidx) in &self.overflow {
            if oh == hash && url_dedup_key(bookmark_at(oidx).1).as_ref() == key {
                return true;
            }
        }
        false
    }
}

#[inline]
fn push_palette_entry(
    arena: &mut String,
    entries: &mut Vec<IndexedEntry>,
    source_idx: usize,
    title: &str,
    url: &str,
) {
    let (url_start, url_end, url_mask) = tr_lowercase_and_mask_append(url, arena);
    let (title_start, title_end, title_mask) = if title.is_empty()
        || title == url
        || (title
            .as_bytes()
            .first()
            .is_some_and(|&b| b <= 0x20 || b >= 0x80)
            && title.trim().is_empty())
    {
        (url_start, url_end, url_mask)
    } else {
        tr_lowercase_and_mask_append(title, arena)
    };
    let title_first = arena.as_bytes().get(title_start).copied().unwrap_or(0);
    entries.push(IndexedEntry {
        source_idx,
        title_start,
        title_len: title_end - title_start,
        url_start,
        url_len: url_end - url_start,
        title_first,
        title_mask,
        url_mask,
    });
}

/// Yer imleri ve geçmiş için önceden küçültülmüş, URL tekilleştirilmiş ve bitişik bellekli dizin.
#[derive(Debug, Clone, Default)]
pub struct PaletteIndex {
    bookmark_arena: String,
    bookmarks: Vec<IndexedEntry>,
    bookmark_urls: BookmarkUrlSet,
    history_arena: String,
    history: Vec<IndexedEntry>,
    bookmarks_len: usize,
    bookmarks_sig: u64,
    history_len: usize,
    history_sig: u64,
    has_sigs: bool,
}

impl PaletteIndex {
    fn rebuild_bookmarks<'a, B>(&mut self, bookmark_len: usize, bookmark_at: &B)
    where
        B: Fn(usize) -> (&'a str, &'a str),
    {
        self.bookmark_arena.clear();
        self.bookmarks.clear();
        self.bookmark_arena.reserve(bookmark_len.saturating_mul(96));
        self.bookmarks.reserve(bookmark_len);
        self.bookmark_urls.reset_and_reserve(bookmark_len);
        for idx in 0..bookmark_len {
            let (title, url) = bookmark_at(idx);
            let key = url_dedup_key(url);
            if key.is_empty() || !self.bookmark_urls.insert_new(idx, key.as_ref(), bookmark_at) {
                continue;
            }
            push_palette_entry(
                &mut self.bookmark_arena,
                &mut self.bookmarks,
                idx,
                title,
                url,
            );
        }
        self.bookmarks_len = bookmark_len;
        self.has_sigs = false;
    }

    fn rebuild_history<'a, B, H>(&mut self, history_len: usize, history_at: &H, bookmark_at: &B)
    where
        B: Fn(usize) -> (&'a str, &'a str),
        H: Fn(usize) -> (&'a str, &'a str),
    {
        self.history_arena.clear();
        self.history.clear();
        self.history_arena.reserve(history_len.saturating_mul(96));
        self.history.reserve(history_len);
        let mut seen_hist: HashSet<Cow<'a, str>> = HashSet::with_capacity(history_len);
        for idx in 0..history_len {
            let (title, url) = history_at(idx);
            let key = url_dedup_key(url);
            if key.is_empty()
                || self.bookmark_urls.contains(key.as_ref(), bookmark_at)
                || !seen_hist.insert(key)
            {
                continue;
            }
            push_palette_entry(&mut self.history_arena, &mut self.history, idx, title, url);
        }
        self.history_len = history_len;
        self.has_sigs = false;
    }

    fn build_inner<'a, B, H>(
        bookmark_len: usize,
        bookmark_at: B,
        history_len: usize,
        history_at: H,
        compute_sigs: bool,
    ) -> Self
    where
        B: Fn(usize) -> (&'a str, &'a str),
        H: Fn(usize) -> (&'a str, &'a str),
    {
        let mut index = Self::default();
        index.rebuild_bookmarks(bookmark_len, &bookmark_at);
        index.rebuild_history(history_len, &history_at, &bookmark_at);
        if compute_sigs {
            index.bookmarks_sig = full_collection_sig(bookmark_len, &bookmark_at);
            index.history_sig = full_collection_sig(history_len, &history_at);
            index.has_sigs = true;
        }
        index
    }

    pub fn build<'a, B, H>(
        bookmark_len: usize,
        bookmark_at: B,
        history_len: usize,
        history_at: H,
    ) -> Self
    where
        B: Fn(usize) -> (&'a str, &'a str),
        H: Fn(usize) -> (&'a str, &'a str),
    {
        Self::build_inner(bookmark_len, bookmark_at, history_len, history_at, true)
    }

    pub fn is_valid_for<'a, B, H>(
        &self,
        bookmark_len: usize,
        bookmark_at: B,
        history_len: usize,
        history_at: H,
    ) -> bool
    where
        B: Fn(usize) -> (&'a str, &'a str),
        H: Fn(usize) -> (&'a str, &'a str),
    {
        self.has_sigs
            && self.bookmarks_len == bookmark_len
            && self.history_len == history_len
            && self.bookmarks_sig == full_collection_sig(bookmark_len, &bookmark_at)
            && self.history_sig == full_collection_sig(history_len, &history_at)
    }

    fn filter_parsed<'a, B, H>(
        &self,
        needle: &str,
        open_tabs: &[(u32, &'a str, &'a str)],
        bookmark_at: B,
        history_at: H,
        cap: usize,
        title_buf: &mut String,
        sec_buf: &mut String,
    ) -> Vec<CommandItem>
    where
        B: Fn(usize) -> (&'a str, &'a str),
        H: Fn(usize) -> (&'a str, &'a str),
    {
        enum HitRef {
            QuickAction(usize),
            Tab(usize),
            Bookmark(usize),
            History(usize),
        }

        let needle_bytes = needle.as_bytes();
        let needle_first = needle_bytes[0];
        let needle_len = needle.len();
        let needle_mask = crate::omnibox::byte_mask(needle_bytes);
        let mut top: TopMatches<HitRef> = TopMatches::new(cap);

        for (idx, def) in QUICK_ACTIONS.iter().enumerate() {
            let title_first = def.title_lower.as_bytes().first().copied().unwrap_or(0);
            if let Some(score) = match_score_precomputed(
                needle,
                needle_bytes,
                needle_first,
                def.title_lower,
                title_first,
                def.subtitle_lower,
                160,
                top.can_accept(560),
                top.can_accept(460),
                top.can_accept(360),
                top.can_accept(260),
            ) {
                top.push(score, HitRef::QuickAction(idx));
            }
        }

        for (idx, &(_, title, url)) in open_tabs.iter().enumerate() {
            if !top.can_accept(540) {
                break;
            }
            let display_title = if title.trim().is_empty() { url } else { title };
            tr_lowercase_into(display_title, title_buf);
            let can_sec = top.can_accept(240);
            if can_sec {
                tr_lowercase_into(url, sec_buf);
            }
            let title_first = title_buf.as_bytes().first().copied().unwrap_or(0);
            if let Some(score) = match_score_precomputed(
                needle,
                needle_bytes,
                needle_first,
                title_buf,
                title_first,
                if can_sec { sec_buf.as_str() } else { "" },
                140,
                top.can_accept(540),
                top.can_accept(440),
                top.can_accept(340),
                can_sec,
            ) {
                top.push(score, HitRef::Tab(idx));
            }
        }

        let bookmark_arena = self.bookmark_arena.as_str();
        for entry in &self.bookmarks {
            let can_exact = top.can_accept(510);
            if !can_exact {
                break;
            }
            let can_prefix = top.can_accept(410);
            let can_title = top.can_accept(310);
            let can_sec = top.can_accept(210);
            let title_may = entry.title_len >= needle_len
                && (entry.title_mask & needle_mask) == needle_mask
                && (can_title
                    || (entry.title_first == needle_first
                        && (can_prefix || entry.title_len == needle_len)));
            let sec_may = can_sec
                && entry.url_len >= needle_len
                && (entry.url_mask & needle_mask) == needle_mask;
            if !title_may && !sec_may {
                continue;
            }
            let title_lower = if title_may {
                &bookmark_arena[entry.title_start..entry.title_start + entry.title_len]
            } else {
                ""
            };
            let sec_lower = if sec_may {
                &bookmark_arena[entry.url_start..entry.url_start + entry.url_len]
            } else {
                ""
            };
            if let Some(score) = match_score_precomputed(
                needle,
                needle_bytes,
                needle_first,
                title_lower,
                entry.title_first,
                sec_lower,
                110,
                true,
                can_prefix && title_may,
                can_title && title_may,
                sec_may,
            ) {
                top.push(score, HitRef::Bookmark(entry.source_idx));
            }
        }

        let history_arena = self.history_arena.as_str();
        for entry in &self.history {
            let can_exact = top.can_accept(480);
            if !can_exact {
                break;
            }
            let can_prefix = top.can_accept(380);
            let can_title = top.can_accept(280);
            let can_sec = top.can_accept(180);
            let title_may = entry.title_len >= needle_len
                && (entry.title_mask & needle_mask) == needle_mask
                && (can_title
                    || (entry.title_first == needle_first
                        && (can_prefix || entry.title_len == needle_len)));
            let sec_may = can_sec
                && entry.url_len >= needle_len
                && (entry.url_mask & needle_mask) == needle_mask;
            if !title_may && !sec_may {
                continue;
            }
            let title_lower = if title_may {
                &history_arena[entry.title_start..entry.title_start + entry.title_len]
            } else {
                ""
            };
            let sec_lower = if sec_may {
                &history_arena[entry.url_start..entry.url_start + entry.url_len]
            } else {
                ""
            };
            if let Some(score) = match_score_precomputed(
                needle,
                needle_bytes,
                needle_first,
                title_lower,
                entry.title_first,
                sec_lower,
                80,
                true,
                can_prefix && title_may,
                can_title && title_may,
                sec_may,
            ) {
                top.push(score, HitRef::History(entry.source_idx));
            }
        }

        let mut results = Vec::with_capacity(top.items.len());
        for (score, hit) in top.items {
            match hit {
                HitRef::QuickAction(idx) => results.push(QUICK_ACTIONS[idx].to_item(score)),
                HitRef::Tab(idx) => {
                    let (id, title, url) = open_tabs[idx];
                    let display_title = if title.trim().is_empty() { url } else { title };
                    results.push(CommandItem {
                        title: display_title.to_string(),
                        subtitle: url.to_string(),
                        shortcut: String::new(),
                        badge: "Sekme".to_string(),
                        action: CommandAction::SwitchTab(id),
                        score,
                    });
                }
                HitRef::Bookmark(idx) => {
                    let (title, url) = bookmark_at(idx);
                    let display_title = if title.trim().is_empty() { url } else { title };
                    results.push(CommandItem {
                        title: display_title.to_string(),
                        subtitle: url.to_string(),
                        shortcut: String::new(),
                        badge: "Yer İmi".to_string(),
                        action: CommandAction::Navigate(url.to_string()),
                        score,
                    });
                }
                HitRef::History(idx) => {
                    let (title, url) = history_at(idx);
                    let display_title = if title.trim().is_empty() { url } else { title };
                    results.push(CommandItem {
                        title: display_title.to_string(),
                        subtitle: url.to_string(),
                        shortcut: String::new(),
                        badge: "Geçmiş".to_string(),
                        action: CommandAction::Navigate(url.to_string()),
                        score,
                    });
                }
            }
        }
        results
    }

    pub fn filter<'a, B, H>(
        &self,
        query: &str,
        open_tabs: &[(u32, &'a str, &'a str)],
        bookmark_at: B,
        history_at: H,
        limit: usize,
    ) -> Vec<CommandItem>
    where
        B: Fn(usize) -> (&'a str, &'a str),
        H: Fn(usize) -> (&'a str, &'a str),
    {
        let cap = limit.min(PALETTE_MAX_ITEMS);
        if cap == 0 {
            return Vec::new();
        }

        let mut lowered_buf = String::new();
        let (tabs_only, needle) = parse_query_mode(query.trim(), &mut lowered_buf);
        if tabs_only || needle.is_empty() {
            return filter_quick_and_tabs_parsed(tabs_only, needle, open_tabs, cap);
        }

        let mut title_buf = String::new();
        let mut sec_buf = String::new();
        self.filter_parsed(needle, open_tabs, bookmark_at, history_at, cap, &mut title_buf, &mut sec_buf)
    }
}

/// Revizyon takipli, tam koleksiyon imzası hesaplamayan kalıcı Komut Paleti önbelleği (gerçek UI yolu).
///
/// İç UI sözleşmesi: yalnız tüm mutasyonların `Browser` arama verisi revizyonlarını
/// artırdığı dahili yolda kullanılır; doğrudan alan mutasyonlarını yakalamak isteyen
/// dış çağrılar imza kontrollü `PaletteIndex` veya `filter_commands` API'lerini kullanmalıdır.
#[derive(Debug, Clone, Default)]
pub(crate) struct PaletteCache {
    index: Option<PaletteIndex>,
    browser_id: Option<u64>,
    bookmarks_rev: u64,
    history_rev: u64,
    bookmarks_len: usize,
    history_total_len: usize,
    #[cfg(test)]
    build_count: u64,
    #[cfg(test)]
    bookmark_build_count: u64,
    #[cfg(test)]
    history_build_count: u64,
    query_buf: String,
    title_buf: String,
    sec_buf: String,
}

impl PaletteCache {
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

    pub(crate) fn filter_for_browser(
        &mut self,
        query: &str,
        browser: &crate::browser::Browser,
        limit: usize,
    ) -> Vec<CommandItem> {
        let cap = limit.min(PALETTE_MAX_ITEMS);
        if cap == 0 {
            return Vec::new();
        }
        let tabs: Vec<(u32, &str, &str)> = browser
            .tabs
            .iter()
            .map(|t| (t.id, t.title.as_str(), t.url.as_str()))
            .collect();
        let mut actions = group_commands(
            query,
            browser.tab_groups.groups(),
            browser.active_tab().and_then(|t| t.group_id),
        );
        if actions.len() >= cap {
            actions.truncate(cap);
        } else {
            let remaining = cap - actions.len();
            let (tabs_only, needle) = parse_query_mode(query.trim(), &mut self.query_buf);
            if tabs_only || needle.is_empty() {
                actions.extend(filter_quick_and_tabs_parsed(tabs_only, needle, &tabs, remaining));
            } else {
                let bookmarks = &browser.profile.data.bookmarks;
                let history = &browser.profile.data.history;
                let hist_len = history.len().min(100);
                let bm_at = |i: usize| (bookmarks[i].title.as_str(), bookmarks[i].url.as_str());
                let hist_at = |i: usize| {
                    let h = &history[history.len() - 1 - i];
                    (h.title.as_str(), h.url.as_str())
                };
                let (bm_rev, hist_rev) = browser.search_data_revision();
                let owner_id = Some(browser.search_data_owner_id());
                let owner_changed = self.browser_id != owner_id;
                let bm_rebuild = owner_changed
                    || self.index.is_none()
                    || self.bookmarks_rev != bm_rev
                    || self.bookmarks_len != bookmarks.len();
                let hist_rebuild = bm_rebuild
                    || self.history_rev != hist_rev
                    || self.history_total_len != history.len();
                if bm_rebuild || hist_rebuild {
                    let idx = self.index.get_or_insert_with(PaletteIndex::default);
                    if bm_rebuild {
                        idx.rebuild_bookmarks(bookmarks.len(), &bm_at);
                        self.bookmarks_rev = bm_rev;
                        self.bookmarks_len = bookmarks.len();
                        #[cfg(test)]
                        {
                            self.bookmark_build_count = self.bookmark_build_count.saturating_add(1);
                        }
                    }
                    if hist_rebuild {
                        idx.rebuild_history(hist_len, &hist_at, &bm_at);
                        self.history_rev = hist_rev;
                        self.history_total_len = history.len();
                        #[cfg(test)]
                        {
                            self.history_build_count = self.history_build_count.saturating_add(1);
                        }
                    }
                    self.browser_id = owner_id;
                    #[cfg(test)]
                    {
                        self.build_count = self.build_count.saturating_add(1);
                    }
                }
                if let Some(ref idx) = self.index {
                    actions.extend(idx.filter_parsed(
                        needle,
                        &tabs,
                        &bm_at,
                        &hist_at,
                        remaining,
                        &mut self.title_buf,
                        &mut self.sec_buf,
                    ));
                }
            }
        }
        let active_pinned = browser.active_tab().is_some_and(|t| t.pinned);
        for item in &mut actions {
            if item.action == CommandAction::TogglePinActiveTab {
                item.title = if active_pinned {
                    "Sabitlemeyi kaldır".to_string()
                } else {
                    "Sekmeyi sabitle".to_string()
                };
            }
        }
        actions.truncate(cap);
        actions
    }
}

fn filter_quick_and_tabs_parsed(
    tabs_only: bool,
    needle: &str,
    open_tabs: &[(u32, &str, &str)],
    cap: usize,
) -> Vec<CommandItem> {
    if cap == 0 {
        return Vec::new();
    }
    enum HitRef {
        QuickAction(usize),
        Tab(usize),
    }

    let mut top: TopMatches<HitRef> = TopMatches::new(cap);
    if tabs_only {
        if needle.is_empty() {
            for idx in 0..open_tabs.len().min(cap) {
                top.push(150, HitRef::Tab(idx));
            }
        } else {
            let needle_bytes = needle.as_bytes();
            let needle_first = needle_bytes[0];
            let mut title_buf = String::new();
            let mut sec_buf = String::new();
            for (idx, &(_, title, url)) in open_tabs.iter().enumerate() {
                if !top.can_accept(550) {
                    break;
                }
                let display_title = if title.trim().is_empty() { url } else { title };
                tr_lowercase_into(display_title, &mut title_buf);
                let can_sec = top.can_accept(250);
                if can_sec {
                    tr_lowercase_into(url, &mut sec_buf);
                }
                let title_first = title_buf.as_bytes().first().copied().unwrap_or(0);
                if let Some(score) = match_score_precomputed(
                    needle,
                    needle_bytes,
                    needle_first,
                    &title_buf,
                    title_first,
                    if can_sec { &sec_buf } else { "" },
                    150,
                    top.can_accept(550),
                    top.can_accept(450),
                    top.can_accept(350),
                    can_sec,
                ) {
                    top.push(score, HitRef::Tab(idx));
                }
            }
        }
    } else {
        for (idx, def) in QUICK_ACTIONS.iter().enumerate() {
            top.push(def.score, HitRef::QuickAction(idx));
        }
        if top.can_accept(60) {
            for idx in 0..open_tabs.len() {
                if !top.can_accept(60) {
                    break;
                }
                top.push(60, HitRef::Tab(idx));
            }
        }
    }

    let mut results = Vec::with_capacity(top.items.len());
    for (score, hit) in top.items {
        match hit {
            HitRef::QuickAction(idx) => results.push(QUICK_ACTIONS[idx].to_item(score)),
            HitRef::Tab(idx) => {
                let (id, title, url) = open_tabs[idx];
                let display_title = if title.trim().is_empty() { url } else { title };
                results.push(CommandItem {
                    title: display_title.to_string(),
                    subtitle: url.to_string(),
                    shortcut: String::new(),
                    badge: "Sekme".to_string(),
                    action: CommandAction::SwitchTab(id),
                    score,
                });
            }
        }
    }
    results
}

/// Boş veya `@sekme`/`@tab` sorgularını yer imleri ve geçmişe dokunmadan filtreler.
pub fn filter_quick_and_tabs(
    query: &str,
    open_tabs: &[(u32, &str, &str)],
    limit: usize,
) -> Vec<CommandItem> {
    let cap = limit.min(PALETTE_MAX_ITEMS);
    if cap == 0 {
        return Vec::new();
    }
    let mut lowered_buf = String::new();
    let (tabs_only, needle) = parse_query_mode(query.trim(), &mut lowered_buf);
    filter_quick_and_tabs_parsed(tabs_only, needle, open_tabs, cap)
}

/// Sorgu metnine göre hızlı komutlar, açık sekmeler, yer imleri ve geçmişi filtreler.
///
/// - `@sekme` veya `@tab` önekiyle başladığında yalnız açık sekmeler aranır.
/// - Boş sorguda hızlı komutlar ve açık sekmeler listelenir.
/// - Yer imleri ve geçmiş arasında URL tekilleştirmesi yapılır (path/query büyük-küçük harf duyarlı).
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

    let mut lowered_buf = String::new();
    let (tabs_only, needle) = parse_query_mode(query.trim(), &mut lowered_buf);

    if tabs_only || needle.is_empty() {
        let tabs_ref: Vec<(u32, &str, &str)> = open_tabs
            .iter()
            .map(|(id, t, u)| (*id, t.as_str(), u.as_str()))
            .collect();
        return filter_quick_and_tabs_parsed(tabs_only, needle, &tabs_ref, cap);
    }

    enum HitRef {
        QuickAction(usize),
        Tab(usize),
        Bookmark(usize),
        History(usize),
    }

    let needle_bytes = needle.as_bytes();
    let needle_first = needle_bytes[0];
    let mut top: TopMatches<HitRef> = TopMatches::new(cap);

    // 1) Hızlı komutlar
    for (idx, def) in QUICK_ACTIONS.iter().enumerate() {
        let title_first = def.title_lower.as_bytes().first().copied().unwrap_or(0);
        if let Some(score) = match_score_precomputed(
            needle,
            needle_bytes,
            needle_first,
            def.title_lower,
            title_first,
            def.subtitle_lower,
            160,
            top.can_accept(560),
            top.can_accept(460),
            top.can_accept(360),
            top.can_accept(260),
        ) {
            top.push(score, HitRef::QuickAction(idx));
        }
    }

    // 2) Açık sekmeler
    let mut title_buf = String::new();
    let mut sec_buf = String::new();
    for (idx, (_, title, url)) in open_tabs.iter().enumerate() {
        if !top.can_accept(540) {
            break;
        }
        let display_title = if title.trim().is_empty() { url.as_str() } else { title.as_str() };
        tr_lowercase_into(display_title, &mut title_buf);
        let can_sec = top.can_accept(240);
        if can_sec {
            tr_lowercase_into(url, &mut sec_buf);
        }
        let title_first = title_buf.as_bytes().first().copied().unwrap_or(0);
        if let Some(score) = match_score_precomputed(
            needle,
            needle_bytes,
            needle_first,
            &title_buf,
            title_first,
            if can_sec { &sec_buf } else { "" },
            140,
            top.can_accept(540),
            top.can_accept(440),
            top.can_accept(340),
            can_sec,
        ) {
            top.push(score, HitRef::Tab(idx));
        }
    }

    // 3) Yer imleri ve geçmiş (URL tekilleştirilmiş, path/query büyük-küçük harf duyarlı)
    if top.can_accept(510) && (!bookmarks.is_empty() || !history.is_empty()) {
        let mut seen_urls: HashSet<Cow<'_, str>> =
            HashSet::with_capacity(bookmarks.len().saturating_add(history.len()));

        for (idx, (title, url)) in bookmarks.iter().enumerate() {
            if !top.can_accept(510) {
                break;
            }
            let key = url_dedup_key(url);
            if key.is_empty() || !seen_urls.insert(key) {
                continue;
            }
            let display_title = if title.trim().is_empty() { url.as_str() } else { title.as_str() };
            tr_lowercase_into(display_title, &mut title_buf);
            let can_sec = top.can_accept(210);
            if can_sec {
                tr_lowercase_into(url, &mut sec_buf);
            }
            let title_first = title_buf.as_bytes().first().copied().unwrap_or(0);
            if let Some(score) = match_score_precomputed(
                needle,
                needle_bytes,
                needle_first,
                &title_buf,
                title_first,
                if can_sec { &sec_buf } else { "" },
                110,
                true,
                top.can_accept(410),
                top.can_accept(310),
                can_sec,
            ) {
                top.push(score, HitRef::Bookmark(idx));
            }
        }

        for (idx, (title, url)) in history.iter().enumerate() {
            if !top.can_accept(480) {
                break;
            }
            let key = url_dedup_key(url);
            if key.is_empty() || !seen_urls.insert(key) {
                continue;
            }
            let display_title = if title.trim().is_empty() { url.as_str() } else { title.as_str() };
            tr_lowercase_into(display_title, &mut title_buf);
            let can_sec = top.can_accept(180);
            if can_sec {
                tr_lowercase_into(url, &mut sec_buf);
            }
            let title_first = title_buf.as_bytes().first().copied().unwrap_or(0);
            if let Some(score) = match_score_precomputed(
                needle,
                needle_bytes,
                needle_first,
                &title_buf,
                title_first,
                if can_sec { &sec_buf } else { "" },
                80,
                true,
                top.can_accept(380),
                top.can_accept(280),
                can_sec,
            ) {
                top.push(score, HitRef::History(idx));
            }
        }
    }

    let mut results = Vec::with_capacity(top.items.len());
    for (score, hit) in top.items {
        match hit {
            HitRef::QuickAction(idx) => results.push(QUICK_ACTIONS[idx].to_item(score)),
            HitRef::Tab(idx) => {
                let (id, title, url) = &open_tabs[idx];
                let display_title = if title.trim().is_empty() { url.as_str() } else { title.as_str() };
                results.push(CommandItem {
                    title: display_title.to_string(),
                    subtitle: url.clone(),
                    shortcut: String::new(),
                    badge: "Sekme".to_string(),
                    action: CommandAction::SwitchTab(*id),
                    score,
                });
            }
            HitRef::Bookmark(idx) => {
                let (title, url) = &bookmarks[idx];
                let display_title = if title.trim().is_empty() { url.as_str() } else { title.as_str() };
                results.push(CommandItem {
                    title: display_title.to_string(),
                    subtitle: url.clone(),
                    shortcut: String::new(),
                    badge: "Yer İmi".to_string(),
                    action: CommandAction::Navigate(url.clone()),
                    score,
                });
            }
            HitRef::History(idx) => {
                let (title, url) = &history[idx];
                let display_title = if title.trim().is_empty() { url.as_str() } else { title.as_str() };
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
            ("Örnek Site Tekrar".to_string(), "HTTPS://ORNEK.EXAMPLE.COM/sayfa".to_string()),
            ("Özel Araçlar".to_string(), "https://ozel.example.com".to_string()),
        ];

        let res = filter_commands("ÖRNEK", &[], &bookmarks, &history, 8);
        assert_eq!(res.len(), 1);
        assert_eq!(res[0].badge, "Yer İmi");
        assert_eq!(res[0].action, CommandAction::Navigate("https://ornek.example.com/sayfa".to_string()));
    }

    #[test]
    fn url_dedup_preserves_path_and_query_case_while_folding_scheme_and_host() {
        assert_eq!(
            url_dedup_key("HTTPS://EXAMPLE.COM/Doc?K=V#Frag"),
            "https://example.com/Doc?K=V#Frag"
        );
        assert_ne!(
            url_dedup_key("https://example.com/Doc"),
            url_dedup_key("https://example.com/doc")
        );
        assert_ne!(
            url_dedup_key("https://example.com/page?q=Doc"),
            url_dedup_key("https://example.com/page?q=doc")
        );
        assert_ne!(
            url_dedup_key("https://User:Pass@EXAMPLE.COM/Doc"),
            url_dedup_key("https://user:pass@example.com/Doc")
        );
        assert_eq!(url_dedup_key("https://example.com/INDEX"), "https://example.com/INDEX");
        assert_eq!(url_dedup_key("ABOUT:Settings"), "about:Settings");
        assert_ne!(url_dedup_key("about:Settings"), url_dedup_key("about:settings"));

        let bookmarks = vec![
            ("Doküman Büyük".to_string(), "https://example.com/Doc".to_string()),
            ("Doküman Küçük".to_string(), "https://example.com/doc".to_string()),
            ("Sorgu Büyük".to_string(), "https://example.com/search?q=Doc".to_string()),
        ];
        let history = vec![
            ("Aynı Büyük".to_string(), "HTTPS://EXAMPLE.COM/Doc".to_string()),
            ("Sorgu Küçük".to_string(), "https://example.com/search?q=doc".to_string()),
        ];
        let res = filter_commands("example.com", &[], &bookmarks, &history, 8);
        let urls: Vec<&str> = res
            .iter()
            .filter_map(|item| match &item.action {
                CommandAction::Navigate(u) => Some(u.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            urls,
            vec![
                "https://example.com/Doc",
                "https://example.com/doc",
                "https://example.com/search?q=Doc",
                "https://example.com/search?q=doc",
            ]
        );
    }

    #[test]
    fn palette_index_invalidates_on_edit_between_sample_positions() {
        let mut bookmarks = vec![("Example", "https://example.org"); 20];
        let no_history = |_| ("", "");
        let index = PaletteIndex::build(bookmarks.len(), |i| bookmarks[i], 0, no_history);
        bookmarks[7] = ("Edited", "https://example.org/new");
        assert!(!index.is_valid_for(bookmarks.len(), |i| bookmarks[i], 0, no_history));
    }

    #[test]
    fn query_mode_and_indexed_filter_match_direct_top_8_order() {
        assert!(!query_needs_history_and_bookmarks(""));
        assert!(!query_needs_history_and_bookmarks("   "));
        assert!(!query_needs_history_and_bookmarks("@sekme"));
        assert!(!query_needs_history_and_bookmarks("@TAB github"));
        assert!(query_needs_history_and_bookmarks("@sekmefoo"));
        assert!(query_needs_history_and_bookmarks("e"));

        let tabs = sample_tabs();
        let tabs_ref: Vec<(u32, &str, &str)> =
            tabs.iter().map(|(id, t, u)| (*id, t.as_str(), u.as_str())).collect();
        let mut bookmarks: Vec<(String, String)> = Vec::new();
        for i in 0..200 {
            bookmarks.push((format!("Öğe {i} e-kitap"), format!("https://bm{i}.example.com/Doc")));
        }
        bookmarks.push(("e".to_string(), "https://exact.example.com".to_string()));
        bookmarks.push(("İstanbul Rehberi".to_string(), "https://ist.example.com/I".to_string()));
        let history = vec![
            ("e".to_string(), "https://exact.example.com".to_string()),
            ("e".to_string(), "https://hist-exact.example.com".to_string()),
            ("eğer".to_string(), "https://hist-prefix.example.com".to_string()),
        ];

        let bm_at = |i: usize| (bookmarks[i].0.as_str(), bookmarks[i].1.as_str());
        let hist_at = |i: usize| (history[i].0.as_str(), history[i].1.as_str());
        let index = PaletteIndex::build(bookmarks.len(), &bm_at, history.len(), &hist_at);
        assert!(index.is_valid_for(bookmarks.len(), &bm_at, history.len(), &hist_at));
        assert!(!index.is_valid_for(bookmarks.len().saturating_sub(1), &bm_at, history.len(), &hist_at));

        for q in ["e", "istanbul", "kitap", "example.com", "https://hist-exact.example.com"] {
            let direct = filter_commands(q, &tabs, &bookmarks, &history, PALETTE_MAX_ITEMS);
            let indexed = index.filter(q, &tabs_ref, &bm_at, &hist_at, PALETTE_MAX_ITEMS);
            assert_eq!(indexed, direct, "query {q:?} indexed vs direct mismatch");
        }
        assert_eq!(tr_lowercase("İSTANBUL IŞIK"), "istanbul ışık");

        let quick_only = filter_quick_and_tabs("@sekme rust", &tabs_ref, PALETTE_MAX_ITEMS);
        assert_eq!(quick_only.len(), 1);
        assert_eq!(quick_only[0].action, CommandAction::SwitchTab(1));
    }

    #[test]
    fn command_palette_20k_bookmarks_preserves_stable_top_8_on_e() {
        let mut bookmarks = Vec::with_capacity(20_000);
        for i in 0..20_000 {
            bookmarks.push((format!("Site {i} e-mail"), format!("https://s{i}.example.com/Doc")));
        }
        let bm_at = |i: usize| (bookmarks[i].0.as_str(), bookmarks[i].1.as_str());
        let empty_hist = |_: usize| ("", "");
        let index = PaletteIndex::build(bookmarks.len(), &bm_at, 0, &empty_hist);

        let direct_e = filter_commands("e", &[], &bookmarks, &[], PALETTE_MAX_ITEMS);
        let indexed_e = index.filter("e", &[], &bm_at, &empty_hist, PALETTE_MAX_ITEMS);
        assert_eq!(direct_e.len(), PALETTE_MAX_ITEMS);
        assert_eq!(indexed_e, direct_e);
        assert!(direct_e.windows(2).all(|w| w[0].score >= w[1].score));
        // "e" sorgusunda 9 hızlı komut başlıkta 'e' içerdiğinden ilk 8 yuva puan 360 ile hızlı komutlardır.
        assert!(direct_e.iter().all(|item| item.score == 360));

        // Yer imi başlıklarında eşleşen "e-mail" sorgusu kararlı ilk 8 sırayı (s0..s7) korumalı.
        let direct_bm = filter_commands("e-mail", &[], &bookmarks, &[], PALETTE_MAX_ITEMS);
        let indexed_bm = index.filter("e-mail", &[], &bm_at, &empty_hist, PALETTE_MAX_ITEMS);
        assert_eq!(indexed_bm, direct_bm);
        let expected_urls: Vec<CommandAction> = (0..PALETTE_MAX_ITEMS)
            .map(|i| CommandAction::Navigate(format!("https://s{i}.example.com/Doc")))
            .collect();
        let actual_urls: Vec<CommandAction> = direct_bm.into_iter().map(|item| item.action).collect();
        assert_eq!(actual_urls, expected_urls);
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

    #[test]
    fn palette_cache_matches_filter_commands_and_skips_sigs() {
        use crate::browser::{Bookmark, Browser, HistoryEntry, ProfileStore};
        use std::sync::atomic::{AtomicU64, Ordering};

        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "oxibrowser-palette-cache-test-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut browser = Browser::with_profile(ProfileStore::load_from_path(dir.join("profile.json")));
        let t1 = browser.new_tab("https://www.rust-lang.org");
        browser.tab_mut(t1).unwrap().title = "Rust Programlama Dili".to_string();
        let t2 = browser.new_tab("https://hava.example.com");
        browser.tab_mut(t2).unwrap().title = "İstanbul Hava Durumu".to_string();
        let gid = browser.tab_groups.create_group("Araştırma", crate::tab_groups::TabGroupColor::Blue);
        browser.tab_mut(t2).unwrap().group_id = Some(gid);

        let bookmarks = vec![
            Bookmark { title: "Şifre Kasa".to_string(), url: "https://sifre.example/Doc".to_string(), created_at: 1 },
            Bookmark { title: "Çağrı Merkezi".to_string(), url: "https://cagri.example/doc".to_string(), created_at: 2 },
            Bookmark { title: "Yunan ΑΒΣ".to_string(), url: "https://sigma.example/A".to_string(), created_at: 3 },
            Bookmark { title: "Işık Rehber".to_string(), url: "https://isik.example/".to_string(), created_at: 4 },
            Bookmark { title: "İçerik".to_string(), url: "https://icerik.example/".to_string(), created_at: 5 },
            Bookmark { title: "Tekrar".to_string(), url: "https://dup.example/Doc".to_string(), created_at: 6 },
        ];
        let history = vec![
            HistoryEntry { title: "Eski Tekrar".to_string(), url: "HTTPS://DUP.EXAMPLE/Doc".to_string(), visited_at: 1 },
            HistoryEntry { title: "Farklı Yol".to_string(), url: "https://dup.example/doc".to_string(), visited_at: 2 },
            HistoryEntry { title: "Geçmiş Σ".to_string(), url: "https://sigma-h.example/".to_string(), visited_at: 3 },
        ];
        browser.profile.data.bookmarks = bookmarks;
        browser.profile.data.history = history.into();

        // UI ile aynı şekilde tarih sırası ters, en fazla 100 kayıt.
        let tabs_owned: Vec<(u32, String, String)> = browser
            .tabs
            .iter()
            .map(|t| (t.id, t.title.clone(), t.url.clone()))
            .collect();
        let bm_owned: Vec<(String, String)> = browser
            .profile
            .data
            .bookmarks
            .iter()
            .map(|b| (b.title.clone(), b.url.clone()))
            .collect();
        let hist_owned: Vec<(String, String)> = browser
            .profile
            .data
            .history
            .iter()
            .rev()
            .take(100)
            .map(|h| (h.title.clone(), h.url.clone()))
            .collect();

        let normalize_pin_title = |mut items: Vec<CommandItem>| {
            let active_pinned = browser.active_tab().is_some_and(|t| t.pinned);
            for item in &mut items {
                if item.action == CommandAction::TogglePinActiveTab {
                    item.title = if active_pinned {
                        "Sabitlemeyi kaldır".to_string()
                    } else {
                        "Sekmeyi sabitle".to_string()
                    };
                }
            }
            items
        };

        let mut cache = PaletteCache::new();
        assert_eq!(cache.build_count(), 0);
        // Boş ve @sekme sorguları indeks kurmamalı.
        for q in ["", "   ", "@sekme", "@TAB", "@sekme rust"] {
            for limit in 0..=10 {
                let mut expected = group_commands(q, browser.tab_groups.groups(), browser.active_tab().and_then(|t| t.group_id));
                let cap = limit.min(PALETTE_MAX_ITEMS);
                if expected.len() < cap {
                    let rem = cap - expected.len();
                    expected.extend(filter_commands(q, &tabs_owned, &bm_owned, &hist_owned, rem));
                }
                expected.truncate(cap);
                let expected = normalize_pin_title(expected);
                assert_eq!(cache.filter_for_browser(q, &browser, limit), expected, "q={q:?} limit={limit}");
            }
        }
        assert_eq!(cache.build_count(), 0);

        let long_q = "şğıöüçŞĞİÖÜÇ".repeat(40);
        for q in [
            "istanbul",
            "İ",
            "I",
            "ışık",
            "şifre",
            "çağrı",
            "ğ",
            "ΑΒΣ",
            "Σ",
            "dup.example",
            "grup",
            "grup ekle araştır",
            "grup ad Çalışma",
            "grup renk mor",
            "sabitle",
            "yok-boyle-bir-sorgu",
            long_q.as_str(),
        ] {
            for limit in 0..=10 {
                let cap = limit.min(PALETTE_MAX_ITEMS);
                let mut expected = group_commands(q, browser.tab_groups.groups(), browser.active_tab().and_then(|t| t.group_id));
                if expected.len() < cap {
                    let rem = cap - expected.len();
                    expected.extend(filter_commands(q, &tabs_owned, &bm_owned, &hist_owned, rem));
                }
                expected.truncate(cap);
                let expected = normalize_pin_title(expected);
                assert_eq!(cache.filter_for_browser(q, &browser, limit), expected, "q={q:?} limit={limit}");
            }
        }
        assert_eq!(cache.build_count(), 1);

        // Revizyonlu UI indeksinde full_collection_sig hesaplanmamalı (`has_sigs == false`).
        let idx = cache.index.as_ref().expect("index built");
        assert!(!idx.has_sigs);
        let bm_at = |i: usize| (browser.profile.data.bookmarks[i].title.as_str(), browser.profile.data.bookmarks[i].url.as_str());
        let hist_at = |i: usize| {
            let h = &browser.profile.data.history[browser.profile.data.history.len() - 1 - i];
            (h.title.as_str(), h.url.as_str())
        };
        assert!(!idx.is_valid_for(browser.profile.data.bookmarks.len(), bm_at, browser.profile.data.history.len().min(100), hist_at));

        // Standalone indeks ise doğrudan dilim mutasyonunda is_valid_for ile geçersizleşmeli.
        let mut raw_bm = vec![("Bir", "https://one.example/"), ("İki", "https://two.example/")];
        let empty_h = |_: usize| ("", "");
        let standalone = PaletteIndex::build(raw_bm.len(), |i| raw_bm[i], 0, empty_h);
        assert!(standalone.has_sigs);
        assert!(standalone.is_valid_for(raw_bm.len(), |i| raw_bm[i], 0, empty_h));
        raw_bm[1] = ("Değişti", "https://changed.example/");
        assert!(!standalone.is_valid_for(raw_bm.len(), |i| raw_bm[i], 0, empty_h));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bookmark_index_checks_exact_keys_in_overflow() {
        let rows = [("First", "https://a.test/"), ("Second", "https://b.test/")];
        let at = |i: usize| rows[i];
        let mut urls = BookmarkUrlSet::default();
        let key = rows[1].1;
        // Simulate two distinct URLs in the same bucket.
        urls.primary.insert(urls.state.hash_one(key), 0);
        assert!(!urls.contains(key, &at));
        assert!(urls.insert_new(1, key, &at));
        assert!(urls.contains(key, &at));
        assert!(!urls.insert_new(1, key, &at));
        urls.reset_and_reserve(2);
        assert!(!urls.contains(key, &at));
    }

    #[test]
    fn palette_cache_reuses_bookmarks_handles_shadowing_unicode_and_profiles() {
        use crate::browser::{Bookmark, Browser, HistoryEntry, ProfileStore};
        use std::sync::atomic::{AtomicU64, Ordering};

        static SEQ: AtomicU64 = AtomicU64::new(1);
        let dir = std::env::temp_dir().join(format!(
            "oxibrowser-palette-split-test-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();

        // url_dedup_key hızlı yolu doğrulaması.
        assert_eq!(url_dedup_key("http://example.com/Doc"), "http://example.com/Doc");
        assert_eq!(url_dedup_key("https://EXAMPLE.COM/Doc?K=V#F"), "https://example.com/Doc?K=V#F");
        assert_eq!(url_dedup_key("  https://User:Pass@EXAMPLE.COM/Doc  "), "https://User:Pass@example.com/Doc");
        assert_eq!(url_dedup_key("   "), "");
        assert_eq!(url_dedup_key("https://example.com/INDEX"), "https://example.com/INDEX");
        assert_eq!(tr_lowercase("İstanbul IŞIK INDEX ΑΒΣ"), "istanbul ışık ındex αβσ");

        let mut b1 = Browser::with_profile(ProfileStore::load_from_path(dir.join("p1.json")));
        let tab = b1.new_tab("https://active.example/");
        b1.tab_mut(tab).unwrap().title = "Aktif".to_string();
        b1.profile.data.bookmarks.push(Bookmark {
            title: "İstanbul İlk".to_string(),
            url: "https://keep.example/Doc".to_string(),
            created_at: 1,
        });
        b1.profile.data.history.push(HistoryEntry {
            title: "Gölge Adayı".to_string(),
            url: "HTTPS://SHADOW.EXAMPLE/Doc".to_string(),
            visited_at: 10,
        });
        b1.profile.data.history.push(HistoryEntry {
            title: "Farklı Yol".to_string(),
            url: "https://shadow.example/doc".to_string(),
            visited_at: 11,
        });
        b1.profile.data.history.push(HistoryEntry {
            title: "Yunan ΑΒΣ".to_string(),
            url: "https://sigma.example/".to_string(),
            visited_at: 12,
        });

        let mut pal = PaletteCache::new();
        let initial = pal.filter_for_browser("shadow.example", &b1, PALETTE_MAX_ITEMS);
        let initial_badges: Vec<(&str, &str)> = initial
            .iter()
            .map(|i| (i.title.as_str(), i.badge.as_str()))
            .collect();
        assert_eq!(
            initial_badges,
            vec![("Farklı Yol", "Geçmiş"), ("Gölge Adayı", "Geçmiş")]
        );
        assert_eq!(pal.bookmark_build_count(), 1);
        assert_eq!(pal.history_build_count(), 1);

        assert!(pal
            .filter_for_browser("istanbul", &b1, PALETTE_MAX_ITEMS)
            .iter()
            .any(|i| i.title == "İstanbul İlk" && i.badge == "Yer İmi"));
        assert!(pal
            .filter_for_browser("αβσ", &b1, PALETTE_MAX_ITEMS)
            .iter()
            .any(|i| i.title == "Yunan ΑΒΣ" && i.badge == "Geçmiş"));
        assert_eq!(pal.bookmark_build_count(), 1);
        assert_eq!(pal.history_build_count(), 1);

        // Geçmişten kayıt silmek yer imi indeksini yeniden kurmamalı.
        assert!(b1.delete_history_at(2));
        assert!(pal.filter_for_browser("αβσ", &b1, PALETTE_MAX_ITEMS).is_empty());
        assert_eq!(pal.bookmark_build_count(), 1);
        assert_eq!(pal.history_build_count(), 2);

        // Yeni yer imi aynı url_dedup_key'e sahip geçmiş kaydını gölgeler, farklı path harfini korur.
        b1.tab_mut(tab).unwrap().url = "https://shadow.example/Doc".to_string();
        b1.tab_mut(tab).unwrap().title = "Yeni Yer İmi".to_string();
        assert!(b1.toggle_bookmark_active());
        b1.tab_mut(tab).unwrap().url = "https://active.example/".to_string();
        b1.tab_mut(tab).unwrap().title = "Aktif".to_string();
        let shadowed = pal.filter_for_browser("shadow.example", &b1, PALETTE_MAX_ITEMS);
        let shadowed_badges: Vec<(&str, &str)> = shadowed
            .iter()
            .map(|i| (i.title.as_str(), i.badge.as_str()))
            .collect();
        assert_eq!(
            shadowed_badges,
            vec![("Yeni Yer İmi", "Yer İmi"), ("Farklı Yol", "Geçmiş")]
        );
        assert_eq!(pal.bookmark_build_count(), 2);
        assert_eq!(pal.history_build_count(), 3);

        // Yer imi silinince gölgelenmiş geçmiş kaydı geri görünür.
        b1.tab_mut(tab).unwrap().url = "https://shadow.example/Doc".to_string();
        assert!(!b1.toggle_bookmark_active());
        b1.tab_mut(tab).unwrap().url = "https://active.example/".to_string();
        let unshadowed = pal.filter_for_browser("shadow.example", &b1, PALETTE_MAX_ITEMS);
        let unshadowed_badges: Vec<(&str, &str)> = unshadowed
            .iter()
            .map(|i| (i.title.as_str(), i.badge.as_str()))
            .collect();
        assert_eq!(
            unshadowed_badges,
            vec![("Farklı Yol", "Geçmiş"), ("Gölge Adayı", "Geçmiş")]
        );
        assert_eq!(pal.bookmark_build_count(), 3);
        assert_eq!(pal.history_build_count(), 4);

        // Eşit revizyon ve uzunlukta profiller arası izolasyon.
        let mut b2 = Browser::with_profile(ProfileStore::load_from_path(dir.join("p2.json")));
        let mut b3 = Browser::with_profile(ProfileStore::load_from_path(dir.join("p3.json")));
        b2.profile.data.bookmarks.push(Bookmark {
            title: "Profil İki".to_string(),
            url: "https://p2.example/".to_string(),
            created_at: 1,
        });
        b2.profile.data.history.push(HistoryEntry {
            title: "Geçmiş İki".to_string(),
            url: "https://h2.example/".to_string(),
            visited_at: 1,
        });
        b3.profile.data.bookmarks.push(Bookmark {
            title: "Profil Üç".to_string(),
            url: "https://p3.example/".to_string(),
            created_at: 1,
        });
        b3.profile.data.history.push(HistoryEntry {
            title: "Geçmiş Üç".to_string(),
            url: "https://h3.example/".to_string(),
            visited_at: 1,
        });
        assert_eq!(b2.search_data_revision(), b3.search_data_revision());

        let mut cross = PaletteCache::new();
        assert!(cross.filter_for_browser("p2.example", &b2, PALETTE_MAX_ITEMS).iter().any(|i| i.badge == "Yer İmi"));
        assert!(cross.filter_for_browser("p2.example", &b3, PALETTE_MAX_ITEMS).is_empty());
        assert!(cross.filter_for_browser("p3.example", &b3, PALETTE_MAX_ITEMS).iter().any(|i| i.badge == "Yer İmi"));
        assert!(cross.filter_for_browser("h3.example", &b3, PALETTE_MAX_ITEMS).iter().any(|i| i.badge == "Geçmiş"));
        assert_eq!(cross.bookmark_build_count(), 2);
        assert_eq!(cross.history_build_count(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
