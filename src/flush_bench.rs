//! Test-only profiling for one isolated profile and its writer thread.
//! Worker durations may overlap caller stages. Never sum their percentiles.
use crate::browser::{Bookmark, Browser, HistoryEntry};
use std::cell::RefCell;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Sample {
    pub uncached_history: bool,
    pub compare: Duration,
    pub barrier: Duration,
    pub serialize: Duration,
    pub write: Duration,
    pub sync: Duration,
    pub rename: Duration,
    pub writes: usize,
}

type Probe = Arc<Mutex<Sample>>;
thread_local! {
    static PROBE: RefCell<Option<Probe>> = const { RefCell::new(None) };
}

pub(crate) fn current() -> Option<Probe> {
    PROBE.with_borrow(Clone::clone)
}

pub(crate) fn attach(probe: Option<Probe>) {
    PROBE.set(probe);
}

pub(crate) fn record(start: Instant, update: impl FnOnce(&mut Sample, Duration)) {
    let elapsed = start.elapsed();
    PROBE.with_borrow(|probe| {
        if let Some(probe) = probe {
            update(&mut probe.lock().unwrap(), elapsed);
        }
    });
}

fn populate(b: &mut Browser) {
    for i in 0..100 {
        b.new_tab(&format!("https://tab-{i}.example/"));
    }
    b.profile.data.history = (0..10_000)
        .map(|i| HistoryEntry {
            title: format!("History {i}"),
            url: format!("https://history-{i}.example/page"),
            visited_at: 1_700_000_000 + i,
        })
        .collect();
    b.profile.data.bookmarks = (0..2_000)
        .map(|i| Bookmark {
            title: format!("Bookmark {i}"),
            url: format!("https://bookmark-{i}.example/"),
            created_at: 1_700_000_000 + i,
        })
        .collect();
    b.persist_session_ui();
    b.profile.flush().unwrap();
    assert_eq!(b.profile.data.session_tabs.len(), 100);
}

pub(crate) fn run(create: impl FnOnce() -> Browser) {
    let probe = Probe::default();
    attach(Some(probe.clone()));
    let mut b = create();
    b.enable_ui_managed_fast_persist();
    populate(&mut b);
    let id = b.active_tab_id().unwrap();

    println!("case,iteration,prepare_us,flush_us,compare_us,barrier_us,serialize_us,write_us,sync_us,rename_us,writes");
    // Interleave cases, discard three warmups per case. Drain the queue before
    // resetting counters so an early writer start is included in the same row.
    for i in 0..43 {
        for case in ["session", "title", "session_title"] {
            let title = format!("{case} {i}");
            *probe.lock().unwrap() = Sample::default();
            let start = Instant::now();
            if case != "title" {
                b.persist_session_ui();
            }
            if case != "session" {
                b.update_tab_title(id, &title);
            }
            let prepare = start.elapsed();
            let start = Instant::now();
            b.profile.flush().unwrap();
            let flush = start.elapsed();
            let s = std::mem::take(&mut *probe.lock().unwrap());
            assert!(s.writes > 0);
            assert!(
                std::fs::read(&b.profile.path).unwrap()
                    == serde_json::to_vec_pretty(&b.profile.data).unwrap(),
                "disk mismatch in {case} iteration {i}"
            );
            if i >= 3 {
                println!(
                    "{case},{},{},{},{},{},{},{},{},{},{}",
                    i - 2,
                    prepare.as_micros(),
                    flush.as_micros(),
                    s.compare.as_micros(),
                    s.barrier.as_micros(),
                    s.serialize.as_micros(),
                    s.write.as_micros(),
                    s.sync.as_micros(),
                    s.rename.as_micros(),
                    s.writes,
                );
            }
        }
    }
    attach(None);
}

/// The non-UI branch retains the original synchronous save. Alternate the order
/// of the two isolated profiles and measure return separately from durability.
pub(crate) fn interactive(mut sync: Browser, mut ui: Browser) {
    ui.enable_ui_managed_fast_persist();
    populate(&mut sync);
    populate(&mut ui);
    for i in 0..33 {
        let home = format!("https://home-{i}.example/");
        let import = serde_json::json!({
            "roots": {"bookmark_bar": {"type":"folder", "children": [{
                "type":"url", "name":"Imported", "url":format!("https://import-{i}.example/")
            }]}}
        })
        .to_string();
        for case in ["home", "session_search", "bookmark"] {
            let mut pair = [("sync", &mut sync), ("ui", &mut ui)];
            if i % 2 == 1 {
                pair.reverse();
            }
            for (mode, b) in pair {
                if case == "session_search" {
                    b.persist_session_ui();
                }
                let start = Instant::now();
                match case {
                    "home" => {
                        b.set_home_url(&home).unwrap();
                    }
                    "session_search" => {
                        b.set_default_search_engine(if i % 2 == 0 { "bing" } else { "google" });
                    }
                    "bookmark" => {
                        assert_eq!(b.import_bookmarks_from_chrome_json(&import).unwrap(), 1);
                    }
                    _ => unreachable!(),
                }
                let foreground = start.elapsed();
                if mode == "ui" {
                    b.profile.flush().unwrap();
                }
                let durable = start.elapsed();
                assert!(
                    std::fs::read(&b.profile.path).unwrap()
                        == serde_json::to_vec_pretty(&b.profile.data).unwrap(),
                    "disk mismatch in {case}/{mode} iteration {i}"
                );
                if i >= 3 {
                    println!(
                        "mutation,{case},{mode},{},{},{}",
                        i - 3,
                        foreground.as_nanos(),
                        durable.as_nanos()
                    );
                }
            }
        }
    }
}
