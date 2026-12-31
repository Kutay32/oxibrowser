use crate::browser::{Bookmark, Browser, HistoryEntry, ProfileStore};
use crate::command_palette::{PaletteCache, PALETTE_MAX_ITEMS};
use crate::omnibox::{OmniboxCache, OMNIBOX_MAX_ITEMS};
use serde_json::json;
use std::path::PathBuf;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

const QUERIES: [&str; 6] = [
    "portal",
    "portal 0978",
    "İSTANBUL",
    "Σίσυφος",
    "tab 009",
    "qq-no-match",
];
const HISTORY_COUNT: usize = 10_000;
const EXISTING_BOOKMARKS: usize = 5_000;
const IMPORT_START: usize = 2_500;
const IMPORT_END: usize = 7_400;

struct FixtureDir(PathBuf);

impl FixtureDir {
    fn new() -> Self {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path =
            std::env::temp_dir().join(format!("oxi-search-bench-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn browser(&self, file: &str) -> Browser {
        Browser::with_profile(ProfileStore::load_from_path(self.0.join(file)))
    }
}

impl Drop for FixtureDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn search_sample(
    phase: &str,
    sample: usize,
    browser: &Browser,
    omni: &mut OmniboxCache,
    palette: &mut PaletteCache,
) {
    let query = QUERIES[sample % QUERIES.len()];
    let start = Instant::now();
    let suggestions = omni.suggest_for_browser(query, browser, OMNIBOX_MAX_ITEMS);
    let omni_ns = start.elapsed().as_nanos();
    let start = Instant::now();
    let commands = palette.filter_for_browser(query, browser, PALETTE_MAX_ITEMS);
    let palette_ns = start.elapsed().as_nanos();
    println!("timing,{phase},{sample},omnibox,{omni_ns}");
    println!("timing,{phase},{sample},palette,{palette_ns}");
    println!("result,{phase},{sample},{query:?},{suggestions:?},{commands:?}");
}

fn search_samples(dir: &FixtureDir) {
    let mut browser = dir.browser("search.json");
    browser.enable_ui_managed_fast_persist();
    let tab_urls = [
        "https://portal-tab.example/alpha",
        "https://portal-tab.example/beta",
    ];
    let mut mutation_tabs = Vec::new();
    for i in 0..100 {
        let url = tab_urls.get(i).map_or_else(
            || format!("https://tabs.example/{i:03}"),
            |url| (*url).to_owned(),
        );
        let id = browser.new_tab(&url);
        browser.tab_mut(id).unwrap().title = format!("Portal Tab {i:03}");
        if i < tab_urls.len() {
            mutation_tabs.push(id);
        }
    }
    browser.profile.data.history = (0..HISTORY_COUNT)
        .map(|i| HistoryEntry {
            title: format!(
                "{} {i:04}",
                ["Portal", "İstanbul", "Σίσυφος", "Reference"][i % 4]
            ),
            url: format!("https://history.example/{i:04}"),
            visited_at: 1_700_000_000 + i as u64,
        })
        .collect();
    browser.profile.data.bookmarks = (0..2_000)
        .map(|i| Bookmark {
            id: (i as u64) + 1,
            title: format!(
                "{} {i:04}",
                ["Portal", "İstanbul", "Σίσυφος", "Reference"][i % 4]
            ),
            url: format!("https://bookmarks.example/{i:04}"),
            folder: String::new(),
            created_at: 1_700_000_000 + i as u64,
        })
        .collect();
    browser.profile.flush().unwrap();
    assert_eq!(browser.tabs.len(), 100);

    for sample in 0..24 {
        search_sample(
            "cold",
            sample,
            &browser,
            &mut OmniboxCache::new(),
            &mut PaletteCache::new(),
        );
    }
    let mut omni = OmniboxCache::new();
    let mut palette = PaletteCache::new();
    for query in QUERIES {
        let _ = omni.suggest_for_browser(query, &browser, OMNIBOX_MAX_ITEMS);
        let _ = palette.filter_for_browser(query, &browser, PALETTE_MAX_ITEMS);
    }
    for sample in 0..60 {
        search_sample("warm", sample, &browser, &mut omni, &mut palette);
    }
    for sample in 0..24 {
        let revision = browser.history_revision();
        let i = sample % tab_urls.len();
        // Reload a tab's existing URL to add a single visit without changing the tab corpus.
        browser.finish_tab_load(mutation_tabs[i], tab_urls[i]);
        browser.profile.flush().unwrap();
        assert_eq!(browser.history_revision(), revision + 1);
        assert_eq!(browser.profile.data.history.len(), HISTORY_COUNT);
        assert_eq!(
            browser.profile.data.history.last().unwrap().url,
            tab_urls[i]
        );
        search_sample("history_change", sample, &browser, &mut omni, &mut palette);
    }
}

fn import_samples(dir: &FixtureDir) {
    let url = |i| format!("https://import.example/{i:04}");
    let mut children = Vec::new();
    for i in IMPORT_START..IMPORT_END {
        children.push(json!({"type": "url", "name": format!("Incoming {i}"), "url": url(i)}));
        if (i - IMPORT_START) % 49 == 0 {
            children.push(json!({"type": "url", "name": "Later duplicate", "url": url(i)}));
        }
    }
    assert_eq!(children.len(), 5_000);
    let input =
        json!({"roots": {"bookmark_bar": {"type": "folder", "children": children}}}).to_string();
    let existing: Vec<_> = (0..EXISTING_BOOKMARKS)
        .map(|i| Bookmark {
            id: (i as u64) + 1,
            title: format!("Existing {i}"),
            url: url(i),
            folder: String::new(),
            created_at: 123,
        })
        .collect();
    let added = IMPORT_END - EXISTING_BOOKMARKS;
    let expected: Vec<_> = (0..IMPORT_END)
        .map(|i| {
            let title = if i < EXISTING_BOOKMARKS {
                format!("Existing {i}")
            } else {
                format!("Incoming {i}")
            };
            (title, url(i))
        })
        .collect();

    for sample in 0..12 {
        let mut browser = dir.browser(&format!("import-{sample}.json"));
        browser.profile.data.bookmarks = existing.clone();
        browser.profile.save().unwrap();
        let start = Instant::now();
        let counts = browser
            .import_bookmarks_from_chrome_json_with_stats(&input)
            .unwrap();
        let elapsed_ns = start.elapsed().as_nanos();
        assert_eq!(counts, (added, 5_000 - added));
        assert_eq!(browser.profile.data.bookmarks.len(), expected.len());
        assert!(browser
            .profile
            .data
            .bookmarks
            .iter()
            .zip(&expected)
            .all(|(actual, (title, url))| { &actual.title == title && &actual.url == url }));
        assert_eq!(
            std::fs::read(&browser.profile.path).unwrap(),
            serde_json::to_vec_pretty(&browser.profile.data).unwrap()
        );
        println!("timing,import,{sample},chrome_json,{elapsed_ns}");
        if sample == 0 {
            // The complete ordered contents were checked above. Wall-clock creation times vary.
            println!("result,import,{counts:?},{expected:?}");
        }
    }
}

#[test]
#[ignore = "local search and Chrome JSON import timing"]
fn benchmark_search_and_import() {
    let dir = FixtureDir::new();
    search_samples(&dir);
    import_samples(&dir);
}

/// Force a second full session to arrive during serialization. Distinct store
/// IDs keep the two-write path as an interleaved control on the same volume.
#[test]
#[ignore = "local overlapping profile write timing"]
fn benchmark_overlapping_profile_writes() {
    overlapping_writes(false);
}

/// Compare the previously untagged full save with the same verified save
/// carrying its store ID. Both arrive while a session is being serialized.
#[test]
#[ignore = "local verified save timing"]
fn benchmark_verified_profile_writes() {
    overlapping_writes(true);
}

fn overlapping_writes(verified: bool) {
    use crate::flush_bench::{attach, Sample};
    use crate::hw_accel::AsyncProfileWriter;
    use std::sync::{mpsc, Arc, Mutex};

    let dir = FixtureDir::new();
    let path = dir.0.join("overlap.json");
    let probe = Arc::new(Mutex::new(Sample::default()));
    attach(Some(probe.clone()));
    let writer = AsyncProfileWriter::new(path.clone());
    attach(None);
    let payload = "x".repeat(918_240);
    for i in 0..1208 {
        let coalesce = matches!(i % 4, 1 | 2);
        let first = json!({"revision": 2 * i, "data": payload});
        let latest = json!({"revision": 2 * i + 1, "data": payload});
        let expected = serde_json::to_vec(&latest).unwrap();
        let (started, ready) = mpsc::channel();
        let (resume, queued) = mpsc::channel();
        *probe.lock().unwrap() = Sample::default();
        let start = Instant::now();
        writer
            .enqueue_snapshot(1, move || {
                started.send(()).unwrap();
                let bytes = serde_json::to_vec(&first).unwrap();
                queued.recv().unwrap();
                Ok(bytes)
            })
            .unwrap();
        ready.recv().unwrap();
        let serialize = move || Ok(serde_json::to_vec(&latest).unwrap());
        if !verified {
            writer.enqueue_snapshot(if coalesce { 1 } else { 2 }, serialize)
        } else if coalesce {
            writer.enqueue_verified(1, serialize)
        } else {
            writer.enqueue_serialize(serialize)
        }
        .unwrap();
        resume.send(()).unwrap();
        writer.flush().unwrap();
        let total = start.elapsed();
        let sample = probe.lock().unwrap();
        assert_eq!(sample.writes, if coalesce { 1 } else { 2 });
        assert!(std::fs::read(&path).unwrap() == expected);
        if i >= 8 {
            println!(
                "overlap,{},{coalesce},{},{},{}",
                i - 8,
                sample.writes,
                sample.sync.as_nanos(),
                total.as_nanos(),
            );
        }
    }
}

/// At capacity, time the UI call separately from the writer and flush verification.
/// Keep this fixture compatible with the pre-optimization Vec implementation.
#[test]
#[ignore = "local history rollover timing"]
fn benchmark_history_rollover() {
    history_rollover(false);
}

/// Interleave the control on the same disk and writer to sample storage stalls
/// in both arms. Each four visits use the order uncached, cached, cached, uncached.
#[test]
#[ignore = "local paired profile timings"]
fn benchmark_paired_history_saves() {
    history_rollover(true);
}

fn history_rollover(paired: bool) {
    use crate::flush_bench::{attach, Sample};
    use std::sync::{Arc, Mutex};

    let probe = Arc::new(Mutex::new(Sample::default()));
    attach(Some(probe.clone()));
    let dir = FixtureDir::new();
    let mut b = dir.browser("rollover.json");
    b.enable_ui_managed_fast_persist();
    for i in 0..100 {
        b.new_tab(&format!("https://tab-{i}.example/"));
    }
    let tab = b.active_tab_id().unwrap();
    b.profile.data.history = (0..HISTORY_COUNT)
        .map(|i| HistoryEntry {
            title: format!("Prior visit {i}"),
            url: format!("https://history.example/{i}"),
            visited_at: 1_700_000_000 + i as u64,
        })
        .collect();
    b.persist_session_ui();
    b.profile.flush().unwrap();
    println!(
        "profile_bytes,{}",
        std::fs::metadata(&b.profile.path).unwrap().len()
    );
    let samples = if paired { 1200 } else { 600 };
    for i in 0..samples + 10 {
        let url = format!("https://visit.example/{i}");
        let uncached_history = paired && i >= 10 && matches!((i - 10) % 4, 0 | 3);
        *probe.lock().unwrap() = Sample {
            uncached_history,
            ..Sample::default()
        };
        let start = Instant::now();
        b.finish_tab_load(tab, &url);
        let foreground = start.elapsed();
        b.profile.flush().unwrap();
        let total = start.elapsed();
        let s = std::mem::take(&mut *probe.lock().unwrap());
        assert_eq!(s.writes, 1);
        let history = &b.profile.data.history;
        assert_eq!(history.len(), HISTORY_COUNT);
        assert_eq!(history[0].url, format!("https://history.example/{}", i + 1));
        assert_eq!(history.last().unwrap().url, url);
        assert!(
            std::fs::read(&b.profile.path).unwrap()
                == serde_json::to_vec(&b.profile.data).unwrap()
        );
        if i >= 10 {
            if paired {
                println!("control,{},{}", i - 10, s.uncached_history);
            }
            println!(
                "rollover,{},{},{}",
                i - 10,
                foreground.as_nanos(),
                total.as_nanos()
            );
            // The writer runs concurrently with comparison. Barrier includes
            // any remaining worker time, so these columns are not additive.
            println!(
                "stages,{},{},{},{},{},{},{},{}",
                i - 10,
                s.compare.as_nanos(),
                s.barrier.as_nanos(),
                s.serialize.as_nanos(),
                s.write.as_nanos(),
                s.sync.as_nanos(),
                s.rename.as_nanos(),
                s.writes
            );
        }
    }
    attach(None);
}

/// Faz 50: 2.000 yer imi filtreleme süresini sekme aramasından ayrı ölçer.
#[test]
#[ignore = "local phase 50 bookmark manager filter timing (separate from tab search)"]
fn benchmark_bookmark_filter_2000() {
    use crate::bookmarks_html::BookmarkFilterIndex;

    let bookmarks: Vec<Bookmark> = (0..2_000)
        .map(|i| Bookmark {
            id: (i as u64) + 1,
            title: format!(
                "{} {i:04}",
                ["Portal", "İstanbul", "Şifre Kasa", "Σίσυφος", "Reference"][i % 5]
            ),
            url: format!("https://bookmarks.example/{i:04}"),
            folder: ["", "İş", "Gezi", "Güvenlik", "Araştırma"][i % 5].to_string(),
            created_at: 1_700_000_000 + i as u64,
        })
        .collect();

    let build_start = Instant::now();
    let index = BookmarkFilterIndex::build(&bookmarks);
    let build_us = build_start.elapsed().as_micros();

    let bm_queries: [(&str, Option<&str>); 6] = [
        ("portal", None),
        ("istanbul", Some("Gezi")),
        ("şifre", Some("Güvenlik")),
        ("Σίσυφος", None),
        ("099", None),
        ("qq-no-match", None),
    ];

    let mut samples_ns = Vec::with_capacity(120);
    for sample in 0..120 {
        let (query, folder) = bm_queries[sample % bm_queries.len()];
        let start = Instant::now();
        let hits = index.filter(query, folder);
        let elapsed_ns = start.elapsed().as_nanos();
        if query == "qq-no-match" {
            assert!(hits.is_empty());
        } else {
            assert!(!hits.is_empty());
        }
        samples_ns.push(elapsed_ns);
    }
    samples_ns.sort_unstable();
    let p95_ns = samples_ns[(samples_ns.len() * 95) / 100];
    println!("bookmark_filter_2000,build_us={build_us},p95_ns={p95_ns}");
    assert!(
        p95_ns <= 5_000_000,
        "2.000 yer imi filtre p95 5 ms hedefini aştı: {p95_ns} ns"
    );
}
