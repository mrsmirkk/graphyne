//! Colours for `.http` files, which have no tree-sitter grammar. Lines are told apart by the
//! rules requests are sent by ([`graphyne_core::http_client::Classifier`]), from the request's
//! `###` line down; each line is then split up by its kind. JSON bodies get JSON colours.

use crate::{HighlightKind, HighlightSpan};
use graphyne_core::http_client::{Classifier, LineKind, variable_uses};
use ropey::Rope;
use std::ops::Range;

/// How far up a request's `###` line is looked for.
const MAX_LOOKBACK: usize = 5_000;
/// Lines above the highlighted range are only classified: their start is enough.
const CLASSIFY_BYTES: usize = 1_024;

/// Spans intersecting `byte_range`, sorted and non-overlapping.
pub fn highlight(rope: &Rope, byte_range: Range<usize>) -> Vec<HighlightSpan> {
    let len = rope.len_bytes();
    let (start, end) = (byte_range.start.min(len), byte_range.end.min(len));
    if start >= end {
        return Vec::new();
    }
    let first = rope.byte_to_line(start);
    let last = rope.byte_to_line(end - 1);
    let top = (first.saturating_sub(MAX_LOOKBACK)..=first).rev().find(|&i| line_prefix(rope, i, 16).trim_start().starts_with("###")).unwrap_or(first.saturating_sub(MAX_LOOKBACK));
    let mut classifier = Classifier::default();
    let mut spans = Vec::new();
    for i in top..=last {
        let line_start = rope.line_to_byte(i);
        if i < first {
            classifier.next(&line_prefix(rope, i, CLASSIFY_BYTES));
            continue;
        }
        // Only as far as the range goes: a minified body is one line of megabytes.
        let text = line_prefix(rope, i, end - line_start);
        let kind = classifier.next(&text);
        for (r, k) in line_spans(kind, &text) {
            let (s, e) = ((line_start + r.start).max(start), (line_start + r.end).min(end));
            if s < e {
                spans.push(HighlightSpan { range: s..e, kind: k });
            }
        }
    }
    spans
}

/// Line `i` without its line break, at most `max` bytes of it (cut at a char boundary).
fn line_prefix(rope: &Rope, i: usize, max: usize) -> String {
    let line = rope.line(i);
    let bytes = line.len_bytes().min(max);
    let chars = line.byte_to_char(bytes);
    let mut s = line.slice(..chars).to_string();
    while s.ends_with('\n') || s.ends_with('\r') {
        s.pop();
    }
    s
}

/// The coloured parts of one line, in line byte offsets, sorted and non-overlapping.
pub fn line_spans(kind: LineKind, line: &str) -> Vec<(Range<usize>, HighlightKind)> {
    use HighlightKind as H;
    let mut paint = vec![H::Plain; line.len()];
    let mut fill = |r: Range<usize>, k: HighlightKind| {
        let e = r.end.min(line.len());
        if r.start < e {
            paint[r.start..e].fill(k);
        }
    };
    let lead = line.len() - line.trim_start().len();
    let t = line.trim_end();
    let mut variables = true;
    match kind {
        LineKind::Blank => {}
        LineKind::Separator => {
            let after = lead + 3;
            fill(lead..after, H::Comment);
            let name = &t[after.min(t.len())..];
            let name_start = after + (name.len() - name.trim_start().len());
            fill(name_start..t.len(), H::Label);
            variables = false;
        }
        LineKind::Comment => {
            fill(0..line.len(), H::Comment);
            // A directive: `# @name create`, `// @no-redirect`.
            let body = t[lead..].trim_start_matches(['#', '/']);
            let at = t.len() - body.trim_start().len();
            if t[at..].starts_with('@') {
                let word_end = t[at..].find(char::is_whitespace).map_or(t.len(), |i| at + i);
                fill(at..word_end, H::Attribute);
            }
            variables = false;
        }
        LineKind::Variable => {
            let eq = line.find('=').unwrap_or(line.len());
            fill(lead..line[..eq].trim_end().len(), H::Constant);
            fill(eq..eq + 1, H::Operator);
            fill(eq + 1..t.len(), H::String);
        }
        LineKind::Request => {
            let mut from = lead;
            if let Some(sp) = t[lead..].find(char::is_whitespace).map(|i| lead + i)
                && graphyne_core::http_client::methods().iter().any(|m| m.eq_ignore_ascii_case(&t[lead..sp]))
            {
                fill(lead..sp, H::Keyword);
                from = sp;
            }
            let mut url_end = t.len();
            if let Some(sp) = t.rfind(char::is_whitespace)
                && sp >= from
                && t[sp + 1..].starts_with("HTTP/")
            {
                fill(sp + 1..t.len(), H::TypeBuiltin);
                url_end = sp;
            }
            if let Some(q) = t[from..url_end].find('?').map(|i| from + i) {
                query(&mut fill, t, q..url_end);
            }
        }
        LineKind::Query => query(&mut fill, t, lead..t.len()),
        LineKind::Header => match t.find(':') {
            Some(colon) => {
                fill(lead..colon, H::Property);
                fill(colon..colon + 1, H::Punctuation);
                fill(colon + 1..t.len(), H::String);
            }
            None => fill(lead..t.len(), H::Property),
        },
        LineKind::Body { json: true } => json(&mut fill, line),
        LineKind::Body { json: false } => {
            // Multipart boundaries.
            if t[lead..].starts_with("--") {
                fill(lead..t.len(), H::Punctuation);
            }
        }
        LineKind::BodyFile => {
            fill(0..1, H::Operator);
            fill(1..t.len(), H::String);
        }
        LineKind::Handler => {
            let marker = ["<>", ">>!", ">>", ">"].iter().find(|m| t.starts_with(**m)).map_or(0, |m| m.len());
            fill(0..marker, H::Operator);
            for m in ["{%", "%}"] {
                let mut from = 0;
                while let Some(i) = t[from..].find(m).map(|i| from + i) {
                    fill(i..i + 2, H::Punctuation);
                    from = i + 2;
                }
            }
            variables = false;
        }
    }
    if variables {
        for (r, _) in variable_uses(line) {
            fill(r, H::Escape);
        }
    }
    let mut spans = Vec::new();
    let mut i = 0;
    while i < paint.len() {
        let k = paint[i];
        let mut j = i + 1;
        while j < paint.len() && paint[j] == k {
            j += 1;
        }
        if k != H::Plain {
            spans.push((i..j, k));
        }
        i = j;
    }
    spans
}

/// `?a=1&b=2`: names, values and the signs between them.
fn query(fill: &mut impl FnMut(Range<usize>, HighlightKind), t: &str, range: Range<usize>) {
    let mut i = range.start;
    for part in t[range.clone()].split_inclusive(['?', '&']) {
        let (sign, body) = match part.char_indices().last() {
            Some((k, '?' | '&')) => (Some(i + k), &part[..k]),
            _ => (None, part),
        };
        let body_start = i;
        let lead = body.len() - body.trim_start().len();
        if let Some(eq) = body.find('=') {
            fill(body_start + lead..body_start + eq, HighlightKind::Parameter);
            fill(body_start + eq..body_start + eq + 1, HighlightKind::Operator);
            fill(body_start + eq + 1..body_start + body.len(), HighlightKind::String);
        } else {
            fill(body_start + lead..body_start + body.len(), HighlightKind::Parameter);
        }
        if let Some(s) = sign {
            fill(s..s + 1, HighlightKind::Operator);
        }
        i += part.len();
    }
}

/// A line of a JSON body: keys, strings, numbers, `true` / `false` / `null`, punctuation.
/// Strings can't span lines in JSON, so a line on its own is enough.
fn json(fill: &mut impl FnMut(Range<usize>, HighlightKind), line: &str) {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'"' => {
                let start = i;
                i += 1;
                let mut escapes = Vec::new();
                while i < b.len() && b[i] != b'"' {
                    if b[i] == b'\\' && i + 1 < b.len() {
                        escapes.push(i..i + 2);
                        i += 1;
                    }
                    i += 1;
                }
                i = (i + 1).min(b.len());
                let rest = line[i..].trim_start();
                let kind = if rest.starts_with(':') { HighlightKind::Property } else { HighlightKind::String };
                fill(start..i, kind);
                for e in escapes {
                    fill(e, HighlightKind::Escape);
                }
            }
            b'-' | b'0'..=b'9' => {
                let start = i;
                i += 1;
                while i < b.len() && matches!(b[i], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-') {
                    i += 1;
                }
                fill(start..i, HighlightKind::Number);
            }
            b'{' | b'}' | b'[' | b']' | b',' | b':' => {
                fill(i..i + 1, HighlightKind::Punctuation);
                i += 1;
            }
            c if c.is_ascii_alphabetic() => {
                let start = i;
                while i < b.len() && b[i].is_ascii_alphanumeric() {
                    i += 1;
                }
                if matches!(&line[start..i], "true" | "false" | "null") {
                    fill(start..i, HighlightKind::ConstantBuiltin);
                }
            }
            _ => i += 1,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use HighlightKind as H;

    /// The text of each coloured part of a line, with its kind.
    fn parts(kind: LineKind, line: &str) -> Vec<(&str, HighlightKind)> {
        line_spans(kind, line).into_iter().map(|(r, k)| (&line[r], k)).collect()
    }

    #[test]
    fn colours_each_kind_of_line() {
        assert_eq!(parts(LineKind::Separator, "### List users"), [("###", H::Comment), ("List users", H::Label)]);
        assert_eq!(parts(LineKind::Comment, "# @name create"), [("# ", H::Comment), ("@name", H::Attribute), (" create", H::Comment)]);
        assert_eq!(parts(LineKind::Variable, "@host = {{base}}:80"), [("@host", H::Constant), ("=", H::Operator), (" ", H::String), ("{{base}}", H::Escape), (":80", H::String)]);
        assert_eq!(
            parts(LineKind::Request, "GET {{host}}/users?page=1&q HTTP/1.1"),
            [
                ("GET", H::Keyword),
                ("{{host}}", H::Escape),
                ("?", H::Operator),
                ("page", H::Parameter),
                ("=", H::Operator),
                ("1", H::String),
                ("&", H::Operator),
                ("q", H::Parameter),
                ("HTTP/1.1", H::TypeBuiltin),
            ]
        );
        assert_eq!(parts(LineKind::Request, "https://example.com/health"), []);
        assert_eq!(parts(LineKind::Query, "    &size=10"), [("&", H::Operator), ("size", H::Parameter), ("=", H::Operator), ("10", H::String)]);
        assert_eq!(parts(LineKind::Header, "Authorization: Bearer {{token}}"), [("Authorization", H::Property), (":", H::Punctuation), (" Bearer ", H::String), ("{{token}}", H::Escape)]);
        assert_eq!(parts(LineKind::BodyFile, "< ./data.json"), [("<", H::Operator), (" ./data.json", H::String)]);
        assert_eq!(parts(LineKind::Handler, "> {% client.test(); %}"), [(">", H::Operator), ("{%", H::Punctuation), ("%}", H::Punctuation)]);
        assert_eq!(parts(LineKind::Body { json: false }, "--boundary"), [("--boundary", H::Punctuation)]);
    }

    #[test]
    fn colours_json_bodies() {
        assert_eq!(
            parts(LineKind::Body { json: true }, r#"  "id": "{{$uuid}}", "n": -1.5e3, "ok": true, "s": "a\"b""#),
            [
                ("\"id\"", H::Property),
                (":", H::Punctuation),
                ("\"", H::String),
                ("{{$uuid}}", H::Escape),
                ("\"", H::String),
                (",", H::Punctuation),
                ("\"n\"", H::Property),
                (":", H::Punctuation),
                ("-1.5e3", H::Number),
                (",", H::Punctuation),
                ("\"ok\"", H::Property),
                (":", H::Punctuation),
                ("true", H::ConstantBuiltin),
                (",", H::Punctuation),
                ("\"s\"", H::Property),
                (":", H::Punctuation),
                ("\"a", H::String),
                ("\\\"", H::Escape),
                ("b\"", H::String),
            ]
        );
    }

    #[test]
    fn a_range_in_the_middle_knows_its_request() {
        let text = "### One\nPOST http://a/\nContent-Type: application/json\n\n{\"k\": 1}\n### Two\nGET http://b/\n";
        let rope = Rope::from_str(text);
        // Only the body line: it still comes out as JSON, its request's header says so.
        let body = text.find("{\"k\"").unwrap();
        let spans = highlight(&rope, body..body + 8);
        let got: Vec<(&str, HighlightKind)> = spans.iter().map(|s| (&text[s.range.clone()], s.kind)).collect();
        assert_eq!(got, [("{", H::Punctuation), ("\"k\"", H::Property), (":", H::Punctuation), ("1", H::Number), ("}", H::Punctuation)]);
        // The whole file: every span stays inside the text and they don't overlap.
        let all = highlight(&rope, 0..text.len());
        assert!(all.windows(2).all(|w| w[0].range.end <= w[1].range.start));
        assert_eq!(all.iter().find(|s| &text[s.range.clone()] == "GET").map(|s| s.kind), Some(H::Keyword));
    }
}
