/// Style engine - CSS kurallarını DOM elementlerine uygula
use crate::css::{self, Declaration};
use crate::dom::{ElementData, Node};
use crate::types::*;
use std::collections::HashMap;

/// Hesaplanmış stiller
#[derive(Debug, Clone)]
pub struct ComputedStyle {
    pub display: DisplayType,
    pub position: PositionType,
    pub width: CssValue,
    pub height: CssValue,
    pub min_width: CssValue,
    pub min_height: CssValue,
    pub max_width: CssValue,
    pub max_height: CssValue,

    // Margin, padding, border
    pub margin_top: CssValue,
    pub margin_right: CssValue,
    pub margin_bottom: CssValue,
    pub margin_left: CssValue,
    pub padding_top: CssValue,
    pub padding_right: CssValue,
    pub padding_bottom: CssValue,
    pub padding_left: CssValue,

    pub border_top_width: CssValue,
    pub border_right_width: CssValue,
    pub border_bottom_width: CssValue,
    pub border_left_width: CssValue,
    pub border_top_color: Color,
    pub border_right_color: Color,
    pub border_bottom_color: Color,
    pub border_left_color: Color,
    pub border_style: String,

    // Renk ve arkaplan
    pub color: Color,
    pub background_color: Color,
    pub background_image: Option<String>,

    // Font
    pub font_family: Vec<String>,
    pub font_size: CssValue,
    pub font_weight: FontWeight,
    pub font_style: FontStyle,

    // Metin
    pub text_align: TextAlign,
    pub line_height: CssValue,

    // Overflow
    pub overflow_x: String,
    pub overflow_y: String,

    // Visibility
    pub visibility: String,

    // Opacity
    pub opacity: f32,

    // Z-index
    pub z_index: i32,

    // Cursor
    pub cursor: String,

    // Position coordinates
    pub top: CssValue,
    pub right: CssValue,
    pub bottom: CssValue,
    pub left: CssValue,
}

impl ComputedStyle {
    pub fn default() -> Self {
        Self {
            display: DisplayType::Block,
            position: PositionType::Static,
            width: CssValue::Auto,
            height: CssValue::Auto,
            min_width: CssValue::Zero,
            min_height: CssValue::Zero,
            max_width: CssValue::None,
            max_height: CssValue::None,
            margin_top: CssValue::Zero,
            margin_right: CssValue::Zero,
            margin_bottom: CssValue::Zero,
            margin_left: CssValue::Zero,
            padding_top: CssValue::Zero,
            padding_right: CssValue::Zero,
            padding_bottom: CssValue::Zero,
            padding_left: CssValue::Zero,
            border_top_width: CssValue::Zero,
            border_right_width: CssValue::Zero,
            border_bottom_width: CssValue::Zero,
            border_left_width: CssValue::Zero,
            border_top_color: Color::TRANSPARENT,
            border_right_color: Color::TRANSPARENT,
            border_bottom_color: Color::TRANSPARENT,
            border_left_color: Color::TRANSPARENT,
            border_style: "none".to_string(),
            color: Color::BLACK,
            background_color: Color::TRANSPARENT,
            background_image: None,
            font_family: vec!["serif".to_string()],
            font_size: CssValue::Pixels(16.0),
            font_weight: FontWeight::Normal,
            font_style: FontStyle::Normal,
            text_align: TextAlign::Left,
            line_height: CssValue::Percentage(120.0),
            overflow_x: "visible".to_string(),
            overflow_y: "visible".to_string(),
            visibility: "visible".to_string(),
            opacity: 1.0,
            z_index: 0,
            cursor: "auto".to_string(),
            top: CssValue::Auto,
            right: CssValue::Auto,
            bottom: CssValue::Auto,
            left: CssValue::Auto,
        }
    }

    /// Inline elementler için varsayılan stiller
    pub fn default_inline() -> Self {
        let mut s = Self::default();
        s.display = DisplayType::Inline;
        s
    }

    /// Block elementler için varsayılan stiller
    pub fn default_block() -> Self {
        let mut s = Self::default();
        s.display = DisplayType::Block;
        s
    }
}

/// DOM ağacına CSS kurallarını uygula
pub fn apply_stylesheet(
    dom: &Node,
    stylesheet: &css::Stylesheet,
) -> HashMap<crate::dom::NodeId, ComputedStyle> {
    let mut styles = HashMap::new();
    let mut inherited = ComputedStyle::default();
    apply_styles_recursive(dom, stylesheet, &mut styles, &mut inherited);
    styles
}

fn apply_styles_recursive(
    node: &Node,
    stylesheet: &css::Stylesheet,
    mut styles: &mut HashMap<crate::dom::NodeId, ComputedStyle>,
    inherited: &mut ComputedStyle,
) {
    match &node.node_type {
        crate::dom::NodeType::Element(el) => {
            let mut style = inherited.clone();

            // Browser defaults should be the baseline. Author CSS and inline
            // styles must be allowed to override them.
            apply_defaults_for_tag(&el.tag_name, &mut style);
            style = apply_rules_to_element(el, stylesheet, &style);

            // Inline styles (style attribute)
            apply_inline_style(el, &mut style);

            styles.insert(node.id, style.clone());
            *inherited = style;
        }
        crate::dom::NodeType::Document => {
            // Document root - varsayılan stilleri ekle
            styles.insert(node.id, ComputedStyle::default());
        }
        crate::dom::NodeType::Text(_) => {
            // Metin düğümleri - parent'dan inherit et
            styles.insert(node.id, inherited.clone());
        }
        crate::dom::NodeType::Comment(_) => {}
    }

    for child in &node.children {
        // Metin düğümleri için inherit edilen stili geç (elementler zaten yeni style oluşturur)
        let mut child_inherited = match &node.node_type {
            crate::dom::NodeType::Element(_) => styles
                .get(&node.id)
                .cloned()
                .unwrap_or_else(|| inherited.clone()),
            _ => inherited.clone(),
        };
        apply_styles_recursive(child, stylesheet, &mut styles, &mut child_inherited);
    }
}

/// CSS kurallarını elemente uygula
fn apply_rules_to_element(
    el: &ElementData,
    stylesheet: &css::Stylesheet,
    inherited: &ComputedStyle,
) -> ComputedStyle {
    let mut style = inherited.clone();

    // Eşleşen kuralları topla (specificity hesaplama)
    struct RuleWithSpec {
        spec: (u32, u32, u32),
        declarations: Vec<css::Declaration>,
    }

    let mut matching_rules: Vec<RuleWithSpec> = Vec::new();

    for rule in &stylesheet.rules {
        for selector in &rule.selectors {
            if css::matches_selector(selector, el) {
                let spec = css::selector_specificity(selector);
                matching_rules.push(RuleWithSpec {
                    spec,
                    declarations: rule.declarations.clone(),
                });
                break;
            }
        }
    }

    // Specificity'ye göre sırala (artan)
    matching_rules.sort_by(|a, b| a.spec.cmp(&b.spec));

    // Bildirimleri uygula
    for rule in &matching_rules {
        for decl in &rule.declarations {
            apply_declaration(&mut style, decl);
        }
    }

    style
}

/// Inline style attribute'unu uygula
fn apply_inline_style(el: &ElementData, style: &mut ComputedStyle) {
    if let Some(inline_css) = el.attributes.get("style") {
        if !inline_css.is_empty() {
            let decls = parse_inline_style(inline_css);
            for decl in &decls {
                apply_declaration(style, decl);
            }
        }
    }
}

/// Inline CSS bildirimlerini parse et
fn parse_inline_style(css_text: &str) -> Vec<Declaration> {
    let mut decls = Vec::new();
    for part in css_text.split(';') {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some(pos) = part.find(':') {
            let property = part[..pos].trim().to_lowercase();
            let value = part[pos + 1..].trim();
            if !property.is_empty() && !value.is_empty() {
                decls.push(Declaration {
                    property,
                    value: css::parse_css_value(value),
                    important: false,
                });
            }
        }
    }
    decls
}

/// Element tipine göre varsayılan stilleri uygula
fn apply_defaults_for_tag(tag: &str, style: &mut ComputedStyle) {
    match tag {
        // Block-level elements
        "html" | "body" | "div" | "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol"
        | "li" | "dl" | "dt" | "dd" | "table" | "tr" | "td" | "th" | "form" | "fieldset"
        | "blockquote" | "pre" | "hr" | "figure" | "figcaption" | "header" | "footer" | "nav"
        | "main" | "section" | "article" | "aside" | "details" | "summary" | "dialog" => {
            style.display = DisplayType::Block;
        }

        // Inline elements
        "span" | "a" | "b" | "i" | "em" | "strong" | "u" | "s" | "sub" | "sup" | "code" | "kbd"
        | "q" | "cite" | "abbr" | "time" | "mark" | "small" | "label" | "button" | "input"
        | "textarea" | "select" | "option" => {
            style.display = DisplayType::Inline;
        }

        // Images
        "img" => {
            style.display = DisplayType::InlineBlock;
        }

        // Script, style, etc.
        "script" | "style" | "noscript" | "meta" | "link" | "head" => {
            style.display = DisplayType::None;
        }

        _ => {}
    }

    // Başlık boyutları
    let heading_sizes: [f32; 6] = [32.0, 24.0, 19.0, 16.0, 13.0, 11.0];
    if let Some(n) = tag.strip_prefix('h') {
        if let Ok(idx) = n.parse::<usize>() {
            if idx >= 1 && idx <= 6 {
                style.font_size = CssValue::Pixels(heading_sizes[idx - 1]);
                style.font_weight = FontWeight::Bold;
            }
        }
    }

    // Body margin
    if tag == "body" {
        style.margin_top = CssValue::Pixels(8.0);
        style.margin_right = CssValue::Pixels(8.0);
        style.margin_bottom = CssValue::Pixels(8.0);
        style.margin_left = CssValue::Pixels(8.0);
    }

    // p margin
    if tag == "p" {
        style.margin_top = CssValue::Pixels(16.0);
        style.margin_bottom = CssValue::Pixels(16.0);
    }

    // a tag - underline and color
    if tag == "a" {
        style.color = Color::BLUE;
        // TODO: text-decoration: underline
    }
}

/// Tek bir CSS bildirimini ComputedStyle'a uygula
fn apply_declaration(style: &mut ComputedStyle, decl: &Declaration) {
    match decl.property.as_str() {
        "display" => {
            style.display = match decl.value.to_keyword() {
                Some("block") => DisplayType::Block,
                Some("inline") => DisplayType::Inline,
                Some("none") => DisplayType::None,
                Some("flex") => DisplayType::Flex,
                Some("grid") => DisplayType::Grid,
                Some("inline-block") => DisplayType::InlineBlock,
                _ => style.display,
            };
        }
        "position" => {
            style.position = match decl.value.to_keyword() {
                Some("static") => PositionType::Static,
                Some("relative") => PositionType::Relative,
                Some("absolute") => PositionType::Absolute,
                Some("fixed") => PositionType::Fixed,
                Some("sticky") => PositionType::Sticky,
                _ => style.position,
            };
        }
        "color" => {
            if let Some((r, g, b, a)) = decl.value.to_color() {
                style.color = Color::new(r, g, b, a);
            }
        }
        "background-color" | "background" => {
            if let Some((r, g, b, a)) = decl.value.to_color() {
                style.background_color = Color::new(r, g, b, a);
            }
        }
        "width" => style.width = css_value_from_decl(&decl.value),
        "height" => style.height = css_value_from_decl(&decl.value),
        "min-width" => style.min_width = css_value_from_decl(&decl.value),
        "min-height" => style.min_height = css_value_from_decl(&decl.value),
        "max-width" => style.max_width = css_value_from_decl(&decl.value),
        "max-height" => style.max_height = css_value_from_decl(&decl.value),

        "margin" | "margin-top" | "margin-right" | "margin-bottom" | "margin-left" => {
            match decl.property.as_str() {
                "margin" => {
                    let (top, right, bottom, left) = edge_values_from_decl(&decl.value);
                    style.margin_top = top;
                    style.margin_right = right;
                    style.margin_bottom = bottom;
                    style.margin_left = left;
                }
                "margin-top" => style.margin_top = css_value_from_decl(&decl.value),
                "margin-right" => style.margin_right = css_value_from_decl(&decl.value),
                "margin-bottom" => style.margin_bottom = css_value_from_decl(&decl.value),
                "margin-left" => style.margin_left = css_value_from_decl(&decl.value),
                _ => {}
            }
        }

        "padding" | "padding-top" | "padding-right" | "padding-bottom" | "padding-left" => {
            match decl.property.as_str() {
                "padding" => {
                    let (top, right, bottom, left) = edge_values_from_decl(&decl.value);
                    style.padding_top = top;
                    style.padding_right = right;
                    style.padding_bottom = bottom;
                    style.padding_left = left;
                }
                "padding-top" => style.padding_top = css_value_from_decl(&decl.value),
                "padding-right" => style.padding_right = css_value_from_decl(&decl.value),
                "padding-bottom" => style.padding_bottom = css_value_from_decl(&decl.value),
                "padding-left" => style.padding_left = css_value_from_decl(&decl.value),
                _ => {}
            }
        }

        "border" | "border-top" | "border-right" | "border-bottom" | "border-left" => {
            apply_border_declaration(style, decl.property.as_str(), &decl.value);
        }

        "border-width" => {
            if let Some(px) = decl.value.to_length_px() {
                style.border_top_width = CssValue::Pixels(px);
                style.border_right_width = CssValue::Pixels(px);
                style.border_bottom_width = CssValue::Pixels(px);
                style.border_left_width = CssValue::Pixels(px);
            }
        }

        "border-color" => {
            if let Some((r, g, b, a)) = decl.value.to_color() {
                let c = Color::new(r, g, b, a);
                style.border_top_color = c;
                style.border_right_color = c;
                style.border_bottom_color = c;
                style.border_left_color = c;
            }
        }

        "border-style" => {
            if let Some(kw) = decl.value.to_keyword() {
                style.border_style = kw.to_string();
            }
        }

        "font-size" => {
            if let Some(px) = decl.value.to_length_px() {
                style.font_size = CssValue::Pixels(px);
            } else if let Some(pct) = decl.value.to_number() {
                style.font_size = CssValue::Pixels(16.0 * pct / 100.0);
            }
        }
        "font-weight" => {
            style.font_weight = match decl.value.to_keyword() {
                Some("bold") | Some("700") => FontWeight::Bold,
                Some("normal") | Some("400") => FontWeight::Normal,
                Some("bolder") => FontWeight::Bolder,
                Some("lighter") => FontWeight::Lighter,
                _ => {
                    if let Some(n) = decl.value.to_number() {
                        FontWeight::Weight(n as u16)
                    } else {
                        style.font_weight
                    }
                }
            };
        }
        "font-style" => {
            style.font_style = match decl.value.to_keyword() {
                Some("italic") => FontStyle::Italic,
                Some("oblique") => FontStyle::Oblique,
                _ => FontStyle::Normal,
            };
        }
        "font-family" => {
            if let Some(kw) = decl.value.to_keyword() {
                style.font_family = kw
                    .split(',')
                    .map(|s| s.trim().trim_matches('"').to_string())
                    .collect();
            }
        }
        "text-align" => {
            style.text_align = match decl.value.to_keyword() {
                Some("left") => TextAlign::Left,
                Some("center") | Some("middle") => TextAlign::Center,
                Some("right") => TextAlign::Right,
                Some("justify") => TextAlign::Justify,
                _ => style.text_align,
            };
        }
        "line-height" => match &decl.value {
            css::CssDeclarationValue::Length(px, unit) if unit == "px" => {
                style.line_height = CssValue::Pixels(*px);
            }
            css::CssDeclarationValue::Percentage(pct) => {
                style.line_height = CssValue::Percentage(*pct);
            }
            css::CssDeclarationValue::Number(n) => {
                style.line_height = CssValue::Percentage(*n * 100.0);
            }
            css::CssDeclarationValue::Keyword(k) if k == "normal" => {
                style.line_height = CssValue::Auto;
            }
            _ => {}
        },
        "opacity" => {
            if let Some(n) = decl.value.to_number() {
                style.opacity = n.max(0.0).min(1.0);
            }
        }
        "z-index" => {
            if let Some(n) = decl.value.to_number() {
                style.z_index = n as i32;
            }
        }
        "cursor" => {
            if let Some(kw) = decl.value.to_keyword() {
                style.cursor = kw.to_string();
            }
        }
        "overflow" | "overflow-x" | "overflow-y" => {
            let val = decl.value.to_keyword().unwrap_or("visible").to_string();
            match decl.property.as_str() {
                "overflow" => {
                    style.overflow_x = val.clone();
                    style.overflow_y = val;
                }
                "overflow-x" => style.overflow_x = val,
                "overflow-y" => style.overflow_y = val,
                _ => {}
            }
        }
        "visibility" => {
            if let Some(kw) = decl.value.to_keyword() {
                style.visibility = kw.to_string();
            }
        }
        "top" => style.top = css_value_from_decl(&decl.value),
        "right" => style.right = css_value_from_decl(&decl.value),
        "bottom" => style.bottom = css_value_from_decl(&decl.value),
        "left" => style.left = css_value_from_decl(&decl.value),
        _ => {} // Bilinmeyen property - ignore
    }
}

/// DeclarationValue'den CssValue'e dönüştür
fn css_value_from_decl(value: &css::CssDeclarationValue) -> CssValue {
    match value {
        css::CssDeclarationValue::Length(v, unit) if unit == "px" => CssValue::Pixels(*v),
        css::CssDeclarationValue::Percentage(v) => CssValue::Percentage(*v),
        css::CssDeclarationValue::Keyword(k) => match k.as_str() {
            "auto" => CssValue::Auto,
            "none" => CssValue::None,
            "inherit" => CssValue::Inherit,
            "0" => CssValue::Zero,
            _ => CssValue::Auto,
        },
        css::CssDeclarationValue::Number(n) => CssValue::Pixels(*n),
        css::CssDeclarationValue::Multiple(values) => values
            .first()
            .map(css_value_from_decl)
            .unwrap_or(CssValue::Auto),
        _ => CssValue::Auto,
    }
}

fn edge_values_from_decl(
    value: &css::CssDeclarationValue,
) -> (CssValue, CssValue, CssValue, CssValue) {
    let values: Vec<CssValue> = match value {
        css::CssDeclarationValue::Multiple(values) => {
            values.iter().map(css_value_from_decl).collect()
        }
        _ => vec![css_value_from_decl(value)],
    };

    match values.as_slice() {
        [one] => (*one, *one, *one, *one),
        [vertical, horizontal] => (*vertical, *horizontal, *vertical, *horizontal),
        [top, horizontal, bottom] => (*top, *horizontal, *bottom, *horizontal),
        [top, right, bottom, left, ..] => (*top, *right, *bottom, *left),
        [] => (
            CssValue::Zero,
            CssValue::Zero,
            CssValue::Zero,
            CssValue::Zero,
        ),
    }
}

fn apply_border_declaration(
    style: &mut ComputedStyle,
    property: &str,
    value: &css::CssDeclarationValue,
) {
    let values: Vec<&css::CssDeclarationValue> = match value {
        css::CssDeclarationValue::Multiple(values) => values.iter().collect(),
        _ => vec![value],
    };

    for value in values {
        if let Some(px) = value.to_length_px() {
            set_border_width(style, property, CssValue::Pixels(px));
            continue;
        }

        if let Some((r, g, b, a)) = value.to_color() {
            set_border_color(style, property, Color::new(r, g, b, a));
            continue;
        }

        if let Some(keyword) = value.to_keyword() {
            match keyword {
                "none" => {
                    style.border_style = "none".to_string();
                    set_border_width(style, property, CssValue::Zero);
                }
                "solid" | "dashed" | "dotted" | "double" => {
                    style.border_style = keyword.to_string();
                }
                _ => {}
            }
        }
    }
}

fn set_border_width(style: &mut ComputedStyle, property: &str, width: CssValue) {
    match property {
        "border-top" => style.border_top_width = width,
        "border-right" => style.border_right_width = width,
        "border-bottom" => style.border_bottom_width = width,
        "border-left" => style.border_left_width = width,
        _ => {
            style.border_top_width = width;
            style.border_right_width = width;
            style.border_bottom_width = width;
            style.border_left_width = width;
        }
    }
}

fn set_border_color(style: &mut ComputedStyle, property: &str, color: Color) {
    match property {
        "border-top" => style.border_top_color = color,
        "border-right" => style.border_right_color = color,
        "border-bottom" => style.border_bottom_color = color,
        "border-left" => style.border_left_color = color,
        _ => {
            style.border_top_color = color;
            style.border_right_color = color;
            style.border_bottom_color = color;
            style.border_left_color = color;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_defaults_set_heading_body_link_and_hidden_tags() {
        let mut doc = Node::document();
        let mut body = Node::element("body");
        let h1 = Node::element("h1");
        let p = Node::element("p");
        let a = Node::element("a");
        let script = Node::element("script");
        let h1_id = h1.id;
        let p_id = p.id;
        let a_id = a.id;
        let script_id = script.id;
        let body_id = body.id;

        body.append_child_owned(h1);
        body.append_child_owned(p);
        body.append_child_owned(a);
        body.append_child_owned(script);
        doc.append_child_owned(body);

        let styles = apply_stylesheet(&doc, &css::Stylesheet::empty());

        assert_eq!(styles[&body_id].margin_top, CssValue::Pixels(8.0));
        assert_eq!(styles[&h1_id].font_size, CssValue::Pixels(32.0));
        assert_eq!(styles[&h1_id].font_weight, FontWeight::Bold);
        assert_eq!(styles[&p_id].margin_top, CssValue::Pixels(16.0));
        assert_eq!(styles[&a_id].display, DisplayType::Inline);
        assert_eq!(styles[&a_id].color, Color::BLUE);
        assert_eq!(styles[&script_id].display, DisplayType::None);
    }

    #[test]
    fn specificity_and_inline_styles_override_lower_priority_rules() {
        let mut doc = Node::document();
        let mut el = Node::element("p");
        el.as_element_mut()
            .unwrap()
            .attributes
            .insert("class".to_string(), "lead".to_string());
        el.as_element_mut()
            .unwrap()
            .attributes
            .insert("id".to_string(), "intro".to_string());
        let el_id = el.id;
        doc.append_child_owned(el);

        let sheet = css::parse_css(
            "p { color: #111111; } #intro { color: #0000ff; } .lead { color: #00ff00; }",
        );
        let styles = apply_stylesheet(&doc, &sheet);
        assert_eq!(styles[&el_id].color, Color::new(0, 0, 255, 255));

        let mut doc2 = Node::document();
        let mut el2 = Node::element("p");
        el2.as_element_mut()
            .unwrap()
            .attributes
            .insert("id".to_string(), "intro".to_string());
        el2.as_element_mut().unwrap().attributes.insert(
            "style".to_string(),
            "color: #ff0000; display: none".to_string(),
        );
        let el2_id = el2.id;
        doc2.append_child_owned(el2);

        let styles2 = apply_stylesheet(&doc2, &sheet);
        assert_eq!(styles2[&el2_id].color, Color::new(255, 0, 0, 255));
        assert_eq!(styles2[&el2_id].display, DisplayType::None);
    }

    #[test]
    fn styles_inherit_to_children_and_text_nodes() {
        let mut doc = Node::document();
        let mut div = Node::element("div");
        div.as_element_mut().unwrap().attributes.insert(
            "style".to_string(),
            "color: #008000; text-align: center".to_string(),
        );
        let mut span = Node::element("span");
        let text = Node::text("içerik");
        let text_id = text.id;
        let span_id = span.id;
        span.append_child_owned(text);
        div.append_child_owned(span);
        doc.append_child_owned(div);

        let styles = apply_stylesheet(&doc, &css::Stylesheet::empty());
        assert_eq!(styles[&span_id].color, Color::new(0, 128, 0, 255));
        assert_eq!(styles[&span_id].text_align, TextAlign::Center);
        assert_eq!(styles[&text_id].color, Color::new(0, 128, 0, 255));
    }

    #[test]
    fn shorthands_opacity_clamp_and_border_parse_correctly() {
        let mut style = ComputedStyle::default();
        for decl in parse_inline_style(
            "margin: 10px 20px; padding: 4px 8px 12px; border: 2px solid #000000; opacity: 1.8; line-height: 24px",
        ) {
            apply_declaration(&mut style, &decl);
        }

        assert_eq!(style.margin_top, CssValue::Pixels(10.0));
        assert_eq!(style.margin_right, CssValue::Pixels(20.0));
        assert_eq!(style.margin_bottom, CssValue::Pixels(10.0));
        assert_eq!(style.margin_left, CssValue::Pixels(20.0));
        assert_eq!(style.padding_top, CssValue::Pixels(4.0));
        assert_eq!(style.padding_right, CssValue::Pixels(8.0));
        assert_eq!(style.padding_bottom, CssValue::Pixels(12.0));
        assert_eq!(style.padding_left, CssValue::Pixels(8.0));
        assert_eq!(style.border_top_width, CssValue::Pixels(2.0));
        assert_eq!(style.border_style, "solid");
        assert_eq!(style.border_left_color, Color::BLACK);
        assert!((style.opacity - 1.0).abs() < f32::EPSILON);
        assert_eq!(style.line_height, CssValue::Pixels(24.0));
    }
}
