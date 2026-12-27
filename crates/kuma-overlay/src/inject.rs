//! The kuma ⇄ overlay contract, applied to an overlay's HTML.

use kuma_core::Fps;
use serde_json::{json, Map, Value};

pub struct Contract<'a> {
    pub vars: &'a Map<String, Value>,
    pub fps: Fps,
    pub width: u32,
    pub height: u32,
    /// Internal duration (clip length × |speed|), seconds.
    pub duration: f64,
    pub speed: f64,
    /// True when rendering for export, false in the live preview.
    pub bake: bool,
    pub clip: Option<&'a str>,
    /// Extra markup inserted at the top of `<head>` (the preview adds `<base>` and the hyperframes
    /// runtime here).
    pub head_extra: &'a str,
    pub fonts: FontCss<'a>,
    /// The page language a `lang` var sets (`OverlayManifest::lang`), written onto `<html lang>`.
    pub lang: Option<&'a str>,
}

/// What the `font` vars bring: their faces' `@font-face` rules, and which vars they are.
#[derive(Debug, Default, Clone, Copy)]
pub struct FontCss<'a> {
    pub faces: &'a str,
    pub vars: &'a [String],
}

impl Contract<'_> {
    pub fn apply(&self, html: &str) -> String {
        let html = stamp_root(html, self.duration, self.width, self.height);
        let html = match self.lang {
            Some(lang) => set_page_lang(&html, lang),
            None => html,
        };
        // One custom property per scalar var; a point becomes `--var-<name>-x`/`-y`.
        let css = |name: &str, v: &Value| {
            if let (Some(family), true) = (v.as_str(), self.fonts.vars.iter().any(|f| f == name)) {
                return format!("--var-{name}: {};", crate::fonts::css_string(family));
            }
            format!("--var-{name}: {};", css_value(&scalar_text(v)))
        };
        let css_vars: String = scalars(self.vars).map(|(name, v)| css(&name, v)).collect::<Vec<_>>().join(" ");
        // `</script>` inside a string var must not end the inline script.
        let payload = json!({
            "vars": self.vars,
            "fps": { "num": self.fps.num, "den": self.fps.den },
            "width": self.width,
            "height": self.height,
            "duration": self.duration,
            "speed": self.speed,
            "bake": self.bake,
            "clip": self.clip,
        })
        .to_string()
        .replace("</", "<\\/");
        let head = format!("{}<script id=\"kuma-inject\">window.kuma = {payload};</script>\n", self.head_extra);
        // The script goes first so the overlay's own scripts see `window.kuma`.
        let style = format!("<style id=\"kuma-vars\">{}:root {{ {css_vars} }}</style>\n", self.fonts.faces.replace('<', ""));
        // Insert after the opening `<head …>` (else `<html …>`, else the doctype) so the document
        // never drops into quirks mode.
        let open_end = |name: &str| tags(&html).find(|t| t.name.eq_ignore_ascii_case(name)).map(|t| t.end);
        let at = open_end("head").or_else(|| open_end("html")).or_else(|| open_end("!doctype")).unwrap_or(0);
        let html = format!("{}\n{head}{}", &html[..at], &html[at..]);
        match html.find("</head>") {
            Some(i) => format!("{}{style}{}", &html[..i], &html[i..]),
            None => format!("{html}{style}"),
        }
    }
}

/// Every var that becomes a custom property, under its property name.
fn scalars(vars: &Map<String, Value>) -> impl Iterator<Item = (String, &Value)> {
    vars.iter().flat_map(|(k, v)| match v {
        Value::Object(o) => o.iter().map(|(sub, x)| (format!("{k}-{sub}"), x)).collect::<Vec<_>>(),
        Value::Array(_) => vec![],
        other => vec![(k.clone(), other)],
    })
}

fn scalar_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// A var's value as the right-hand side of its custom property: nothing in it can close the
/// declaration or the block.
fn css_value(s: &str) -> String {
    let c: Vec<char> = s.replace([';', '{', '}', '<', '>', '\n', '\r', '\x0c'], " ").chars().collect();
    // The index of the quote closing a string opened just before `from`, skipping escapes.
    let closing = |from: usize, q: char| {
        let mut j = from;
        while j < c.len() {
            match c[j] {
                '\\' => j += 2,
                x if x == q => return Some(j),
                _ => j += 1,
            }
        }
        None
    };
    let comment_end = |from: usize| (from..c.len().saturating_sub(1)).find(|&j| c[j] == '*' && c[j + 1] == '/').map(|j| j + 2);
    let mut out = String::with_capacity(c.len());
    let mut i = 0;
    while i < c.len() {
        // Where what starts here ends; `None` for an opener nothing closes.
        let end = match c[i] {
            q @ ('"' | '\'') => closing(i + 1, q).map(|e| e + 1),
            '\\' => (i + 1 < c.len()).then_some(i + 2),
            '/' if c.get(i + 1) == Some(&'*') => comment_end(i + 2),
            _ => Some(i + 1),
        };
        match end {
            Some(end) => {
                out.extend(&c[i..end]);
                i = end;
            }
            // Escaped, and read as the character it is: `\'`, `\"`, `\\`, and `/\` before a `*`.
            None => {
                out.extend(if c[i] == '/' { ['/', '\\'] } else { ['\\', c[i]] });
                i += 1;
            }
        }
    }
    out
}

/// An opening tag (or comment/doctype) in the markup: its name and byte span.
pub(crate) struct Tag<'a> {
    pub(crate) name: &'a str,
    pub(crate) text: &'a str,
    pub(crate) start: usize,
    pub(crate) end: usize,
}

/// Every `<…>` in document order, skipping text and the contents of `<script>`, `<style>` and
/// comments so a selector or string mentioning `data-composition-id` cannot be mistaken for the
/// root.
pub(crate) fn tags(html: &str) -> impl Iterator<Item = Tag<'_>> {
    let mut pos = 0;
    std::iter::from_fn(move || {
        let start = pos + html[pos..].find('<')?;
        let rest = &html[start..];
        let name = rest[1..].split(|c: char| c.is_whitespace() || c == '>' || c == '/').next().unwrap_or("");
        let len = if let Some(comment) = rest.strip_prefix("<!--") {
            comment.find("-->").map(|i| i + 7)
        } else {
            // A `>` inside a quoted value does not end the tag.
            let last_value = attrs(rest).filter_map(|(_, v)| v).last().map_or(0, |v| v.1);
            rest[last_value..].find('>').map(|i| last_value + i + 1)
        };
        let end = start + len.unwrap_or(rest.len());
        // Raw-text elements: jump past the closing tag.
        let lower = name.to_ascii_lowercase();
        pos = if lower == "script" || lower == "style" {
            html[end..].to_ascii_lowercase().find(&format!("</{lower}")).map_or(html.len(), |i| end + i)
        } else {
            end
        };
        Some(Tag { name, text: &html[start..end], start, end })
    })
}

/// Each attribute of the tag `tag` begins with: its name, and its value's byte span if it has one.
pub(crate) fn attrs(tag: &str) -> impl Iterator<Item = (&str, Option<(usize, usize)>)> {
    let b = tag.as_bytes();
    let skip = move |from: usize, over: fn(u8) -> bool| (from..b.len()).find(|&i| !over(b[i])).unwrap_or(b.len());
    let mut i = skip(0, |c| !c.is_ascii_whitespace() && !matches!(c, b'>' | b'/'));
    std::iter::from_fn(move || {
        let from = skip(i, |c| c.is_ascii_whitespace() || c == b'/');
        if from == b.len() || b[from] == b'>' {
            return None;
        }
        let to = skip(from + 1, |c| !c.is_ascii_whitespace() && !matches!(c, b'=' | b'>' | b'/'));
        i = to;
        let eq = skip(to, |c| c.is_ascii_whitespace());
        let value = (b.get(eq) == Some(&b'=')).then(|| {
            let v = skip(eq + 1, |c| c.is_ascii_whitespace());
            match b.get(v) {
                Some(&q @ (b'"' | b'\'')) => {
                    let end = tag[v + 1..].find(q as char).map_or(b.len(), |n| v + 1 + n);
                    i = end + 1;
                    (v + 1, end)
                }
                _ => {
                    i = skip(v, |c| !c.is_ascii_whitespace() && c != b'>');
                    (v, i)
                }
            }
        });
        Some((&tag[from..to], value))
    })
}

/// Rewrite the root composition's timing/size attributes.
pub fn stamp_root(html: &str, duration: f64, width: u32, height: u32) -> String {
    let Some(root) = tags(html).find(|t| !t.name.starts_with('!') && attr_value_span(t.text, "data-composition-id").is_some()) else {
        return html.to_string();
    };
    let old_default = attr_num(root.text, "data-duration");
    let root_start = root.start;
    let is_composition = |text: &str| attr_value_span(text, "data-composition-id").is_some() || text.contains("data-composition-src");
    let mut out = String::with_capacity(html.len() + 64);
    let mut pos = 0;
    let mut nested = 0usize; // element depth inside a nested composition, which is opaque
    for t in tags(html) {
        out.push_str(&html[pos..t.start]);
        pos = t.end;
        let text = t.text;
        let is_close = text.starts_with("</");
        let is_void = t.name.starts_with('!') || is_void(t.name, text);
        let mut stamped = text.to_string();
        if nested > 0 {
            if is_close {
                nested -= 1;
            } else if !is_void {
                nested += 1;
            }
        } else if t.start == root_start {
            stamped = set_attr(text, "data-duration", &fmt_secs(duration));
            stamped = set_attr(&stamped, "data-width", &width.to_string());
            stamped = set_attr(&stamped, "data-height", &height.to_string());
        } else if !is_close && is_composition(text) {
            if !is_void {
                nested = 1;
            }
        } else if !is_close {
            if let (Some(d0), Some(child_dur)) = (old_default, attr_num(text, "data-duration")) {
                let start = attr_num(text, "data-start").unwrap_or(0.0);
                if (start + child_dur - d0).abs() < 1e-6 {
                    stamped = set_attr(text, "data-duration", &fmt_secs((duration - start).max(0.0)));
                }
            }
        }
        out.push_str(&stamped);
    }
    out.push_str(&html[pos..]);
    out
}

/// The page's `<html lang>` set to `lang`: the attribute replaced or added, or, on a page that
/// never opens `<html>`, an `<html lang>` opened after the doctype.
pub fn set_page_lang(html: &str, lang: &str) -> String {
    let lang: String = lang.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    if let Some(t) = tags(html).find(|t| t.name.eq_ignore_ascii_case("html")) {
        return format!("{}{}{}", &html[..t.start], set_attr(t.text, "lang", &lang), &html[t.end..]);
    }
    let at = tags(html).find(|t| t.name.eq_ignore_ascii_case("!doctype")).map_or(0, |t| t.end);
    format!("{}<html lang=\"{lang}\">{}", &html[..at], &html[at..])
}

/// Seconds as a compact decimal (`32.633`, `4`), never exponent notation.
pub fn fmt_secs(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() { "0".into() } else { s.to_string() }
}

/// Numeric value of `name="…"` / `name='…'` in an opening tag, if present.
fn attr_num(tag: &str, name: &str) -> Option<f64> {
    let (vs, ve) = attr_value_span(tag, name)?;
    tag[vs..ve].trim().parse().ok()
}

/// An attribute's value in an opening tag.
pub(crate) fn attr<'t>(tag: &'t str, name: &str) -> Option<&'t str> {
    let (a, b) = attr_value_span(tag, name)?;
    Some(tag[a..b].trim())
}

/// An element that has no closing tag, so it holds nothing.
pub(crate) fn is_void(name: &str, text: &str) -> bool {
    text.ends_with("/>")
        || matches!(
            name.to_ascii_lowercase().as_str(),
            "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input" | "link" | "meta" | "param" | "source" | "track" | "wbr"
        )
}

/// Byte span of the value of attribute `name` inside an opening tag (quoted or bare).
fn attr_value_span(tag: &str, name: &str) -> Option<(usize, usize)> {
    attrs(tag).find(|(n, _)| *n == name)?.1
}

/// Replace (or append) an attribute value in an opening tag (with or without its `>`).
fn set_attr(tag: &str, name: &str, value: &str) -> String {
    match attr_value_span(tag, name) {
        Some((vs, ve)) => format!("{}{}{}", &tag[..vs], value, &tag[ve..]),
        None => {
            let close = if tag.ends_with("/>") { 2 } else if tag.ends_with('>') { 1 } else { 0 };
            let body = tag[..tag.len() - close].trim_end();
            format!("{body} {name}=\"{value}\"{}", &tag[tag.len() - close..])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_root_and_end_anchored_children_only() {
        let html = "<html><body><div id=\"root\" data-composition-id=\"main\" data-start=\"0\" data-duration=\"4\" data-width=\"1920\" data-height=\"1080\"><div class=\"clip\" data-start=\"0\" data-duration=\"4\"></div><div data-start=\"1\" data-duration=\"1\"></div><div data-start=\"1\" data-duration=\"3\"></div></div></body></html>";
        let out = stamp_root(html, 32.5, 1080, 1920);
        assert!(out.contains("data-composition-id=\"main\" data-start=\"0\" data-duration=\"32.5\" data-width=\"1080\" data-height=\"1920\""), "{out}");
        assert!(out.contains("<div class=\"clip\" data-start=\"0\" data-duration=\"32.5\">"), "whole-clip child stretched: {out}");
        assert!(out.contains("data-start=\"1\" data-duration=\"1\""), "shorter child untouched: {out}");
        assert!(out.contains("data-start=\"1\" data-duration=\"31.5\""), "end-anchored child stretched from its start: {out}");
    }

    #[test]
    fn handles_quotes_and_missing_attributes() {
        let out = stamp_root("<div data-composition-id='main' data-duration='5'>", 8.0, 1920, 1080);
        assert!(out.contains("data-duration='8'"), "{out}");
        let out = stamp_root("<div data-composition-id=\"main\">", 2.25, 1920, 1080);
        assert_eq!(out, "<div data-composition-id=\"main\" data-duration=\"2.25\" data-width=\"1920\" data-height=\"1080\">");
        // A `>` in a value is text, a bare value ends at the tag's, and a name in a value is no attribute.
        let out = stamp_root("<div title=\"data-width = 1 > 0\" data-composition-id=main data-duration=4><p data-duration=4></p>", 8.0, 64, 36);
        assert_eq!(out, "<div title=\"data-width = 1 > 0\" data-composition-id=main data-duration=8 data-width=\"64\" data-height=\"36\"><p data-duration=8></p>");
        assert_eq!(fmt_secs(32.633), "32.633");
        assert_eq!(fmt_secs(4.0), "4");
    }

    #[test]
    fn contract_injects_payload_and_css_vars() {
        let mut vars = Map::new();
        vars.insert("label".into(), json!("hi"));
        vars.insert("at".into(), json!({ "x": 0.5, "y": 0.25 }));
        let c = Contract { vars: &vars, fps: Fps::new(30, 1), width: 1920, height: 1080, duration: 2.0, speed: 1.0, bake: true, clip: None, head_extra: "<base href=\"/x/\">\n", fonts: FontCss::default(), lang: None };
        let html = c.apply("<html><head><title>x</title></head><body><div data-composition-id=\"main\" data-duration=\"4\"></div></body></html>");
        assert!(html.find("<base").unwrap() < html.find("kuma-inject").unwrap());
        assert!(html.find("kuma-inject").unwrap() < html.find("<title>").unwrap());
        // The vars style comes after the overlay's own <head> content so it wins the cascade.
        assert!(html.find("<title>").unwrap() < html.find("kuma-vars").unwrap());
        assert!(html.find("kuma-vars").unwrap() < html.find("</head>").unwrap());
        assert!(html.contains("window.kuma = {"));
        assert!(html.contains("--var-label: hi;"));
        assert!(html.contains("--var-at-x: 0.5; --var-at-y: 0.25;"), "{html}");
        assert!(html.contains("data-composition-id=\"main\" data-duration=\"2\""), "{html}");
    }

    #[test]
    fn font_vars_are_quoted_families_beside_their_faces() {
        let mut vars = Map::new();
        vars.insert("font".into(), json!("Playfair Display"));
        vars.insert("label".into(), json!("Playfair Display"));
        let font_vars = vec!["font".to_string()];
        let faces = "@font-face { font-family: \"Playfair Display\"; src: url(\"_fonts/playfair-display/0.ttf\"); }\n";
        let c = Contract { vars: &vars, fps: Fps::new(30, 1), width: 1920, height: 1080, duration: 2.0, speed: 1.0, bake: true, clip: None, head_extra: "", fonts: FontCss { faces, vars: &font_vars }, lang: None };
        let html = c.apply("<html><head></head><body><div data-composition-id=\"main\"></div></body></html>");
        assert!(html.contains("--var-font: \"Playfair Display\";"), "{html}");
        assert!(html.contains("--var-label: Playfair Display;"), "only font vars are quoted: {html}");
        assert!(html.contains("<style id=\"kuma-vars\">@font-face { font-family: \"Playfair Display\""), "{html}");
    }

    #[test]
    fn root_is_found_by_tag_not_by_text_and_nested_compositions_are_opaque() {
        let html = "<!doctype html><html><head><style>[data-composition-id]{x:1}</style><script>const S=\"data-composition-id\";</script></head><body><!-- <div data-composition-id=\"m\" data-duration=\"9\"> -->\
<div title=\"a < b\" data-composition-id=\"main\" data-duration=\"4\"><div class=\"clip\" data-start=\"0\" data-duration=\"4\"></div>\
<div data-composition-id=\"sub\" data-start=\"0\" data-duration=\"4\"><div data-start=\"0\" data-duration=\"4\"></div></div><div data-start=\"1\" data-duration=\"3\"></div></div></body></html>";
        let out = stamp_root(html, 8.0, 1080, 1920);
        assert!(out.contains("<style>[data-composition-id]{x:1}</style>"), "{out}");
        assert!(out.contains("<!-- <div data-composition-id=\"m\" data-duration=\"9\"> -->"), "{out}");
        assert!(out.contains("data-composition-id=\"main\" data-duration=\"8\" data-width=\"1080\" data-height=\"1920\""), "{out}");
        assert!(out.contains("<div class=\"clip\" data-start=\"0\" data-duration=\"8\">"), "{out}");
        assert!(out.contains("<div data-composition-id=\"sub\" data-start=\"0\" data-duration=\"4\"><div data-start=\"0\" data-duration=\"4\"></div></div>"), "nested untouched: {out}");
        assert!(out.contains("<div data-start=\"1\" data-duration=\"7\">"), "{out}");
    }

    #[test]
    fn injection_lands_inside_head_or_after_the_doctype() {
        let c = Contract { vars: &Map::new(), fps: Fps::new(30, 1), width: 1920, height: 1080, duration: 2.0, speed: 1.0, bake: true, clip: None, head_extra: "", fonts: FontCss::default(), lang: None };
        let a = c.apply("<!DOCTYPE html><html lang=\"en\"><head lang=\"en\"><title>x</title></head><body></body></html>");
        assert!(a.find("<head lang=\"en\">").unwrap() < a.find("kuma-inject").unwrap() && a.find("kuma-inject").unwrap() < a.find("<title>").unwrap(), "{a}");
        let b = c.apply("<!DOCTYPE html><div data-composition-id=\"main\"></div>");
        assert!(b.starts_with("<!DOCTYPE html>"), "{b}");
        assert!(b.find("kuma-inject").unwrap() < b.find("data-composition-id").unwrap(), "{b}");
    }

    #[test]
    fn user_text_cannot_break_out_of_script_or_style() {
        let mut vars = Map::new();
        vars.insert("label".into(), json!("</script><script>alert(1)</script>"));
        vars.insert("sub".into(), json!("x; } body { display:none"));
        let c = Contract { vars: &vars, fps: Fps::new(30, 1), width: 1920, height: 1080, duration: 2.0, speed: 1.0, bake: false, clip: Some("c1"), head_extra: "", fonts: FontCss::default(), lang: None };
        let html = c.apply("<html><head></head><body><div data-composition-id=\"main\"></div></body></html>");
        assert!(!html.contains("</script><script>alert"), "{html}");
        assert!(html.contains("<\\/script>"), "{html}");
        let style = &html[html.find("<style id=\"kuma-vars\">").unwrap() + 22..];
        let style = &style[..style.find("</style>").unwrap()];
        assert!(!style.contains('<') && style.contains("--var-sub: x    body   display:none;"), "{style}");
    }

    /// A lone apostrophe opened a CSS string that swallowed every declaration after it.
    #[test]
    fn a_quote_that_never_closes_cannot_swallow_the_vars_after_it() {
        for (given, written) in [
            ("Let's go", r"Let\'s go"),
            (r#"say "hi"#, r#"say \"hi"#),
            (r#"It's "fine""#, r#"It\'s "fine""#),
            (r#""quoted, on purpose""#, r#""quoted, on purpose""#),
            ("'a' and 'b'", "'a' and 'b'"),
            (r"'escaped \' inside'", r"'escaped \' inside'"),
            (r"C:\", r"C:\\"),
            (r"a\b", r"a\b"),
            ("and/or /* note", r"and/or /\* note"),
            ("a /* closed */ b", "a /* closed */ b"),
            ("0 2px 4px rgba(0,0,0,.5)", "0 2px 4px rgba(0,0,0,.5)"),
            ("line\r\nbreak", "line  break"),
        ] {
            assert_eq!(css_value(given), written, "{given:?}");
        }
        let mut vars = Map::new();
        vars.insert("a_title".into(), json!("Let's go"));
        vars.insert("b_color".into(), json!("#ff0000"));
        let c = Contract { vars: &vars, fps: Fps::new(30, 1), width: 1920, height: 1080, duration: 2.0, speed: 1.0, bake: true, clip: None, head_extra: "", fonts: FontCss::default(), lang: None };
        let html = c.apply("<html><head></head><body><div data-composition-id=\"main\"></div></body></html>");
        assert!(html.contains(r"--var-a_title: Let\'s go; --var-b_color: #ff0000;"), "{html}");
    }

    /// A `lang` var's value lands on `<html lang>`, replacing the page's own, or on an `<html>`
    /// opened where the parser would have implied one.
    #[test]
    fn a_lang_var_is_the_pages_language() {
        assert_eq!(set_page_lang(r#"<!doctype html><html lang="en"><head>"#, "ja"), r#"<!doctype html><html lang="ja"><head>"#);
        assert_eq!(set_page_lang(r#"<HTML class="x" xml:lang="en">"#, "zh-Hant"), r#"<HTML class="x" xml:lang="en" lang="zh-Hant">"#);
        assert_eq!(set_page_lang("<!DOCTYPE html><div>", "ko"), r#"<!DOCTYPE html><html lang="ko"><div>"#);
        assert_eq!(set_page_lang("<div>", "ja\"><script>"), r#"<html lang="jascript"><div>"#, "only a tag's characters");
        let page = "<!doctype html><html lang=\"en\"><head></head><body><div data-composition-id=\"main\"></div></body></html>";
        let none = Map::new();
        let c = |lang| Contract { vars: &none, fps: Fps::new(30, 1), width: 1920, height: 1080, duration: 2.0, speed: 1.0, bake: true, clip: None, head_extra: "", fonts: FontCss::default(), lang };
        assert!(c(Some("ja")).apply(page).starts_with("<!doctype html><html lang=\"ja\"><head>"));
        assert!(c(None).apply(page).starts_with("<!doctype html><html lang=\"en\"><head>"));
    }
}
