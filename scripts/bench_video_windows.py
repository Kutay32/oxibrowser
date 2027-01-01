"""Reusable Windows video benchmark runner for OxiBrowser (Phase 48 -> Phase 52).

Self-contained under scripts/ (zero imports from target/). Uses:
- Isolated non-interactive Win32 desktop (`CreateDesktopW`) so user windows are never touched.
- Fresh isolated synthetic profile per run (`OXIBROWSER_PROFILE_DIR`, `OXIBROWSER_OFFLINE=1`).
- Loopback-only HTTP Range fixture server (`127.0.0.1:0`) and proxy bypass.
- Owned process-tree resource sampling (`scripts/video_bench_resources.ps1`).
- Separate segments for normal, fullscreen, pip, hidden, and 20-switch stress (when bg > 0).
- Separate cold startup, cold first frame (Phase 48 equivalent), and warm first frame probe.
- Alternating baseline/candidate matrix mode with median, IQR, paired deltas, and raw logs.
"""

from __future__ import annotations

import argparse
from contextlib import ExitStack
import ctypes
from ctypes import wintypes
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import mimetypes
import os
from pathlib import Path
import platform
import re
import shutil
import socket
import subprocess
import sys
import threading
import time
from typing import Any
from urllib.request import ProxyHandler, build_opener
from uuid import uuid4

import websockets
from websockets.exceptions import ConnectionClosed
from websockets.sync.client import connect

SCRIPT_DIR = Path(__file__).resolve().parent
REPO_ROOT = SCRIPT_DIR.parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

from video_bench_summarize import aggregate_matrix, render_markdown, summarize_run  # noqa: E402


HTTP = build_opener(ProxyHandler({}))
RESOURCES_SCRIPT = SCRIPT_DIR / "video_bench_resources.ps1"
DEFAULT_OUT_DIR = REPO_ROOT / "target" / "phase52" / "runs"
AUDIO_VERIFICATION_DEFAULT = {
    "status": "not_measured",
    "reason": "System audio output / dual-audio loopback capture is not implemented in this runner.",
}

PAGE = b'''<!doctype html><meta charset="utf-8"><title>Faz 52 Synthetic Video</title>
<link rel="icon" href="data:,"><style>body{background:#222;color:white;margin:0}video{width:100vw;height:90vh}</style>
<video src="/fixture.mp4" preload="auto" controls playsinline></video>
<script>
const v = document.querySelector('video');
const events = [];
for (const name of ['play','playing','pause','waiting','stalled','ended','error','seeking','seeked','enterpictureinpicture','leavepictureinpicture']) {
  v.addEventListener(name, () => events.push({name, t:performance.now(), media:v.currentTime, visibility:document.visibilityState}));
}
for (const name of ['fullscreenchange','visibilitychange']) {
  document.addEventListener(name, () => events.push({name, t:performance.now(), media:v.currentTime, visibility:document.visibilityState}));
}
let firstFrame = null, firstFrameArrived = null, firstFrameMediaTime = null, presented = 0;
function frame(now, metadata) {
  if (firstFrame === null) {
    firstFrame = now;
    firstFrameArrived = performance.now();
    firstFrameMediaTime = metadata.mediaTime;
  }
  presented = metadata.presentedFrames;
  v.requestVideoFrameCallback(frame);
}
function start() {
  const started = performance.now();
  const firstPlaying = new Promise(resolve => v.addEventListener('playing', () => resolve(performance.now()), {once:true}));
  v.requestVideoFrameCallback(frame);
  v.volume = 0.05;
  return v.play().then(() => firstPlaying).then(playing => ({started, playing, playMs:playing-started}));
}
function canPlayProbe() {
  return {
    mp4AvcBaseline: v.canPlayType('video/mp4; codecs="avc1.42E01E, mp4a.40.2"'),
    mp4AvcHigh: v.canPlayType('video/mp4; codecs="avc1.640033, mp4a.40.2"'),
    mp4Generic: v.canPlayType('video/mp4'),
    width: v.videoWidth,
    height: v.videoHeight,
    duration: Number.isFinite(v.duration) ? v.duration : null,
    ready: v.readyState,
    error: v.error ? {code: v.error.code, message: v.error.message} : null,
  };
}
async function warmProbe() {
  v.pause();
  if (Math.abs(v.currentTime) > 0.001) {
    const seekDone = new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error('seek_timeout')), 5000);
      v.addEventListener('seeked', () => { clearTimeout(timer); resolve(); }, {once:true});
    });
    v.currentTime = 0;
    await seekDone;
  }
  await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  const baseMedia = v.currentTime;
  const firstPlaying = new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('warm_playing_timeout')), 5000);
    v.addEventListener('playing', () => { clearTimeout(timer); resolve(performance.now()); }, {once:true});
  });
  const started = performance.now();
  const playPromise = v.play();
  const firstWarmFrame = new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new Error('warm_frame_timeout')), 5000);
    function waitFrame(now, metadata) {
      const arrived = performance.now();
      if (metadata.mediaTime > baseMedia) {
        clearTimeout(timer);
        resolve({now, arrived, mediaTime: metadata.mediaTime, presentedFrames: metadata.presentedFrames});
        return;
      }
      v.requestVideoFrameCallback(waitFrame);
    }
    v.requestVideoFrameCallback(waitFrame);
  });
  await playPromise;
  const playing = await firstPlaying;
  const frameInfo = await firstWarmFrame;
  const arrivedMs = frameInfo.arrived - started;
  const callbackNowMs = frameInfo.now - started;
  return {
    started,
    playing,
    baseMedia,
    warmFirstFrame: frameInfo.arrived,
    warmFirstFrameCallbackNow: frameInfo.now,
    warmFrameMediaTime: frameInfo.mediaTime,
    warmPlayMs: playing - started,
    warmFirstFrameMs: arrivedMs,
    warm_playing_ms: playing - started,
    warm_first_frame_ms: arrivedMs,
    warm_first_frame_callback_now_ms: callbackNowMs,
  };
}
function snapshot() {
  const q = v.getVideoPlaybackQuality();
  return {
    t:performance.now(), media:v.currentTime, duration:Number.isFinite(v.duration) ? v.duration : null,
    ready:v.readyState, paused:v.paused, ended:v.ended,
    width:v.videoWidth, height:v.videoHeight, total:q.totalVideoFrames, dropped:q.droppedVideoFrames,
    decoded:v.webkitDecodedFrameCount, presented, firstFrame, firstFrameArrived, firstFrameMediaTime,
    hidden:document.hidden,
    focus:document.hasFocus(), fullscreen:!!document.fullscreenElement, pip:!!document.pictureInPictureElement,
    pipEnabled:document.pictureInPictureEnabled, muted:v.muted, volume:v.volume,
    playerCount:document.querySelectorAll('audio,video').length,
    error:v.error ? {code: v.error.code, message: v.error.message} : null,
  };
}
</script>'''


# Win32 bindings (isolated non-interactive desktop + process lifecycle).
USER32 = ctypes.WinDLL("user32", use_last_error=True)
KERNEL32 = ctypes.WinDLL("kernel32", use_last_error=True)

USER32.CreateDesktopW.argtypes = (
    wintypes.LPCWSTR, wintypes.LPCWSTR, ctypes.c_void_p,
    wintypes.DWORD, wintypes.DWORD, ctypes.c_void_p,
)
USER32.CreateDesktopW.restype = wintypes.HANDLE
USER32.CloseDesktop.argtypes = (wintypes.HANDLE,)

TH32CS_SNAPPROCESS = 0x00000002
PROCESS_TERMINATE = 0x0001
PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
MAX_PATH = 260


class StartupInfoW(ctypes.Structure):
    _fields_ = [
        ("cb", wintypes.DWORD),
        ("lpReserved", wintypes.LPWSTR),
        ("lpDesktop", wintypes.LPWSTR),
        ("lpTitle", wintypes.LPWSTR),
        ("dwX", wintypes.DWORD),
        ("dwY", wintypes.DWORD),
        ("dwXSize", wintypes.DWORD),
        ("dwYSize", wintypes.DWORD),
        ("dwXCountChars", wintypes.DWORD),
        ("dwYCountChars", wintypes.DWORD),
        ("dwFillAttribute", wintypes.DWORD),
        ("dwFlags", wintypes.DWORD),
        ("wShowWindow", wintypes.WORD),
        ("cbReserved2", wintypes.WORD),
        ("lpReserved2", ctypes.c_void_p),
        ("hStdInput", wintypes.HANDLE),
        ("hStdOutput", wintypes.HANDLE),
        ("hStdError", wintypes.HANDLE),
    ]


class ProcessInfo(ctypes.Structure):
    _fields_ = [
        ("hProcess", wintypes.HANDLE),
        ("hThread", wintypes.HANDLE),
        ("dwProcessId", wintypes.DWORD),
        ("dwThreadId", wintypes.DWORD),
    ]


class ProcessEntry32W(ctypes.Structure):
    _fields_ = [
        ("dwSize", wintypes.DWORD),
        ("cntUsage", wintypes.DWORD),
        ("th32ProcessID", wintypes.DWORD),
        ("th32DefaultHeapID", ctypes.c_size_t),
        ("th32ModuleID", wintypes.DWORD),
        ("cntThreads", wintypes.DWORD),
        ("th32ParentProcessID", wintypes.DWORD),
        ("pcPriClassBase", ctypes.c_long),
        ("dwFlags", wintypes.DWORD),
        ("szExeFile", wintypes.WCHAR * MAX_PATH),
    ]


class FileTime(ctypes.Structure):
    _fields_ = [("dwLowDateTime", wintypes.DWORD), ("dwHighDateTime", wintypes.DWORD)]


KERNEL32.CreateProcessW.argtypes = (
    wintypes.LPCWSTR, wintypes.LPWSTR, ctypes.c_void_p, ctypes.c_void_p,
    wintypes.BOOL, wintypes.DWORD, ctypes.c_void_p, wintypes.LPCWSTR,
    ctypes.POINTER(StartupInfoW), ctypes.POINTER(ProcessInfo),
)
KERNEL32.WaitForSingleObject.argtypes = (wintypes.HANDLE, wintypes.DWORD)
KERNEL32.WaitForSingleObject.restype = wintypes.DWORD
KERNEL32.GetExitCodeProcess.argtypes = (wintypes.HANDLE, ctypes.POINTER(wintypes.DWORD))
KERNEL32.TerminateProcess.argtypes = (wintypes.HANDLE, wintypes.UINT)
KERNEL32.CloseHandle.argtypes = (wintypes.HANDLE,)
KERNEL32.CreateToolhelp32Snapshot.argtypes = (wintypes.DWORD, wintypes.DWORD)
KERNEL32.CreateToolhelp32Snapshot.restype = wintypes.HANDLE
KERNEL32.Process32FirstW.argtypes = (wintypes.HANDLE, ctypes.POINTER(ProcessEntry32W))
KERNEL32.Process32NextW.argtypes = (wintypes.HANDLE, ctypes.POINTER(ProcessEntry32W))
KERNEL32.OpenProcess.argtypes = (wintypes.DWORD, wintypes.BOOL, wintypes.DWORD)
KERNEL32.OpenProcess.restype = wintypes.HANDLE
KERNEL32.GetProcessTimes.argtypes = (
    wintypes.HANDLE,
    ctypes.POINTER(FileTime),
    ctypes.POINTER(FileTime),
    ctypes.POINTER(FileTime),
    ctypes.POINTER(FileTime),
)


def _check(result: Any) -> Any:
    if not result:
        raise ctypes.WinError(ctypes.get_last_error())
    return result


def _filetime_u64(ft: FileTime) -> int:
    return (int(ft.dwHighDateTime) << 32) | int(ft.dwLowDateTime)


def _process_creation_time(pid: int) -> int | None:
    handle = KERNEL32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
    if not handle:
        return None
    try:
        ct, et, kt, ut = FileTime(), FileTime(), FileTime(), FileTime()
        if not KERNEL32.GetProcessTimes(handle, ctypes.byref(ct), ctypes.byref(et), ctypes.byref(kt), ctypes.byref(ut)):
            return None
        return _filetime_u64(ct)
    finally:
        KERNEL32.CloseHandle(handle)


def snapshot_owned_children(roots: dict[int, int]) -> dict[int, int]:
    """Return {pid: creation_filetime} for all descendant processes of verified roots.

    Validates child creation_time >= parent creation_time to resist PID reuse.
    """
    if not roots:
        return {}
    snap = KERNEL32.CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
    if not snap or snap == wintypes.HANDLE(-1).value:
        return {}
    entries: list[tuple[int, int]] = []
    try:
        pe = ProcessEntry32W()
        pe.dwSize = ctypes.sizeof(pe)
        if KERNEL32.Process32FirstW(snap, ctypes.byref(pe)):
            while True:
                entries.append((int(pe.th32ProcessID), int(pe.th32ParentProcessID)))
                if not KERNEL32.Process32NextW(snap, ctypes.byref(pe)):
                    break
    finally:
        KERNEL32.CloseHandle(snap)

    owned: dict[int, int] = {}
    for rpid, rct in roots.items():
        if _process_creation_time(rpid) == rct:
            owned[rpid] = rct
    added = True
    while added:
        added = False
        for pid, ppid in entries:
            if pid in owned or ppid not in owned:
                continue
            ctime = _process_creation_time(pid)
            if ctime is None or ctime < owned[ppid]:
                continue
            owned[pid] = ctime
            added = True
    return {pid: ct for pid, ct in owned.items() if pid not in roots}


def cleanup_owned_children(known_children: dict[int, int], wait_seconds: float = 2.0) -> None:
    if not known_children:
        return
    # Expand any surviving grandchildren from verified known parents before terminating.
    extra = snapshot_owned_children(known_children)
    all_children = {**known_children, **extra}
    deadline = time.perf_counter() + wait_seconds
    while time.perf_counter() < deadline:
        alive = {pid: ct for pid, ct in all_children.items() if _process_creation_time(pid) == ct}
        if not alive:
            return
        time.sleep(0.1)
    for pid, ct in all_children.items():
        if _process_creation_time(pid) != ct:
            continue
        handle = KERNEL32.OpenProcess(PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
        if not handle:
            continue
        try:
            c2, e2, k2, u2 = FileTime(), FileTime(), FileTime(), FileTime()
            if KERNEL32.GetProcessTimes(handle, ctypes.byref(c2), ctypes.byref(e2), ctypes.byref(k2), ctypes.byref(u2)):
                if _filetime_u64(c2) == ct:
                    KERNEL32.TerminateProcess(handle, 1)
        finally:
            KERNEL32.CloseHandle(handle)


class IsolatedProcess:
    def __init__(self, info: ProcessInfo):
        self.handle = info.hProcess
        self.pid = info.dwProcessId
        self.thread = info.dwThreadId
        self.creation_time = _process_creation_time(self.pid)
        self.known_children: dict[int, int] = {}
        _check(KERNEL32.CloseHandle(info.hThread))

    def record_children(self) -> None:
        roots: dict[int, int] = {}
        if self.creation_time is not None:
            roots[self.pid] = self.creation_time
        roots.update(self.known_children)
        if roots:
            self.known_children.update(snapshot_owned_children(roots))

    def poll(self) -> int | None:
        if KERNEL32.WaitForSingleObject(self.handle, 0) == 258:
            return None
        result = wintypes.DWORD()
        _check(KERNEL32.GetExitCodeProcess(self.handle, ctypes.byref(result)))
        return int(result.value)

    def close(self) -> None:
        try:
            self.record_children()
            if self.poll() is None:
                _check(KERNEL32.TerminateProcess(self.handle, 1))
                if KERNEL32.WaitForSingleObject(self.handle, 10000) == 258:
                    raise TimeoutError("isolated browser did not terminate")
        finally:
            KERNEL32.CloseHandle(self.handle)
            cleanup_owned_children(self.known_children)


def launch(exe: Path, environment: dict[str, str], work_dir: Path) -> tuple[IsolatedProcess, Any]:
    name = "OxiPhase52-" + uuid4().hex
    desktop = _check(USER32.CreateDesktopW(name, None, None, 0, 0x000F01FF, None))
    startup = StartupInfoW()
    startup.cb = ctypes.sizeof(startup)
    startup.lpDesktop = "WinSta0\\" + name
    info = ProcessInfo()
    command_line = ctypes.create_unicode_buffer(f'"{exe}"')
    env_block = ctypes.create_unicode_buffer(
        "\0".join(
            f"{key}={value}"
            for key, value in sorted(environment.items(), key=lambda kv: kv[0].upper())
        )
        + "\0"
    )
    try:
        _check(
            KERNEL32.CreateProcessW(
                str(exe),
                command_line,
                None,
                None,
                False,
                0x400,
                env_block,
                str(work_dir),
                ctypes.byref(startup),
                ctypes.byref(info),
            )
        )
        return IsolatedProcess(info), desktop
    except BaseException:
        USER32.CloseDesktop(desktop)
        raise


class FixtureServer(ThreadingHTTPServer):
    fixture: Path

    def handle_error(self, request: Any, client_address: Any) -> None:
        if not isinstance(sys.exception(), (ConnectionResetError, ConnectionAbortedError, BrokenPipeError)):
            super().handle_error(request, client_address)


class FixtureHandler(BaseHTTPRequestHandler):
    def log_message(self, *_: Any) -> None:
        pass

    def do_GET(self) -> None:
        self.respond(True)

    def do_HEAD(self) -> None:
        self.respond(False)

    def respond(self, send_body: bool) -> None:
        if self.path == "/video":
            body = PAGE
        elif self.path.startswith("/tab/"):
            tab = int(self.path.rsplit("/", 1)[1])
            body = f'<!doctype html><title>Faz 52 tab {tab}</title><input autofocus><body>Yerel sekme {tab}'.encode()
        elif self.path == "/fixture.mp4":
            self.send_video(send_body)
            return
        else:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        if send_body:
            self.wfile.write(body)

    def send_video(self, send_body: bool) -> None:
        size = self.server.fixture.stat().st_size  # type: ignore[attr-defined]
        byte_range = re.fullmatch(r"bytes=(\d+)-(\d*)", self.headers.get("Range", ""))
        start = int(byte_range[1]) if byte_range else 0
        stop = min(int(byte_range[2]), size - 1) if byte_range and byte_range[2] else size - 1
        if start > stop or start >= size:
            self.send_error(416)
            return
        self.send_response(206 if byte_range else 200)
        self.send_header("Content-Type", mimetypes.guess_type("fixture.mp4")[0] or "video/mp4")
        self.send_header("Content-Length", str(stop - start + 1))
        self.send_header("Accept-Ranges", "bytes")
        if byte_range:
            self.send_header("Content-Range", f"bytes {start}-{stop}/{size}")
        self.end_headers()
        if not send_body:
            return
        with self.server.fixture.open("rb") as video:  # type: ignore[attr-defined]
            video.seek(start)
            remaining = stop - start + 1
            while remaining:
                buf = video.read(min(remaining, 512 * 1024))
                if not buf:
                    break
                try:
                    self.wfile.write(buf)
                except (ConnectionAbortedError, ConnectionResetError, BrokenPipeError):
                    return
                remaining -= len(buf)


class CDP:
    def __init__(self, target: dict[str, Any]):
        self.socket = connect(target["webSocketDebuggerUrl"], proxy=None, open_timeout=5, legacy=True)
        self.sequence = 0

    def call(self, method: str, timeout: float = 5.0, **params: Any) -> dict[str, Any]:
        self.sequence += 1
        self.socket.send(json.dumps({"id": self.sequence, "method": method, "params": params}))
        while True:
            response = json.loads(self.socket.recv(timeout=timeout))
            if response.get("id") != self.sequence:
                continue
            if "error" in response:
                raise RuntimeError(response["error"])
            return response["result"]

    def evaluate(self, expression: str, gesture: bool = False, await_promise: bool = True, timeout: float = 10.0) -> Any:
        reply = self.call(
            "Runtime.evaluate",
            timeout=timeout,
            expression=expression,
            returnByValue=True,
            awaitPromise=await_promise,
            userGesture=gesture,
        )
        if "exceptionDetails" in reply:
            raise RuntimeError(reply["result"].get("description", str(reply["exceptionDetails"])))
        return reply["result"].get("value")

    def key(self, reverse: bool) -> None:
        event = {
            "key": "Tab",
            "code": "Tab",
            "ctrlKey": True,
            "shiftKey": reverse,
            "bubbles": True,
            "cancelable": True,
        }
        cancelled = self.evaluate(
            f"!document.activeElement.dispatchEvent(new KeyboardEvent('keydown', {json.dumps(event)}))",
            await_promise=False,
        )
        if not cancelled:
            raise RuntimeError("WebView shortcut listener did not cancel synthetic Ctrl+Tab")

    def close(self) -> None:
        try:
            self.socket.close()
        except OSError:
            pass


def reserve_port() -> int:
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        return int(listener.getsockname()[1])


def raw_targets(port: int) -> list[dict[str, Any]]:
    try:
        with HTTP.open(f"http://127.0.0.1:{port}/json/list", timeout=1) as response:
            result = json.load(response)
    except (OSError, ValueError):
        return []
    return [item for item in result if item.get("type") == "page"]


def wait_for(description: str, fn: Any, seconds: float) -> Any:
    limit = time.perf_counter() + seconds
    while time.perf_counter() < limit:
        result = fn()
        if result:
            return result
        time.sleep(0.005)
    raise TimeoutError(description)


def emit(output: Path, **fields: Any) -> None:
    line = json.dumps(fields, ensure_ascii=False)
    print(line, flush=True)
    with output.open("a", encoding="utf-8") as destination:
        destination.write(line + "\n")


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(4 * 1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def pick_powershell() -> str:
    return shutil.which("pwsh") or shutil.which("powershell") or "powershell"


def collect_environment() -> dict[str, Any]:
    ps = pick_powershell()
    script = (
        "$cpu = Get-CimInstance Win32_Processor | Select-Object -First 1 Name,NumberOfLogicalProcessors;"
        "$gpus = @(Get-CimInstance Win32_VideoController | ForEach-Object { @{name=$_.Name;driver=$_.DriverVersion} });"
        "$wv = (Get-ItemProperty 'HKLM:\\SOFTWARE\\WOW6432Node\\Microsoft\\EdgeUpdate\\Clients\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}' -ErrorAction SilentlyContinue).pv;"
        "[ordered]@{cpu=$cpu.Name;cpu_logical=[int]$cpu.NumberOfLogicalProcessors;gpus=$gpus;webview2_version=$wv} | ConvertTo-Json -Depth 4 -Compress"
    )
    hw: dict[str, Any] = {}
    try:
        raw = subprocess.check_output(
            [ps, "-NoProfile", "-Command", script],
            creationflags=subprocess.CREATE_NO_WINDOW,
            text=True,
            timeout=15,
        ).strip()
        if raw:
            hw = json.loads(raw)
    except (OSError, subprocess.SubprocessError, ValueError) as exc:
        hw = {"probe_error": str(exc)}
    hw.update(
        {
            "os": platform.platform(),
            "python_version": platform.python_version(),
            "websockets_version": getattr(websockets, "__version__", None),
            "powershell": ps,
        }
    )
    return hw


def probe_fixture(path: Path) -> dict[str, Any]:
    ffprobe = shutil.which("ffprobe")
    if not ffprobe:
        return {"probe_error": "ffprobe_not_found"}
    try:
        raw = subprocess.check_output(
            [
                ffprobe,
                "-v",
                "error",
                "-show_entries",
                "format=duration,size,bit_rate:stream=index,codec_type,codec_name,profile,width,height,r_frame_rate,avg_frame_rate,pix_fmt,sample_rate,channels",
                "-of",
                "json",
                str(path),
            ],
            creationflags=subprocess.CREATE_NO_WINDOW,
            text=True,
            timeout=15,
        )
        data = json.loads(raw)
        video_stream = next((s for s in data.get("streams", []) if s.get("codec_type") == "video"), {})
        audio_stream = next((s for s in data.get("streams", []) if s.get("codec_type") == "audio"), {})
        return {
            "width": video_stream.get("width"),
            "height": video_stream.get("height"),
            "video_codec": video_stream.get("codec_name"),
            "video_profile": video_stream.get("profile"),
            "avg_frame_rate": video_stream.get("avg_frame_rate"),
            "pix_fmt": video_stream.get("pix_fmt"),
            "audio_codec": audio_stream.get("codec_name"),
            "audio_sample_rate": audio_stream.get("sample_rate"),
            "duration_s": float(data["format"]["duration"]) if data.get("format", {}).get("duration") else None,
            "size_bytes": int(data["format"]["size"]) if data.get("format", {}).get("size") else None,
            "bit_rate": int(data["format"]["bit_rate"]) if data.get("format", {}).get("bit_rate") else None,
        }
    except (OSError, subprocess.SubprocessError, ValueError, KeyError) as exc:
        return {"probe_error": str(exc)}


def write_profile(profile: Path, count: int, url: str) -> None:
    profile.mkdir(parents=True, exist_ok=True)
    tabs = [
        {"id": i + 1, "title": f"Faz 52 tab {i}", "url": dest, "history": [dest]}
        for i in range(count + 1)
        for dest in [f"{url}/tab/{i}" if i else f"{url}/video"]
    ]
    data = {
        "active_tab": 0,
        "session_tabs": tabs,
        "settings": {
            "default_search_url": f"{url}/?q={{query}}",
            "home_url": tabs[0]["url"],
            "restore_session": True,
            "dns_provider": "System",
            "memory_saver_enabled": False,
            "adblock_ubol_enabled": False,
        },
    }
    (profile / "profile.json").write_text(json.dumps(data), encoding="utf-8")


def transition(output: Path, connection: CDP, name: str, expression: str, expected: bool, field: str) -> bool:
    before = time.perf_counter()
    script = f"""Promise.race([Promise.resolve().then(() => {expression})
      .then(() => ({{ok:true}})).catch(e => ({{error:String(e)}})),
      new Promise(resolve => setTimeout(() => resolve({{error:'timeout'}}), 1500))])"""
    try:
        result = connection.evaluate(script, gesture=True)
        snapshot = connection.evaluate("snapshot()", await_promise=False)
        elapsed_ms = (time.perf_counter() - before) * 1000.0
        success = bool(result.get("ok", False) and snapshot[field] == expected)
        emit(
            output,
            kind="transition",
            name=name,
            success=success,
            elapsed_ms=elapsed_ms,
            result=result,
            snapshot=snapshot,
        )
        return success
    except (RuntimeError, TimeoutError, ConnectionClosed) as error:
        emit(output, kind="transition", name=name, success=False, error=str(error))
        return False


def timed_segment(output: Path, connection: CDP, mode: str, duration: float, switch: Any = None, extra_sample: Any = None) -> None:
    start = time.perf_counter()
    emit(
        output,
        kind="segment_start",
        mode=mode,
        elapsed=start,
        snapshot=connection.evaluate("snapshot()", await_promise=False),
    )
    steps = 20 if switch else 5
    for index in range(1, steps + 1):
        deadline = start + index * duration / (steps + 1)
        time.sleep(max(0.0, deadline - time.perf_counter()))
        if switch:
            switch(index)
        else:
            payload: dict[str, Any] = {
                "kind": "sample",
                "mode": mode,
                "elapsed": time.perf_counter(),
                "snapshot": connection.evaluate("snapshot()", await_promise=False),
            }
            if extra_sample:
                payload["extra"] = extra_sample()
            emit(output, **payload)
    time.sleep(max(0.0, start + duration - time.perf_counter()))
    emit(
        output,
        kind="segment_end",
        mode=mode,
        elapsed=time.perf_counter(),
        snapshot=connection.evaluate("snapshot()", await_promise=False),
    )


def stop_sampler(sampler: subprocess.Popen[bytes]) -> None:
    if sampler.poll() is None:
        sampler.terminate()
        try:
            sampler.wait(timeout=5)
        except subprocess.TimeoutExpired:
            sampler.kill()
            sampler.wait(timeout=5)


def cleanup_profile(output: Path, profile: Path, run_dir: Path, out_root: Path) -> None:
    resolved = profile.resolve()
    expected = (run_dir / "profile").resolve()
    if resolved != expected or not resolved.is_relative_to(out_root.resolve()):
        raise ValueError(f"Unexpected temporary profile path {resolved}")
    cleanup_error: Exception | None = None
    for _ in range(30):
        try:
            shutil.rmtree(resolved)
            return
        except FileNotFoundError:
            if not resolved.exists():
                return
            raise
        except PermissionError as error:
            cleanup_error = error
            time.sleep(0.2)
    emit(output, kind="cleanup_pending", reason=str(cleanup_error))


def run_single(
    *,
    out_root: Path,
    exe: Path,
    binary_sha256: str,
    fixture: Path,
    fixture_sha256: str,
    fixture_info: dict[str, Any],
    environment_info: dict[str, Any],
    role: str,
    label: str,
    bg_count: int,
    duration: float,
    idle_seconds: float,
    settle_seconds: float,
    sample_interval_ms: int,
    switches_count: int,
    cleanup_profile_flag: bool,
    skip_4k_if_unsupported: bool,
    pair_index: int | None = None,
    order_index: int | None = None,
) -> Path:
    if bg_count > 0 and switches_count != 20:
        raise ValueError("Faz 52 requires exactly 20 switches for bg > 0 runs")
    run_id = uuid4().hex[:8]
    pair_tag = f"-p{pair_index}o{order_index}" if pair_index is not None and order_index is not None else ""
    run_dir = out_root / f"{label}{pair_tag}-{fixture.stem}-bg{bg_count}-{run_id}"
    run_dir.mkdir(parents=True, exist_ok=True)
    output = run_dir / "samples.jsonl"
    profile = run_dir / "profile"

    server = FixtureServer(("127.0.0.1", 0), FixtureHandler)
    server.fixture = fixture
    threading.Thread(target=server.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{server.server_port}"
    write_profile(profile, bg_count, url)
    debug_port = reserve_port()
    env = os.environ | {
        "OXIBROWSER_PROFILE_DIR": str(profile),
        "OXIBROWSER_OFFLINE": "1",
        "WEBVIEW2_USER_DATA_FOLDER": str(profile / "webview2-data"),
        "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS": (
            f"--remote-debugging-address=127.0.0.1 --remote-debugging-port={debug_port} "
            "--proxy-server=http://127.0.0.1:1 --proxy-bypass-list=127.0.0.1;localhost "
            "--disable-background-networking --disable-component-update"
        ),
    }

    metadata: dict[str, Any] = {
        "kind": "metadata",
        "role": role,
        "label": label,
        "pair_index": pair_index,
        "order_index": order_index,
        "background_tabs": bg_count,
        "executable": str(exe),
        "binary_sha256": binary_sha256,
        "fixture": str(fixture),
        "fixture_name": fixture.stem,
        "fixture_sha256": fixture_sha256,
        "fixture_probe": fixture_info,
        "duration": duration,
        "idle_seconds": idle_seconds,
        "settle_seconds": settle_seconds,
        "sample_interval_ms": sample_interval_ms,
        "switches_target": switches_count if bg_count > 0 else 0,
        "environment": environment_info,
        "audio_verification": AUDIO_VERIFICATION_DEFAULT,
    }
    emit(output, **metadata)

    started = time.perf_counter()
    process, desktop = launch(exe, env, run_dir)
    ps = pick_powershell()
    with ExitStack() as cleanup:
        cleanup.callback(server.server_close)
        cleanup.callback(server.shutdown)
        cleanup.callback(USER32.CloseDesktop, desktop)
        cleanup.callback(process.close)
        sampler_errors = cleanup.enter_context((run_dir / "resources-errors.txt").open("w", encoding="utf-8"))
        sampler = subprocess.Popen(
            [
                ps,
                "-NoProfile",
                "-File",
                str(RESOURCES_SCRIPT),
                str(process.pid),
                str(run_dir / "resources.jsonl"),
                "-IntervalMs",
                str(sample_interval_ms),
            ],
            creationflags=subprocess.CREATE_NO_WINDOW,
            stdout=subprocess.DEVNULL,
            stderr=sampler_errors,
        )
        cleanup.callback(stop_sampler, sampler)
        try:
            video = CDP(
                wait_for(
                    "video CDP target",
                    lambda: next((t for t in raw_targets(debug_port) if t["url"] == f"{url}/video"), None),
                    20,
                )
            )
            cleanup.callback(video.close)
            process.record_children()

            wait_for(
                "video script loaded",
                lambda: video.evaluate('typeof canPlayProbe !== "undefined" && typeof snapshot !== "undefined"', await_promise=False),
                15,
            )
            codec_probe = video.evaluate("canPlayProbe()", await_promise=False)
            expected_w = fixture_info.get("width") or 0
            expected_h = fixture_info.get("height") or 0
            is_4k_fixture = (
                expected_w >= 3840
                or expected_h >= 2160
                or "2160" in fixture.stem.lower()
                or "4k" in fixture.stem.lower()
            )
            if skip_4k_if_unsupported and is_4k_fixture:
                if not codec_probe.get("mp4Generic") or codec_probe.get("error"):
                    emit(
                        output,
                        kind="unsupported",
                        reason=f"4K fixture not decodable in WebView2 before preload: {codec_probe}",
                    )
                    return run_dir

            try:
                idle_state = wait_for(
                    "video preload",
                    lambda: (
                        s
                        if (s := video.evaluate("snapshot()", await_promise=False))
                        and (s["ready"] >= 2 or s.get("error"))
                        else None
                    ),
                    15,
                )
            except TimeoutError as exc:
                if skip_4k_if_unsupported and is_4k_fixture:
                    emit(
                        output,
                        kind="unsupported",
                        reason=f"4K fixture preload timed out: {exc}",
                    )
                    return run_dir
                raise
            codec_probe = video.evaluate("canPlayProbe()", await_promise=False)
            emit(
                output,
                kind="startup",
                elapsed_ms=(time.perf_counter() - started) * 1000.0,
                snapshot=idle_state,
                codec_probe=codec_probe,
            )
            if skip_4k_if_unsupported and is_4k_fixture:
                if idle_state.get("error") or not codec_probe.get("mp4Generic") or int(codec_probe.get("width") or 0) < 3840:
                    emit(
                        output,
                        kind="unsupported",
                        reason=f"4K fixture not decodable in WebView2: {codec_probe}",
                    )
                    return run_dir

            other: CDP | None = None
            if bg_count > 0:
                video.key(False)
                other = CDP(
                    wait_for(
                        "background CDP target",
                        lambda: next((t for t in raw_targets(debug_port) if t["url"] == f"{url}/tab/1"), None),
                        10,
                    )
                )
                cleanup.callback(other.close)
                wait_for(
                    "background tab loaded and visible",
                    lambda: other.evaluate(
                        '!document.hidden && document.readyState === "complete" && document.title === "Faz 52 tab 1"',
                        await_promise=False,
                    ),
                    5,
                )
                other.key(True)
                wait_for("video tab visible", lambda: video.evaluate("!document.hidden", await_promise=False), 5)
                process.record_children()

            initial_target_count = len(raw_targets(debug_port))
            if settle_seconds > 0:
                emit(output, kind="settle_start", elapsed=time.perf_counter())
                try:
                    wait_for(
                        "video buffered readyState >= 4",
                        lambda: video.evaluate("snapshot().ready >= 4", await_promise=False),
                        min(settle_seconds, 5.0),
                    )
                except TimeoutError:
                    pass
                time.sleep(settle_seconds)
                emit(output, kind="settle_end", elapsed=time.perf_counter())

            emit(output, kind="idle_start", elapsed=time.perf_counter())
            time.sleep(idle_seconds)
            emit(output, kind="idle_end", elapsed=time.perf_counter())

            playback = video.evaluate("start()", gesture=True)
            first_arrived = wait_for(
                "first presented frame",
                lambda: video.evaluate("firstFrameArrived", await_promise=False),
                5,
            )
            first_cb_now = video.evaluate("firstFrame", await_promise=False)
            first_media_time = video.evaluate("firstFrameMediaTime", await_promise=False)
            cold_ff_ms = float(first_arrived - playback["started"])
            cold_cb_now_ms = float(first_cb_now - playback["started"]) if first_cb_now is not None else None
            emit(
                output,
                kind="playback_start",
                elapsed=time.perf_counter(),
                playback_start_js=playback["started"],
                playing_ms=playback["playMs"],
                first_frame_ms=cold_ff_ms,
                cold_first_frame_ms=cold_ff_ms,
                cold_first_frame_callback_now_ms=cold_cb_now_ms,
                cold_frame_media_time=first_media_time,
                snapshot=video.evaluate("snapshot()", await_promise=False),
            )
            process.record_children()

            if bg_count > 0:
                step = duration / 5.0
            else:
                step = duration / 3.0

            timed_segment(output, video, "normal", step)

            full = transition(output, video, "fullscreen_enter", "v.requestFullscreen()", True, "fullscreen")
            timed_segment(output, video, "fullscreen" if full else "fullscreen_unavailable", step)
            if full:
                transition(output, video, "fullscreen_exit", "document.exitFullscreen()", False, "fullscreen")

            pip = transition(output, video, "pip_enter", "v.requestPictureInPicture()", True, "pip")
            timed_segment(output, video, "pip" if pip else "pip_unavailable", step)
            if pip:
                transition(output, video, "pip_exit", "document.exitPictureInPicture()", False, "pip")

            switch_samples: list[bool] = []
            if other is not None:
                video.key(False)
                wait_for("video tab hidden for hidden segment", lambda: video.evaluate("document.hidden", await_promise=False), 5)
                wait_for("other tab visible for hidden segment", lambda: other.evaluate("!document.hidden", await_promise=False), 5)
                timed_segment(
                    output,
                    video,
                    "hidden",
                    step,
                    extra_sample=lambda: other.evaluate(
                        '({hidden:document.hidden, players:document.querySelectorAll("audio,video").length})',
                        await_promise=False,
                    ),
                )
                other.key(True)
                wait_for("video tab visible after hidden segment", lambda: video.evaluate("!document.hidden", await_promise=False), 5)

                def do_switch(index: int) -> None:
                    is_to_visible = index % 2 == 0
                    source_cdp, dest_cdp = (other, video) if is_to_visible else (video, other)
                    source_visible = bool(source_cdp.evaluate("!document.hidden", await_promise=False))
                    desynced = not source_visible
                    pre_snap = video.evaluate("snapshot()", await_promise=False)
                    before = time.perf_counter()
                    if not desynced:
                        source_cdp.key(is_to_visible)
                        try:
                            wait_for(
                                "switch destination visible",
                                lambda: dest_cdp.evaluate("!document.hidden", await_promise=False),
                                2,
                            )
                            successful = True
                        except TimeoutError:
                            successful = False
                    else:
                        # Already off expected source tab; do not blindly toggle onto an arbitrary tab.
                        successful = False
                    elapsed_ms = (time.perf_counter() - before) * 1000.0
                    post_snap = video.evaluate("snapshot()", await_promise=False)
                    tabs_state = other.evaluate(
                        '({hidden:document.hidden, players:document.querySelectorAll("audio,video").length})',
                        await_promise=False,
                    )
                    switch_samples.append(successful)
                    emit(
                        output,
                        kind="switch",
                        n=index,
                        direction="to_visible" if is_to_visible else "to_hidden",
                        success=successful,
                        desynced=desynced,
                        elapsed_ms=elapsed_ms,
                        elapsed=time.perf_counter(),
                        pre_snapshot=pre_snap,
                        snapshot=post_snap,
                        video_players=post_snap.get("playerCount"),
                        background=tabs_state,
                    )

                timed_segment(output, video, "switch", step, switch=do_switch)

            playback_end_elapsed = time.perf_counter()
            final_snap = video.evaluate("snapshot()", await_promise=False)
            events_log = video.evaluate("events", await_promise=False)
            extra_targets = max(0, len(raw_targets(debug_port)) - initial_target_count)
            emit(
                output,
                kind="playback_end",
                elapsed=playback_end_elapsed,
                playback_end_js=final_snap["t"],
            )

            # Separate warm first-frame probe after uninterrupted playback ends.
            try:
                warm = video.evaluate("warmProbe()", gesture=True, timeout=15.0)
                emit(output, kind="warm_first_frame", **warm)
            except (RuntimeError, TimeoutError, ConnectionClosed) as warm_err:
                emit(output, kind="warm_first_frame", error=str(warm_err))

            emit(
                output,
                kind="summary",
                elapsed=time.perf_counter(),
                process_exit=process.poll(),
                switches=len(switch_samples),
                successful_switches=sum(switch_samples),
                extra_targets=extra_targets,
                final=final_snap,
                events=events_log,
            )
            process.record_children()
        except Exception as error:
            emit(output, kind="blocked", reason=repr(error), exit_code=process.poll())
            raise

    if cleanup_profile_flag:
        cleanup_profile(output, profile, run_dir, out_root)
    return run_dir


def build_schedule(args: argparse.Namespace) -> list[dict[str, Any]]:
    schedule: list[dict[str, Any]] = []
    if args.exe:
        for fixture in args.fixtures:
            for bg in args.background:
                for rep in range(1, args.repeats + 1):
                    schedule.append(
                        {
                            "role": "single",
                            "label": args.label,
                            "exe": args.exe,
                            "fixture": fixture,
                            "background_tabs": bg,
                            "pair_index": rep,
                            "order_index": 0,
                        }
                    )
    else:
        for fixture in args.fixtures:
            for bg in args.background:
                for pair_idx in range(1, args.repeats + 1):
                    if pair_idx % 2 == 1:
                        pair = [
                            ("baseline", args.baseline_label, args.baseline_exe),
                            ("candidate", args.candidate_label, args.candidate_exe),
                        ]
                    else:
                        pair = [
                            ("candidate", args.candidate_label, args.candidate_exe),
                            ("baseline", args.baseline_label, args.baseline_exe),
                        ]
                    for order_idx, (role, label, exe) in enumerate(pair):
                        schedule.append(
                            {
                                "role": role,
                                "label": label,
                                "exe": exe,
                                "fixture": fixture,
                                "background_tabs": bg,
                                "pair_index": pair_idx,
                                "order_index": order_idx,
                            }
                        )
    return schedule


def main() -> int:
    parser = argparse.ArgumentParser(description="Reusable OxiBrowser Windows video benchmark runner (Phase 52).")
    exe_group = parser.add_mutually_exclusive_group(required=True)
    exe_group.add_argument("--exe", type=Path, help="Single executable mode (e.g. smoke test).")
    exe_group.add_argument("--baseline-exe", type=Path, help="Baseline executable for paired matrix mode.")
    parser.add_argument("--candidate-exe", type=Path, help="Candidate executable (required with --baseline-exe).")
    parser.add_argument("--label", default="smoke", help="Run label for single executable mode.")
    parser.add_argument("--baseline-label", default="base", help="Run label for baseline binary in matrix mode.")
    parser.add_argument("--candidate-label", default="cand", help="Run label for candidate binary in matrix mode.")
    parser.add_argument("--fixtures", type=Path, nargs="+", required=True, help="One or more fixed MP4 fixtures.")
    parser.add_argument("--background", type=int, nargs="+", default=[0, 50, 100], help="Background tab counts.")
    parser.add_argument("--repeats", type=int, default=3, help="Repeats per (fixture, background) condition.")
    parser.add_argument("--duration", type=float, default=60.0, help="Playback measurement duration in seconds.")
    parser.add_argument("--idle-seconds", type=float, default=10.0, help="Pre-playback idle CPU window in seconds.")
    parser.add_argument("--settle-seconds", type=float, default=3.0, help="Settle delay before idle CPU window.")
    parser.add_argument("--sample-interval-ms", type=int, default=1200, help="Resource sampler polling interval in ms.")
    parser.add_argument("--switches", type=int, default=20, help="Switch count for bg > 0 (Faz 52 requires 20).")
    parser.add_argument("--out-dir", type=Path, default=DEFAULT_OUT_DIR, help="Output directory (defaults under target/phase52/runs).")
    parser.add_argument("--cleanup-profile", action="store_true", help="Remove temporary synthetic profile after each run.")
    parser.add_argument("--skip-4k-if-unsupported", action="store_true", help="Record unsupported instead of failing if 4K60 cannot decode.")
    parser.add_argument("--continue-on-error", action="store_true", help="Continue remaining runs if one run blocks/fails.")
    parser.add_argument("--dry-run", action="store_true", help="Print schedule, hashes, and environment without launching browser.")
    args = parser.parse_args()

    if args.baseline_exe and not args.candidate_exe:
        parser.error("--candidate-exe is required with --baseline-exe")
    if args.candidate_exe and not args.baseline_exe:
        parser.error("--baseline-exe is required with --candidate-exe")
    if args.repeats < 1:
        parser.error("--repeats must be >= 1")
    if args.duration <= 0:
        parser.error("--duration must be > 0")
    if args.idle_seconds < 0:
        parser.error("--idle-seconds must be >= 0")
    if args.settle_seconds < 0:
        parser.error("--settle-seconds must be >= 0")
    if not (200 <= args.sample_interval_ms <= 10000):
        parser.error("--sample-interval-ms must be between 200 and 10000")
    if any(bg < 0 for bg in args.background):
        parser.error("--background counts must be >= 0")
    if any(bg > 0 for bg in args.background) and args.switches != 20:
        parser.error("--switches must be 20 for bg > 0 runs (Faz 52 requirement)")

    if args.exe:
        args.exe = args.exe.resolve(strict=True)
    if args.baseline_exe:
        args.baseline_exe = args.baseline_exe.resolve(strict=True)
        args.candidate_exe = args.candidate_exe.resolve(strict=True)
    args.fixtures = [p.resolve(strict=True) for p in args.fixtures]

    out_root = args.out_dir.resolve()
    out_root.mkdir(parents=True, exist_ok=True)
    mode = "single" if args.exe else "matrix"
    schedule = build_schedule(args)
    env_info = collect_environment()

    exe_hashes: dict[str, str] = {}
    for exe in {item["exe"] for item in schedule}:
        exe_hashes[str(exe)] = sha256_file(exe)

    fixture_meta: dict[str, dict[str, Any]] = {}
    for fx in args.fixtures:
        info = probe_fixture(fx)
        dur = info.get("duration_s")
        if dur is not None and args.duration > float(dur):
            parser.error(f"--duration {args.duration}s exceeds fixture {fx.name} duration ({dur}s)")
        fixture_meta[str(fx)] = {
            "sha256": sha256_file(fx),
            "probe": info,
        }

    manifest: dict[str, Any] = {
        "schema_version": 2,
        "mode": mode,
        "repeats": args.repeats,
        "duration": args.duration,
        "idle_seconds": args.idle_seconds,
        "settle_seconds": args.settle_seconds,
        "sample_interval_ms": args.sample_interval_ms,
        "switches": args.switches,
        "background": args.background,
        "fixtures": {str(fx): fixture_meta[str(fx)] for fx in args.fixtures},
        "executables": exe_hashes,
        "environment": env_info,
        "audio_verification": AUDIO_VERIFICATION_DEFAULT,
        "schedule": [
            {
                **item,
                "exe": str(item["exe"]),
                "fixture": str(item["fixture"]),
            }
            for item in schedule
        ],
        "run_dirs": [],
    }

    if args.dry_run:
        print(json.dumps(manifest, indent=2, ensure_ascii=False))
        return 0

    manifest_path = out_root / "manifest.json"
    manifest_path.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")

    run_dirs: list[Path] = []
    errors: list[str] = []
    try:
        for idx, item in enumerate(schedule, start=1):
            print(
                f"=== [{idx}/{len(schedule)}] role={item['role']} label={item['label']} "
                f"fixture={item['fixture'].stem} bg={item['background_tabs']} "
                f"pair={item['pair_index']} order={item['order_index']} ===",
                flush=True,
            )
            before_dirs = {p for p in out_root.iterdir() if p.is_dir()}
            try:
                rd = run_single(
                    out_root=out_root,
                    exe=item["exe"],
                    binary_sha256=exe_hashes[str(item["exe"])],
                    fixture=item["fixture"],
                    fixture_sha256=fixture_meta[str(item["fixture"])]["sha256"],
                    fixture_info=fixture_meta[str(item["fixture"])]["probe"],
                    environment_info=env_info,
                    role=item["role"],
                    label=item["label"],
                    bg_count=item["background_tabs"],
                    duration=args.duration,
                    idle_seconds=args.idle_seconds,
                    settle_seconds=args.settle_seconds,
                    sample_interval_ms=args.sample_interval_ms,
                    switches_count=args.switches,
                    cleanup_profile_flag=args.cleanup_profile,
                    skip_4k_if_unsupported=args.skip_4k_if_unsupported,
                    pair_index=item["pair_index"],
                    order_index=item["order_index"],
                )
                run_dirs.append(rd)
            except Exception as exc:
                new_dirs = sorted(p for p in out_root.iterdir() if p.is_dir() and p not in before_dirs)
                run_dirs.extend(new_dirs)
                errors.append(f"{item['label']}/{item['fixture'].stem}/bg{item['background_tabs']}/p{item['pair_index']}: {exc!r}")
                if not args.continue_on_error:
                    raise
            finally:
                manifest["run_dirs"] = [str(p.relative_to(out_root)) for p in run_dirs]
                manifest_path.write_text(json.dumps(manifest, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    finally:
        summaries = [summarize_run(p) for p in run_dirs if (p / "samples.jsonl").exists()]
        report = aggregate_matrix(summaries, manifest=manifest)
        (out_root / "matrix-summary.json").write_text(
            json.dumps(report, indent=2, ensure_ascii=False) + "\n",
            encoding="utf-8",
        )
        (out_root / "matrix-summary.md").write_text(
            render_markdown(report),
            encoding="utf-8",
        )
        print(f"Wrote summary: {out_root / 'matrix-summary.json'}", flush=True)
        print(f"Wrote markdown: {out_root / 'matrix-summary.md'}", flush=True)

    return 1 if errors else 0


if __name__ == "__main__":
    raise SystemExit(main())
