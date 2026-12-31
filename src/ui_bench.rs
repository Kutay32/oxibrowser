use super::*;
use crate::browser::{ProfileStore, Tab};
use crate::favicon_cache::MAX_CACHED_FAVICONS;
use crate::tab_groups::{Sidebar, VERTICAL_TAB_HEIGHT};
use std::hint::black_box;
use std::time::{SystemTime, UNIX_EPOCH};

const WIDTH: f32 = 1_200.0;
const HEIGHT: f32 = 720.0;
const TOP: f32 = 86.0;
const SAMPLES: usize = 30;
const WARMUP: usize = 5;

struct FixtureDir(PathBuf);

impl Drop for FixtureDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture(n: usize, path: PathBuf) -> (Browser, FaviconCache) {
    let mut browser = Browser::with_profile(ProfileStore::load_from_path(path));
    let mut cache = FaviconCache::new();
    for i in 0..8 {
        let mut icon = Pixmap::new(16, 16).unwrap();
        icon.fill(tiny_skia::Color::from_rgba8(30 + i * 20, 100, 180, 255));
        cache.insert(&format!("site{i}.example"), Arc::new(icon));
    }
    let filler = cache.peek("site0.example").unwrap();
    for i in 8..MAX_CACHED_FAVICONS {
        cache.insert(&format!("site{i}.example"), Arc::clone(&filler));
    }
    assert_eq!(cache.len(), MAX_CACHED_FAVICONS);
    let mut group = 0;
    for i in 0..n {
        let id = i as u32 + 1;
        let group_id = if i >= 4 && i % 12 < 8 {
            if i == 4 || i % 12 == 0 {
                group = browser
                    .tab_groups
                    .create_group(&format!("Group {}", i / 12), TabGroupColor::Blue);
                if i / 12 % 2 == 1 {
                    browser.tab_groups.toggle_collapse(group);
                }
            }
            assert!(browser.tab_groups.assign_tab(id, group));
            Some(group)
        } else {
            None
        };
        browser.tabs.push(Tab {
            id,
            title: format!("Tab {i:04} — documentation and examples"),
            url: format!("https://site{}.example/page/{i}", i % 8),
            history: Vec::new(),
            history_pos: 0,
            zoom_percent: DEFAULT_ZOOM_PERCENT,
            loading: i % 19 == 0,
            incognito: i % 17 == 0,
            pinned: i < 4 || i == n / 2,
            group_id,
            audible: i % 13 == 0,
            muted: i % 11 == 0,
            favicon_url: None,
        });
    }
    browser.active_tab = n / 2;
    (browser, cache)
}

fn favicon_hits(
    cache: &FaviconCache,
    chrome: &ChromeSnapshot,
    layout: &tab_drag::TabStripLayout,
    sidebar: Option<&Sidebar>,
    sidebar_width: f32,
) -> Vec<Option<Arc<Pixmap>>> {
    let mut icons = vec![None; chrome.tabs.len()];
    populate_visible_tab_favicons(
        &mut icons,
        &chrome.tabs,
        chrome.vertical_tabs,
        layout,
        sidebar,
        true,
        sidebar_width,
        cache,
    );
    icons
}

fn sidebar_layout(
    groups: &TabGroupRegistry,
    ids: &[u32],
    active: Option<u32>,
    scroll: f32,
) -> Sidebar {
    groups.sidebar_with_options(
        ids,
        active,
        VERTICAL_SIDEBAR_WIDTH,
        TOP,
        HEIGHT,
        scroll,
        true,
    )
}

fn measure<T>(case: &str, n: usize, mut run: impl FnMut() -> T) {
    for i in 0..SAMPLES + WARMUP {
        let start = Instant::now();
        let result = black_box(run());
        let ns = start.elapsed().as_nanos();
        drop(result);
        if i >= WARMUP {
            println!("timing,{case},{n},{},{ns}", i - WARMUP);
        }
    }
}

fn pixel_checksum(pixmap: &Pixmap) -> u64 {
    assert!(pixmap.data().iter().any(|&channel| channel != 0));
    pixmap
        .data()
        .iter()
        .fold(0xcbf29ce484222325, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
        })
}

fn bench_size(n: usize, path: PathBuf) {
    let (mut browser, cache) = fixture(n, path);
    let palette = ThemePalette::light();
    let active_index = browser.active_tab;
    let active_id = browser.active_tab_id();
    let first = active_index - 4;
    let mut horizontal = Pixmap::new(WIDTH as u32, TAB_STRIP_HEIGHT as u32).unwrap();
    let mut horizontal_frame = || {
        let layout = horizontal_tab_layout(n, active_index, WIDTH, first, false);
        let chrome = ChromeSnapshot::from_browser_visible(&browser, &layout, None, true, 0.0);
        let icons = favicon_hits(&cache, &chrome, &layout, None, 0.0);
        draw_tab_strip(
            &mut horizontal,
            WIDTH,
            &chrome,
            &layout,
            &icons,
            &browser.tab_groups,
            Some(active_index),
            None,
            false,
            None,
            None,
            0.0,
            0.0,
            1.0,
            WIDTH,
            &palette,
        );
        layout
    };
    measure("horizontal_frame", n, &mut horizontal_frame);
    let layout = horizontal_frame();
    let visible_ids: Vec<_> = layout
        .slots
        .iter()
        .map(|slot| browser.tabs[slot.index].id)
        .collect();
    assert_eq!(visible_ids.len(), layout.visible_count);
    assert!(layout.overflow && visible_ids.contains(&active_id.unwrap()));
    let chrome = ChromeSnapshot::from_browser_visible(&browser, &layout, None, true, 0.0);
    let hit_icons = || favicon_hits(&cache, &chrome, &layout, None, 0.0);
    measure("horizontal_favicon_hits", n, hit_icons);
    let hit_ids: Vec<_> = hit_icons()
        .iter()
        .zip(&chrome.tabs)
        .filter_map(|(icon, tab)| icon.as_ref().map(|_| tab.id))
        .collect();
    assert!(!hit_ids.is_empty());
    println!(
        "result,horizontal,{n},{:016x},{visible_ids:?},{hit_ids:?}",
        pixel_checksum(&horizontal)
    );

    browser.profile.data.settings.vertical_tabs = true;
    let ids: Vec<_> = browser.tabs.iter().map(|t| t.id).collect();
    let groups = &browser.tab_groups;
    let scroll = groups.sidebar_entries(&ids, active_id).len() as f32 * VERTICAL_TAB_HEIGHT * 0.5;
    measure("sidebar_layout", n, || {
        sidebar_layout(groups, &ids, active_id, scroll)
    });
    let mut vertical = Pixmap::new(VERTICAL_SIDEBAR_WIDTH as u32, HEIGHT as u32).unwrap();
    let mut vertical_frame = || {
        let ids: Vec<_> = browser.tabs.iter().map(|tab| tab.id).collect();
        let list = sidebar_layout(groups, &ids, active_id, scroll);
        let chrome = ChromeSnapshot::from_browser_visible(
            &browser,
            &layout,
            Some(&list),
            true,
            VERTICAL_SIDEBAR_WIDTH,
        );
        let icons = favicon_hits(
            &cache,
            &chrome,
            &layout,
            Some(&list),
            VERTICAL_SIDEBAR_WIDTH,
        );
        draw_vertical_sidebar(
            &mut vertical,
            &chrome,
            &icons,
            groups,
            &list,
            VERTICAL_SIDEBAR_WIDTH,
            TOP,
            HEIGHT,
            Some(active_index),
            None,
            None,
            1.0,
            &palette,
        );
        list
    };
    measure("vertical_frame", n, &mut vertical_frame);
    let list = vertical_frame();
    let rows: Vec<_> = list
        .rows
        .iter()
        .map(|row| (row.tab_id, row.header, row.slot.y.to_bits()))
        .collect();
    assert!(rows.iter().any(|row| row.0 == active_id));
    assert!(rows.iter().any(|row| row.1.is_some()));
    assert!(!rows.is_empty() && rows.len() < n);
    println!(
        "result,vertical,{n},{:016x},{},{rows:?}",
        pixel_checksum(&vertical),
        list.scroll.to_bits()
    );
}

#[test]
#[ignore = "local tab strip and grouped sidebar timing"]
fn benchmark_tab_ui() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        FixtureDir(std::env::temp_dir().join(format!("oxi-tab-ui-{}-{nonce}", std::process::id())));
    std::fs::create_dir(&dir.0).unwrap();
    for n in [50, 100, 1_000] {
        bench_size(n, dir.0.join(n.to_string()).join("profile.json"));
    }
    let (_, mut cache) = fixture(50, dir.0.join("lru").join("profile.json"));
    let hot: Vec<_> = (0..8).map(|i| format!("site{i}.example")).collect();
    measure("favicon_get_batch", MAX_CACHED_FAVICONS, || {
        hot.iter()
            .cycle()
            .take(128)
            .filter(|host| cache.get(host).is_some())
            .count()
    });
    assert_eq!(cache.len(), MAX_CACHED_FAVICONS);
    let hits = hot.iter().filter(|host| cache.peek(host).is_some()).count();
    assert_eq!(hits, hot.len());
    println!("result,favicon_get_batch,{},128,{hits}", cache.len());
}

#[test]
#[ignore = "local toolbar timings and optional PNG captures"]
fn benchmark_navbar() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = FixtureDir(
        std::env::temp_dir().join(format!("oxi-toolbar-{}-{nonce}", std::process::id())),
    );
    std::fs::create_dir(&dir.0).unwrap();
    let browser = Browser::with_profile(ProfileStore::load_from_path(dir.0.join("profile.json")));
    let output = std::env::var_os("OXI_NAVBAR_CAPTURE_DIR").map(PathBuf::from);
    for (w, percent, count, dark) in [
        (800, 100, 8, false),
        (1024, 125, 8, true),
        (1366, 150, 0, false),
        (1200, 100, 0, true),
    ] {
        let scale = percent as f32 / 100.0;
        let logical = w as f32;
        let width = logical * scale;
        let palette = if dark {
            ThemePalette::dark()
        } else {
            ThemePalette::light()
        };
        let layout =
            horizontal_tab_layout(browser.tabs.len(), browser.active_tab, logical, 0, false);
        let mut chrome = ChromeSnapshot::from_browser_visible(&browser, &layout, None, true, 0.0);
        chrome.url = "https://example.org/".into();
        chrome.url_bar_text = chrome.url.clone();
        chrome.url_bar_focused = false;
        chrome.active_download_count = 3;
        chrome.can_back = true;
        chrome.can_forward = false;
        chrome.toolbar_extensions = (0..count)
            .map(|i| ToolbarExtensionInfo {
                name: format!("{} tools", (b'A' + i) as char),
                path: dir.0.join(i.to_string()),
            })
            .collect();
        let mut frame = Pixmap::new(width as u32, (CHROME_HEIGHT * scale).ceil() as u32).unwrap();
        measure("navbar", w, || {
            draw_toolbar(
                &mut frame,
                width,
                &chrome,
                &[],
                Some(ChromeHit::Back),
                scale,
                logical,
                &palette,
            );
        });
        assert_ne!(pixel_checksum(&frame), 0);
        if let Some(root) = &output {
            let rect = tiny_skia::IntRect::from_xywh(
                0,
                (TAB_STRIP_HEIGHT * scale) as i32,
                width as u32,
                (TOOLBAR_HEIGHT * scale).ceil() as u32,
            )
            .unwrap();
            frame
                .clone_rect(rect)
                .unwrap()
                .save_png(root.join(format!("navbar-{w}.png")))
                .unwrap();
        }
    }
}

#[test]
#[ignore = "local quick panel timings and optional PNG captures"]
fn benchmark_quick_panels() {
    use crate::browser::{DownloadItem, DownloadState};
    use crate::quick_panels::*;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir =
        FixtureDir(std::env::temp_dir().join(format!("oxi-panels-{}-{nonce}", std::process::id())));
    std::fs::create_dir(&dir.0).unwrap();
    let mut browser =
        Browser::with_profile(ProfileStore::load_from_path(dir.0.join("profile.json")));
    browser.new_tab("about:welcome");
    let output = std::env::var_os("OXI_PANEL_CAPTURE_DIR").map(PathBuf::from);
    for n in [0, 200, 10_000] {
        browser.profile.data.downloads = (0..n)
            .map(|i| {
                let state = match n - i {
                    1 => DownloadState::InProgress,
                    3 => DownloadState::Failed,
                    _ => DownloadState::Completed,
                };
                let name = [
                    "Rapor.pdf",
                    "Tasarım.png",
                    "Belgeler.zip",
                    "Sunum.pdf",
                    "Notlar.txt",
                    "Fotoğraf.jpg",
                ][i % 6];
                DownloadItem {
                    url: format!("https://example.org/{i}/{name}"),
                    path: Some(PathBuf::from("Downloads").join(name)),
                    started_at: i as u64,
                    finished_at: (state != DownloadState::InProgress).then_some(i as u64 + 1),
                    state,
                }
            })
            .collect();
        let items = &browser.profile.data.downloads;
        let snapshot = || build_quick_downloads_snapshot(items, false, None, |_| true);
        measure("downloads_snapshot", n, snapshot);
        let downloads = snapshot();
        let layout = downloads_layout(&downloads, 0.0);
        let mut frame =
            Pixmap::new(layout.width.ceil() as u32, layout.height.ceil() as u32).unwrap();
        let palette = ThemePalette::dark();
        let mut cache = None;
        measure("downloads_draw", n, || {
            draw_downloads_panel(&mut frame, &downloads, 0.0, None, None, 1.0, &palette, &mut cache);
        });
        assert_ne!(pixel_checksum(&frame), 0);
        if let Some(root) = &output {
            frame
                .save_png(root.join(format!("downloads-{n}.png")))
                .unwrap();
        }
    }
    let folder = std::path::Path::new("D:/İndirmeler");
    let settings = build_quick_settings_snapshot(
        crate::theme::ThemeMode::Dark,
        true,
        Some(folder),
        folder,
        None,
    );
    let layout = settings_layout(&settings);
    let mut frame = Pixmap::new(layout.width.ceil() as u32, layout.height.ceil() as u32).unwrap();
    let palette = ThemePalette::dark();
    measure("settings_draw", 1, || {
        draw_settings_panel(&mut frame, &settings, None, None, 1.0, &palette);
    });
    assert_ne!(pixel_checksum(&frame), 0);
    if let Some(root) = &output {
        frame.save_png(root.join("settings.png")).unwrap();
    }
}

fn summarize_ns(case: &str, n: usize, mut samples: Vec<u128>) {
    samples.sort_unstable();
    let p50 = samples[samples.len() / 2];
    let p95_idx = ((samples.len() * 95).div_ceil(100))
        .saturating_sub(1)
        .min(samples.len() - 1);
    let p95 = samples[p95_idx];
    let max = *samples.last().unwrap();
    println!(
        "summary,{case},{n},p50_ms={:.3},p95_ms={:.3},max_ms={:.3}",
        p50 as f64 / 1_000_000.0,
        p95 as f64 / 1_000_000.0,
        max as f64 / 1_000_000.0
    );
}

#[test]
#[ignore = "local tab search and switch timing (50/100 tabs)"]
fn benchmark_tab_search_and_switch() {
    use crate::command_palette::{CommandAction, PaletteCache, MAX_TAB_SEARCH_ITEMS};
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = FixtureDir(
        std::env::temp_dir().join(format!("oxi-p47-bench-{}-{nonce}", std::process::id())),
    );
    std::fs::create_dir(&dir.0).unwrap();
    let palette = ThemePalette::light();

    for n in [50usize, 100] {
        let (mut browser, cache) = fixture(n, dir.0.join(n.to_string()).join("profile.json"));
        let owner_id = browser.window_owner_id();
        let mut pal = PaletteCache::new();
        let target_idx = n * 3 / 4;
        let target_id = browser.tabs[target_idx].id;
        browser.tabs[target_idx].title = "İstanbul Mimari Örneği".to_string();
        browser.tabs[target_idx].url = "https://mimari.example.org/rehber".to_string();
        let sleeping: HashSet<u32> = browser
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(i, t)| (i % 4 == 0).then_some(t.id))
            .collect();

        // Warmup + measure searches (title, domain, group, empty @sekme MRU).
        for (label, query) in [
            ("tab_search_mru", "@sekme "),
            ("tab_search_title", "@sekme istanbul"),
            ("tab_search_domain", "@sekme mimari.example.org"),
            ("tab_search_group", "@sekme group 1"),
        ] {
            for _ in 0..WARMUP {
                black_box(pal.filter_for_browser_tabs_rich(
                    query,
                    &browser,
                    Some(&sleeping),
                    MAX_TAB_SEARCH_ITEMS,
                ));
            }
            let mut times = Vec::with_capacity(SAMPLES);
            for i in 0..SAMPLES {
                let start = Instant::now();
                let res = black_box(pal.filter_for_browser_tabs_rich(
                    query,
                    &browser,
                    Some(&sleeping),
                    MAX_TAB_SEARCH_ITEMS,
                ));
                let ns = start.elapsed().as_nanos();
                times.push(ns);
                println!("timing,{label},{n},{i},{ns}");
                if label == "tab_search_title" || label == "tab_search_domain" {
                    assert_eq!(res[0].action, CommandAction::SwitchTab(target_id));
                } else {
                    assert!(!res.is_empty());
                }
            }
            summarize_ns(label, n, times);
        }

        // 100 rapid ready-tab switches (horizontal + vertical chrome frame render, NO WebView wake/load).
        let ids: Vec<u32> = browser.tabs.iter().map(|t| t.id).collect();
        let mut h_frame = Pixmap::new(WIDTH as u32, TAB_STRIP_HEIGHT as u32).unwrap();
        let mut v_frame = Pixmap::new(VERTICAL_SIDEBAR_WIDTH as u32, HEIGHT as u32).unwrap();
        let mut switch_times = Vec::with_capacity(100);
        let mut first = 0usize;
        let mut v_scroll = 0.0f32;
        for step in 0..100usize {
            let next_id = ids[(step * 7 + 3) % n];
            let start = Instant::now();
            let res = browser.switch_to_tab_id_for_window(owner_id, next_id);
            assert!(res.found);
            let active_idx = browser.active_tab;
            let active_id = browser.active_tab_id();
            let layout = horizontal_tab_layout(n, active_idx, WIDTH, first, true);
            first = layout.first_index;
            let chrome = ChromeSnapshot::from_browser_visible(&browser, &layout, None, true, 0.0);
            let icons = favicon_hits(&cache, &chrome, &layout, None, 0.0);
            draw_tab_strip(
                &mut h_frame,
                WIDTH,
                &chrome,
                &layout,
                &icons,
                &browser.tab_groups,
                Some(active_idx),
                None,
                false,
                None,
                None,
                0.0,
                0.0,
                1.0,
                WIDTH,
                &palette,
            );
            let list = sidebar_layout(&browser.tab_groups, &ids, active_id, v_scroll);
            v_scroll = list.scroll;
            let v_chrome = ChromeSnapshot::from_browser_visible(
                &browser,
                &layout,
                Some(&list),
                true,
                VERTICAL_SIDEBAR_WIDTH,
            );
            let v_icons = favicon_hits(
                &cache,
                &v_chrome,
                &layout,
                Some(&list),
                VERTICAL_SIDEBAR_WIDTH,
            );
            draw_vertical_sidebar(
                &mut v_frame,
                &v_chrome,
                &v_icons,
                &browser.tab_groups,
                &list,
                VERTICAL_SIDEBAR_WIDTH,
                TOP,
                HEIGHT,
                Some(active_idx),
                None,
                None,
                1.0,
                &palette,
            );
            let ns = start.elapsed().as_nanos();
            switch_times.push(ns);
            println!("timing,ready_tab_switch_frame,{n},{step},{ns}");
            assert_eq!(browser.active_tab_id(), Some(next_id));
            assert_eq!(browser.url_bar_text, browser.current_url);
            assert_eq!(browser.page_title, browser.tabs[active_idx].title);
            if let Some(gid) = browser.tabs[active_idx].group_id {
                assert!(!browser.tab_groups.group(gid).unwrap().collapsed);
            }
            assert!(layout.slots.iter().any(|s| s.index == active_idx));
            assert!(list.rows.iter().any(|r| r.tab_id == Some(next_id)));
        }
        assert_ne!(pixel_checksum(&h_frame), 0);
        assert_ne!(pixel_checksum(&v_frame), 0);
        summarize_ns("ready_tab_switch_frame", n, switch_times);

        // Separately report sleeping-tab state transition (WebView wake / page load excluded).
        let sleep_id = *sleeping.iter().next().unwrap();
        let mut wake_meta_times = Vec::with_capacity(SAMPLES);
        for i in 0..SAMPLES {
            let start = Instant::now();
            let res = browser.switch_to_tab_id_for_window(owner_id, sleep_id);
            let ns = start.elapsed().as_nanos();
            assert!(res.found);
            wake_meta_times.push(ns);
            println!("timing,sleeping_tab_state_only,{n},{i},{ns}");
            let _ = browser.switch_to_previous_active_tab();
        }
        summarize_ns("sleeping_tab_state_only", n, wake_meta_times);
        println!(
            "note,tab_switch_scope,{n},ready_tab_switch_frame measures CPU chrome frame render only; WebView wake and page load require live Windows WebView2"
        );
    }
}
