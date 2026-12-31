//! Netscape yer imi HTML ayrıştırma, dışa aktarma, klasör düzleştirme,
//! kalıcı benzersiz kimlik yardımcıları ve hızlı Türkçe uyumlu filtreleme.

use crate::browser::Bookmark;
use crate::chrome_import::{escape_html, is_safe_http_url, MAX_TITLE_CHARS, MAX_URL_CHARS};
use std::collections::{HashMap, HashSet};

pub const MAX_BOOKMARK_FOLDER_CHARS: usize = 120;
pub const MAX_BOOKMARK_IMPORT_BYTES: usize = 16 * 1024 * 1024;
const MAX_BOOKMARK_IMPORT_ITEMS: usize = 50_000;
const MAX_FOLDER_DEPTH: usize = 64;

/// Ayrıştırılmış Netscape HTML yer imi kaydı.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedNetscapeBookmark {
    pub title: String,
    pub url: String,
    pub folder: String,
    pub original_folder_path: String,
    pub created_at: u64,
}

/// Netscape HTML içe aktarma önizleme sonucu.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NetscapeParseReport {
    pub items: Vec<ParsedNetscapeBookmark>,
    pub skipped_unsafe: usize,
    pub flattened_folders: Vec<(String, String)>,
}

/// JSON serileştirmesinde varsayılan 0 kimliği atlamak için yardımcı.
pub fn is_zero_u64(v: &u64) -> bool {
    *v == 0
}

fn strip_control_chars(raw: &str) -> String {
    raw.chars()
        .filter(|&ch| !ch.is_control())
        .collect::<String>()
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text.to_string()
    } else {
        text.chars().take(max_chars).collect()
    }
}

/// Tek seviyeli yer imi klasör adını temizler (kontrol karakterlerini çıkarır,
/// baş/son boşlukları kırpar ve uzunluğu sınırlar).
pub fn normalize_bookmark_folder(raw: &str) -> String {
    let cleaned = strip_control_chars(raw);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        String::new()
    } else {
        truncate_chars(trimmed, MAX_BOOKMARK_FOLDER_CHARS)
    }
}

/// Yer imi başlığını temizler; boşsa URL'ye düşer.
pub fn normalize_bookmark_title(raw: &str, fallback_url: &str) -> String {
    let cleaned = strip_control_chars(raw);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        truncate_chars(fallback_url.trim(), MAX_TITLE_CHARS)
    } else {
        truncate_chars(trimmed, MAX_TITLE_CHARS)
    }
}

/// Verilen listedeki mevcut kimliklerle çakışmayan pozitif bir sonraki kimliği üretir.
pub fn next_bookmark_id(bookmarks: &[Bookmark]) -> u64 {
    let max_id = bookmarks.iter().map(|b| b.id).max().unwrap_or(0);
    if max_id < u64::MAX {
        return max_id + 1;
    }
    let used: HashSet<u64> = bookmarks.iter().map(|b| b.id).collect();
    let mut candidate = 1_u64;
    while used.contains(&candidate) {
        candidate = candidate.saturating_add(1);
    }
    candidate
}

/// Her yer iminin pozitif ve benzersiz kimliğe sahip olmasını sağlar.
/// Değişiklik yapıldıysa `true` döner. Geçerli mevcut kimlikler korunur.
pub fn ensure_bookmark_ids(bookmarks: &mut [Bookmark]) -> bool {
    let mut used = HashSet::with_capacity(bookmarks.len());
    let mut next_id = bookmarks
        .iter()
        .map(|b| b.id)
        .filter(|&id| id > 0 && id < u64::MAX)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    let mut changed = false;

    for bm in bookmarks.iter_mut() {
        if bm.id > 0 && used.insert(bm.id) {
            continue;
        }
        while used.contains(&next_id) || next_id == 0 {
            next_id = next_id.checked_add(1).unwrap_or(1);
        }
        bm.id = next_id;
        used.insert(next_id);
        next_id = next_id.checked_add(1).unwrap_or(1);
        changed = true;
    }
    changed
}

/// Türkçe `İ`/`I`/`ı` ve aksan duyarlı küçük harf katlaması (arama ve filtreleme için).
pub fn fold_turkish_search(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            'İ' | 'I' | 'ı' => out.push('i'),
            'Ç' | 'ç' => out.push('ç'),
            'Ğ' | 'ğ' => out.push('ğ'),
            'Ö' | 'ö' => out.push('ö'),
            'Ş' | 'ş' => out.push('ş'),
            'Ü' | 'ü' => out.push('ü'),
            _ => {
                for lc in ch.to_lowercase() {
                    if lc == '\u{0307}' {
                        continue;
                    }
                    out.push(lc);
                }
            }
        }
    }
    out
}

/// 2.000+ yer imi için hızlı arama dizini (arama metni bir kez katlanır).
#[derive(Debug, Clone, Default)]
pub struct BookmarkFilterIndex {
    folded_rows: Vec<String>,
    folders: Vec<String>,
}

impl BookmarkFilterIndex {
    pub fn build(bookmarks: &[Bookmark]) -> Self {
        let mut folded_rows = Vec::with_capacity(bookmarks.len());
        let mut folders = Vec::with_capacity(bookmarks.len());
        for bm in bookmarks {
            let mut row = String::with_capacity(
                bm.title.len() + bm.url.len() + bm.folder.len() + 2,
            );
            row.push_str(&fold_turkish_search(&bm.title));
            row.push('\0');
            row.push_str(&fold_turkish_search(&bm.url));
            row.push('\0');
            row.push_str(&fold_turkish_search(&bm.folder));
            folded_rows.push(row);
            folders.push(bm.folder.clone());
        }
        Self {
            folded_rows,
            folders,
        }
    }

    /// Eşleşen yer imi indekslerini döndürür. `folder`:
    /// - `None`: tüm klasörler
    /// - `Some("")`: yalnızca klasörsüz kayıtlar
    /// - `Some(name)`: yalnızca `name` klasörü
    pub fn filter(&self, query: &str, folder: Option<&str>) -> Vec<usize> {
        let q = fold_turkish_search(query.trim());
        let mut out = Vec::new();
        for (idx, row) in self.folded_rows.iter().enumerate() {
            if let Some(target_folder) = folder {
                if self.folders[idx] != target_folder {
                    continue;
                }
            }
            if q.is_empty() || row.contains(&q) {
                out.push(idx);
            }
        }
        out
    }
}

/// Doğrudan dilim üzerinde yer imlerini filtreler.
pub fn filter_bookmarks(bookmarks: &[Bookmark], query: &str, folder: Option<&str>) -> Vec<usize> {
    let q = fold_turkish_search(query.trim());
    let mut out = Vec::new();
    for (idx, bm) in bookmarks.iter().enumerate() {
        if let Some(target_folder) = folder {
            if bm.folder != target_folder {
                continue;
            }
        }
        if q.is_empty()
            || fold_turkish_search(&bm.title).contains(&q)
            || fold_turkish_search(&bm.url).contains(&q)
            || fold_turkish_search(&bm.folder).contains(&q)
        {
            out.push(idx);
        }
    }
    out
}

/// HTML entity kodlarını tek geçişte güvenli şekilde çözer (çift çözme yapmaz).
pub fn decode_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(rel_end) = input[i + 1..].find(';').filter(|&p| p <= 16) {
                let entity = &input[i + 1..i + 1 + rel_end];
                let decoded_char = match entity {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some(' '),
                    _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                        u32::from_str_radix(&entity[2..], 16)
                            .ok()
                            .and_then(char::from_u32)
                    }
                    _ if entity.starts_with('#') => {
                        entity[1..].parse::<u32>().ok().and_then(char::from_u32)
                    }
                    _ => None,
                };
                if let Some(ch) = decoded_char {
                    out.push(ch);
                    i += rel_end + 2;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn find_tag_end(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = start;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'>' => return Some(i),
            None => {}
        }
        i += 1;
    }
    None
}

fn parse_tag_attrs(raw_attrs: &str) -> HashMap<String, String> {
    let mut attrs = HashMap::new();
    let bytes = raw_attrs.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'/' {
            break;
        }
        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'/'
        {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let name = raw_attrs[name_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let q = bytes[i];
                i += 1;
                let val_start = i;
                while i < bytes.len() && bytes[i] != q {
                    i += 1;
                }
                let val = &raw_attrs[val_start..i];
                if i < bytes.len() {
                    i += 1;
                }
                decode_html_entities(val)
            } else {
                let val_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                decode_html_entities(&raw_attrs[val_start..i])
            }
        } else {
            String::new()
        };
        attrs.insert(name, value);
    }
    attrs
}

fn format_folder_stack(stack: &[Option<String>]) -> (String, String) {
    let active: Vec<&str> = stack.iter().filter_map(|s| s.as_deref()).collect();
    match active.len() {
        0 => (String::new(), String::new()),
        1 => {
            let name = normalize_bookmark_folder(active[0]);
            (name.clone(), name)
        }
        _ => {
            let original = active.join(" > ");
            let flattened = normalize_bookmark_folder(&active.join(" / "));
            (original, flattened)
        }
    }
}

struct PendingAnchor {
    href: String,
    add_date: u64,
    text: String,
}

fn finalize_pending_anchor(
    anchor: PendingAnchor,
    dl_stack: &[Option<String>],
    default_ts: u64,
    report: &mut NetscapeParseReport,
    seen_flattened: &mut HashSet<(String, String)>,
) {
    if report.items.len() >= MAX_BOOKMARK_IMPORT_ITEMS {
        return;
    }
    let trimmed_url = anchor.href.trim();
    if trimmed_url.len() > MAX_URL_CHARS || !is_safe_http_url(trimmed_url) {
        report.skipped_unsafe += 1;
        return;
    }
    let title = normalize_bookmark_title(&anchor.text, trimmed_url);
    let (original_path, folder) = format_folder_stack(dl_stack);
    let active_depth = dl_stack.iter().filter(|s| s.is_some()).count();
    if active_depth >= 2 && !folder.is_empty() {
        let pair = (original_path.clone(), folder.clone());
        if seen_flattened.insert(pair.clone()) {
            report.flattened_folders.push(pair);
        }
    }
    report.items.push(ParsedNetscapeBookmark {
        title,
        url: trimmed_url.to_string(),
        folder,
        original_folder_path: original_path,
        created_at: if anchor.add_date > 0 {
            anchor.add_date
        } else {
            default_ts
        },
    });
}

/// Netscape HTML yer imi dosyasını `<H3>`, `<DL>`, `</DL>`, `<A>` yapısından çözer.
/// Yinelemeli (iterative) çalışır; özyineleme derinliği riski yoktur.
/// İç içe klasörler `"Üst / Alt"` biçiminde düzleştirilir ve önizlemede raporlanır.
pub fn parse_netscape_bookmarks_html(html_text: &str, default_ts: u64) -> NetscapeParseReport {
    let mut report = NetscapeParseReport::default();
    let bounded = if html_text.len() > MAX_BOOKMARK_IMPORT_BYTES {
        let mut end = MAX_BOOKMARK_IMPORT_BYTES;
        while !html_text.is_char_boundary(end) {
            end -= 1;
        }
        &html_text[..end]
    } else {
        html_text
    };

    let bytes = bounded.as_bytes();
    let mut pos = 0usize;
    let mut ignored_depth = 0usize;
    let mut dl_stack: Vec<Option<String>> = Vec::new();
    let mut pending_folder: Option<String> = None;
    let mut current_h3: Option<String> = None;
    let mut current_anchor: Option<PendingAnchor> = None;
    let mut skip_until_tag: Option<&'static str> = None;
    let mut seen_flattened: HashSet<(String, String)> = HashSet::new();

    while pos < bytes.len() {
        if let Some(tag) = skip_until_tag.take() {
            let close = format!("</{tag}");
            let Some(offset) = bytes[pos..].windows(close.len())
                .position(|w| w.eq_ignore_ascii_case(close.as_bytes())) else { break };
            pos += offset;
        }
        let Some(rel_lt) = bounded[pos..].find('<') else {
            let tail = decode_html_entities(&bounded[pos..]);
            if skip_until_tag.is_none() {
                if let Some(ref mut a) = current_anchor {
                    a.text.push_str(&tail);
                } else if let Some(ref mut h) = current_h3 {
                    h.push_str(&tail);
                }
            }
            break;
        };
        if rel_lt > 0 && skip_until_tag.is_none() {
            let text = decode_html_entities(&bounded[pos..pos + rel_lt]);
            if let Some(ref mut a) = current_anchor {
                a.text.push_str(&text);
            } else if let Some(ref mut h) = current_h3 {
                h.push_str(&text);
            }
        }
        let lt = pos + rel_lt;

        if bounded[lt..].starts_with("<!--") {
            pos = bounded[lt + 4..]
                .find("-->")
                .map(|off| lt + 4 + off + 3)
                .unwrap_or(bytes.len());
            continue;
        }
        if bounded[lt..].starts_with("<!") || bounded[lt..].starts_with("<?") {
            pos = bounded[lt..]
                .find('>')
                .map(|off| lt + off + 1)
                .unwrap_or(bytes.len());
            continue;
        }

        let Some(gt) = find_tag_end(bounded, lt + 1) else {
            break;
        };
        let raw_inner = bounded[lt + 1..gt].trim();
        pos = gt + 1;
        if raw_inner.is_empty() {
            continue;
        }

        let is_closing = raw_inner.starts_with('/');
        let after_slash = if is_closing {
            raw_inner[1..].trim_start()
        } else {
            raw_inner
        };
        let name_end = after_slash
            .find(|c: char| c.is_ascii_whitespace() || c == '/')
            .unwrap_or(after_slash.len());
        let tag_name = after_slash[..name_end].to_ascii_lowercase();

        if !is_closing && (tag_name == "script" || tag_name == "style") {
            if !after_slash.ends_with('/') {
                skip_until_tag = if tag_name == "script" {
                    Some("script")
                } else {
                    Some("style")
                };
            }
            continue;
        }

        match (is_closing, tag_name.as_str()) {
            (false, "h3") => {
                if let Some(anchor) = current_anchor.take() {
                    finalize_pending_anchor(
                        anchor,
                        &dl_stack,
                        default_ts,
                        &mut report,
                        &mut seen_flattened,
                    );
                }
                current_h3 = Some(String::new());
                pending_folder = None;
            }
            (true, "h3") => {
                if let Some(raw_folder) = current_h3.take() {
                    let norm = normalize_bookmark_folder(&raw_folder);
                    pending_folder = if norm.is_empty() { None } else { Some(norm) };
                }
            }
            (false, "dl") => {
                if let Some(anchor) = current_anchor.take() {
                    finalize_pending_anchor(
                        anchor,
                        &dl_stack,
                        default_ts,
                        &mut report,
                        &mut seen_flattened,
                    );
                }
                if let Some(raw_folder) = current_h3.take() {
                    let norm = normalize_bookmark_folder(&raw_folder);
                    if !norm.is_empty() {
                        pending_folder = Some(norm);
                    }
                }
                if dl_stack.len() < MAX_FOLDER_DEPTH {
                    dl_stack.push(pending_folder.take());
                } else {
                    ignored_depth += 1;
                    pending_folder = None;
                }
            }
            (true, "dl") => {
                if let Some(anchor) = current_anchor.take() {
                    finalize_pending_anchor(
                        anchor,
                        &dl_stack,
                        default_ts,
                        &mut report,
                        &mut seen_flattened,
                    );
                }
                current_h3 = None;
                pending_folder = None;
                if ignored_depth > 0 {
                    ignored_depth -= 1;
                } else {
                    dl_stack.pop();
                }
            }
            (false, "dt" | "dd" | "p") => {
                if let Some(anchor) = current_anchor.take() {
                    finalize_pending_anchor(
                        anchor,
                        &dl_stack,
                        default_ts,
                        &mut report,
                        &mut seen_flattened,
                    );
                }
                if let Some(raw_folder) = current_h3.take() {
                    let norm = normalize_bookmark_folder(&raw_folder);
                    if !norm.is_empty() {
                        pending_folder = Some(norm);
                    }
                }
            }
            (false, "a") => {
                pending_folder = None;
                current_h3 = None;
                if let Some(anchor) = current_anchor.take() {
                    finalize_pending_anchor(
                        anchor,
                        &dl_stack,
                        default_ts,
                        &mut report,
                        &mut seen_flattened,
                    );
                }
                let attrs_part = &after_slash[name_end..];
                let attrs = parse_tag_attrs(attrs_part);
                if let Some(href) = attrs.get("href") {
                    let add_date = attrs
                        .get("add_date")
                        .and_then(|s| s.trim().parse::<u64>().ok())
                        .unwrap_or(0);
                    current_anchor = Some(PendingAnchor {
                        href: href.clone(),
                        add_date,
                        text: String::new(),
                    });
                }
            }
            (true, "a") => {
                if let Some(anchor) = current_anchor.take() {
                    finalize_pending_anchor(
                        anchor,
                        &dl_stack,
                        default_ts,
                        &mut report,
                        &mut seen_flattened,
                    );
                }
            }
            _ => {}
        }
    }

    if let Some(anchor) = current_anchor.take() {
        finalize_pending_anchor(
            anchor,
            &dl_stack,
            default_ts,
            &mut report,
            &mut seen_flattened,
        );
    }

    report
}

/// Yer imlerini Netscape Bookmark HTML biçiminde dışa aktarır.
/// Yalnızca ayrıştırılmış güvenli HTTP(S) adresleri yazılır; atlanan kayıt sayısı döndürülür.
/// Tüm metin ve öznitelik değerleri HTML kaçışından geçirilir.
pub fn export_bookmarks_netscape_html(bookmarks: &[Bookmark]) -> (String, usize) {
    let mut skipped_non_http = 0usize;
    let mut root_items: Vec<&Bookmark> = Vec::new();
    let mut folder_order: Vec<String> = Vec::new();
    let mut folder_map: HashMap<String, Vec<&Bookmark>> = HashMap::new();

    for bm in bookmarks {
        let trimmed_url = bm.url.trim();
        if trimmed_url.len() > MAX_URL_CHARS || !is_safe_http_url(trimmed_url) {
            skipped_non_http += 1;
            continue;
        }
        let folder = normalize_bookmark_folder(&bm.folder);
        if folder.is_empty() {
            root_items.push(bm);
        } else {
            let entry = folder_map.entry(folder.clone()).or_insert_with(|| {
                folder_order.push(folder);
                Vec::new()
            });
            entry.push(bm);
        }
    }

    let mut out = String::from(
        "<!DOCTYPE NETSCAPE-Bookmark-file-1>\n\
         <!-- This is an automatically generated file. -->\n\
         <META HTTP-EQUIV=\"Content-Type\" CONTENT=\"text/html; charset=UTF-8\">\n\
         <TITLE>Bookmarks</TITLE>\n\
         <H1>Yer İmleri</H1>\n\
         <DL><p>\n",
    );

    for bm in root_items {
        let url = escape_html(bm.url.trim());
        let title = escape_html(&normalize_bookmark_title(&bm.title, bm.url.trim()));
        out.push_str(&format!(
            "    <DT><A HREF=\"{url}\" ADD_DATE=\"{}\">{title}</A>\n",
            bm.created_at
        ));
    }

    for folder_name in folder_order {
        let Some(items) = folder_map.get(&folder_name) else {
            continue;
        };
        let esc_folder = escape_html(&folder_name);
        out.push_str(&format!(
            "    <DT><H3 ADD_DATE=\"0\">{esc_folder}</H3>\n    <DL><p>\n"
        ));
        for bm in items {
            let url = escape_html(bm.url.trim());
            let title = escape_html(&normalize_bookmark_title(&bm.title, bm.url.trim()));
            out.push_str(&format!(
                "        <DT><A HREF=\"{url}\" ADD_DATE=\"{}\">{title}</A>\n",
                bm.created_at
            ));
        }
        out.push_str("    </DL><p>\n");
    }

    out.push_str("</DL><p>\n");
    (out, skipped_non_http)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_bm(id: u64, title: &str, url: &str, folder: &str, ts: u64) -> Bookmark {
        Bookmark {
            id,
            title: title.to_string(),
            url: url.to_string(),
            folder: folder.to_string(),
            created_at: ts,
        }
    }

    #[test]
    fn netscape_parser_reads_folders_and_flattens_nested_paths() {
        let html = r#"<!DOCTYPE NETSCAPE-Bookmark-file-1>
        <META HTTP-EQUIV="Content-Type" CONTENT="text/html; charset=UTF-8">
        <DL><p>
            <DT><A HREF="https://root.example/" ADD_DATE="10">Kök Site</A>
            <DT><H3 ADD_DATE="1">İş</H3>
            <DL><p>
                <DT><A HREF="https://work.example/" ADD_DATE="20">İş Paneli</A>
                <DT><H3 ADD_DATE="2">Rust &amp; Araçlar</H3>
                <DL><p>
                    <DT><A HREF="https://doc.rust-lang.org/" ADD_DATE="30">Rust Belgeler</A>
                </DL><p>
            </DL><p>
            <DT><A HREF="javascript:alert(1)">Kötü JS</A>
            <DT><A HREF="about:settings">İç Sayfa</A>
            <script><a href="https://evil.example/script">Sahte</a></script>
        </DL><p>"#;

        let report = parse_netscape_bookmarks_html(html, 999);
        assert_eq!(report.skipped_unsafe, 2);
        assert_eq!(report.items.len(), 3);
        assert_eq!(report.items[0].folder, "");
        assert_eq!(report.items[0].title, "Kök Site");
        assert_eq!(report.items[0].created_at, 10);
        assert_eq!(report.items[1].folder, "İş");
        assert_eq!(report.items[1].title, "İş Paneli");
        assert_eq!(report.items[2].folder, "İş / Rust & Araçlar");
        assert_eq!(report.items[2].original_folder_path, "İş > Rust & Araçlar");
        assert_eq!(report.items[2].url, "https://doc.rust-lang.org/");
        assert_eq!(
            report.flattened_folders,
            vec![("İş > Rust & Araçlar".to_string(), "İş / Rust & Araçlar".to_string())]
        );
    }

    #[test]
    fn netscape_html_roundtrip_preserves_unicode_titles_urls_and_folders_100_percent() {
        let original = vec![
            mk_bm(1, "Kök Türkçe ğüşıöçĞÜŞİÖÇ 🚀", "https://kok.example/a?x=1&y=2", "", 100),
            mk_bm(2, r#"<script>alert("xss")</script> & 'tek'"#, "https://xss.example/?q=1&b=2", "Güvenlik <Test> \"1\"", 200),
            mk_bm(3, "Σίσυφος Belge", "http://localhost:8080/docs", "Araştırma", 300),
            mk_bm(4, "İç Sayfa Atlanır", "about:settings", "", 400),
        ];

        let (exported, skipped) = export_bookmarks_netscape_html(&original);
        assert_eq!(skipped, 1);
        assert!(!exported.contains("<script>alert"));
        assert!(!exported.contains("about:settings"));

        let reimported = parse_netscape_bookmarks_html(&exported, 0);
        assert_eq!(reimported.skipped_unsafe, 0);
        assert!(reimported.flattened_folders.is_empty());
        assert_eq!(reimported.items.len(), 3);
        for (src, dst) in original.iter().take(3).zip(reimported.items.iter()) {
            assert_eq!(dst.title, src.title);
            assert_eq!(dst.url, src.url);
            assert_eq!(dst.folder, src.folder);
            assert_eq!(dst.created_at, src.created_at);
        }
    }

    #[test]
    fn ensure_bookmark_ids_assigns_unique_persistent_ids_and_handles_u64_max() {
        let mut list = vec![
            mk_bm(0, "Eski 1", "https://a.example/", "", 1),
            mk_bm(5, "Var Olan", "https://b.example/", "", 2),
            mk_bm(5, "Çakışan", "https://c.example/", "", 3),
            mk_bm(u64::MAX, "Max", "https://d.example/", "", 4),
        ];
        assert!(ensure_bookmark_ids(&mut list));
        assert_eq!(list[1].id, 5);
        assert_eq!(list[3].id, u64::MAX);
        let ids: HashSet<u64> = list.iter().map(|b| b.id).collect();
        assert_eq!(ids.len(), 4);
        assert!(ids.iter().all(|&id| id > 0));
        assert!(!ensure_bookmark_ids(&mut list));
    }

    #[test]
    fn import_ignores_script_text_and_balances_deep_folders() {
        let text = format!(r#"<script> if (a < b) x = "'"; </script>
            <h3>Kök</h3><dl>{}{}<a href="https://one.example/">Bir<dd>Açıklama
            <h3>Artık</h3><dt><a href="https://two.example/">İki</a>
            <dl><a href="https://three.example/">Üç</a></dl></dl>"#,
            "<dl>".repeat(75), "</dl>".repeat(75));
        let report = parse_netscape_bookmarks_html(&text, 10);
        assert_eq!(report.items.len(), 3);
        assert_eq!(report.items[0].title, "Bir");
        assert!(report.items.iter().all(|item| item.folder == "Kök"));
    }

    #[test]
    fn turkish_bookmark_filter_handles_case_diacritics_and_folders() {
        let list = vec![
            mk_bm(1, "İstanbul Rehberi", "https://rehber.example/", "Gezi", 1),
            mk_bm(2, "Şifre Kasası", "https://kasa.example/", "Güvenlik", 2),
            mk_bm(3, "Kök Not", "https://not.example/", "", 3),
        ];
        let idx = BookmarkFilterIndex::build(&list);
        assert_eq!(idx.filter("istanbul", None), vec![0]);
        assert_eq!(idx.filter("İSTANBUL", Some("Gezi")), vec![0]);
        assert_eq!(idx.filter("İSTANBUL", Some("")), Vec::<usize>::new());
        assert_eq!(idx.filter("güvenlik", None), vec![1]);
        assert_eq!(idx.filter("", Some("")), vec![2]);
        assert_eq!(filter_bookmarks(&list, "kasa", None), vec![1]);
    }
}
