use super::HistoryEntry;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::value::RawValue;
use std::cell::Cell;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

pub(super) const HISTORY_COMPACT_THRESHOLD: usize = 512;
pub(super) const HISTORY_CHUNK_SIZE: usize = 128;
pub(super) const HISTORY_CACHE_MIN_ENTRIES: usize = HISTORY_COMPACT_THRESHOLD;
const HISTORY_CACHE_MAX_ENTRY_STR_BYTES: usize = 2 * 1024;
const HISTORY_CACHE_MAX_CHUNK_BYTES: usize = 128 * 1024;

thread_local! {
    static COMPACT_CHUNK_CACHE_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

struct CompactCacheGuard(bool);

impl Drop for CompactCacheGuard {
    fn drop(&mut self) {
        COMPACT_CHUNK_CACHE_ACTIVE.with(|flag| flag.set(self.0));
    }
}

pub(super) fn with_compact_chunk_cache<R>(f: impl FnOnce() -> R) -> R {
    let prev = COMPACT_CHUNK_CACHE_ACTIVE.with(|flag| flag.replace(true));
    let _guard = CompactCacheGuard(prev);
    f()
}

fn is_compact_chunk_cache_active() -> bool {
    COMPACT_CHUNK_CACHE_ACTIVE.with(Cell::get)
}

fn build_chunk_compact_cache(entries: &[HistoryEntry]) -> Option<Box<[Box<RawValue>]>> {
    let mut cached = Vec::with_capacity(entries.len());
    let mut total_bytes = 0usize;
    for entry in entries {
        if entry.title.len().saturating_add(entry.url.len()) > HISTORY_CACHE_MAX_ENTRY_STR_BYTES {
            return None;
        }
        // Typed serde_json compact serialization preserves exact escaping and key order.
        let compact = serde_json::to_string(entry).ok()?;
        total_bytes = total_bytes.checked_add(compact.len())?;
        if total_bytes > HISTORY_CACHE_MAX_CHUNK_BYTES {
            return None;
        }
        cached.push(RawValue::from_string(compact).ok()?);
    }
    Some(cached.into_boxed_slice())
}

struct HistoryChunk {
    entries: Box<[HistoryEntry]>,
    seen: AtomicBool,
    compact_cache: OnceLock<Option<Box<[Box<RawValue>]>>>,
}

impl HistoryChunk {
    fn from_slice(entries: &[HistoryEntry]) -> Arc<Self> {
        Self::from_vec(entries.to_vec())
    }

    fn from_vec(entries: Vec<HistoryEntry>) -> Arc<Self> {
        Arc::new(Self {
            entries: entries.into_boxed_slice(),
            seen: AtomicBool::new(false),
            compact_cache: OnceLock::new(),
        })
    }

    fn compact_entries(&self) -> Option<&[Box<RawValue>]> {
        if self.entries.len() != HISTORY_CHUNK_SIZE {
            return None;
        }
        if let Some(cached) = self.compact_cache.get() {
            return cached.as_deref();
        }
        // Render normally on the first worker pass so cold one-shot chunks pay no cache cost.
        if !self.seen.swap(true, Ordering::Relaxed) {
            return None;
        }
        self.compact_cache
            .get_or_init(|| build_chunk_compact_cache(&self.entries))
            .as_deref()
    }
}

fn empty_history_entry() -> HistoryEntry {
    HistoryEntry {
        title: String::new(),
        url: String::new(),
        visited_at: 0,
    }
}

/// Contiguous history storage with a logical head offset.
///
/// Evicted front slots are overwritten immediately with empty entries so their
/// heap-allocated strings drop right away, while shifting the backing `Vec`
/// happens only occasionally after `HISTORY_COMPACT_THRESHOLD` pops.
#[derive(Debug, Default)]
pub struct HistoryBuffer {
    entries: Vec<HistoryEntry>,
    head: usize,
}

impl HistoryBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: Vec::with_capacity(capacity),
            head: 0,
        }
    }

    pub fn as_slice(&self) -> &[HistoryEntry] {
        &self.entries[self.head..]
    }

    pub fn as_mut_slice(&mut self) -> &mut [HistoryEntry] {
        &mut self.entries[self.head..]
    }

    pub fn len(&self) -> usize {
        self.entries.len() - self.head
    }

    pub fn is_empty(&self) -> bool {
        self.head >= self.entries.len()
    }

    pub fn push(&mut self, entry: HistoryEntry) {
        self.entries.push(entry);
    }

    pub fn reserve(&mut self, additional: usize) {
        self.entries.reserve(additional);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
        self.head = 0;
    }

    pub fn remove(&mut self, idx: usize) -> HistoryEntry {
        let len = self.len();
        assert!(
            idx < len,
            "removal index (is {idx}) should be < len (is {len})"
        );
        if idx == 0 {
            let entry = std::mem::replace(&mut self.entries[self.head], empty_history_entry());
            self.head += 1;
            self.maybe_compact();
            return entry;
        }
        let entry = self.entries.remove(self.head + idx);
        if self.head == self.entries.len() {
            self.entries.clear();
            self.head = 0;
        }
        entry
    }

    pub fn retain<F>(&mut self, mut f: F)
    where
        F: FnMut(&HistoryEntry) -> bool,
    {
        if self.head > 0 {
            self.entries.drain(0..self.head);
            self.head = 0;
        }
        self.entries.retain(|entry| f(entry));
    }

    pub fn evict_front(&mut self, count: usize) -> usize {
        let len = self.len();
        let evicted = count.min(len);
        if evicted == 0 {
            return 0;
        }
        if evicted == len {
            self.clear();
            return evicted;
        }
        let end = self.head + evicted;
        for slot in &mut self.entries[self.head..end] {
            *slot = empty_history_entry();
        }
        self.head = end;
        self.maybe_compact();
        evicted
    }

    pub fn take_vec(&mut self) -> Vec<HistoryEntry> {
        let mut entries = std::mem::take(&mut self.entries);
        let head = std::mem::take(&mut self.head);
        if head > 0 {
            entries.drain(0..head);
        }
        entries
    }

    fn maybe_compact(&mut self) {
        if self.head == 0 {
            return;
        }
        if self.head >= self.entries.len() {
            self.entries.clear();
            self.head = 0;
        } else if self.head >= HISTORY_COMPACT_THRESHOLD {
            self.entries.drain(0..self.head);
            self.head = 0;
        }
    }

    #[cfg(test)]
    pub(super) fn head_offset(&self) -> usize {
        self.head
    }

    #[cfg(test)]
    pub(super) fn raw_len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub(super) fn raw_slot_is_empty(&self, raw_idx: usize) -> bool {
        let entry = &self.entries[raw_idx];
        entry.title.is_empty() && entry.url.is_empty() && entry.visited_at == 0
    }
}

impl Clone for HistoryBuffer {
    fn clone(&self) -> Self {
        Self {
            entries: self.as_slice().to_vec(),
            head: 0,
        }
    }

    fn clone_from(&mut self, source: &Self) {
        self.entries.clear();
        self.entries.extend_from_slice(source.as_slice());
        self.head = 0;
    }
}

impl PartialEq for HistoryBuffer {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for HistoryBuffer {}

impl PartialEq<Vec<HistoryEntry>> for HistoryBuffer {
    fn eq(&self, other: &Vec<HistoryEntry>) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl PartialEq<HistoryBuffer> for Vec<HistoryEntry> {
    fn eq(&self, other: &HistoryBuffer) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl PartialEq<[HistoryEntry]> for HistoryBuffer {
    fn eq(&self, other: &[HistoryEntry]) -> bool {
        self.as_slice() == other
    }
}

impl PartialEq<&[HistoryEntry]> for HistoryBuffer {
    fn eq(&self, other: &&[HistoryEntry]) -> bool {
        self.as_slice() == *other
    }
}

impl Deref for HistoryBuffer {
    type Target = [HistoryEntry];

    fn deref(&self) -> &[HistoryEntry] {
        self.as_slice()
    }
}

impl DerefMut for HistoryBuffer {
    fn deref_mut(&mut self) -> &mut [HistoryEntry] {
        self.as_mut_slice()
    }
}

impl AsRef<[HistoryEntry]> for HistoryBuffer {
    fn as_ref(&self) -> &[HistoryEntry] {
        self.as_slice()
    }
}

impl AsMut<[HistoryEntry]> for HistoryBuffer {
    fn as_mut(&mut self) -> &mut [HistoryEntry] {
        self.as_mut_slice()
    }
}

impl From<Vec<HistoryEntry>> for HistoryBuffer {
    fn from(entries: Vec<HistoryEntry>) -> Self {
        Self { entries, head: 0 }
    }
}

impl FromIterator<HistoryEntry> for HistoryBuffer {
    fn from_iter<I: IntoIterator<Item = HistoryEntry>>(iter: I) -> Self {
        Self {
            entries: iter.into_iter().collect(),
            head: 0,
        }
    }
}

impl Extend<HistoryEntry> for HistoryBuffer {
    fn extend<I: IntoIterator<Item = HistoryEntry>>(&mut self, iter: I) {
        self.entries.extend(iter);
    }
}

impl IntoIterator for HistoryBuffer {
    type Item = HistoryEntry;
    type IntoIter = std::iter::Skip<std::vec::IntoIter<HistoryEntry>>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.into_iter().skip(self.head)
    }
}

impl<'a> IntoIterator for &'a HistoryBuffer {
    type Item = &'a HistoryEntry;
    type IntoIter = std::slice::Iter<'a, HistoryEntry>;

    fn into_iter(self) -> Self::IntoIter {
        self.as_slice().iter()
    }
}

impl<'a> IntoIterator for &'a mut HistoryBuffer {
    type Item = &'a mut HistoryEntry;
    type IntoIter = std::slice::IterMut<'a, HistoryEntry>;

    fn into_iter(self) -> Self::IntoIter {
        self.as_mut_slice().iter_mut()
    }
}

impl Serialize for HistoryBuffer {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.as_slice().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for HistoryBuffer {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let entries = Vec::<HistoryEntry>::deserialize(deserializer)?;
        Ok(Self::from(entries))
    }
}

/// Immutable chunked snapshot of profile history for background serialization.
///
/// Chunks are never mutated after publication; a single rolling append clones
/// only the outer chunk pointer slice and (when below `HISTORY_CHUNK_SIZE`) the
/// tail chunk, while advancing `first_offset` for front evictions and dropping
/// fully consumed leading chunks.
#[derive(Clone)]
pub(super) struct HistorySnapshot {
    chunks: Arc<[Arc<HistoryChunk>]>,
    first_offset: usize,
    len: usize,
}

impl Default for HistorySnapshot {
    fn default() -> Self {
        Self::empty()
    }
}

impl HistorySnapshot {
    pub(super) fn empty() -> Self {
        Self {
            chunks: Arc::from(Vec::new()),
            first_offset: 0,
            len: 0,
        }
    }

    pub(super) fn from_slice(entries: &[HistoryEntry]) -> Self {
        if entries.is_empty() {
            return Self::empty();
        }
        let chunks: Vec<Arc<HistoryChunk>> = entries
            .chunks(HISTORY_CHUNK_SIZE)
            .map(HistoryChunk::from_slice)
            .collect();
        Self {
            chunks: Arc::from(chunks),
            first_offset: 0,
            len: entries.len(),
        }
    }

    pub(super) fn len(&self) -> usize {
        self.len
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &HistoryEntry> {
        self.chunks.iter().enumerate().flat_map(|(i, chunk)| {
            let start = if i == 0 { self.first_offset } else { 0 };
            chunk.entries[start..].iter()
        })
    }

    pub(super) fn eq_slice(&self, current: &[HistoryEntry]) -> bool {
        if self.len != current.len() {
            return false;
        }
        let mut offset = 0usize;
        for (i, chunk) in self.chunks.iter().enumerate() {
            let start = if i == 0 { self.first_offset } else { 0 };
            let logical = &chunk.entries[start..];
            if logical != &current[offset..offset + logical.len()] {
                return false;
            }
            offset += logical.len();
        }
        debug_assert_eq!(offset, current.len());
        true
    }

    pub(super) fn apply_single_append(
        &self,
        evicted: usize,
        appended: &HistoryEntry,
    ) -> Option<Self> {
        if evicted > self.len {
            return None;
        }
        let mut drop_rem = evicted;
        let mut start_chunk = 0usize;
        let mut first_offset = self.first_offset;
        while drop_rem > 0 && start_chunk < self.chunks.len() {
            let avail = self.chunks[start_chunk].entries.len() - first_offset;
            if drop_rem >= avail {
                drop_rem -= avail;
                start_chunk += 1;
                first_offset = 0;
            } else {
                first_offset += drop_rem;
                drop_rem = 0;
            }
        }
        if drop_rem != 0 {
            return None;
        }
        let remaining = &self.chunks[start_chunk..];
        let mut next_chunks = Vec::with_capacity(remaining.len() + 1);
        // Only a partial tail needs new strings. A single surviving chunk
        // may also contain an already evicted prefix.
        if let Some((tail, prefix)) = remaining
            .split_last()
            .filter(|(last, _)| last.entries.len() < HISTORY_CHUNK_SIZE)
        {
            next_chunks.extend_from_slice(prefix);
            let start = if prefix.is_empty() {
                std::mem::take(&mut first_offset)
            } else {
                0
            };
            let mut rebuilt = Vec::with_capacity(tail.entries.len() - start + 1);
            rebuilt.extend_from_slice(&tail.entries[start..]);
            rebuilt.push(appended.clone());
            next_chunks.push(HistoryChunk::from_vec(rebuilt));
        } else {
            next_chunks.extend_from_slice(remaining);
            next_chunks.push(HistoryChunk::from_vec(vec![appended.clone()]));
        }
        Some(Self {
            chunks: Arc::from(next_chunks),
            first_offset,
            len: self.len - evicted + 1,
        })
    }

    #[cfg(test)]
    pub(super) fn chunks_ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.chunks, &other.chunks)
    }

    #[cfg(test)]
    pub(super) fn chunk_count(&self) -> usize {
        self.chunks.len()
    }

    #[cfg(test)]
    pub(super) fn first_offset(&self) -> usize {
        self.first_offset
    }

    #[cfg(test)]
    pub(super) fn chunk_ptr_eq(&self, idx: usize, other: &Self, other_idx: usize) -> bool {
        Arc::ptr_eq(&self.chunks[idx], &other.chunks[other_idx])
    }

    #[cfg(test)]
    pub(super) fn chunk_is_cached(&self, idx: usize) -> bool {
        self.chunks[idx]
            .compact_cache
            .get()
            .and_then(|c| c.as_deref())
            .is_some()
    }

    #[cfg(test)]
    pub(super) fn chunk_cache_evaluated(&self, idx: usize) -> bool {
        self.chunks[idx].compact_cache.get().is_some()
    }

    #[cfg(test)]
    pub(super) fn chunk_cache_ptr(&self, idx: usize) -> Option<*const Box<RawValue>> {
        self.chunks[idx]
            .compact_cache
            .get()
            .and_then(|c| c.as_deref())
            .map(|s| s.as_ptr())
    }
}

pub(super) fn serialize_profile_compact<S: Serializer>(
    snapshot: &HistorySnapshot,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeSeq;
    if !is_compact_chunk_cache_active() || snapshot.len < HISTORY_CACHE_MIN_ENTRIES {
        return snapshot.serialize(serializer);
    }
    let mut seq = serializer.serialize_seq(Some(snapshot.len))?;
    for (i, chunk) in snapshot.chunks.iter().enumerate() {
        let start = if i == 0 { snapshot.first_offset } else { 0 };
        if let Some(cached) = chunk.compact_entries() {
            for raw in &cached[start..] {
                seq.serialize_element(raw.as_ref())?;
            }
        } else {
            for entry in &chunk.entries[start..] {
                seq.serialize_element(entry)?;
            }
        }
    }
    seq.end()
}

impl Serialize for HistorySnapshot {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;
        let mut seq = serializer.serialize_seq(Some(self.len))?;
        for entry in self.iter() {
            seq.serialize_element(entry)?;
        }
        seq.end()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(i: usize) -> HistoryEntry {
        HistoryEntry {
            title: format!("Title {i}"),
            url: format!("https://example.test/{i}"),
            visited_at: 1_000 + i as u64,
        }
    }

    #[test]
    fn history_buffer_rolling_eviction_drops_and_compacts_at_threshold() {
        let cap = HISTORY_COMPACT_THRESHOLD + 10;
        let mut buf: HistoryBuffer = (0..cap).map(entry).collect();
        let mut model: Vec<HistoryEntry> = (0..cap).map(entry).collect();

        for i in 0..(HISTORY_COMPACT_THRESHOLD - 1) {
            let next = entry(cap + i);
            buf.push(next.clone());
            model.push(next);
            assert_eq!(buf.evict_front(1), 1);
            model.remove(0);
            assert_eq!(buf.head_offset(), i + 1);
            assert!(buf.raw_slot_is_empty(i));
            assert_eq!(buf.len(), cap);
            assert_eq!(buf, model);
        }

        // Next eviction hits HISTORY_COMPACT_THRESHOLD and compacts head back to 0.
        let next = entry(cap + HISTORY_COMPACT_THRESHOLD - 1);
        buf.push(next.clone());
        model.push(next);
        assert_eq!(buf.evict_front(1), 1);
        model.remove(0);
        assert_eq!(buf.head_offset(), 0);
        assert_eq!(buf.raw_len(), cap);
        assert_eq!(buf, model);

        // Advance head again to verify logical clone, eq, serde, remove(0), retain, and take_vec.
        assert_eq!(buf.remove(0).url, model.remove(0).url);
        assert_eq!(buf.head_offset(), 1);
        assert!(buf.raw_slot_is_empty(0));

        let cloned = buf.clone();
        assert_eq!(cloned.head_offset(), 0);
        assert_eq!(cloned, buf);

        let json_buf = serde_json::to_string(&buf).unwrap();
        let json_vec = serde_json::to_string(&model).unwrap();
        assert_eq!(json_buf, json_vec);
        let decoded: HistoryBuffer = serde_json::from_str(&json_buf).unwrap();
        assert_eq!(decoded, model);

        let keep_after = model[model.len() / 2].visited_at;
        buf.retain(|e| e.visited_at >= keep_after);
        model.retain(|e| e.visited_at >= keep_after);
        assert_eq!(buf.head_offset(), 0);
        assert_eq!(buf, model);

        assert_eq!(buf.evict_front(1), 1);
        model.remove(0);
        let taken = buf.take_vec();
        assert_eq!(taken, model);
        assert!(buf.is_empty());
        assert_eq!(buf.head_offset(), 0);

        // Evicting all clears immediately.
        let mut small = HistoryBuffer::from(vec![entry(1), entry(2)]);
        assert_eq!(small.evict_front(2), 2);
        assert!(small.is_empty());
        assert_eq!(small.head_offset(), 0);
        assert_eq!(small.raw_len(), 0);
    }

    #[test]
    fn history_snapshot_shares_chunks_is_immutable_and_serializes_flat() {
        let initial_len = HISTORY_CHUNK_SIZE * 2 + 10;
        let mut model: Vec<HistoryEntry> = (0..initial_len).map(entry).collect();
        let s0 = HistorySnapshot::from_slice(&model);
        let s0_json = serde_json::to_string(&s0).unwrap();
        assert_eq!(s0_json, serde_json::to_string(&model).unwrap());
        assert_eq!(s0.chunk_count(), 3);
        assert_eq!(s0.first_offset(), 0);

        let e1 = entry(initial_len);
        let s1 = s0.apply_single_append(1, &e1).unwrap();
        model.remove(0);
        model.push(e1);
        assert!(s0.chunk_ptr_eq(0, &s1, 0));
        assert!(s0.chunk_ptr_eq(1, &s1, 1));
        assert!(!s0.chunk_ptr_eq(2, &s1, 2));
        assert_eq!(s1.first_offset(), 1);
        assert_eq!(
            serde_json::to_string(&s1).unwrap(),
            serde_json::to_string(&model).unwrap()
        );
        // Original snapshot remains immutable.
        assert_eq!(s0.first_offset(), 0);
        assert_eq!(s0.len(), initial_len);
        assert_eq!(serde_json::to_string(&s0).unwrap(), s0_json);

        // Advance until leading chunk is fully evicted and dropped.
        let mut cur = s1;
        for step in 1..HISTORY_CHUNK_SIZE {
            let next = entry(initial_len + step);
            cur = cur.apply_single_append(1, &next).unwrap();
            model.remove(0);
            model.push(next);
            assert_eq!(cur.len(), initial_len);
            assert!(cur.first_offset() < cur.chunks[0].entries.len());
            assert!(cur.chunks.iter().all(|c| !c.entries.is_empty()));
        }
        assert_eq!(cur.first_offset(), 0);
        assert!(s0.chunk_ptr_eq(1, &cur, 0));
        assert_eq!(
            serde_json::to_string(&cur).unwrap(),
            serde_json::to_string(&model).unwrap()
        );

        // Single-entry rolling replace and single full-chunk rolling.
        let one = HistorySnapshot::from_slice(&[entry(1)]);
        let one_next = one.apply_single_append(1, &entry(2)).unwrap();
        assert_eq!(one_next.chunk_count(), 1);
        assert_eq!(one_next.first_offset(), 0);
        assert_eq!(
            serde_json::to_string(&one_next).unwrap(),
            serde_json::to_string(&[entry(2)]).unwrap()
        );

        let mut full_model: Vec<HistoryEntry> = (0..HISTORY_CHUNK_SIZE).map(entry).collect();
        let mut full_snap = HistorySnapshot::from_slice(&full_model);
        for step in 0..HISTORY_CHUNK_SIZE {
            let next = entry(HISTORY_CHUNK_SIZE + step);
            full_snap = full_snap.apply_single_append(1, &next).unwrap();
            full_model.remove(0);
            full_model.push(next);
        }
        assert_eq!(full_snap.chunk_count(), 1);
        assert_eq!(full_snap.first_offset(), 0);
        assert_eq!(
            serde_json::to_string(&full_snap).unwrap(),
            serde_json::to_string(&full_model).unwrap()
        );
    }

    #[test]
    fn history_snapshot_compact_cache_matches_bytes_reuses_and_bounds() {
        #[derive(Serialize)]
        struct CachedWrapper<'a> {
            #[serde(serialize_with = "serialize_profile_compact")]
            history: &'a HistorySnapshot,
        }

        #[derive(Serialize)]
        struct PlainWrapper<'a> {
            history: &'a HistorySnapshot,
        }

        let encode_cached = |snap: &HistorySnapshot| {
            with_compact_chunk_cache(|| {
                serde_json::to_vec(&CachedWrapper { history: snap }).unwrap()
            })
        };
        let encode_plain = |snap: &HistorySnapshot| {
            serde_json::to_vec(&PlainWrapper { history: snap }).unwrap()
        };

        let len = HISTORY_CACHE_MIN_ENTRIES + HISTORY_CHUNK_SIZE + 5;
        let mut model: Vec<HistoryEntry> = (0..len).map(entry).collect();
        for idx in [0, 1, HISTORY_CHUNK_SIZE - 1, HISTORY_CHUNK_SIZE, len - 1] {
            model[idx].title = format!(
                "ğüşıöçĞÜŞİÖÇ \"q\" \\ \\n \t\nline2\r\n\u{0008}\u{001f}\u{2028}\u{2029} 🦊 {idx}"
            );
            model[idx].url = format!("https://example.test/{idx}?a=1&b=ğ\u{2028}x");
        }
        let s0 = HistorySnapshot::from_slice(&model);
        let tail_idx = s0.chunk_count() - 1;

        // First worker pass renders normally without populating cache.
        let expected0 = encode_plain(&s0);
        assert_eq!(encode_cached(&s0), expected0);
        assert!(!s0.chunk_cache_evaluated(0));
        assert!(!s0.chunk_cache_evaluated(tail_idx));

        // Second pass populates full chunks only; partial tail stays uncached.
        assert_eq!(encode_cached(&s0), expected0);
        assert!(s0.chunk_is_cached(0));
        assert!(s0.chunk_is_cached(1));
        assert!(!s0.chunk_cache_evaluated(tail_idx));
        let cached0_ptr = s0.chunk_cache_ptr(0).unwrap();

        // Unchanged snapshot reuses cached chunk fragments with identical bytes.
        assert_eq!(encode_cached(&s0), expected0);
        assert_eq!(s0.chunk_cache_ptr(0), Some(cached0_ptr));

        // Front eviction preserves chunk 0 cache pointer and reuses entries 1..128.
        let next = entry(len);
        let s1 = s0.apply_single_append(1, &next).unwrap();
        model.remove(0);
        model.push(next);
        assert_eq!(s1.first_offset(), 1);
        assert!(s0.chunk_ptr_eq(0, &s1, 0));
        assert_eq!(s1.chunk_cache_ptr(0), Some(cached0_ptr));
        assert_eq!(encode_cached(&s1), encode_plain(&s1));
        assert!(!s1.chunk_cache_evaluated(tail_idx));

        // Normal HistorySnapshot Serialize outside worker scope stays exact.
        assert_eq!(
            serde_json::to_string_pretty(&s1).unwrap(),
            serde_json::to_string_pretty(&model).unwrap()
        );
        assert_eq!(
            serde_json::to_string(&s1).unwrap(),
            serde_json::to_string(&model).unwrap()
        );
        assert_eq!(
            serde_json::to_vec_pretty(&CachedWrapper { history: &s1 }).unwrap(),
            serde_json::to_vec_pretty(&PlainWrapper { history: &s1 }).unwrap()
        );

        // Small histories bypass the cache even across repeated saves.
        let small = HistorySnapshot::from_slice(&model[..HISTORY_CACHE_MIN_ENTRIES - 1]);
        let small_expected = encode_plain(&small);
        for _ in 0..3 {
            assert_eq!(encode_cached(&small), small_expected);
        }
        assert!(!small.chunk_cache_evaluated(0));
        assert_eq!(
            serde_json::to_vec_pretty(&CachedWrapper { history: &small }).unwrap(),
            serde_json::to_vec_pretty(&PlainWrapper { history: &small }).unwrap()
        );

        // Memory bounds skip oversized entry strings (chunk 0) and oversized chunks (chunk 1).
        let mut bounded_model: Vec<HistoryEntry> = (0..len).map(entry).collect();
        bounded_model[3].title = "x".repeat(HISTORY_CACHE_MAX_ENTRY_STR_BYTES + 1);
        for e in &mut bounded_model[HISTORY_CHUNK_SIZE..HISTORY_CHUNK_SIZE * 2] {
            e.title = "y".repeat(1100);
        }
        let bounded = HistorySnapshot::from_slice(&bounded_model);
        let bounded_expected = encode_plain(&bounded);
        assert_eq!(encode_cached(&bounded), bounded_expected);
        assert_eq!(encode_cached(&bounded), bounded_expected);
        assert!(bounded.chunk_cache_evaluated(0));
        assert!(!bounded.chunk_is_cached(0));
        assert!(bounded.chunk_cache_evaluated(1));
        assert!(!bounded.chunk_is_cached(1));
        assert!(bounded.chunk_is_cached(2));
    }
}
