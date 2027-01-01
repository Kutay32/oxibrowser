# Third-Party Notices — OxiBrowser

OxiBrowser is licensed under the **MIT License** (see [LICENSE](LICENSE)).
Generated from `cargo metadata --format-version 1` after dependency cleanup.

## Direct Dependencies (29 entries)

| Crate | Version | SPDX License | Repository |
|---|---|---|---|
| `accesskit` | `0.25.2` | `MIT OR Apache-2.0` | https://github.com/AccessKit/accesskit |
| `accesskit_winit` | `0.34.3` | `Apache-2.0` | https://github.com/AccessKit/accesskit |
| `base64` | `0.22.1` | `MIT OR Apache-2.0` | https://github.com/marshallpierce/rust-base64 |
| `base64` | `0.23.1` | `MIT OR Apache-2.0` | https://github.com/marshallpierce/rust-base64 |
| `cosmic-text` | `0.19.0` | `MIT OR Apache-2.0` | https://github.com/pop-os/cosmic-text |
| `dirs` | `6.0.0` | `MIT OR Apache-2.0` | https://github.com/soc/dirs-rs |
| `env_logger` | `0.11.13` | `MIT OR Apache-2.0` | https://github.com/rust-cli/env_logger |
| `log` | `0.4.35` | `MIT OR Apache-2.0` | https://github.com/rust-lang/log |
| `objc2` | `0.5.3` | `MIT` | https://github.com/madsmtm/objc2 |
| `objc2` | `0.6.5` | `MIT` | https://github.com/madsmtm/objc2 |
| `objc2-app-kit` | `0.2.2` | `MIT` | https://github.com/madsmtm/objc2 |
| `objc2-app-kit` | `0.3.2` | `Zlib OR Apache-2.0 OR MIT` | https://github.com/madsmtm/objc2 |
| `objc2-foundation` | `0.2.2` | `MIT` | https://github.com/madsmtm/objc2 |
| `objc2-foundation` | `0.3.2` | `MIT` | https://github.com/madsmtm/objc2 |
| `reqwest` | `0.12.28` | `MIT OR Apache-2.0` | https://github.com/seanmonstar/reqwest |
| `ring` | `0.17.14` | `Apache-2.0 AND ISC` | https://github.com/briansmith/ring |
| `rusqlite` | `0.44.0` | `MIT` | https://github.com/rusqlite/rusqlite |
| `serde` | `1.0.230` | `MIT OR Apache-2.0` | https://github.com/serde-rs/serde |
| `serde_json` | `1.0.157` | `MIT OR Apache-2.0` | https://github.com/serde-rs/json |
| `softbuffer` | `0.4.8` | `MIT OR Apache-2.0` | https://github.com/rust-windowing/softbuffer |
| `tiny-skia` | `0.11.4` | `BSD-3-Clause` | https://github.com/RazrFalcon/tiny-skia |
| `tokio` | `1.55.0` | `MIT` | https://github.com/tokio-rs/tokio |
| `unicode-segmentation` | `1.14.0` | `MIT OR Apache-2.0` | https://github.com/unicode-rs/unicode-segmentation |
| `url` | `2.5.9` | `MIT OR Apache-2.0` | https://github.com/servo/rust-url |
| `windows` | `0.61.3` | `MIT OR Apache-2.0` | https://github.com/microsoft/windows-rs |
| `winit` | `0.30.13` | `Apache-2.0` | https://github.com/rust-windowing/winit |
| `wry` | `0.55.1` | `Apache-2.0 OR MIT` | https://github.com/tauri-apps/wry |
| `zeroize` | `1.9.2` | `Apache-2.0 OR MIT` | https://github.com/RustCrypto/utils |
| `zip` | `2` | `MIT` | https://github.com/zip-rs/zip2 |

## Transitive Dependency License Summary (543 external crates across all targets)

| Count | SPDX License Expression |
|---:|---|
| 214 | `MIT OR Apache-2.0` |
| 127 | `MIT` |
| 28 | `Apache-2.0 OR MIT` |
| 18 | `Unicode-3.0` |
| 17 | `MIT/Apache-2.0` |
| 17 | `Zlib OR Apache-2.0 OR MIT` |
| 8 | `Apache-2.0` |
| 6 | `Unlicense OR MIT` |
| 6 | `Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT` |
| 5 | `MPL-2.0` |
| 5 | `MIT OR Apache-2.0 OR Zlib` |
| 3 | `Zlib` |
| 3 | `ISC` |
| 3 | `BSD-3-Clause` |
| 2 | `Apache-2.0 OR ISC OR MIT` |
| 2 | `MIT OR Zlib OR Apache-2.0` |
| 2 | `BSD-3-Clause OR MIT OR Apache-2.0` |
| 2 | `Unlicense/MIT` |
| 2 | `BSD-2-Clause OR Apache-2.0 OR MIT` |
| 1 | `0BSD OR MIT OR Apache-2.0` |
| 1 | `BSD-2-Clause` |
| 1 | `Apache-2.0/MIT` |
| 1 | `Apache-2.0 AND MIT` |
| 1 | `CC0-1.0 OR MIT-0 OR Apache-2.0` |
| 1 | `MIT OR Apache-2.0 OR LGPL-2.1-or-later` |
| 1 | `Apache-2.0 AND ISC` |
| 1 | `Apache-2.0 OR BSL-1.0` |
| 1 | `Apache-2.0 OR GPL-2.0-only` |
| 1 | `Apache-2.0 WITH LLVM-exception` |
| 1 | `(MIT OR Apache-2.0) AND Unicode-3.0` |
| 1 | `CDLA-Permissive-2.0` |

> Note: Unused `cssparser` (MPL-2.0), `image`, `raw-window-handle`, and `unicode-linebreak` were removed from `Cargo.toml`.
> Note: Direct dependencies `ab_glyph` (`0.2.33`, `Apache-2.0`) and `fontdb` (`0.16.2`, `MIT`) were replaced by `cosmic-text` (`0.19.0`, `MIT OR Apache-2.0`), which brings `harfrust`, `swash`, `skrifa`, and `fontdb` (`0.23.0`) transitively.
> Note: Direct dependencies `accesskit` (`0.25.2`, `MIT OR Apache-2.0`) and `accesskit_winit` (`0.34.3`, `Apache-2.0`) were added for cross-platform accessibility (Windows UIA, macOS NSAccessibility, Linux AT-SPI via default `async-io`). Total external crates across all targets: `543` (`cargo metadata --format-version 1 --locked`).
> Note: Transitive `self_cell` (`1.3.0`) is dual-licensed `Apache-2.0 OR GPL-2.0-only`; OxiBrowser elects the permissive `Apache-2.0` license.
> Note: Transitive `r-efi` (`7.2.0`) is multi-licensed `MIT OR Apache-2.0 OR LGPL-2.1-or-later`; OxiBrowser elects `MIT`/`Apache-2.0`.
> Note: `ring` uses a permissive OpenSSL/ISC-style multi-license; inspect the crate's `LICENSE` file before commercial redistribution.
> Note: `rusqlite` (`features = ["bundled"]`) compiles `libsqlite3-sys` (`0.41.0`, `MIT`) with bundled SQLite (`Public Domain`, https://www.sqlite.org/copyright.html).

## Bundled Vector Assets

| Asset | License | Source |
|---|---|---|
| Google Material Design Icons (SVG path data in `src/icons.rs`) | `Apache-2.0` | https://github.com/google/material-design-icons |

## Runtime Browser Extensions (Downloaded Dynamically)

| Extension | License | Source | Notes |
|---|---|---|---|
| uBlock Origin Lite (uBOL) | `GPL-3.0` | https://github.com/uBlockOrigin/uBOL-home | İsteğe bağlı bağımsız WebView2 MV3 uzantısı; çalışma zamanında kullanıcı profiline indirilir, OxiBrowser MIT kaynak koduna/ikilisine gömülmez. |
