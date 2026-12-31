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

fn emit_breakdown(case: &str, n: usize, samples: &[crate::render::DrawTextProfile]) {
    let mut buf = Vec::with_capacity(samples.len());
    let mut shape = Vec::with_capacity(samples.len());
    let mut raster = Vec::with_capacity(samples.len());
    let mut total = Vec::with_capacity(samples.len());
    let mut hits = 0_usize;
    for s in samples {
        buf.push(s.buffer_new_ns);
        shape.push(s.shape_ns);
        raster.push(s.raster_blit_ns);
        total.push(s.total_ns);
        if s.cache_hit {
            hits += 1;
        }
    }
    let stats = |mut v: Vec<u128>| {
        v.sort_unstable();
        let p50 = v[v.len() / 2] as f64 / 1_000_000.0;
        let p95_idx = ((v.len() * 95).div_ceil(100))
            .saturating_sub(1)
            .min(v.len() - 1);
        let p95 = v[p95_idx] as f64 / 1_000_000.0;
        let max = *v.last().unwrap() as f64 / 1_000_000.0;
        (p50, p95, max)
    };
    let (bp50, bp95, _) = stats(buf);
    let (sp50, sp95, _) = stats(shape);
    let (rp50, rp95, _) = stats(raster);
    let (tp50, tp95, tmax) = stats(total);
    println!(
        "phase,{case},{n},buf_p50_ms={bp50:.4},buf_p95_ms={bp95:.4},shape_p50_ms={sp50:.4},shape_p95_ms={sp95:.4},raster_p50_ms={rp50:.4},raster_p95_ms={rp95:.4},total_p50_ms={tp50:.4},total_p95_ms={tp95:.4},total_max_ms={tmax:.4},hits={hits}/{}",
        samples.len()
    );
}

#[test]
#[ignore = "cold font init, shaping/raster breakdown, and cache on/off A/B comparison"]
fn benchmark_text_pipeline_cold_and_warm() {
    use crate::browser::{DownloadItem, DownloadState};
    use crate::quick_panels::*;
    use crate::render::{
        clear_static_label_cache, draw_ui_text_profiled, reset_static_label_cache_stats,
        set_static_label_cache_enabled, static_label_cache_stats, text_engine_init_ns,
    };

    // 1. Cold font initialization in a fresh process: MUST run before any other render call.
    let mut cold_pm = Pixmap::new(320, 48).unwrap();
    let light_palette = ThemePalette::light();
    let dark_palette = ThemePalette::dark();
    let cold = draw_ui_text_profiled(
        &mut cold_pm,
        "İndirilenler",
        8.0,
        8.0,
        240.0,
        13.5,
        1.0,
        dark_palette.text_primary,
        TextAlign::Left,
    );
    let init_ns = text_engine_init_ns();
    assert!(init_ns > 0, "expected fresh process to measure cold FontSystem init");
    println!(
        "cold,first_draw,1,engine_init_ms={:.3},buf_ms={:.4},shape_ms={:.4},raster_ms={:.4},total_ms={:.3},glyphs={}",
        init_ns as f64 / 1_000_000.0,
        cold.buffer_new_ns as f64 / 1_000_000.0,
        cold.shape_ns as f64 / 1_000_000.0,
        cold.raster_blit_ns as f64 / 1_000_000.0,
        cold.total_ns as f64 / 1_000_000.0,
        cold.glyph_count
    );

    // 2. Warm draw_text phase breakdown: Buffer::new vs shaping vs swash raster/blit (cache OFF vs ON).
    let static_labels = [
        ("Hızlı Ayarlar", 13.5_f32, 220.0_f32, TextAlign::Left),
        ("Görünüm ve indirme klasörü", 10.5, 220.0, TextAlign::Left),
        ("Tema", 11.5, 260.0, TextAlign::Left),
        ("Sistem", 11.5, 84.0, TextAlign::Center),
        ("Açık", 11.5, 84.0, TextAlign::Center),
        ("Koyu", 11.5, 84.0, TextAlign::Center),
        ("Dikey sekmeler", 12.0, 180.0, TextAlign::Left),
        ("Açık · sol kenar şeridi", 10.0, 180.0, TextAlign::Left),
        ("İndirme klasörü", 12.0, 150.0, TextAlign::Left),
        ("Özel", 9.5, 42.0, TextAlign::Center),
        ("Değiştir…", 11.0, 80.0, TextAlign::Center),
        ("Varsayılan", 11.0, 80.0, TextAlign::Center),
        ("Tüm ayarlar", 12.0, 160.0, TextAlign::Left),
        ("Ctrl+,", 10.5, 52.0, TextAlign::Right),
        ("İndirilenler", 13.5, 220.0, TextAlign::Left),
        ("Tamamlandı", 10.0, 120.0, TextAlign::Left),
        ("Klasörde göster", 11.0, 94.0, TextAlign::Center),
        ("Bitenleri listeden sil", 11.0, 120.0, TextAlign::Center),
        ("Tüm indirmeler · Ctrl+J", 11.0, 140.0, TextAlign::Center),
    ];
    let user_labels = [
        ("Tab 0042 — documentation and examples", 12.0_f32, 180.0_f32, TextAlign::Left),
        ("Rapor.pdf", 12.0, 200.0, TextAlign::Left),
        ("Tasarım.png", 12.0, 200.0, TextAlign::Left),
        ("Belgeler.zip", 12.0, 200.0, TextAlign::Left),
        ("https://site3.example/page/42", 10.0, 200.0, TextAlign::Left),
    ];

    let mut scratch = Pixmap::new(320, 64).unwrap();
    for (mode, enabled) in [("off", false), ("on", true)] {
        clear_static_label_cache();
        reset_static_label_cache_stats();
        set_static_label_cache_enabled(enabled);

        let mut static_samples = Vec::with_capacity(SAMPLES * static_labels.len());
        for i in 0..(WARMUP + SAMPLES) {
            let mut sum = crate::render::DrawTextProfile::default();
            let mut all_hit = true;
            for &(lbl, fs, mw, al) in &static_labels {
                let p = draw_ui_text_profiled(
                    &mut scratch,
                    lbl,
                    8.0,
                    8.0,
                    mw,
                    fs,
                    1.0,
                    dark_palette.text_primary,
                    al,
                );
                sum.buffer_new_ns += p.buffer_new_ns;
                sum.shape_ns += p.shape_ns;
                sum.raster_blit_ns += p.raster_blit_ns;
                sum.total_ns += p.total_ns;
                sum.glyph_count += p.glyph_count;
                all_hit &= p.cache_hit;
            }
            sum.cache_hit = all_hit;
            if i >= WARMUP {
                static_samples.push(sum);
            }
        }
        // Check hit count accurately per batch call by probing one more pass.
        let before_batch = static_label_cache_stats();
        for &(lbl, fs, mw, al) in &static_labels {
            let _ = draw_ui_text_profiled(
                &mut scratch,
                lbl,
                8.0,
                8.0,
                mw,
                fs,
                1.0,
                dark_palette.text_primary,
                al,
            );
        }
        let after_batch = static_label_cache_stats();
        println!(
            "cache,static_batch_{mode},{},entries={},bytes={},glyph_size={},hits_delta={},misses_delta={},bypasses_delta={},evictions={}",
            static_labels.len(),
            after_batch.entries,
            after_batch.bytes,
            after_batch.layout_glyph_size,
            after_batch.hits - before_batch.hits,
            after_batch.misses - before_batch.misses,
            after_batch.bypasses - before_batch.bypasses,
            after_batch.evictions
        );
        emit_breakdown(&format!("static_labels_batch_{mode}"), static_labels.len(), &static_samples);

        let before_user = static_label_cache_stats();
        let mut user_samples = Vec::with_capacity(SAMPLES);
        for i in 0..(WARMUP + SAMPLES) {
            let mut sum = crate::render::DrawTextProfile::default();
            for &(lbl, fs, mw, al) in &user_labels {
                let p = draw_ui_text_profiled(
                    &mut scratch,
                    lbl,
                    8.0,
                    8.0,
                    mw,
                    fs,
                    1.0,
                    light_palette.text_primary,
                    al,
                );
                assert!(!p.cache_hit, "user text must never hit static label cache");
                sum.buffer_new_ns += p.buffer_new_ns;
                sum.shape_ns += p.shape_ns;
                sum.raster_blit_ns += p.raster_blit_ns;
                sum.total_ns += p.total_ns;
                sum.glyph_count += p.glyph_count;
            }
            if i >= WARMUP {
                user_samples.push(sum);
            }
        }
        let after_user = static_label_cache_stats();
        assert_eq!(after_user.entries, before_user.entries, "user text leaked into cache");
        assert_eq!(after_user.bytes, before_user.bytes, "user text bytes leaked into cache");
        emit_breakdown(&format!("user_labels_batch_{mode}"), user_labels.len(), &user_samples);
    }

    // 3. Full panel & tab frame A/B (cache OFF vs ON) + exact pixel checksum parity across themes/scales.
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = FixtureDir(
        std::env::temp_dir().join(format!("oxi-p51-ab-{}-{nonce}", std::process::id())),
    );
    std::fs::create_dir(&dir.0).unwrap();
    let mut browser =
        Browser::with_profile(ProfileStore::load_from_path(dir.0.join("profile.json")));
    browser.new_tab("about:welcome");
    let folder = std::path::Path::new("D:/İndirmeler");
    let settings = build_quick_settings_snapshot(
        crate::theme::ThemeMode::Dark,
        true,
        Some(folder),
        folder,
        None,
    );
    let settings_layout_v = settings_layout(&settings);

    let make_downloads = |n: usize| -> Vec<DownloadItem> {
        (0..n)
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
            .collect()
    };

    let (tab_browser, fav_cache) = fixture(100, dir.0.join("tabs100").join("profile.json"));
    let active_index = tab_browser.active_tab;
    let active_id = tab_browser.active_tab_id();
    let first = active_index - 4;
    let h_layout = horizontal_tab_layout(100, active_index, WIDTH, first, false);
    let h_chrome = ChromeSnapshot::from_browser_visible(&tab_browser, &h_layout, None, true, 0.0);
    let h_icons = favicon_hits(&fav_cache, &h_chrome, &h_layout, None, 0.0);
    let mut v_browser = Browser::with_profile(ProfileStore::load_from_path(
        dir.0.join("vtabs100").join("profile.json"),
    ));
    v_browser.tabs = tab_browser.tabs.clone();
    v_browser.tab_groups = tab_browser.tab_groups.clone();
    v_browser.active_tab = tab_browser.active_tab;
    v_browser.profile.data.settings.vertical_tabs = true;
    let v_ids: Vec<_> = v_browser.tabs.iter().map(|t| t.id).collect();
    let v_scroll = v_browser.tab_groups.sidebar_entries(&v_ids, active_id).len() as f32
        * VERTICAL_TAB_HEIGHT
        * 0.5;
    let v_list = sidebar_layout(&v_browser.tab_groups, &v_ids, active_id, v_scroll);
    let v_chrome = ChromeSnapshot::from_browser_visible(
        &v_browser,
        &h_layout,
        Some(&v_list),
        true,
        VERTICAL_SIDEBAR_WIDTH,
    );
    let v_icons = favicon_hits(
        &fav_cache,
        &v_chrome,
        &h_layout,
        Some(&v_list),
        VERTICAL_SIDEBAR_WIDTH,
    );

    let mut off_checksums = std::collections::HashMap::<String, u64>::new();
    for (mode, enabled) in [("off", false), ("on", true)] {
        clear_static_label_cache();
        reset_static_label_cache_stats();
        set_static_label_cache_enabled(enabled);

        // Settings draw across light/dark and 100%/125%/150% scale
        for (theme_name, pal) in [("dark", &dark_palette), ("light", &light_palette)] {
            for scale_pct in [100_u32, 125, 150] {
                let s = scale_pct as f32 / 100.0;
                let mut pm = Pixmap::new(
                    (settings_layout_v.width * s).ceil() as u32,
                    (settings_layout_v.height * s).ceil() as u32,
                )
                .unwrap();
                let case_key = format!("settings_{theme_name}_{scale_pct}");
                if theme_name == "dark" && scale_pct == 100 {
                    measure(&format!("ab_settings_{mode}"), 1, || {
                        draw_settings_panel(&mut pm, &settings, None, None, s, pal);
                    });
                } else {
                    draw_settings_panel(&mut pm, &settings, None, None, s, pal);
                    draw_settings_panel(&mut pm, &settings, None, None, s, pal);
                }
                let ck = pixel_checksum(&pm);
                if mode == "off" {
                    off_checksums.insert(case_key, ck);
                } else {
                    let expected = off_checksums[&case_key];
                    assert_eq!(ck, expected, "pixel mismatch for {case_key}");
                }
            }
        }

        for n in [200_usize, 10_000] {
            let items = make_downloads(n);
            let downloads = build_quick_downloads_snapshot(&items, false, None, |_| true);
            let dl_layout = downloads_layout(&downloads, 0.0);
            let mut pm = Pixmap::new(
                dl_layout.width.ceil() as u32,
                dl_layout.height.ceil() as u32,
            )
            .unwrap();
            let mut row_cache = None;
            measure(&format!("ab_downloads_{mode}"), n, || {
                draw_downloads_panel(
                    &mut pm,
                    &downloads,
                    0.0,
                    None,
                    None,
                    1.0,
                    &dark_palette,
                    &mut row_cache,
                );
            });
            let ck = pixel_checksum(&pm);
            let key = format!("downloads_{n}");
            if mode == "off" {
                off_checksums.insert(key, ck);
            } else {
                assert_eq!(ck, off_checksums[&key], "pixel mismatch for {key}");
            }
        }

        let mut h_pm = Pixmap::new(WIDTH as u32, TAB_STRIP_HEIGHT as u32).unwrap();
        measure(&format!("ab_horizontal_{mode}"), 100, || {
            draw_tab_strip(
                &mut h_pm,
                WIDTH,
                &h_chrome,
                &h_layout,
                &h_icons,
                &tab_browser.tab_groups,
                Some(active_index),
                None,
                false,
                None,
                None,
                0.0,
                0.0,
                1.0,
                WIDTH,
                &light_palette,
            );
        });
        let h_ck = pixel_checksum(&h_pm);
        if mode == "off" {
            off_checksums.insert("horizontal_100".to_string(), h_ck);
        } else {
            assert_eq!(h_ck, off_checksums["horizontal_100"], "pixel mismatch horizontal_100");
        }

        let mut v_pm = Pixmap::new(VERTICAL_SIDEBAR_WIDTH as u32, HEIGHT as u32).unwrap();
        measure(&format!("ab_vertical_{mode}"), 100, || {
            draw_vertical_sidebar(
                &mut v_pm,
                &v_chrome,
                &v_icons,
                &v_browser.tab_groups,
                &v_list,
                VERTICAL_SIDEBAR_WIDTH,
                TOP,
                HEIGHT,
                Some(active_index),
                None,
                None,
                1.0,
                &light_palette,
            );
        });
        let v_ck = pixel_checksum(&v_pm);
        if mode == "off" {
            off_checksums.insert("vertical_100".to_string(), v_ck);
        } else {
            assert_eq!(v_ck, off_checksums["vertical_100"], "pixel mismatch vertical_100");
        }

        let st = static_label_cache_stats();
        println!(
            "cache,ab_{mode},1,enabled={},entries={},bytes={},hits={},misses={},bypasses={},evictions={}",
            st.enabled, st.entries, st.bytes, st.hits, st.misses, st.bypasses, st.evictions
        );
    }

    // Restore cache default before exiting.
    set_static_label_cache_enabled(true);
    println!("result,ab_pixel_parity,all,ok,checksums={}", off_checksums.len());
}
