import fs from 'node:fs';
import vm from 'node:vm';
import assert from 'node:assert/strict';

const rs = fs.readFileSync(new URL('../src/media_controls.rs', import.meta.url), 'utf8');
const fnIdx = rs.indexOf('pub fn media_controls_script()');
assert.ok(fnIdx >= 0, 'media_controls_script not found');
const startMarker = 'r#"';
const endMarker = '"#\r\n}';
const endMarkerLf = '"#\n}';
const sIdx = rs.indexOf(startMarker, fnIdx);
assert.ok(sIdx >= 0, 'raw string start not found');
let eIdx = rs.indexOf(endMarker, sIdx + startMarker.length);
if (eIdx < 0) eIdx = rs.indexOf(endMarkerLf, sIdx + startMarker.length);
assert.ok(eIdx >= 0, 'raw string end not found');
const script = rs.slice(sIdx + startMarker.length, eIdx);

function makeHarness() {
  let now = 0;
  let nextTimerId = 1;
  const timers = new Map();
  const docListeners = new Map();
  const winListeners = new Map();
  const messages = [];

  function addListener(map, type, fn) {
    if (!map.has(type)) map.set(type, new Set());
    map.get(type).add(fn);
  }
  function removeListener(map, type, fn) {
    const s = map.get(type);
    if (s) s.delete(fn);
  }
  function dispatch(map, type, event) {
    const s = map.get(type);
    if (!s) return;
    for (const fn of Array.from(s)) fn(event);
  }
  function listenerCount(type) {
    return docListeners.get(type)?.size || 0;
  }

  class MockMutationObserver {
    constructor(cb) { this.cb = cb; this.active = false; }
    observe() { this.active = true; }
    disconnect() { this.active = false; }
  }

  const document = {
    title: 'Test Page',
    documentElement: {},
    pictureInPictureEnabled: true,
    pictureInPictureElement: null,
    __oxiMutedMedia: new WeakSet(),
    addEventListener: (t, fn) => addListener(docListeners, t, fn),
    removeEventListener: (t, fn) => removeListener(docListeners, t, fn),
    exitPictureInPicture: () => {
      document.pictureInPictureElement = null;
      return Promise.resolve();
    },
    querySelectorAll: () => allMedia,
  };
  const allMedia = [];
  const window = {
    top: null,
    location: { href: 'https://video.example/watch' },
    navigator: { mediaSession: { metadata: { title: 'Doc Video', artist: 'Test Artist' } } },
    ipc: { postMessage: (s) => messages.push(JSON.parse(s)) },
    document,
    performance: { now: () => now },
    Date: { now: () => now },
    Math,
    JSON,
    Number,
    String,
    WeakMap,
    Map,
    isFinite,
    MutationObserver: MockMutationObserver,
    addEventListener: (t, fn) => addListener(winListeners, t, fn),
    removeEventListener: (t, fn) => removeListener(winListeners, t, fn),
    setTimeout: (fn, delay) => {
      const id = nextTimerId++;
      timers.set(id, { id, at: now + Math.max(0, Number(delay) || 0), fn });
      return id;
    },
    clearTimeout: (id) => {
      timers.delete(id);
    },
  };
  window.window = window;
  window.top = window;

  const ctx = vm.createContext(window);
  vm.runInContext(script, ctx);

  function advanceBy(ms) {
    const target = now + ms;
    while (true) {
      let next = null;
      for (const t of timers.values()) {
        if (t.at <= target && (!next || t.at < next.at || (t.at === next.at && t.id < next.id))) {
          next = t;
        }
      }
      if (!next) break;
      timers.delete(next.id);
      now = next.at;
      next.fn();
    }
    now = target;
  }

  function makeMedia(tag, opts = {}) {
    let ranges = opts.ranges || [[0, 120]];
    const el = {
      tagName: tag.toUpperCase(),
      isConnected: true,
      paused: opts.paused ?? false,
      ended: false,
      muted: opts.muted ?? false,
      volume: opts.volume ?? 1,
      playbackRate: opts.playbackRate ?? 1,
      duration: opts.duration ?? 120,
      currentTime: opts.currentTime ?? 0,
      disablePictureInPicture: opts.disablePip ?? false,
      playCalls: 0,
      pauseCalls: 0,
      seekableReads: 0,
      get seekable() {
        el.seekableReads += 1;
        return {
          get length() { return ranges.length; },
          start: (i) => ranges[i][0],
          end: (i) => ranges[i][1],
        };
      },
      setRanges(r) { ranges = r; },
      getAttribute: (name) => (opts.attrs && opts.attrs[name]) || '',
      play() {
        el.playCalls += 1;
        el.paused = false;
        return Promise.resolve();
      },
      pause() {
        el.pauseCalls += 1;
        el.paused = true;
      },
      requestPictureInPicture() {
        document.pictureInPictureElement = el;
        dispatch(docListeners, 'enterpictureinpicture', { target: el });
        return Promise.resolve();
      },
    };
    allMedia.push(el);
    return el;
  }

  return {
    window, document, messages, timers, listenerCount,
    dispatchDoc: (t, ev) => dispatch(docListeners, t, ev),
    dispatchWin: (t, ev) => dispatch(winListeners, t, ev),
    advanceBy,
    getNow: () => now,
    makeMedia,
    clearMessages: () => { messages.length = 0; },
    posMessages: () => messages.filter((m) => m.kind === 'media-position'),
    stateMessages: () => messages.filter((m) => m.kind === 'media-state'),
    resultMessages: () => messages.filter((m) => m.kind === 'media-action-result'),
  };
}

// 1. Closed panel emits ZERO media-position IPC and does not attach timeupdate.
{
  const h = makeHarness();
  const v = h.makeMedia('video', { duration: 120, currentTime: 5 });
  h.dispatchDoc('play', { target: v });
  assert.equal(h.listenerCount('timeupdate'), 0, 'timeupdate must stay detached when closed');
  const states = h.stateMessages();
  assert.equal(states.length, 1);
  assert.equal(states[0].artist, 'Test Artist');
  assert.equal(states[0].duration_ms, 120000);
  assert.equal(states[0].is_live, false);
  assert.equal('position_ms' in states[0], false, 'media-state must not carry position_ms');
  const docId = states[0].doc_id;
  const mediaId = states[0].media_id;
  for (let i = 0; i < 100; i++) {
    v.currentTime = i;
    h.dispatchDoc('timeupdate', { target: v });
    h.advanceBy(100);
  }
  assert.equal(h.posMessages().length, 0, 'closed panel must emit 0 position IPC');

  // Segment seekable growth on closed panel produces 0 extra media-state IPC
  // and does NOT read el.seekable before signature dedup (Finding 8).
  const readsBeforeDedup = v.seekableReads;
  v.setRanges([[0, 30]]);
  h.dispatchDoc('durationchange', { target: v });
  assert.equal(h.stateMessages().length, 1);
  assert.equal(v.seekableReads, readsBeforeDedup, 'deduped reportElement must not read el.seekable');

  // 2. Open panel + subscribe -> <=2 Hz even with burst timeupdate AND renewal spam!
  h.clearMessages();
  h.window.__oxiMediaPositionSub(docId, mediaId, 1, 4000);
  assert.equal(h.listenerCount('timeupdate'), 1);
  assert.equal(h.posMessages().length, 1, 'initial position sent immediately');
  for (let step = 1; step <= 20; step++) {
    h.advanceBy(50);
    v.currentTime = step * 0.5;
    h.dispatchDoc('timeupdate', { target: v });
    // Spam renewals every 50ms!
    h.window.__oxiMediaPositionSub(docId, mediaId, 1, 4000);
  }
  // Over 1000ms elapsed (t=0..1000): at most 3 messages (t=0, t=500, t=1000)!
  const sent = h.posMessages();
  assert.ok(sent.length <= 3, `expected <=3 pos updates in 1000ms even with renewal spam, got ${sent.length}`);
  assert.ok(sent.length >= 2, `expected trailing updates, got ${sent.length}`);

  // 3. Rapid subscription switch (subId 2 -> 3 -> 4 inside 300ms) STILL obeys <=2 Hz!
  h.clearMessages();
  h.advanceBy(100);
  v.currentTime = 40;
  h.window.__oxiMediaPositionSub(docId, mediaId, 2, 4000);
  h.advanceBy(100);
  v.currentTime = 41;
  h.window.__oxiMediaPositionSub(docId, mediaId, 3, 4000);
  h.advanceBy(100);
  v.currentTime = 42;
  h.window.__oxiMediaPositionSub(docId, mediaId, 4, 4000);
  assert.equal(h.posMessages().length, 0, 'must not exceed 2Hz during rapid sub switches');
  h.advanceBy(250);
  assert.equal(h.posMessages().length, 1, 'trailing update delivers latest sub after 500ms');
  assert.equal(h.posMessages()[0].sub_id, 4);

  // 4. Stale unsub does NOT cancel active sub; real unsub detaches listeners & stops IPC.
  h.clearMessages();
  h.window.__oxiMediaPositionUnsub(docId, mediaId, 999);
  assert.equal(h.listenerCount('timeupdate'), 1, 'stale unsub must be ignored');
  h.window.__oxiMediaPositionUnsub(docId, mediaId, 4);
  assert.equal(h.listenerCount('timeupdate'), 0, 'unsubscribe must detach timeupdate');
  v.currentTime = 50;
  h.advanceBy(1000);
  h.dispatchDoc('timeupdate', { target: v });
  assert.equal(h.posMessages().length, 0);

  // 5. Lost unsubscribe -> TTL expiry auto-stops position IPC!
  h.clearMessages();
  h.window.__oxiMediaPositionSub(docId, mediaId, 5, 2000);
  assert.equal(h.posMessages().length, 1);
  h.advanceBy(2100);
  assert.equal(h.listenerCount('timeupdate'), 0, 'expiry must detach listeners');
  v.currentTime = 60;
  h.dispatchDoc('timeupdate', { target: v });
  assert.equal(h.posMessages().length, 1, 'no position IPC allowed after TTL expiry');

  // 6. Seekable gaps clamping (absolute and relative).
  v.setRanges([[0, 10], [30, 60]]);
  v.currentTime = 5;
  h.clearMessages();
  h.window.__oxiMediaAction(docId, mediaId, 'seek-to', 15000);
  assert.equal(v.currentTime, 10);
  h.window.__oxiMediaAction(docId, mediaId, 'seek-to', 25000);
  assert.equal(v.currentTime, 30);
  v.currentTime = 5;
  h.window.__oxiMediaAction(docId, mediaId, 'seek-by', 10000);
  assert.equal(v.currentTime, 10);
  h.window.__oxiMediaAction(docId, mediaId, 'seek-by', 10000);
  assert.equal(v.currentTime, 30);
  h.window.__oxiMediaAction(docId, mediaId, 'seek-by', -10000);
  assert.equal(v.currentTime, 10);
  v.currentTime = 35;
  h.window.__oxiMediaAction(docId, mediaId, 'seek-by', -10000);
  assert.equal(v.currentTime, 30);

  // 7. Invalid numeric values rejected.
  h.clearMessages();
  for (const [act, val] of [
    ['seek-by', 5000],
    ['seek-by', NaN],
    ['seek-by', Infinity],
    ['seek-by', 10000.5],
    ['seek-to', -1],
    ['seek-to', Infinity],
    ['seek-to', '1000'],
    ['set-volume', -1],
    ['set-volume', 101],
    ['set-volume', 50.5],
    ['set-rate', 50],
    ['set-rate', 110],
    ['set-rate', 250],
    ['set-rate', Infinity],
  ]) {
    h.window.__oxiMediaAction(docId, mediaId, act, val);
  }
  const results = h.resultMessages();
  assert.equal(results.length, 14);
  assert.ok(results.every((r) => !r.ok && r.reason === 'unsupported'), 'all invalid numeric commands rejected');

  // 8. Zero volume preserves lastVolume for unmute; set-volume > 0 unmutes & clears __oxiMutedMedia.
  v.volume = 0.5;
  v.muted = true;
  h.document.__oxiMutedMedia.add(v);
  h.window.__oxiMediaAction(docId, mediaId, 'set-volume', 0);
  assert.equal(v.volume, 0);
  h.window.__oxiMediaAction(docId, mediaId, 'unmute');
  assert.equal(v.muted, false);
  assert.equal(v.volume, 0.5, 'unmute after zero volume must restore last non-zero volume');
  v.muted = true;
  h.document.__oxiMutedMedia.add(v);
  h.window.__oxiMediaAction(docId, mediaId, 'set-volume', 70);
  assert.equal(v.volume, 0.7);
  assert.equal(v.muted, false);
  assert.equal(h.document.__oxiMutedMedia.has(v), false);

  // 9. Valid rate change works; no extra play() calls during mute/volume/rate/seek/PiP.
  assert.equal(v.playCalls, 0);
  h.window.__oxiMediaAction(docId, mediaId, 'set-rate', 150);
  assert.equal(v.playbackRate, 1.5);
  assert.equal(v.playCalls, 0);

  // 10. Stale doc_id rejected after pageshow(persisted).
  h.clearMessages();
  h.dispatchWin('pagehide', {});
  h.dispatchWin('pageshow', { persisted: true });
  const newState = h.stateMessages().find((m) => m.event === 'update');
  assert.ok(newState && newState.doc_id !== docId, 'pageshow(persisted) rotates docId');
  h.clearMessages();
  h.window.__oxiMediaAction(docId, mediaId, 'set-rate', 100);
  assert.equal(h.resultMessages()[0].ok, false);
  assert.equal(h.resultMessages()[0].reason, 'not-found');
}

// 11. Live stream & unknown duration rules.
{
  const h = makeHarness();
  const live = h.makeMedia('video', { duration: Infinity, ranges: [] });
  h.dispatchDoc('play', { target: live });
  const st = h.stateMessages()[0];
  assert.equal(st.is_live, true);
  assert.equal(st.duration_ms, null);
  h.clearMessages();
  h.window.__oxiMediaAction(st.doc_id, st.media_id, 'seek-to', 1000);
  h.window.__oxiMediaAction(st.doc_id, st.media_id, 'seek-by', -10000);
  h.window.__oxiMediaAction(st.doc_id, st.media_id, 'set-rate', 125);
  assert.ok(h.resultMessages().every((r) => !r.ok && r.reason === 'unsupported'));

  // Live DVR allows seek-by inside seekable window while still denying seek-to and set-rate.
  live.setRanges([[100, 200]]);
  live.currentTime = 150;
  h.clearMessages();
  h.window.__oxiMediaAction(st.doc_id, st.media_id, 'seek-by', -10000);
  assert.equal(live.currentTime, 140);
  assert.equal(h.resultMessages()[0].ok, true);

  // Unknown duration (NaN) denies seek-to.
  const unk = h.makeMedia('audio', { duration: NaN, ranges: [[0, 30]], currentTime: 10 });
  h.dispatchDoc('play', { target: unk });
  const st2 = h.stateMessages().find((m) => m.media_kind === 'audio');
  assert.equal(st2.is_live, false);
  assert.equal(st2.duration_ms, null);
  h.clearMessages();
  h.window.__oxiMediaAction(st2.doc_id, st2.media_id, 'seek-to', 5000);
  assert.equal(h.resultMessages()[0].ok, false);
  assert.equal(h.resultMessages()[0].reason, 'unsupported');
}

// 12. 20 rapid switches + PiP + eviction respects subscribed paused player.
{
  const h = makeHarness();
  const v1 = h.makeMedia('video', { duration: 120, currentTime: 10 });
  h.dispatchDoc('play', { target: v1 });
  const s1 = h.stateMessages()[0];
  v1.pause();
  h.dispatchDoc('pause', { target: v1 });
  h.window.__oxiMediaPositionSub(s1.doc_id, s1.media_id, 1, 4000);
  // Add 16 more paused-after-play elements -> v1 (subscribed) must NOT be evicted first!
  for (let i = 0; i < 16; i++) {
    const el = h.makeMedia('video', { duration: 60 });
    h.dispatchDoc('play', { target: el });
    el.pause();
    h.dispatchDoc('pause', { target: el });
  }
  assert.equal(h.listenerCount('timeupdate'), 1, 'subscribed paused player survived eviction');
  h.clearMessages();
  h.window.__oxiMediaAction(s1.doc_id, s1.media_id, 'seek-to', 20000);
  assert.equal(v1.currentTime, 20);
  assert.equal(h.resultMessages()[0].ok, true);
}

console.log('ALL_JS_MEDIA_TESTS_PASSED');
