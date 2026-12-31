/// Icon drawing utilities - tiny-skia ile vektörel ikonlar
use crate::types::Color;
use tiny_skia::{FillRule, Paint, PathBuilder, Pixmap, Stroke, Transform};

fn make_stroke(width: f32) -> Stroke {
    Stroke {
        width,
        miter_limit: 4.0,
        line_cap: tiny_skia::LineCap::Round,
        line_join: tiny_skia::LineJoin::Round,
        dash: None,
    }
}

// Shared 24-unit grid. Expand rounded strokes once, then reuse the outlines at
// every DPI and tint them with the current theme, just like the filled icons.
const NAV_LINES: &[(&str, &str)] = &[
    ("back", "M20 12H4M11 5L4 12L11 19"),
    ("forward", "M4 12H20M13 5L20 12L13 19"),
    ("refresh", "M20 9C18 3 11 2 6.8 5.6C2 9.6 3.2 17.1 8.8 19.6C13.2 21.5 18 19.4 19.8 15M20 4V9H15"),
    ("home", "M3 10.5L10.7 4C11.5 3.3 12.5 3.3 13.3 4L21 10.5M5 9V18.5C5 19.6 5.9 20.5 7 20.5H10V14H14V20.5H17C18.1 20.5 19 19.6 19 18.5V9"),
    ("search", "M17 10.3C17 14 14 17 10.3 17C6.6 17 3.6 14 3.6 10.3C3.6 6.6 6.6 3.6 10.3 3.6C14 3.6 17 6.6 17 10.3ZM15 15L20.5 20.5"),
    ("tab_search", "M8 18H5C3.9 18 3 17.1 3 16V6C3 4.9 3.9 4 5 4H18C19.1 4 20 4.9 20 6V9M3 8H12M18.5 14.5C18.5 19.8 10.5 19.8 10.5 14.5C10.5 9.2 18.5 9.2 18.5 14.5ZM17.5 17.5L21 21"),
    ("download", "M12 3V15M7.5 10.5L12 15L16.5 10.5M4 15V18C4 19.1 4.9 20 6 20H18C19.1 20 20 19.1 20 18V15"),
    ("history", "M3 5V10H8M3.5 10C4.4 6.2 7.8 3.5 12 3.5C23.3 3.5 23.3 20.5 12 20.5C8.5 20.5 5.5 18.5 4.2 15.5M12 7.5V12L15.5 14.3"),
    ("settings", "M10 3H14L14.7 5.5L16.5 6.5L19 6L21 9.5L19.1 11.2V12.8L21 14.5L19 18L16.5 17.5L14.7 18.5L14 21H10L9.3 18.5L7.5 17.5L5 18L3 14.5L4.9 12.8V11.2L3 9.5L5 6L7.5 6.5L9.3 5.5ZM15 12C15 16 9 16 9 12C9 8 15 8 15 12Z"),
    ("key", "M13 10C10.8 4.5 3 6.2 3 12C3 17.8 10.8 19.5 13 14H15V17H18V14H21V10ZM7 12H7.15"),
    ("person", "M15.5 8C15.5 12.7 8.5 12.7 8.5 8C8.5 3.3 15.5 3.3 15.5 8ZM5 20C5 12.8 19 12.8 19 20"),
];

/// Google Material Design Icons (Apache-2.0), 24x24 viewBox, dolgulu yollar.
const MATERIAL: &[(&str, &str)] = &[
    ("star", "M12 17.27 18.18 21l-1.64-7.03L22 9.24l-7.19-.61L12 2 9.19 8.63 2 9.24l5.46 4.73L5.82 21z"),
    ("star_outline", "M22 9.24l-7.19-.62L12 2 9.19 8.63 2 9.24l5.46 4.73L5.82 21 12 17.27 18.18 21l-1.63-7.03L22 9.24zM12 15.4l-3.76 2.27 1-4.28-3.32-2.88 4.38-.38L12 6.1l1.71 4.04 4.38.38-3.32 2.88 1 4.28L12 15.4z"),
    ("lock", "M18 8h-1V6c0-2.76-2.24-5-5-5S7 3.24 7 6v2H6c-1.1 0-2 .9-2 2v10c0 1.1.9 2 2 2h12c1.1 0 2-.9 2-2V10c0-1.1-.9-2-2-2zm-6 9c-1.1 0-2-.9-2-2s.9-2 2-2 2 .9 2 2-.9 2-2 2zm3.1-9H8.9V6c0-1.71 1.39-3.1 3.1-3.1 1.71 0 3.1 1.39 3.1 3.1v2z"),
    ("globe", "M11.99 2C6.47 2 2 6.48 2 12s4.47 10 9.99 10C17.52 22 22 17.52 22 12S17.52 2 11.99 2zm6.93 6h-2.95c-.32-1.25-.78-2.45-1.38-3.56 1.84.63 3.37 1.91 4.33 3.56zM12 4.04c.83 1.2 1.48 2.53 1.91 3.96h-3.82c.43-1.43 1.08-2.76 1.91-3.96zM4.26 14C4.1 13.36 4 12.69 4 12s.1-1.36.26-2h3.38c-.08.66-.14 1.32-.14 2s.06 1.34.14 2H4.26zm.82 2h2.95c.32 1.25.78 2.45 1.38 3.56-1.84-.63-3.37-1.9-4.33-3.56zm2.95-8H5.08c.96-1.66 2.49-2.93 4.33-3.56C8.81 5.55 8.35 6.75 8.03 8zM12 19.96c-.83-1.2-1.48-2.53-1.91-3.96h3.82c-.43 1.43-1.08 2.76-1.91 3.96zM14.34 14H9.66c-.09-.66-.16-1.32-.16-2s.07-1.35.16-2h4.68c.09.65.16 1.32.16 2s-.07 1.34-.16 2zm.25 5.56c.6-1.11 1.06-2.31 1.38-3.56h2.95c-.96 1.65-2.49 2.93-4.33 3.56zM16.36 14c.08-.66.14-1.32.14-2s-.06-1.34-.14-2h3.38c.16.64.26 1.31.26 2s-.1 1.36-.26 2h-3.38z"),
    ("menu", "M3 18h18v-2H3v2zm0-5h18v-2H3v2zm0-7v2h18V6H3z"),
    ("close", "M19 6.41L17.59 5 12 10.59 6.41 5 5 6.41 10.59 12 5 17.59 6.41 19 12 13.41 17.59 19 19 17.59 13.41 12 19 6.41z"),
    ("plus", "M19 13h-6v6h-2v-6H5v-2h6V5h2v6h6v2z"),
    ("sync", "M12 4V1L8 5l4 4V6c3.31 0 6 2.69 6 6 0 1.01-.25 1.97-.7 2.8l1.46 1.46C19.54 15.03 20 13.57 20 12c0-4.42-3.58-8-8-8zm0 14c-3.31 0-6-2.69-6-6 0-1.01.25-1.97.7-2.8L5.24 7.74C4.46 8.97 4 10.43 4 12c0 4.42 3.58 8 8 8v3l4-4-4-4v3z"),
    ("extension", "M10.5 4.5c.28 0 .5.22.5.5v2h6v6h2c.28 0 .5.22.5.5s-.22.5-.5.5h-2v6h-2.12c-.68-1.75-2.39-3-4.38-3s-3.7 1.25-4.38 3H4v-2.12c1.75-.68 3-2.39 3-4.38 0-1.99-1.24-3.7-2.99-4.38L4 7h6V5c0-.28.22-.5.5-.5m0-2C9.12 2.5 8 3.62 8 5H4c-1.1 0-1.99.9-1.99 2v3.8h.29c1.49 0 2.7 1.21 2.7 2.7s-1.21 2.7-2.7 2.7H2V20c0 1.1.9 2 2 2h3.8v-.3c0-1.49 1.21-2.7 2.7-2.7s2.7 1.21 2.7 2.7v.3H17c1.1 0 2-.9 2-2v-4c1.38 0 2.5-1.12 2.5-2.5S20.38 11 19 11V7c0-1.1-.9-2-2-2h-4c0-1.38-1.12-2.5-2.5-2.5z"),
    ("more_vert", "M12 8c1.1 0 2-.9 2-2s-.9-2-2-2-2 .9-2 2 .9 2 2 2zm0 2c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2zm0 6c-1.1 0-2 .9-2 2s.9 2 2 2 2-.9 2-2-.9-2-2-2z"),
    ("minus", "M19 13H5v-2h14v2z"),
    ("chevron_right", "M10 6L8.59 7.41 13.17 12l-4.58 4.59L10 18l6-6z"),
    ("delete", "M6 19c0 1.1.9 2 2 2h8c1.1 0 2-.9 2-2V7H6v12zM19 4h-3.5l-1-1h-5l-1 1H5v2h14V4z"),
    ("shield", "M12 1L3 5v6c0 5.55 3.84 10.74 9 12 5.16-1.26 9-6.45 9-12V5l-9-4zm0 10.99h7c-.53 4.12-3.28 7.79-7 8.94V12H5V6.3l7-3.11v8.8z"),
    ("speed", "M20.38 8.57l-1.23 1.85c1.15 2.13 1.07 4.74-.24 6.78L19 17h-2.16c1.21-1.92 1.24-4.38.07-6.33l-4.56 4.56L10 13l7.32-7.32C15.72 4.62 13.91 4 12 4 7.58 4 4 7.58 4 12c0 1.85.63 3.55 1.69 4.9L5.5 17H3.34C2.48 15.52 2 13.82 2 12 2 6.48 6.48 2 12 2c3.21 0 6.06 1.52 7.89 3.87l.49 2.7zM12 15c-1.1 0-2-.9-2-2s.9-2 2-2 2 .9 2 2-.9 2-2 2z"),
    ("restore", "M13 3c-4.97 0-9 4.03-9 9H1l3.89 3.89.07.14L9 12H6c0-3.87 3.13-7 7-7s7 3.13 7 7-3.13 7-7 7c-1.93 0-3.68-.79-4.94-2.06l-1.42 1.42C8.27 19.99 10.51 21 13 21c4.97 0 9-4.03 9-9s-4.03-9-9-9z"),
    ("incognito", "M17 11H7L8.4 6.5c.2-.6.8-1 1.4-1h4.4c.6 0 1.2.4 1.4 1L17 11zM2 12h20v1.8H2V12zm5.5 3c1.66 0 3 1.34 3 3s-1.34 3-3 3-3-1.34-3-3 1.34-3 3-3zm0 1.8c-.66 0-1.2.54-1.2 1.2s.54 1.2 1.2 1.2 1.2-.54 1.2-1.2-.54-1.2-1.2-1.2zm9-1.8c1.66 0 3 1.34 3 3s-1.34 3-3 3-3-1.34-3-3 1.34-3 3-3zm0 1.8c-.66 0-1.2.54-1.2 1.2s.54 1.2 1.2 1.2 1.2-.54 1.2-1.2-.54-1.2-1.2-1.2zm-6 .8h3v1.6h-3v-1.6z"),
    ("logout", "M17 7l-1.41 1.41L18.17 11H8v2h10.17l-2.58 2.58L17 17l5-5zM4 5h8V3H4c-1.1 0-2 .9-2 2v14c0 1.1.9 2 2 2h8v-2H4V5z"),
    ("info", "M11 7h2v2h-2zm0 4h2v6h-2zm1-9C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10S17.52 2 12 2zm0 18c-4.41 0-8-3.59-8-8s3.59-8 8-8 8 3.59 8 8-3.59 8-8 8z"),
    ("cookie", "M12 2C6.48 2 2 6.48 2 12s4.48 10 10 10 10-4.48 10-10c0-.76-.09-1.5-.25-2.22-.45.14-.93.22-1.42.22-2.21 0-4-1.79-4-4 0-.49.08-.97.22-1.42C15.83 2.09 13.97 2 12 2zm0 2c.68 0 1.35.09 1.99.26-.12.56-.19 1.14-.19 1.74 0 3.04 2.46 5.5 5.5 5.5.22 0 .44-.01.66-.04C19.69 16.22 16.22 20 12 20c-4.41 0-8-3.59-8-8s3.59-8 8-8zm-2.5 5.5c-.83 0-1.5.67-1.5 1.5s.67 1.5 1.5 1.5S11 11.83 11 11s-.67-1.5-1.5-1.5zm4.5 3.5c-.83 0-1.5.67-1.5 1.5S13.17 16 14 16s1.5-.67 1.5-1.5S14.83 13 14 13zm-5 1.5c-.55 0-1 .45-1 1s.45 1 1 1 1-.45 1-1-.45-1-1-1z"),
    ("fullscreen", "M7 14H5v5h5v-2H7v-3zm-2-4h2V7h3V5H5v5zm12 7h-3v2h5v-5h-2v3zM14 5v2h3v3h2V5h-5z"),
    ("fullscreen_exit", "M5 16h3v3h2v-5H5v2zm3-8H5v2h5V5H8v3zm6 11h2v-3h3v-2h-5v5zm2-11V5h-2v5h5V8h-3z"),
    ("dock_left", "M4 5h16v14H4V5zM13 7v10h5V7h-5z"),
    ("dock_right", "M4 5h16v14H4V5zM6 7v10h5V7H6z"),
    ("dark_mode", "M12 3c-4.97 0-9 4.03-9 9s4.03 9 9 9 9-4.03 9-9c0-.46-.04-.92-.1-1.36-.98 1.37-2.58 2.26-4.4 2.26-2.98 0-5.4-2.42-5.4-5.4 0-1.81.89-3.42 2.26-4.4-.44-.06-.9-.1-1.36-.1z"),
    ("light_mode", "M12 7c-2.76 0-5 2.24-5 5s2.24 5 5 5 5-2.24 5-5-2.24-5-5-5zM2 13h2c.55 0 1-.45 1-1s-.45-1-1-1H2c-.55 0-1 .45-1 1s.45 1 1 1zm18 0h2c.55 0 1-.45 1-1s-.45-1-1-1h-2c-.55 0-1 .45-1 1s.45 1 1 1zM11 2v2c0 .55.45 1 1 1s1-.45 1-1V2c0-.55-.45-1-1-1s-1 .45-1 1zm0 18v2c0 .55.45 1 1 1s1-.45 1-1v-2c0-.55-.45-1-1-1s-1 .45-1 1zM5.99 4.58c-.39-.39-1.03-.39-1.41 0-.39.39-.39 1.03 0 1.41l1.06 1.06c.39.39 1.03.39 1.41 0 .39-.39.39-1.03 0-1.41L5.99 4.58zm12.37 12.37c-.39-.39-1.03-.39-1.41 0-.39.39-.39 1.03 0 1.41l1.06 1.06c.39.39 1.03.39 1.41 0 .39-.39.39-1.03 0-1.41l-1.06-1.06zm1.06-10.96c.39-.39.39-1.03 0-1.41-.39-.39-1.03-.39-1.41 0l-1.06 1.06c-.39.39-.39 1.03 0 1.41.39.39 1.03.39 1.41 0l1.06-1.06zM7.05 18.36c.39-.39.39-1.03 0-1.41-.39-.39-1.03-.39-1.41 0l-1.06 1.06c-.39.39-.39 1.03 0 1.41.39.39 1.03.39 1.41 0l1.06-1.06z"),
    ("view_sidebar", "M16 20H2V4h14v16zm2-12h4V4h-4v4zm0 12h4v-4h-4v4zm0-6h4v-4h-4v4z"),
    ("splitscreen", "M4 4h7v16H4V4zm9 0h7v16h-7V4zm-7 2v12h3V6H6zm9 0v12h3V6h-3z"),
    ("volume_up", "M3 9v6h4l5 5V4L7 9H3zm13.5 3c0-1.77-1.02-3.29-2.5-4.03v8.05c1.48-.73 2.5-2.25 2.5-4.02zM14 3.23v2.06c2.89.86 5 3.54 5 6.71s-2.11 5.85-5 6.71v2.06c4.01-.91 7-4.49 7-8.77s-2.99-7.86-7-8.77z"),
    ("volume_off", "M16.5 12c0-1.77-1.02-3.29-2.5-4.03v2.21l2.45 2.45c.03-.2.05-.41.05-.63zm2.5 0c0 .94-.2 1.82-.54 2.64l1.51 1.51C20.63 14.91 21 13.5 21 12c0-4.28-2.99-7.86-7-8.77v2.06c2.89.86 5 3.54 5 6.71zM4.27 3L3 4.27 7.73 9H3v6h4l5 5v-6.73l4.25 4.25c-.67.52-1.42.93-2.25 1.18v2.06c1.38-.31 2.63-.95 3.69-1.81L19.73 21 21 19.73l-9-9L4.27 3zM12 4L9.91 6.09 12 8.18V4z"),
    ("media_player", "M20 4H4c-1.1 0-2 .9-2 2v12c0 1.1.9 2 2 2h16c1.1 0 2-.9 2-2V6c0-1.1-.9-2-2-2zm0 14H4V6h16v12zM9.5 8v8l7-4z"),
    ("play_arrow", "M8 5v14l11-7z"),
    ("pause", "M6 19h4V5H6v14zm8-14v14h4V5h-4z"),
    ("pip", "M19 7h-8v6h8V7zm2-4H3c-1.1 0-2 .9-2 2v14c0 1.1.9 2 2 2h18c1.1 0 2-.9 2-2V5c0-1.1-.9-2-2-2zm0 16H3V5h18v14z"),
    ("pip_exit", "M19 11h-8v6h8v-6zm4 8V5c0-1.1-.9-2-2-2H3c-1.1 0-2 .9-2 2v14c0 1.1.9 2 2 2h18c1.1 0 2-.9 2-2zm-2 0H3V5h18v14zM5 7h4v2H8.4l2.2 2.2-1.4 1.4L7 10.4V12H5V7z"),
    ("videocam", "M17 10.5V7c0-.55-.45-1-1-1H4c-.55 0-1 .45-1 1v10c0 .55.45 1 1 1h12c.55 0 1-.45 1-1v-3.5l4 4v-11l-4 4z"),
    ("music_note", "M12 3v10.55c-.59-.34-1.27-.55-2-.55-2.21 0-4 1.79-4 4s1.79 4 4 4 4-1.79 4-4V7h4V3h-6z"),
    ("open_in_new", "M19 19H5V5h7V3H5c-1.11 0-2 .9-2 2v14c0 1.1.89 2 2 2h14c1.1 0 2-.9 2-2v-7h-2v7zM14 3v2h3.59l-9.83 9.83 1.41 1.41L19 6.41V10h2V3h-7z"),
    ("bolt", "M11 21h-1l1-7H7.5c-.58 0-.57-.32-.38-.66.19-.34.05-.08.07-.12C8.48 10.94 10.42 7.54 13 3h1l-1 7h3.5c.49 0 .56.33.47.51l-.07.15C12.96 17.55 11 21 11 21z"),
];

fn next_num(b: &[u8], i: &mut usize) -> Option<f32> {
    while *i < b.len() && (b[*i].is_ascii_whitespace() || b[*i] == b',') {
        *i += 1;
    }
    let start = *i;
    if *i < b.len() && (b[*i] == b'-' || b[*i] == b'+') {
        *i += 1;
    }
    while *i < b.len() && b[*i].is_ascii_digit() {
        *i += 1;
    }
    if *i < b.len() && b[*i] == b'.' {
        *i += 1;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
    }
    std::str::from_utf8(&b[start..*i]).ok()?.parse().ok()
}

/// SVG path verisini (M L H V C S Z, mutlak/göreli) tiny-skia yoluna çevirir.
fn parse_svg_path(d: &str) -> Option<tiny_skia::Path> {
    let b = d.as_bytes();
    let (mut i, mut cmd) = (0usize, b'M');
    let (mut cx, mut cy, mut sx, mut sy) = (0f32, 0f32, 0f32, 0f32);
    let mut last_ctrl: Option<(f32, f32)> = None;
    let mut pb = PathBuilder::new();
    loop {
        while i < b.len() && (b[i].is_ascii_whitespace() || b[i] == b',') {
            i += 1;
        }
        if i >= b.len() {
            break;
        }
        if b[i].is_ascii_alphabetic() {
            cmd = b[i];
            i += 1;
            if cmd == b'z' || cmd == b'Z' {
                pb.close();
                (cx, cy, last_ctrl) = (sx, sy, None);
                continue;
            }
        }
        let rel = cmd.is_ascii_lowercase();
        let (ox, oy) = if rel { (cx, cy) } else { (0.0, 0.0) };
        match cmd.to_ascii_uppercase() {
            b'M' | b'L' => {
                let (x, y) = (ox + next_num(b, &mut i)?, oy + next_num(b, &mut i)?);
                if cmd.eq_ignore_ascii_case(&b'M') {
                    pb.move_to(x, y);
                    (sx, sy) = (x, y);
                    cmd = if rel { b'l' } else { b'L' };
                } else {
                    pb.line_to(x, y);
                }
                (cx, cy, last_ctrl) = (x, y, None);
            }
            b'H' => {
                cx = ox + next_num(b, &mut i)?;
                pb.line_to(cx, cy);
                last_ctrl = None;
            }
            b'V' => {
                cy = oy + next_num(b, &mut i)?;
                pb.line_to(cx, cy);
                last_ctrl = None;
            }
            b'C' | b'S' => {
                let (x1, y1) = if cmd.eq_ignore_ascii_case(&b'C') {
                    (ox + next_num(b, &mut i)?, oy + next_num(b, &mut i)?)
                } else {
                    last_ctrl.map_or((cx, cy), |(lx, ly)| (2.0 * cx - lx, 2.0 * cy - ly))
                };
                let (x2, y2) = (ox + next_num(b, &mut i)?, oy + next_num(b, &mut i)?);
                let (x, y) = (ox + next_num(b, &mut i)?, oy + next_num(b, &mut i)?);
                pb.cubic_to(x1, y1, x2, y2, x, y);
                (cx, cy, last_ctrl) = (x, y, Some((x2, y2)));
            }
            _ => return None,
        }
    }
    pb.finish()
}

fn cached_icon_path(name: &str) -> Option<&'static tiny_skia::Path> {
    static CACHE: std::sync::OnceLock<std::collections::HashMap<&'static str, tiny_skia::Path>> =
        std::sync::OnceLock::new();
    CACHE
        .get_or_init(|| {
            let stroke = make_stroke(1.9);
            let lines = NAV_LINES.iter().filter_map(|&(name, data)| {
                let outline = parse_svg_path(data)?.stroke(&stroke, 2.0)?;
                Some((name, outline))
            });
            MATERIAL
                .iter()
                .filter_map(|&(n, d)| parse_svg_path(d).map(|p| (n, p)))
                .chain(lines)
                .collect()
        })
        .get(name)
}

pub fn draw_icon(pixmap: &mut Pixmap, icon: &str, x: f32, y: f32, size: f32, color: Color) {
    let s = size;
    let mut paint = Paint::default();
    paint.set_color_rgba8(
        (color.r * 255.0) as u8,
        (color.g * 255.0) as u8,
        (color.b * 255.0) as u8,
        (color.a * 255.0) as u8,
    );
    if let Some(path) = cached_icon_path(icon) {
        // Material canlı alanı 2..22 (20 birim): `size` bu 20 birime eşlenir.
        let k = s / 20.0;
        let t = Transform::from_row(k, 0.0, 0.0, k, x - 2.0 * k, y - 2.0 * k);
        pixmap.fill_path(path, &paint, FillRule::Winding, t, None);
        return;
    }
    let stroke = make_stroke(s * 0.1);

    match icon {
        "user" => {
            let cx = x + s * 0.5;
            let cy = y + s * 0.5;
            let mut pb = PathBuilder::new();
            // Head circle
            let hr = s * 0.18;
            let hk = hr * 0.55;
            pb.move_to(cx, cy - s * 0.33);
            pb.quad_to(cx + hk, cy - s * 0.33, cx + hr, cy - s * 0.33 + hk);
            pb.quad_to(cx + hr, cy - s * 0.15, cx + hk, cy - s * 0.15);
            pb.quad_to(cx, cy - s * 0.15, cx - hk, cy - s * 0.15);
            pb.quad_to(cx - hr, cy - s * 0.15, cx - hr, cy - s * 0.33 + hk);
            pb.quad_to(cx - hr, cy - s * 0.33, cx - hk, cy - s * 0.33);
            pb.quad_to(cx, cy - s * 0.33, cx, cy - s * 0.33);
            pb.close();
            // Body
            pb.move_to(cx - s * 0.35, y + s * 0.85);
            pb.line_to(cx - s * 0.35, y + s * 0.6);
            pb.quad_to(cx - s * 0.35, y + s * 0.35, cx, y + s * 0.35);
            pb.quad_to(cx + s * 0.35, y + s * 0.35, cx + s * 0.35, y + s * 0.6);
            pb.line_to(cx + s * 0.35, y + s * 0.85);
            pb.close();
            if let Some(p) = pb.finish() {
                pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
        "bookmark" => {
            let mut pb = PathBuilder::new();
            pb.move_to(x + s * 0.2, y + s * 0.1);
            pb.line_to(x + s * 0.8, y + s * 0.1);
            pb.line_to(x + s * 0.8, y + s * 0.85);
            pb.line_to(x + s * 0.5, y + s * 0.65);
            pb.line_to(x + s * 0.2, y + s * 0.85);
            pb.close();
            if let Some(p) = pb.finish() {
                pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
        }
        "win_minimize" => {
            let y_mid = (y + s * 0.5).round() + 0.5;
            let thin = Stroke {
                width: (s * 0.1).clamp(1.0, 1.25),
                miter_limit: 4.0,
                line_cap: tiny_skia::LineCap::Butt,
                line_join: tiny_skia::LineJoin::Miter,
                dash: None,
            };
            let mut pb = PathBuilder::new();
            pb.move_to(x + s * 0.05, y_mid);
            pb.line_to(x + s * 0.95, y_mid);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &thin, Transform::identity(), None);
            }
        }
        "win_maximize" => {
            let thin = Stroke {
                width: (s * 0.1).clamp(1.0, 1.25),
                miter_limit: 4.0,
                line_cap: tiny_skia::LineCap::Square,
                line_join: tiny_skia::LineJoin::Miter,
                dash: None,
            };
            let pad = s * 0.08;
            let mut pb = PathBuilder::new();
            pb.move_to(x + pad, y + pad);
            pb.line_to(x + s - pad, y + pad);
            pb.line_to(x + s - pad, y + s - pad);
            pb.line_to(x + pad, y + s - pad);
            pb.close();
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &thin, Transform::identity(), None);
            }
        }
        "win_restore" => {
            let thin = Stroke {
                width: (s * 0.1).clamp(1.0, 1.2),
                miter_limit: 4.0,
                line_cap: tiny_skia::LineCap::Square,
                line_join: tiny_skia::LineJoin::Miter,
                dash: None,
            };
            // Back square (top-right offset)
            let mut pb = PathBuilder::new();
            pb.move_to(x + s * 0.28, y + s * 0.24);
            pb.line_to(x + s * 0.28, y + s * 0.08);
            pb.line_to(x + s * 0.92, y + s * 0.08);
            pb.line_to(x + s * 0.92, y + s * 0.72);
            pb.line_to(x + s * 0.76, y + s * 0.72);
            // Front square
            pb.move_to(x + s * 0.08, y + s * 0.28);
            pb.line_to(x + s * 0.72, y + s * 0.28);
            pb.line_to(x + s * 0.72, y + s * 0.92);
            pb.line_to(x + s * 0.08, y + s * 0.92);
            pb.close();
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &thin, Transform::identity(), None);
            }
        }
        "win_close" => {
            let thin = make_stroke((s * 0.1).clamp(1.0, 1.25));
            let mut pb = PathBuilder::new();
            pb.move_to(x + s * 0.1, y + s * 0.1);
            pb.line_to(x + s * 0.9, y + s * 0.9);
            pb.move_to(x + s * 0.9, y + s * 0.1);
            pb.line_to(x + s * 0.1, y + s * 0.9);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &thin, Transform::identity(), None);
            }
        }
        "cookie" => {
            let cx = x + s * 0.5;
            let cy = y + s * 0.5;
            let r = s * 0.38;
            let k = r * 0.55;
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy - r);
            pb.quad_to(cx + k, cy - r, cx + r, cy - k);
            pb.quad_to(cx + r, cy, cx + r, cy + k);
            pb.quad_to(cx + r, cy + r, cx + k, cy + r);
            pb.quad_to(cx, cy + r, cx - k, cy + r);
            pb.quad_to(cx - r, cy + r, cx - r, cy + k);
            pb.quad_to(cx - r, cy, cx - r, cy - k);
            pb.quad_to(cx - k, cy - r, cx, cy - r);
            pb.close();
            if let Some(p) = pb.finish() {
                pixmap.fill_path(&p, &paint, FillRule::Winding, Transform::identity(), None);
            }
            // Chips
            let mut fill_paint = Paint::default();
            fill_paint.set_color_rgba8(255, 255, 255, 200);
            for (dx, dy, dr) in &[(0.15, -0.1, 0.06), (-0.12, 0.12, 0.05), (0.1, 0.15, 0.04), (-0.15, -0.08, 0.05)] {
                let mut pb2 = PathBuilder::new();
                let chip_cx = cx + s * dx;
                let chip_cy = cy + s * dy;
                let chip_r = s * dr;
                let chip_k = chip_r * 0.55;
                pb2.move_to(chip_cx, chip_cy - chip_r);
                pb2.quad_to(chip_cx + chip_k, chip_cy - chip_r, chip_cx + chip_r, chip_cy - chip_k);
                pb2.quad_to(chip_cx + chip_r, chip_cy, chip_cx + chip_r, chip_cy + chip_k);
                pb2.quad_to(chip_cx + chip_r, chip_cy + chip_r, chip_cx + chip_k, chip_cy + chip_r);
                pb2.quad_to(chip_cx, chip_cy + chip_r, chip_cx - chip_k, chip_cy + chip_r);
                pb2.quad_to(chip_cx - chip_r, chip_cy + chip_r, chip_cx - chip_r, chip_cy + chip_k);
                pb2.quad_to(chip_cx - chip_r, chip_cy, chip_cx - chip_r, chip_cy - chip_k);
                pb2.quad_to(chip_cx - chip_k, chip_cy - chip_r, chip_cx, chip_cy - chip_r);
                pb2.close();
                if let Some(p) = pb2.finish() {
                    pixmap.fill_path(&p, &fill_paint, FillRule::Winding, Transform::identity(), None);
                }
            }
        }
        "devtools" => {
            let mut pb = PathBuilder::new();
            pb.move_to(x + s * 0.25, y + s * 0.2);
            pb.line_to(x + s * 0.1, y + s * 0.5);
            pb.line_to(x + s * 0.25, y + s * 0.8);
            pb.move_to(x + s * 0.75, y + s * 0.2);
            pb.line_to(x + s * 0.9, y + s * 0.5);
            pb.line_to(x + s * 0.75, y + s * 0.8);
            pb.move_to(x + s * 0.55, y + s * 0.15);
            pb.line_to(x + s * 0.45, y + s * 0.85);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        "incognito" => {
            let cx = x + s * 0.5;
            let cy = y + s * 0.5;
            let lr = s * 0.15;
            let lk = lr * 0.55;
            let mut pb = PathBuilder::new();
            // Left lens
            pb.move_to(cx - s * 0.2, cy - lr);
            pb.quad_to(cx - s * 0.2 + lk, cy - lr, cx - s * 0.2 + lr, cy - lr + lk);
            pb.quad_to(cx - s * 0.2 + lr, cy, cx - s * 0.2 + lr, cy + lr - lk);
            pb.quad_to(cx - s * 0.2 + lk, cy + lr, cx - s * 0.2, cy + lr);
            pb.quad_to(cx - s * 0.2 - lk, cy + lr, cx - s * 0.2 - lr, cy + lr - lk);
            pb.quad_to(cx - s * 0.2 - lr, cy, cx - s * 0.2 - lr, cy - lr + lk);
            pb.quad_to(cx - s * 0.2 - lk, cy - lr, cx - s * 0.2, cy - lr);
            pb.close();
            // Right lens
            pb.move_to(cx + s * 0.2, cy - lr);
            pb.quad_to(cx + s * 0.2 + lk, cy - lr, cx + s * 0.2 + lr, cy - lr + lk);
            pb.quad_to(cx + s * 0.2 + lr, cy, cx + s * 0.2 + lr, cy + lr - lk);
            pb.quad_to(cx + s * 0.2 + lk, cy + lr, cx + s * 0.2, cy + lr);
            pb.quad_to(cx + s * 0.2 - lk, cy + lr, cx + s * 0.2 - lr, cy + lr - lk);
            pb.quad_to(cx + s * 0.2 - lr, cy, cx + s * 0.2 - lr, cy - lr + lk);
            pb.quad_to(cx + s * 0.2 - lk, cy - lr, cx + s * 0.2, cy - lr);
            pb.close();
            // Bridge
            pb.move_to(cx - s * 0.05, cy - lr);
            pb.line_to(cx + s * 0.05, cy - lr);
            if let Some(p) = pb.finish() {
                pixmap.stroke_path(&p, &paint, &stroke, Transform::identity(), None);
            }
        }
        _ => {
            crate::render::draw_ui_text(pixmap, icon, x, y, size, size * 0.8, color, crate::types::TextAlign::Center);
        }
    }
}

/// Helper to append a rounded rectangle path into a `PathBuilder`.
fn push_rounded_rect(pb: &mut PathBuilder, x: f32, y: f32, w: f32, h: f32, r: f32) {
    let r = r.min(w * 0.5).min(h * 0.5);
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.quad_to(x + w, y, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.quad_to(x + w, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.quad_to(x, y + h, x, y + h - r);
    pb.line_to(x, y + r);
    pb.quad_to(x, y, x + r, y);
    pb.close();
}

/// Renders the OxiBrowser application icon as straight (unpremultiplied) RGBA bytes.
/// Uses a rounded blue-teal gradient badge with a subtle inner highlight and a crisp white "O" ring.
pub fn create_app_icon_rgba(size: u32) -> Vec<u8> {
    if size == 0 {
        return Vec::new();
    }
    let Some(mut pixmap) = Pixmap::new(size, size) else {
        return vec![0u8; (size as usize) * (size as usize) * 4];
    };

    let s = size as f32;
    let margin = s * 0.06;
    let badge_w = s - margin * 2.0;
    let corner_r = s * 0.22;

    // 1. Rounded badge with blue -> teal linear gradient fill
    let mut bg_pb = PathBuilder::new();
    push_rounded_rect(&mut bg_pb, margin, margin, badge_w, badge_w, corner_r);
    if let Some(bg_path) = bg_pb.finish() {
        let mut grad_paint = Paint::default();
        grad_paint.anti_alias = true;
        let shader = tiny_skia::LinearGradient::new(
            tiny_skia::Point::from_xy(0.0, margin),
            tiny_skia::Point::from_xy(s, s - margin),
            vec![
                tiny_skia::GradientStop::new(0.0, tiny_skia::Color::from_rgba8(30, 100, 200, 255)),
                tiny_skia::GradientStop::new(0.55, tiny_skia::Color::from_rgba8(20, 148, 178, 255)),
                tiny_skia::GradientStop::new(1.0, tiny_skia::Color::from_rgba8(15, 118, 110, 255)),
            ],
            tiny_skia::SpreadMode::Pad,
            Transform::identity(),
        );
        if let Some(sh) = shader {
            grad_paint.shader = sh;
        } else {
            grad_paint.set_color_rgba8(15, 118, 110, 255);
        }
        pixmap.fill_path(&bg_path, &grad_paint, FillRule::Winding, Transform::identity(), None);
    }

    // 2. Subtle inner rounded overlay (matches scripts/generate_icons.py motif)
    let inner_margin = s * 0.14;
    let inner_w = s - inner_margin * 2.0;
    let mut inner_pb = PathBuilder::new();
    push_rounded_rect(&mut inner_pb, inner_margin, inner_margin, inner_w, inner_w, s * 0.16);
    if let Some(inner_path) = inner_pb.finish() {
        let mut overlay_paint = Paint::default();
        overlay_paint.anti_alias = true;
        overlay_paint.set_color_rgba8(255, 255, 255, 38);
        pixmap.fill_path(&inner_path, &overlay_paint, FillRule::Winding, Transform::identity(), None);
    }

    // 3. Crisp white "O" ring
    let cx = s * 0.5;
    let cy = s * 0.5;
    let ring_r = s * 0.24;
    if let Some(ring_path) = PathBuilder::from_circle(cx, cy, ring_r) {
        let mut ring_paint = Paint::default();
        ring_paint.anti_alias = true;
        ring_paint.set_color_rgba8(255, 255, 255, 240);
        let ring_stroke = make_stroke((s * 0.085).max(1.5));
        pixmap.stroke_path(&ring_path, &ring_paint, &ring_stroke, Transform::identity(), None);
    }

    // Convert tiny-skia premultiplied RGBA -> straight RGBA for winit::window::Icon
    let src = pixmap.data();
    let mut out = Vec::with_capacity(src.len());
    for px in src.chunks_exact(4) {
        let a = px[3];
        if a == 0 {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else if a == 255 {
            out.extend_from_slice(px);
        } else {
            let af = a as f32 / 255.0;
            let r = ((px[0] as f32 / af).round()).clamp(0.0, 255.0) as u8;
            let g = ((px[1] as f32 / af).round()).clamp(0.0, 255.0) as u8;
            let b = ((px[2] as f32 / af).round()).clamp(0.0, 255.0) as u8;
            out.extend_from_slice(&[r, g, b, a]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_material_icon_parses_and_fits_the_24_unit_viewbox() {
        for &(name, d) in MATERIAL {
            let path = parse_svg_path(d).unwrap_or_else(|| panic!("{name} ayrıştırılamadı"));
            let b = path.bounds();
            assert!(
                b.left() >= -0.1 && b.top() >= -0.1 && b.right() <= 24.1 && b.bottom() <= 24.1,
                "{name} viewBox dışında: {b:?}"
            );
        }
    }

    #[test]
    fn navigation_icons_keep_their_bounds_and_tint_at_common_scales() {
        for &(name, _) in NAV_LINES {
            assert!(cached_icon_path(name).is_some(), "{name}");
            for size in [16, 20, 24, 30] {
                let mut frame = Pixmap::new(size + 8, size + 8).unwrap();
                draw_icon(&mut frame, name, 4.0, 4.0, size as f32, Color::new(0, 155, 0, 255));
                assert!(count_non_transparent(&frame) > 15, "{name} {size}");
                for (i, px) in frame.data().chunks_exact(4).enumerate() {
                    if px[3] == 0 {
                        continue;
                    }
                    let x = i as u32 % frame.width();
                    let y = i as u32 / frame.width();
                    assert!((3..size + 5).contains(&x) && (3..size + 5).contains(&y), "{name}");
                    assert_eq!((px[0], px[2]), (0, 0));
                }
            }
        }
    }

    fn count_non_transparent(pixmap: &Pixmap) -> usize {
        pixmap
            .data()
            .chunks_exact(4)
            .filter(|px| px[3] > 0)
            .count()
    }

    #[test]
    fn app_icon_rgba_has_expected_size_and_opaque_pixels() {
        let rgba = create_app_icon_rgba(64);
        assert_eq!(rgba.len(), 64 * 64 * 4);
        let opaque_count = rgba.chunks_exact(4).filter(|px| px[3] == 255).count();
        assert!(
            opaque_count > 1000,
            "expected substantial opaque pixels in 64x64 app icon, got {opaque_count}"
        );
        // Center pixel sits inside the rounded badge
        let center_idx = (32 * 64 + 32) * 4;
        assert_eq!(rgba[center_idx + 3], 255);
    }

    #[test]
    fn all_vector_icons_draw_non_transparent_pixels() {
        let names = [
            "back",
            "forward",
            "refresh",
            "close",
            "plus",
            "star",
            "star_outline",
            "user",
            "menu",
            "lock",
            "search",
            "download",
            "history",
            "bookmark",
            "globe",
            "settings",
            "key",
            "cookie",
            "sync",
            "extension",
            "devtools",
            "incognito",
            "win_minimize",
            "win_maximize",
            "win_restore",
            "win_close",
            "dark_mode",
            "light_mode",
            "view_sidebar",
            "splitscreen",
            "volume_up",
            "volume_off",
            "bolt",
        ];
        let color = Color::from_f32(0.1, 0.2, 0.3, 1.0);
        for name in names {
            let mut pixmap = Pixmap::new(32, 32).expect("32x32 pixmap");
            draw_icon(&mut pixmap, name, 4.0, 4.0, 24.0, color);
            let drawn = count_non_transparent(&pixmap);
            assert!(
                drawn > 0,
                "icon '{name}' drew zero non-transparent pixels on 32x32 pixmap"
            );
        }
    }

    #[test]
    fn windows_app_icon_ico_exists_and_has_valid_header() {
        let ico_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("assets")
            .join("AppIcon.ico");
        let bytes = std::fs::read(&ico_path)
            .unwrap_or_else(|e| panic!("failed to read {}: {e}", ico_path.display()));
        assert!(
            bytes.len() >= 4,
            "AppIcon.ico is unexpectedly small ({} bytes)",
            bytes.len()
        );
        assert_eq!(
            &bytes[0..4],
            &[0x00, 0x00, 0x01, 0x00],
            "AppIcon.ico missing valid ICO header"
        );
    }

    #[test]
    fn refresh_and_lock_icons_render_colored_strokes() {
        let teal = Color::from_f32(0.06, 0.46, 0.43, 1.0);

        let mut refresh_pm = Pixmap::new(32, 32).expect("32x32 pixmap");
        draw_icon(&mut refresh_pm, "refresh", 4.0, 4.0, 24.0, teal);
        let refresh_colored = refresh_pm
            .data()
            .chunks_exact(4)
            .filter(|px| px[3] > 0 && px[1] > px[0])
            .count();
        assert!(
            refresh_colored > 15,
            "expected colored strokes for 'refresh' icon, got {refresh_colored}"
        );

        let mut lock_pm = Pixmap::new(32, 32).expect("32x32 pixmap");
        draw_icon(&mut lock_pm, "lock", 4.0, 4.0, 24.0, teal);
        let lock_colored = lock_pm
            .data()
            .chunks_exact(4)
            .filter(|px| px[3] > 0 && px[1] > px[0])
            .count();
        assert!(
            lock_colored > 15,
            "expected colored strokes/fill for 'lock' icon, got {lock_colored}"
        );
    }
}
