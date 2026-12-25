/// Built-in internal page stylesheets for OxiBrowser (`about:*` and error pages).

/// Calm consumer Start Page stylesheet (`about:welcome`) fitting cleanly inside `1200x800`.
pub fn welcome_css() -> &'static str {
    r#"
body { font-family: "Segoe UI Variable Text", "Segoe UI", -apple-system, BlinkMacSystemFont, sans-serif; margin: 0; background: #f8fafc; color: #1f2937; }
.start-shell { max-width: 780px; margin: 0 auto; padding: 36px 24px 24px 24px; }
.start-top { display: flex; align-items: center; justify-content: space-between; gap: 12px; margin-bottom: 52px; }
.start-brand { display: flex; align-items: center; gap: 10px; }
.start-logo { display: inline-block; width: 26px; height: 26px; border-radius: 7px; background: #0f766e; color: #ffffff; font-size: 14px; font-weight: 700; text-align: center; line-height: 26px; }
.start-wordmark { font-size: 15px; font-weight: 700; color: #0f172a; letter-spacing: -0.01em; }
.start-clock { font-size: 13px; color: #64748b; margin-left: 6px; }
.start-pills { display: flex; align-items: center; gap: 8px; }
.status-pill { display: inline-block; padding: 4px 10px; border-radius: 999px; font-size: 12px; font-weight: 600; background: #ecfdf5; color: #065f46; border: 1px solid #a7f3d0; text-decoration: none; }
.status-pill-muted { background: #f1f5f9; color: #475569; border: 1px solid #cbd5e1; }
.status-pill:hover { text-decoration: none; background: #d1fae5; }
.start-hero { text-align: center; margin-bottom: 34px; }
.start-greeting { margin: 0 0 18px 0; font-size: 32px; font-weight: 600; color: #0f172a; letter-spacing: -0.02em; }
.search-form { display: flex; align-items: center; max-width: 600px; margin: 0 auto; background: #ffffff; border: 1px solid #cbd5e1; border-radius: 26px; padding: 6px 8px 6px 18px; }
.search-form input { flex: 1; border: 0; outline: 0; background: transparent; font-size: 15px; color: #0f172a; padding: 8px 6px; font-family: inherit; }
.search-form button { border: 0; border-radius: 20px; background: #0f766e; color: #ffffff; font-size: 13.5px; font-weight: 600; padding: 9px 18px; cursor: pointer; font-family: inherit; }
.search-form button:hover { background: #115e59; }
.shortcut-grid { display: grid; grid-template-columns: repeat(4, 1fr); gap: 14px; max-width: 640px; margin: 0 auto 44px auto; }
.shortcut-tile { display: block; background: #ffffff; border: 1px solid #e2e8f0; border-radius: 12px; padding: 14px 10px; text-align: center; text-decoration: none; color: #0f172a; }
.shortcut-tile:hover { border-color: #0f766e; background: #f0fdfa; text-decoration: none; }
.shortcut-icon { display: inline-block; width: 38px; height: 38px; border-radius: 10px; line-height: 38px; font-size: 16px; font-weight: 700; color: #ffffff; margin-bottom: 8px; }
.shortcut-title { display: block; font-size: 13px; font-weight: 600; color: #1e293b; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
.shortcut-host { display: block; font-size: 11.5px; color: #64748b; margin-top: 2px; overflow: hidden; white-space: nowrap; text-overflow: ellipsis; }
.start-footer { display: flex; justify-content: center; gap: 22px; padding-top: 14px; border-top: 1px solid #e2e8f0; }
.start-footer a { color: #475569; font-size: 13px; font-weight: 600; text-decoration: none; }
.start-footer a:hover { color: #0f766e; text-decoration: underline; }
"#
}

/// Clean card-list stylesheet for history, downloads, bookmarks, passwords, etc.
pub fn list_page_css() -> &'static str {
    r#"
body { font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; margin: 0; background: #f8fafc; color: #1f2937; }
main { max-width: 920px; margin: 0 auto; padding: 28px 24px; }
h1 { margin: 0 0 6px 0; color: #111827; font-size: 28px; }
p { margin: 0 0 18px 0; color: #64748b; font-size: 14px; }
ul { list-style: none; margin: 0; padding: 0; background: #ffffff; border: 1px solid #d7dee8; border-radius: 8px; overflow: hidden; }
li { padding: 12px 16px; border-bottom: 1px solid #e5e7eb; }
li:last-child { border-bottom: 0; }
li > a, li > strong { display: block; color: #0f766e; text-decoration: none; font-size: 15px; }
a { color: #0f766e; text-decoration: none; font-weight: 600; }
a:hover { text-decoration: underline; }
.footer-links { display: flex; flex-wrap: wrap; gap: 14px; margin-top: 16px; }
small { display: block; margin-top: 4px; color: #64748b; word-break: break-all; font-size: 12.5px; }
.badge-ok { display: inline-block; padding: 2px 8px; border-radius: 999px; font-size: 12px; font-weight: 600; background: #dcfce7; color: #166534; border: 1px solid #bbf7d0; }
.badge-warn { display: inline-block; padding: 2px 8px; border-radius: 999px; font-size: 12px; font-weight: 600; background: #fef3c7; color: #92400e; border: 1px solid #fde68a; }
.badge-err { display: inline-block; padding: 2px 8px; border-radius: 999px; font-size: 12px; font-weight: 600; background: #fee2e2; color: #991b1b; border: 1px solid #fecaca; }
.toolbar-row { display: flex; flex-wrap: wrap; align-items: center; gap: 10px; margin-bottom: 14px; }
.toolbar-row input { padding: 7px 11px; border: 1px solid #cbd5e1; border-radius: 6px; font-size: 13.5px; background: #ffffff; color: #0f172a; min-width: 240px; }
.btn-primary { cursor: pointer; border: 1px solid #0f766e; background: #0f766e; color: #ffffff; border-radius: 6px; padding: 7px 13px; font-size: 13px; font-weight: 600; font-family: inherit; }
.btn-primary:hover { background: #115e59; }
.group-hdr { background: #f1f5f9; font-weight: 700; color: #334155; font-size: 13px; padding: 8px 16px; }
.item-actions { display: flex; flex-wrap: wrap; gap: 12px; margin-top: 6px; font-size: 12.5px; }
.section-hdr { background: #f1f5f9; font-weight: 700; color: #1e293b; font-size: 13px; padding: 9px 16px; }
.pill-row { display: flex; flex-wrap: wrap; gap: 8px; margin-top: 8px; }
.pill-link { display: inline-block; padding: 5px 11px; border-radius: 999px; font-size: 12.5px; font-weight: 600; background: #f8fafc; color: #334155; border: 1px solid #cbd5e1; text-decoration: none; }
.pill-link:hover { background: #e2e8f0; text-decoration: none; }
.pill-active { background: #0f766e; color: #ffffff; border-color: #0f766e; }
.pill-active:hover { background: #115e59; color: #ffffff; }
.btn-secondary { cursor: pointer; border: 1px solid #cbd5e1; background: #f8fafc; color: #0f172a; border-radius: 6px; padding: 7px 13px; font-size: 13px; font-weight: 600; font-family: inherit; }
.btn-secondary:hover { background: #e2e8f0; }
.adv-box { margin-top: 16px; background: #ffffff; border: 1px solid #d7dee8; border-radius: 8px; padding: 12px 16px; }
.adv-box summary { cursor: pointer; font-weight: 700; color: #334155; font-size: 14px; }
.adv-grid { display: flex; flex-wrap: wrap; gap: 10px 18px; margin-top: 12px; font-size: 13.5px; }
"#
}

/// Stylesheet for `about:version`.
pub fn version_css() -> &'static str {
    r#"
body { font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; margin: 28px; color: #1f2937; background: #f8fafc; }
.box { max-width: 680px; border: 1px solid #d7dee8; padding: 22px 24px; background: #ffffff; border-radius: 8px; }
h1 { margin: 0 0 8px 0; color: #0f766e; font-size: 26px; }
p { line-height: 1.5; font-size: 14px; color: #334155; }
a { color: #0f766e; font-weight: 600; text-decoration: none; }
a:hover { text-decoration: underline; }
"#
}

/// Stylesheet for navigation/network error pages.
pub fn error_css() -> &'static str {
    r#"
body { font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Helvetica, Arial, sans-serif; margin: 28px; background: #fff7ed; color: #1f2937; }
.box { max-width: 760px; background: #ffffff; border: 1px solid #fed7aa; padding: 22px 24px; border-radius: 8px; }
h1 { margin: 0 0 10px 0; color: #c2410c; font-size: 26px; }
p { line-height: 1.5; font-size: 14px; color: #334155; }
code { color: #7c2d12; background: #ffedd5; padding: 2px 6px; border-radius: 4px; font-size: 13px; }
a { color: #0f766e; font-weight: 600; text-decoration: none; }
a:hover { text-decoration: underline; }
"#
}

/// Stylesheet for `about:vault` (1Password-inspired slate/teal OxiVault UI).
pub fn vault_css() -> &'static str {
    r#"
body { font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; margin: 0; background: #f1f5f9; color: #0f172a; }
main { max-width: 980px; margin: 0 auto; padding: 24px 20px 40px 20px; }
h1 { margin: 0; color: #0f172a; font-size: 26px; letter-spacing: -0.02em; }
h2 { margin: 0 0 12px 0; color: #1e293b; font-size: 17px; }
p { margin: 6px 0; font-size: 14px; line-height: 1.45; color: #475569; }
a { color: #0f766e; font-weight: 600; text-decoration: none; }
a:hover { text-decoration: underline; }
.vault-header { display: flex; flex-wrap: wrap; align-items: center; justify-content: space-between; gap: 12px; margin-bottom: 18px; }
.vault-title-row { display: flex; align-items: center; gap: 10px; }
.vault-actions { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }
.status-badge { display: inline-block; padding: 3px 10px; border-radius: 999px; font-size: 12px; font-weight: 700; }
.status-unlocked { background: #dcfce7; color: #166534; border: 1px solid #86efac; }
.status-locked { background: #fef3c7; color: #92400e; border: 1px solid #fcd34d; }
.status-init { background: #e2e8f0; color: #334155; border: 1px solid #cbd5e1; }
.banner { padding: 10px 14px; border-radius: 8px; font-size: 13.5px; margin-bottom: 16px; border: 1px solid #cbd5e1; background: #ffffff; color: #1e293b; }
.banner-ok { background: #f0fdf4; border-color: #86efac; color: #166534; }
.banner-err { background: #fef2f2; border-color: #fca5a5; color: #991b1b; }
.lock-card { max-width: 440px; margin: 40px auto; background: #ffffff; border: 1px solid #cbd5e1; border-radius: 12px; padding: 28px 26px; box-shadow: 0 4px 16px rgba(15, 23, 42, 0.06); }
.lock-icon { font-size: 36px; line-height: 1; margin-bottom: 10px; }
.lock-meta { display: inline-block; margin-bottom: 16px; padding: 3px 10px; border-radius: 999px; background: #f1f5f9; color: #334155; font-size: 12.5px; font-weight: 600; }
.panel { background: #ffffff; border: 1px solid #cbd5e1; border-radius: 10px; padding: 18px 20px; margin-bottom: 18px; }
.form-grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(220px, 1fr)); gap: 10px 12px; }
.field { display: flex; flex-direction: column; gap: 4px; margin-bottom: 10px; }
.field-full { grid-column: 1 / -1; }
label { font-size: 12.5px; font-weight: 600; color: #334155; }
input, select, textarea { box-sizing: border-box; width: 100%; padding: 8px 10px; border: 1px solid #cbd5e1; border-radius: 6px; font-size: 13.5px; color: #0f172a; background: #f8fafc; font-family: inherit; }
input:focus, select:focus, textarea:focus { outline: none; border-color: #0f766e; background: #ffffff; box-shadow: 0 0 0 2px rgba(15, 118, 110, 0.15); }
textarea { min-height: 64px; resize: vertical; }
button { cursor: pointer; border: 1px solid transparent; border-radius: 6px; padding: 8px 13px; font-size: 13px; font-weight: 600; font-family: inherit; }
.btn-primary { background: #0f766e; color: #ffffff; }
.btn-primary:hover { background: #115e59; }
.btn-secondary { background: #ffffff; color: #0f172a; border-color: #cbd5e1; }
.btn-secondary:hover { background: #f8fafc; }
.btn-danger { background: #fef2f2; color: #b91c1c; border-color: #fecaca; }
.btn-danger:hover { background: #fee2e2; }
.btn-sm { padding: 5px 9px; font-size: 12px; }
.gen-bar { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; margin: 8px 0 12px 0; padding: 10px 12px; background: #f0fdfa; border: 1px solid #99f6e4; border-radius: 8px; }
.gen-preview { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 13px; color: #115e59; word-break: break-all; flex: 1; }
.search-bar { display: flex; gap: 8px; margin-bottom: 14px; }
.search-bar input { max-width: 340px; background: #ffffff; }
.entry-list { display: flex; flex-direction: column; gap: 10px; }
.entry-card { background: #ffffff; border: 1px solid #cbd5e1; border-radius: 10px; padding: 14px 16px; }
.entry-card.is-fav { border-left: 4px solid #eab308; }
.entry-top { display: flex; flex-wrap: wrap; justify-content: space-between; align-items: flex-start; gap: 8px; }
.entry-title { font-size: 15.5px; font-weight: 700; color: #0f172a; }
.entry-meta { font-size: 12.5px; color: #64748b; margin-top: 2px; word-break: break-all; }
.cat-chip { display: inline-block; padding: 2px 7px; border-radius: 4px; background: #e2e8f0; color: #334155; font-size: 11px; font-weight: 700; margin-left: 6px; }
.tag-chip { display: inline-block; padding: 2px 7px; border-radius: 999px; background: #f0fdfa; color: #0f766e; border: 1px solid #99f6e4; font-size: 11px; margin-right: 4px; margin-top: 6px; }
.secret-row { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; margin-top: 10px; padding: 7px 10px; background: #f8fafc; border: 1px solid #e2e8f0; border-radius: 6px; }
.secret-val { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 13px; color: #0f172a; flex: 1; word-break: break-all; }
.notes-box { margin-top: 8px; font-size: 13px; color: #334155; background: #f8fafc; border-radius: 6px; padding: 7px 10px; white-space: pre-wrap; word-break: break-word; }
.vault-empty { background: #ffffff; border: 1px dashed #cbd5e1; border-radius: 10px; padding: 24px; text-align: center; color: #64748b; font-size: 14px; }
"#
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_balanced_braces(css: &str) -> bool {
        let mut depth: i32 = 0;
        for ch in css.chars() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth < 0 {
                        return false;
                    }
                }
                _ => {}
            }
        }
        depth == 0
    }

    #[test]
    fn all_page_styles_have_balanced_braces() {
        for (name, css) in [
            ("welcome_css", welcome_css()),
            ("list_page_css", list_page_css()),
            ("version_css", version_css()),
            ("error_css", error_css()),
            ("vault_css", vault_css()),
        ] {
            assert!(
                has_balanced_braces(css),
                "{name} has unbalanced curly braces"
            );
        }
    }

    #[test]
    fn all_page_styles_parse_with_non_empty_rules() {
        for (name, css) in [
            ("welcome_css", welcome_css()),
            ("list_page_css", list_page_css()),
            ("version_css", version_css()),
            ("error_css", error_css()),
            ("vault_css", vault_css()),
        ] {
            let sheet = crate::css::parse_css(css);
            assert!(
                !sheet.rules.is_empty(),
                "{name} produced zero parsed CSS rules"
            );
        }
    }
}
