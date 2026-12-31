//! Declarative themes: an HTML/CSS template plus app state.
//!
//! A theme refers to state in two ways:
//!
//! 1. **Placeholders** `{{key}}` anywhere in the HTML (text or attribute values) are replaced
//!    with the value, HTML-escaped. Booleans become `true` / `false`, so themes can style
//!    states with attribute selectors, e.g. `data-muted="{{dial1.muted}}"` plus
//!    `[data-muted="true"] { ... }`.
//! 2. **CSS custom properties**: every number and boolean is also injected as a property on
//!    `:root`, with dots turned into dashes (`dial1.value` becomes `--dial1-value`, and booleans
//!    become 1 or 0). That lets CSS use values directly, e.g.
//!    `width: calc(var(--dial1-value) * 1%)`.
//!
//! 3. **Cards**: `<template data-card="TYPE">` elements hold the markup for each card type,
//!    and `{{cards}}` marks where the cards go. For each card in the state (`cards.count`,
//!    then `card1.*`, `card2.*`, ...), the template for its `cardN.type` is copied in, inside
//!    `<div class="lh-card" data-card="TYPE" ...>`, with `{{card.KEY}}` meaning that card's
//!    `cardN.KEY`. The wrapper carries `data-` attributes for the card's type, size and common
//!    states, and its numbers and booleans as custom properties, with dots and underscores
//!    as dashes: `cardN.col0` becomes `--card-col0` and `cardN.display_chars` becomes
//!    `--card-display-chars` on that card, so its CSS can use them.
//!
//! 4. **Rows**: where a card's template has `{{card.rows}}` (or a list a plugin publishes), the theme's
//!    `<template data-rows="TYPE">` is repeated for each row of that card's list, with
//!    `{{row.KEY}}` meaning that row's `KEY`.
//!
//! 5. **Plugins' cards** ([`Theme::with_plugins`]): a card type `PLUGIN.CARD` uses the theme's own
//!    template for it if there is one, else the plugin's. Its wrapper also has
//!    `data-plugin="PLUGIN"`. See [`crate::plugin_cards`].
//!
//! There is no JavaScript: logic lives in the daemon (and later, its scripting layer).

use crate::plugin_cards::PluginCards;
use std::collections::BTreeMap;
use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Number(f64),
    Bool(bool),
    Text(String),
    /// A list's rows, each with state of its own: a `{{card.rows}}` placeholder repeats the
    /// card type's `<template data-rows="TYPE">` for each.
    Rows(Vec<State>),
}

impl Value {
    /// As text, the way placeholders show it.
    pub fn display(&self) -> String {
        match self {
            Value::Number(n) => format_number(*n),
            Value::Bool(b) => b.to_string(),
            Value::Text(s) => s.clone(),
            Value::Rows(_) => String::new(),
        }
    }

    fn css(&self) -> Option<String> {
        match self {
            Value::Number(n) => Some(format_number(*n)),
            Value::Bool(b) => Some(if *b { "1" } else { "0" }.into()),
            Value::Text(_) | Value::Rows(_) => None,
        }
    }
}

impl From<f64> for Value {
    fn from(n: f64) -> Self {
        Value::Number(n)
    }
}
impl From<i32> for Value {
    fn from(n: i32) -> Self {
        Value::Number(n as f64)
    }
}
impl From<u32> for Value {
    fn from(n: u32) -> Self {
        Value::Number(n as f64)
    }
}
impl From<bool> for Value {
    fn from(b: bool) -> Self {
        Value::Bool(b)
    }
}
impl From<&str> for Value {
    fn from(s: &str) -> Self {
        Value::Text(s.into())
    }
}
impl From<String> for Value {
    fn from(s: String) -> Self {
        Value::Text(s)
    }
}

/// A flat key/value snapshot of everything a theme can show.
pub type State = BTreeMap<String, Value>;

fn format_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// Keys may only use letters, digits, `.`, `_` and `-`, so they're safe as CSS property names.
fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

#[derive(Debug, Clone)]
pub struct Theme {
    template: String,
    /// Card markup by card type, from `<template data-card="TYPE">`.
    cards: BTreeMap<String, String>,
    /// Markup for one row of a card's list, by card type, from `<template data-rows="TYPE">`.
    rows: BTreeMap<String, String>,
}

/// Attributes put on every card's wrapper, from its `cardN.*` state.
const CARD_ATTRIBUTES: [&str; 17] = [
    "type", "x", "y", "w", "h", "tall", "tone", "bound", "active", "muted", "pressed", "has_control", "has_data", "on", "available",
    "highlighted", "controlled",
];

/// The theme colours plugins' cards can use, for themes that don't set them.
const PLUGIN_DEFAULTS: &str =
    ":root{--lh-text:currentColor;--lh-muted:currentColor;--lh-track:rgba(128,128,128,0.3);--lh-accent:currentColor}";

/// The result of binding state into a theme.
#[derive(Debug, Clone, PartialEq)]
pub struct Bound {
    pub html: String,
    /// Placeholders the template used that the state didn't provide (rendered as empty).
    pub missing: Vec<String>,
}

impl Theme {
    pub fn from_html(template: impl Into<String>) -> Self {
        let mut template = template.into();
        let cards = take_templates(&mut template, "data-card");
        let rows = take_templates(&mut template, "data-rows");
        Self { template, cards, rows }
    }

    /// The card types this theme has templates for.
    pub fn card_types(&self) -> impl Iterator<Item = &str> {
        self.cards.keys().map(|k| k.as_str())
    }

    /// This theme with plugins' cards added. A card the theme has a template for stays the
    /// theme's. Plugins' styles go before the theme's own, which therefore win.
    pub fn with_plugins(&self, plugins: &[PluginCards]) -> Self {
        let mut theme = self.clone();
        if plugins.is_empty() {
            return theme;
        }
        let mut style = format!("\n<style id=\"lighthouse-plugins\">\n{PLUGIN_DEFAULTS}\n");
        for p in plugins {
            style.push_str(&p.style);
            for (kind, body) in &p.cards {
                theme.cards.entry(kind.clone()).or_insert_with(|| body.clone());
            }
            for (kind, body) in &p.rows {
                theme.rows.entry(kind.clone()).or_insert_with(|| body.clone());
            }
        }
        style.push_str("</style>\n");
        let at = theme.template.find("<head>").map_or(0, |i| i + "<head>".len());
        // Without a head, keep a doctype first: anything before it would mean quirks mode.
        let at = match theme.template.get(..9) {
            Some(d) if at == 0 && d.eq_ignore_ascii_case("<!doctype") => theme.template.find('>').map_or(0, |i| i + 1),
            _ => at,
        };
        theme.template.insert_str(at, &style);
        theme
    }

    pub fn load(path: &std::path::Path) -> anyhow::Result<Self> {
        Ok(Self::from_html(std::fs::read_to_string(path)?))
    }

    pub fn bind(&self, state: &State) -> Bound {
        let mut missing = Vec::new();
        let mut html = String::with_capacity(self.template.len() + 256);
        self.substitute(&self.template, state, None, None, &mut missing, &mut html);

        let style = css_block(state);
        let html = match html.find("</head>") {
            Some(i) => format!("{}{}{}", &html[..i], style, &html[i..]),
            None => format!("{style}{html}"),
        };
        Bound { html, missing }
    }

    /// Replace the placeholders in `text`. Inside a card, `card` names that card's state;
    /// inside one of its rows, `row` is that row's.
    fn substitute(&self, text: &str, state: &State, card: Option<&str>, row: Option<&State>, missing: &mut Vec<String>, html: &mut String) {
        let mut rest = text;
        while let Some(start) = rest.find("{{") {
            html.push_str(&rest[..start]);
            let after = &rest[start + 2..];
            let Some(end) = after.find("}}") else {
                // Unclosed: emit the remainder literally.
                html.push_str(&rest[start..]);
                rest = "";
                break;
            };
            let key = after[..end].trim();
            if key == "cards" && card.is_none() {
                self.expand_cards(state, missing, html);
            } else if valid_key(key) {
                let (value, key) = match (card, key.strip_prefix("card."), row, key.strip_prefix("row.")) {
                    (.., Some(row), Some(field)) => (row.get(field), key.to_string()),
                    (Some(prefix), Some(field), ..) => {
                        let key = format!("{prefix}.{field}");
                        (state.get(&key), key)
                    }
                    _ => (state.get(key), key.to_string()),
                };
                match value {
                    Some(Value::Rows(rows)) => self.expand_rows(rows, state, card, missing, html),
                    Some(v) => html.push_str(&escape_html(&v.display())),
                    None => {
                        if !missing.contains(&key) {
                            missing.push(key);
                        }
                    }
                }
            } else {
                // Not a placeholder we understand (e.g. literal braces in CSS); keep it as-is.
                html.push_str(&rest[start..start + 2 + end + 2]);
            }
            rest = &after[end + 2..];
        }
        html.push_str(rest);
    }

    /// The card type's row template, once per row.
    fn expand_rows(&self, rows: &[State], state: &State, card: Option<&str>, missing: &mut Vec<String>, html: &mut String) {
        let kind = card.and_then(|c| state.get(&format!("{c}.type"))).map(|v| v.display()).unwrap_or_default();
        match self.rows.get(&kind) {
            Some(body) => rows.iter().for_each(|row| self.substitute(body, state, card, Some(row), missing, html)),
            None => {
                let what = format!("template data-rows={kind:?}");
                if !missing.contains(&what) {
                    missing.push(what);
                }
            }
        }
    }

    /// Each card's wrapper and template.
    fn expand_cards(&self, state: &State, missing: &mut Vec<String>, html: &mut String) {
        let count = match state.get("cards.count") {
            Some(Value::Number(n)) if *n >= 0.0 => *n as usize,
            _ => 0,
        };
        for n in 1..=count {
            let prefix = format!("card{n}");
            let get = |field: &str| state.get(&format!("{prefix}.{field}"));
            let kind = get("type").map(|v| v.display()).unwrap_or_default();

            let _ = write!(html, "<div class=\"lh-card\"");
            for attr in CARD_ATTRIBUTES {
                if let Some(v) = get(attr) {
                    let name = if attr == "type" { "card".to_string() } else { attr.replace('_', "-") };
                    let _ = write!(html, " data-{name}=\"{}\"", escape_html(&v.display()));
                }
            }
            if let Some((plugin, _)) = kind.split_once('.') {
                let _ = write!(html, " data-plugin=\"{}\"", escape_html(plugin));
            }
            html.push_str(" style=\"");
            let own = format!("{prefix}.");
            for (key, value) in state.range(own.clone()..) {
                let Some(field) = key.strip_prefix(&own) else { break };
                if let (true, Some(v)) = (valid_key(key), value.css()) {
                    let _ = write!(html, "--card-{}:{};", field.replace(['.', '_'], "-"), v);
                }
            }
            html.push_str("\">");
            match self.cards.get(&kind) {
                Some(body) => self.substitute(body, state, Some(&prefix), None, missing, html),
                None => {
                    let what = format!("template data-card={kind:?}");
                    if !missing.contains(&what) {
                        missing.push(what);
                    }
                }
            }
            html.push_str("</div>");
        }
    }
}

/// Take every `<template ATTRIBUTE="TYPE">` out of a theme: its contents, by type.
pub(crate) fn take_templates(template: &mut String, attribute: &str) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let open = format!("<template {attribute}=\"");
    const CLOSE: &str = "</template>";
    let mut from = 0;
    while let Some(start) = template[from..].find(&open).map(|i| from + i) {
        // Skip mentions inside comments (such as a theme's own documentation).
        if let Some(comment) = template[from..start].rfind("<!--").map(|i| from + i)
            && !template[comment..start].contains("-->")
        {
            match template[start..].find("-->") {
                Some(end) => {
                    from = start + end;
                    continue;
                }
                None => break,
            }
        }
        let id_start = start + open.len();
        let parsed = (|| {
            let id_end = id_start + template[id_start..].find('"')?;
            let body_start = id_end + template[id_end..].find('>')? + 1;
            let body_end = body_start + template[body_start..].find(CLOSE)?;
            Some((template[id_start..id_end].to_string(), body_start, body_end))
        })();
        let Some((id, body_start, body_end)) = parsed else { break };
        found.insert(id, template[body_start..body_end].to_string());
        template.replace_range(start..body_end + CLOSE.len(), "");
        from = start;
    }
    found
}

fn css_block(state: &State) -> String {
    let mut css = String::from("<style id=\"lighthouse-state\">:root{");
    for (key, value) in state {
        if let (true, Some(v)) = (valid_key(key), value.css()) {
            let _ = write!(css, "--{}:{};", key.replace('.', "-"), v);
        }
    }
    css.push_str("}</style>");
    css
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(pairs: &[(&str, Value)]) -> State {
        pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect()
    }

    #[test]
    fn replaces_placeholders_and_escapes() {
        let t = Theme::from_html("<p title=\"{{name}}\">{{ name }} at {{dial1.value}}%</p>");
        let s = state(&[("name", "<Tom & \"Jerry\">".into()), ("dial1.value", 42.into())]);
        let b = t.bind(&s);
        assert!(b.html.contains(
            "<p title=\"&lt;Tom &amp; &quot;Jerry&quot;&gt;\">&lt;Tom &amp; &quot;Jerry&quot;&gt; at 42%</p>"
        ));
        assert!(b.missing.is_empty());
    }

    #[test]
    fn plugin_cards_join_a_theme_which_can_replace_and_restyle_them() {
        let wx = PluginCards::parse(
            "wx",
            "<style>.t{color:red}</style><template data-card=\"now\"><b class=\"t\">{{data.wx.t}}</b></template><template data-card=\"later\">plugin's {{data.wx.days}}</template><template data-rows=\"later\"><i class=\"d\">{{row.name}}</i></template>",
        );
        let theme = Theme::from_html(
            "<!doctype html><html><head><style>.wx-t{color:blue}</style></head><body>{{cards}}</body></html><template data-card=\"wx.later\">theme's {{data.wx.days}}</template>",
        );
        let s = state(&[
            ("cards.count", 2.into()),
            ("card1.type", "wx.now".into()),
            ("card2.type", "wx.later".into()),
            ("data.wx.t", "18\u{b0}".into()),
            ("data.wx.days", Value::Rows(["Mon", "Tue"].map(|d| state(&[("name", d.into())])).into())),
        ]);
        let b = theme.with_plugins(&[wx.clone()]).bind(&s);
        assert!(b.missing.is_empty(), "{:?}", b.missing);
        assert!(b.html.contains("<b class=\"wx-t\">18\u{b0}</b>") && b.html.contains("data-plugin=\"wx\""), "{}", b.html);
        assert!(b.html.contains("theme's <i class=\"wx-d\">Mon</i><i class=\"wx-d\">Tue</i>") && !b.html.contains("plugin's"));
        assert!(b.html.find("color:red").unwrap() < b.html.find("color:blue").unwrap(), "the theme's styles come last");
        assert!(theme.with_plugins(&[]).bind(&s).html.starts_with("<!doctype html><html><head><style>.wx-t"), "unchanged without plugins");
        let bare = Theme::from_html("<!DOCTYPE html><p>{{cards}}").with_plugins(&[wx]);
        assert!(bare.bind(&state(&[])).html.contains("<!DOCTYPE html>\n<style id=\"lighthouse-plugins\">"));
    }

    #[test]
    fn injects_css_properties_before_head_end() {
        let t = Theme::from_html("<html><head><title>x</title></head><body></body></html>");
        let s = state(&[
            ("dial1.value", 42.into()),
            ("dial1.muted", true.into()),
            ("label", "Music".into()),
            ("gain", 1.5.into()),
        ]);
        let b = t.bind(&s);
        let expected = "<style id=\"lighthouse-state\">:root{--dial1-muted:1;--dial1-value:42;--gain:1.5;}</style></head>";
        assert!(b.html.contains(expected), "{}", b.html);
        assert!(!b.html.contains("--label"), "text values are not CSS properties");
    }

    #[test]
    fn booleans_render_as_words_in_placeholders() {
        let t = Theme::from_html("<div data-muted=\"{{m}}\"></div>");
        let b = t.bind(&state(&[("m", false.into())]));
        assert!(b.html.contains("data-muted=\"false\""));
    }

    #[test]
    fn reports_missing_once_and_renders_empty() {
        let t = Theme::from_html("<i>{{nope}}</i><b>{{nope}}</b>");
        let b = t.bind(&State::new());
        assert!(b.html.ends_with("<i></i><b></b>"));
        assert_eq!(b.missing, vec!["nope".to_string()]);
    }

    #[test]
    fn expands_cards_from_templates() {
        let t = Theme::from_html(
            "<head><!-- Cards: <template data-card=\"TYPE\"> ... </template> --></head><body><main>{{cards}}</main>\
             <template data-card=\"ring\"><b>{{card.label}}</b> {{view.page}}</template>\
             <template data-card=\"text\"><i>{{card.settings.text}}</i></template></body>",
        );
        assert_eq!(t.card_types().collect::<Vec<_>>(), vec!["ring", "text"]);
        let s = state(&[
            ("cards.count", 3.into()),
            ("card1.type", "ring".into()),
            ("card1.label", "Music".into()),
            ("card1.col0", (-1).into()),
            ("card1.muted", true.into()),
            ("card1.display_fit", 4.into()),
            ("card2.type", "text".into()),
            ("card2.settings.text", "<hi>".into()),
            ("card3.type", "nope".into()),
            ("card10.type", "ring".into()),
            ("view.page", 2.into()),
        ]);
        let b = t.bind(&s);
        assert!(!b.html.contains("<template data-card=\"ring\""), "templates are removed: {}", b.html);
        assert!(b.html.contains("<!-- Cards: <template data-card=\"TYPE\">"), "comments are left alone");
        assert!(
            b.html.contains(
                "<main><div class=\"lh-card\" data-card=\"ring\" data-muted=\"true\" style=\"--card-col0:-1;--card-display-fit:4;--card-muted:1;\"><b>Music</b> 2</div>"
            ),
            "{}",
            b.html
        );
        assert!(b.html.contains("<i>&lt;hi&gt;</i></div>"), "{}", b.html);
        assert!(b.html.contains("data-card=\"nope\" style=\"\"></div></main>"), "unknown types get an empty card: {}", b.html);
        assert_eq!(b.missing, vec!["template data-card=\"nope\"".to_string()]);
        assert!(!b.html.contains("card10"), "only cards.count cards");
    }

    #[test]
    fn repeats_a_row_template_for_each_row() {
        let t = Theme::from_html(
            "{{cards}}<template data-card=\"list\"><ul>{{card.rows}}</ul></template>\
             <template data-rows=\"list\"><li data-on=\"{{row.on}}\">{{row.label}} of {{card.label}}{{row.nope}}</li></template>",
        );
        let row = |label: &str, on: bool| state(&[("label", label.into()), ("on", on.into())]);
        let s = state(&[
            ("cards.count", 1.into()),
            ("card1.type", "list".into()),
            ("card1.label", "Scenes".into()),
            ("card1.rows", Value::Rows(vec![row("<A>", false), row("B", true)])),
        ]);
        let b = t.bind(&s);
        assert!(
            b.html.contains("<ul><li data-on=\"false\">&lt;A&gt; of Scenes</li><li data-on=\"true\">B of Scenes</li></ul>"),
            "{}",
            b.html
        );
        assert_eq!(b.missing, vec!["row.nope".to_string()]);
    }

    #[test]
    fn leaves_non_placeholder_braces_alone() {
        let t = Theme::from_html("<style>a{{color:red}}</style>{{ unclosed");
        let b = t.bind(&State::new());
        assert!(b.html.contains("a{{color:red}}"));
        assert!(b.html.ends_with("{{ unclosed"));
    }
}
