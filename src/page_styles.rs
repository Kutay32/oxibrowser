/// Built-in internal page stylesheets for OxiBrowser (`about:*` and error pages).

/// Compact stylesheet for `about:welcome` so the entire page fits cleanly inside
/// a `1200x800` window without a vertical scrollbar.
pub fn welcome_css() -> &'static str {
    r#"
body { font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; margin: 14px 24px; background: #f8fafc; color: #1f2937; }
.container { max-width: 820px; margin: 0 auto; background: #ffffff; padding: 18px 24px; border: 1px solid #d7dee8; border-radius: 10px; }
h1 { margin: 0 0 4px 0; color: #0f766e; font-size: 28px; }
p { margin: 6px 0; font-size: 14px; line-height: 1.45; color: #334155; }
a { color: #0f766e; font-weight: 600; text-decoration: none; }
a:hover { text-decoration: underline; }
.feature { margin: 8px 0; padding: 9px 12px; border-left: 4px solid #0f766e; background: #f0fdfa; border-radius: 4px; }
.feature h3 { margin: 0 0 3px 0; color: #115e59; font-size: 15px; }
.feature p { margin: 0; font-size: 13.5px; line-height: 1.4; }
.shortcut { display: inline-block; background: #f1f5f9; border: 1px solid #cbd5e1; padding: 1px 6px; border-radius: 4px; font-size: 12px; font-family: monospace; }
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
a, strong { display: block; color: #0f766e; text-decoration: none; font-size: 15px; }
a:hover { text-decoration: underline; }
small { display: block; margin-top: 4px; color: #64748b; word-break: break-all; font-size: 12.5px; }
.badge-ok { display: inline-block; padding: 2px 8px; border-radius: 999px; font-size: 12px; font-weight: 600; background: #dcfce7; color: #166534; border: 1px solid #bbf7d0; }
.badge-warn { display: inline-block; padding: 2px 8px; border-radius: 999px; font-size: 12px; font-weight: 600; background: #fef3c7; color: #92400e; border: 1px solid #fde68a; }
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
        ] {
            let sheet = crate::css::parse_css(css);
            assert!(
                !sheet.rules.is_empty(),
                "{name} produced zero parsed CSS rules"
            );
        }
    }
}
