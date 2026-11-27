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
//! There is no JavaScript: logic lives in the daemon (and later, its scripting layer).

use std::collections::BTreeMap;
use std::fmt::Write as _;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Number(f64),
    Bool(bool),
    Text(String),
}

impl Value {
    fn display(&self) -> String {
        match self {
            Value::Number(n) => format_number(*n),
            Value::Bool(b) => b.to_string(),
            Value::Text(s) => s.clone(),
        }
    }

    fn css(&self) -> Option<String> {
        match self {
            Value::Number(n) => Some(format_number(*n)),
            Value::Bool(b) => Some(if *b { "1" } else { "0" }.into()),
            Value::Text(_) => None,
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
}

/// The result of binding state into a theme.
#[derive(Debug, Clone, PartialEq)]
pub struct Bound {
    pub html: String,
    /// Placeholders the template used that the state didn't provide (rendered as empty).
    pub missing: Vec<String>,
}

impl Theme {
    pub fn from_html(template: impl Into<String>) -> Self {
        Self { template: template.into() }
    }

    pub fn load(path: &std::path::Path) -> anyhow::Result<Self> {
        Ok(Self::from_html(std::fs::read_to_string(path)?))
    }

    pub fn bind(&self, state: &State) -> Bound {
        let mut missing = Vec::new();
        let mut html = String::with_capacity(self.template.len() + 256);
        let mut rest = self.template.as_str();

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
            if valid_key(key) {
                match state.get(key) {
                    Some(v) => html.push_str(&escape_html(&v.display())),
                    None => {
                        if !missing.iter().any(|m| m == key) {
                            missing.push(key.to_string());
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

        let style = css_block(state);
        let html = match html.find("</head>") {
            Some(i) => format!("{}{}{}", &html[..i], style, &html[i..]),
            None => format!("{style}{html}"),
        };
        Bound { html, missing }
    }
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
    fn leaves_non_placeholder_braces_alone() {
        let t = Theme::from_html("<style>a{{color:red}}</style>{{ unclosed");
        let b = t.bind(&State::new());
        assert!(b.html.contains("a{{color:red}}"));
        assert!(b.html.ends_with("{{ unclosed"));
    }
}
