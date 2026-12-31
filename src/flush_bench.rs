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
            id: i + 1,
            title: format!("Bookmark {i}"),
            url: format!("https://bookmark-{i}.example/"),
            folder: String::new(),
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
                    == serde_json::to_vec(&b.profile.data).unwrap(),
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
                        == serde_json::to_vec(&b.profile.data).unwrap(),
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

#[test]
#[ignore]
fn benchmark_sync_tail_controls() {
    use std::fs::{self, OpenOptions};
    use std::io::{Seek, SeekFrom, Write};
    use std::path::{Path, PathBuf};
    use std::time::{Instant, SystemTime, UNIX_EPOCH};

    const CYCLES: usize = 400;
    const LARGE_LEN: usize = 918_303;
    const SMALL_LEN: usize = 4_096;
    const PATTERN: [usize; 6] = [0, 1, 2, 2, 1, 0];
    const MODES: [&str; 3] = ["A", "B", "C"];
    const LENS: [usize; 3] = [LARGE_LEN, SMALL_LEN, LARGE_LEN];

    struct TempDirGuard {
        dir: PathBuf,
        targets: [PathBuf; 3],
        pending_tmp: Option<PathBuf>,
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            if let Some(tmp) = self.pending_tmp.take() {
                let _ = fs::remove_file(tmp);
            }
            for path in &self.targets {
                let _ = fs::remove_file(path);
            }
            let _ = fs::remove_dir(&self.dir);
        }
    }

    let dir = (0..1024u32)
        .find_map(|attempt| {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let candidate = std::env::temp_dir().join(format!(
                "oxibrowser-sync-tail-{}-{nanos}-{attempt}",
                std::process::id()
            ));
            match fs::create_dir(&candidate) {
                Ok(()) => Some(candidate),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => None,
                Err(e) => panic!("failed to create temp dir {}: {e}", candidate.display()),
            }
        })
        .expect("failed to create unique temp dir");

    let mut guard = TempDirGuard {
        targets: [
            dir.join("target-a.bin"),
            dir.join("target-b.bin"),
            dir.join("target-c.bin"),
        ],
        dir,
        pending_tmp: None,
    };

    let mut bufs: [Vec<u8>; 2] = [
        (0..LARGE_LEN)
            .map(|i| (i as u8).wrapping_mul(31) ^ 0x55)
            .collect(),
        (0..LARGE_LEN)
            .map(|i| (i as u8).wrapping_mul(31) ^ 0xAA)
            .collect(),
    ];
    let stamp = |buf: &mut [u8], tag: u64| {
        buf[..8].copy_from_slice(&tag.to_le_bytes());
    };
    let write_seed = |path: &Path, data: &[u8]| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        file.write_all(data).unwrap();
        file.sync_all().unwrap();
    };

    stamp(&mut bufs[1], u64::MAX);
    for arm in 0..3 {
        write_seed(&guard.targets[arm], &bufs[1][..LENS[arm]]);
    }

    println!("index,mode,write_ns,sync_ns,clean_ns,total_ns");
    let mut counts = [0usize; 3];
    let mut last = [(0u64, 0usize); 3];
    let mut index = 0usize;

    for _ in 0..CYCLES {
        for &arm in &PATTERN {
            let slot = counts[arm] & 1;
            counts[arm] += 1;
            let tag = index as u64;
            stamp(&mut bufs[slot], tag);
            let payload = &bufs[slot][..LENS[arm]];
            let is_rename = arm != 2;
            if is_rename {
                guard.pending_tmp = Some(guard.dir.join(format!("tmp-{index}.bin")));
            }

            let total_start = Instant::now();
            let mut file = if is_rename {
                OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(guard.pending_tmp.as_ref().unwrap())
                    .unwrap()
            } else {
                let mut f = OpenOptions::new()
                    .write(true)
                    .open(&guard.targets[arm])
                    .unwrap();
                f.seek(SeekFrom::Start(0)).unwrap();
                f
            };
            let write_start = Instant::now();
            file.write_all(payload).unwrap();
            let write_ns = write_start.elapsed().as_nanos();
            let sync_start = Instant::now();
            file.sync_all().unwrap();
            let before_clean = Instant::now();
            let sync_ns = before_clean.duration_since(sync_start).as_nanos();
            file.sync_all().unwrap();
            let after_clean = Instant::now();
            let clean_ns = after_clean.duration_since(before_clean).as_nanos();
            drop(file);
            if is_rename {
                fs::rename(guard.pending_tmp.as_ref().unwrap(), &guard.targets[arm]).unwrap();
            }
            let end = Instant::now();
            if is_rename {
                guard.pending_tmp = None;
            }
            let total_ns = (before_clean.duration_since(total_start)
                + end.duration_since(after_clean))
            .as_nanos();

            println!(
                "{index},{},{write_ns},{sync_ns},{clean_ns},{total_ns}",
                MODES[arm]
            );
            last[arm] = (tag, slot);
            index += 1;
        }
    }

    assert_eq!(index, CYCLES * PATTERN.len());
    for arm in 0..3 {
        let (tag, slot) = last[arm];
        stamp(&mut bufs[slot], tag);
        let expected = &bufs[slot][..LENS[arm]];
        let actual = fs::read(&guard.targets[arm]).unwrap();
        assert_eq!(
            actual.len(),
            expected.len(),
            "length mismatch for {}",
            MODES[arm]
        );
        assert!(
            actual.as_slice() == expected,
            "bytes mismatch for {}",
            MODES[arm]
        );
    }
}
