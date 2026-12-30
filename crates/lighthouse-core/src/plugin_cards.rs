//! Card markup and styles that come from a plugin (its `assets/cards.html`), for
//! [`Theme::with_plugins`](crate::theme::Theme::with_plugins).
//!
//! The file is written like a theme's: `<template data-card="ID">` for each card, and
//! `<style>`, and `<template data-rows="ID">` for a card that shows a list. So that a plugin can't disturb the theme or another plugin, and so that a theme
//! can restyle its cards from the theme's own stylesheet:
//!
//! - every class is prefixed with the plugin's id, in the markup and the styles: the `weather`
//!   plugin's `.temp` becomes `.weather-temp`. (`lh-` classes are Lighthouse's own, and stay.)
//! - the styles are nested in `:where(.lh-card[data-plugin="ID"])`, which keeps them to that
//!   plugin's cards without making them any more specific. `.lh-card` in them means the card
//!   itself, so `.lh-card[data-w="1"] .temp` works as in a theme.
//! - they go before the theme's own styles, so for the same selector the theme wins.

use crate::theme::take_templates;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct PluginCards {
    pub plugin: String,
    /// Markup by full card type, `<plugin>.<card>`.
    pub cards: BTreeMap<String, String>,
    /// Markup for one row of the card's list, by full card type.
    pub rows: BTreeMap<String, String>,
    /// The scoped stylesheet.
    pub style: String,
}

impl PluginCards {
    pub fn parse(plugin: &str, html: &str) -> Self {
        let mut rest = html.to_string();
        let mut take = |attribute| -> BTreeMap<String, String> {
            let found = take_templates(&mut rest, attribute).into_iter();
            found.map(|(id, body)| (format!("{plugin}.{id}"), prefix_html(&body, plugin))).collect()
        };
        let (cards, rows) = (take("data-card"), take("data-rows"));
        let css = styles(&rest);
        let style = match css.trim() {
            "" => String::new(),
            css => format!(":where(.lh-card[data-plugin=\"{plugin}\"]){{\n{}\n}}\n", prefix_css(css, plugin)),
        };
        PluginCards { plugin: plugin.into(), cards, rows, style }
    }

    /// Whether there's markup for the plugin's card `id`.
    pub fn has(&self, id: &str) -> bool {
        self.cards.contains_key(&format!("{}.{id}", self.plugin))
    }
}

/// The contents of every `<style>`, leaving out HTML comments.
fn styles(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    loop {
        let (comment, style) = (rest.find("<!--"), rest.find("<style"));
        match (comment, style) {
            (Some(c), s) if s.is_none_or(|s| c < s) => match rest[c..].find("-->") {
                Some(end) => rest = &rest[c + end + 3..],
                None => return out,
            },
            (_, Some(s)) => {
                let Some(open) = rest[s..].find('>').map(|i| s + i + 1) else { return out };
                let end = rest[open..].find("</style>").map_or(rest.len(), |i| open + i);
                out.push_str(&rest[open..end]);
                out.push('\n');
                rest = &rest[end..];
                rest = rest.strip_prefix("</style>").unwrap_or(rest);
            }
            _ => return out,
        }
    }
}

fn prefixed(class: &str, plugin: &str) -> String {
    let own = class.strip_prefix(plugin).is_some_and(|r| r.starts_with('-'));
    if own || class.starts_with("lh-") { class.into() } else { format!("{plugin}-{class}") }
}

/// Up to and including the `}}` of a placeholder that `text` starts with.
fn placeholder(text: &str) -> Option<usize> {
    text.starts_with("{{").then(|| text.find("}}").map(|i| i + 2)).flatten()
}

/// Prefix the classes in every `class="..."`.
fn prefix_html(html: &str, plugin: &str) -> String {
    let mut out = String::with_capacity(html.len() + 64);
    let mut rest = html;
    while let Some(at) = rest.find("class=") {
        let value = at + "class=".len();
        let quote = rest[value..].chars().next().filter(|q| matches!(q, '"' | '\''));
        let end = quote.and_then(|q| rest[value + 1..].find(q)).map(|i| value + 1 + i);
        // Not an attribute of its own, such as `data-class=`.
        let whole = rest[..at].ends_with(|c: char| c.is_whitespace());
        let (true, Some(end)) = (whole, end) else {
            out.push_str(&rest[..value]);
            rest = &rest[value..];
            continue;
        };
        out.push_str(&rest[..value + 1]);
        let names: Vec<String> = class_names(&rest[value + 1..end]).iter().map(|c| prefixed(c, plugin)).collect();
        out.push_str(&names.join(" "));
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// A class list's names. A placeholder is part of its name, whatever is in it.
fn class_names(list: &str) -> Vec<String> {
    let mut names = vec![String::new()];
    let mut i = 0;
    while i < list.len() {
        let rest = &list[i..];
        let len = placeholder(rest).unwrap_or_else(|| rest.chars().next().unwrap().len_utf8());
        if rest[..len].trim().is_empty() {
            names.push(String::new());
        } else {
            names.last_mut().unwrap().push_str(&rest[..len]);
        }
        i += len;
    }
    names.retain(|n| !n.is_empty());
    names
}

/// Prefix the class selectors in a stylesheet, and turn `.lh-card` into the nesting selector.
/// Comments are dropped; strings, `url()`s and placeholders are left alone.
fn prefix_css(css: &str, plugin: &str) -> String {
    let mut out = String::with_capacity(css.len() + 128);
    let mut i = 0;
    while i < css.len() {
        let rest = &css[i..];
        let c = rest.chars().next().unwrap();
        if rest.starts_with("/*") {
            i += rest[2..].find("*/").map_or(rest.len(), |e| e + 4);
            continue;
        }
        let len = if let Some(n) = placeholder(rest) {
            n
        } else if matches!(c, '"' | '\'') {
            string_len(rest, c)
        } else if rest.starts_with("url(") {
            // A quoted address can hold a `)`.
            match rest[4..].trim_start().chars().next() {
                Some('"' | '\'') => 4,
                _ => rest.find(')').map_or(rest.len(), |e| e + 1),
            }
        } else if c == '.' && rest[1..].starts_with(|n: char| n.is_ascii_alphabetic() || matches!(n, '_' | '-') || !n.is_ascii()) {
            let name = &rest[1..];
            let end = name.find(|n: char| !(n.is_ascii_alphanumeric() || matches!(n, '_' | '-') || !n.is_ascii())).unwrap_or(name.len());
            match &name[..end] {
                "lh-card" => out.push('&'),
                name => {
                    out.push('.');
                    out.push_str(&prefixed(name, plugin));
                }
            }
            i += 1 + end;
            continue;
        } else {
            c.len_utf8()
        };
        out.push_str(&rest[..len]);
        i += len;
    }
    out
}

/// The length of the quoted string `text` starts with, quotes included.
fn string_len(text: &str, quote: char) -> usize {
    let mut escaped = false;
    for (i, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            c if c == quote => return i + 1,
            _ => {}
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefixes_classes_in_markup() {
        let html = r#"<div class="temp  big {{ data.w.a }}-x lh-own"><i data-class="no" class='wx-done'>class="</i></div>"#;
        assert_eq!(
            prefix_html(html, "wx"),
            r#"<div class="wx-temp wx-big wx-{{ data.w.a }}-x lh-own"><i data-class="no" class='wx-done'>class="</i></div>"#
        );
    }

    #[test]
    fn prefixes_classes_in_styles_only_where_they_are_classes() {
        let css = r#"/* .no */ .temp, .temp.big > b { margin: .5em 1.5px; background: url(a.png) } .lh-card[data-w="1"] .temp::after { content: ".x"; }"#;
        assert_eq!(
            prefix_css(css, "wx").trim(),
            r#".wx-temp, .wx-temp.wx-big > b { margin: .5em 1.5px; background: url(a.png) } &[data-w="1"] .wx-temp::after { content: ".x"; }"#
        );
        // Unfinished pieces don't panic or loop.
        for bad in ["/* x", "a{content:\"é", ".", ".é{", "url(", "{{x", ".a{b:url(\"x)"] {
            prefix_css(bad, "wx");
        }
    }

    #[test]
    fn parses_a_file() {
        let p = PluginCards::parse(
            "wx",
            "<!-- <style>.no{}</style> <template data-card=\"no\"></template> --><style>.a{color:red}</style>\
             <template data-card=\"now\"><b class=\"a\">{{data.wx.temp}}</b></template><style>.b{}</style>",
        );
        assert_eq!(p.cards.keys().collect::<Vec<_>>(), ["wx.now"]);
        assert_eq!(p.cards["wx.now"], "<b class=\"wx-a\">{{data.wx.temp}}</b>");
        assert!(p.has("now") && !p.has("no"));
        assert!(p.style.starts_with(":where(.lh-card[data-plugin=\"wx\"]){") && p.style.contains(".wx-a{color:red}") && p.style.contains(".wx-b{}"));
        assert!(!p.style.contains("no"));
        assert_eq!(PluginCards::parse("wx", "").style, "");
    }
}
