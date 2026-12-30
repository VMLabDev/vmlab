//! Keep guest-controlled text inert at the CLI boundary.
use std::borrow::Cow;
use std::fmt::Write;
use std::io::IsTerminal;

fn steers(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{200e}' | '\u{200f}' | '\u{061c}')
        || ('\u{2028}'..='\u{202e}').contains(&c)
        || ('\u{2066}'..='\u{2069}').contains(&c)
}

pub(super) fn shown<'a>(text: &'a str, keep: &[char]) -> Cow<'a, str> {
    let escape = |c| steers(c) && !keep.contains(&c);
    if !text.chars().any(escape) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            c if !escape(c) => out.push(c),
            '\n' => out.push_str("\\n"),
            // Let the following LF end the line in multiline reports.
            '\r' if keep.contains(&'\n') && chars.peek() == Some(&'\n') => {}
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.extend(c.escape_unicode()),
        }
    }
    Cow::Owned(out)
}

/// Human reports, including live script output, retain their layout.
pub(crate) fn report(text: &str) -> Cow<'_, str> {
    // On a server, a client reads its own paths.
    match crate::client_paths::shown(text) {
        Cow::Borrowed(text) => shown(text, &['\n', '\t']),
        Cow::Owned(text) => Cow::Owned(shown(&text, &['\n', '\t']).into_owned()),
    }
}

/// Preserve redirected data streams independently for each descriptor.
pub(super) fn data(text: &str, stream: impl IsTerminal) -> Cow<'_, str> {
    if stream.is_terminal() {
        report(text)
    } else {
        Cow::Borrowed(text)
    }
}

/// serde_json already quotes C0. Quote DEL, C1 and bidi controls with
/// JSON escapes so parsing the output still recovers the original value.
pub(super) fn json(text: &str) -> Cow<'_, str> {
    let escape = |c| steers(c) && !matches!(c, '\n' | '\t');
    if !text.chars().any(escape) {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if escape(c) {
            write!(out, "\\u{:04x}", c as u32).unwrap();
        } else {
            out.push(c);
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_script_chunks_cannot_start_terminal_sequences() {
        let chunks = ["héllo\t\x1b", "]title\x07\n", "\u{9b}2J\rend"];
        let output: String = chunks.into_iter().map(report).collect();
        assert_eq!(output, "héllo\t\\u{1b}]title\\u{7}\n\\u{9b}2J\\rend");
    }

    #[test]
    fn redirected_exec_preserves_guest_data() {
        let file = tempfile::tempfile().unwrap();
        let text = "output\r\n\x1b[31m";
        assert_eq!(data(text, file), text);
        assert_eq!(report(text), "output\n\\u{1b}[31m");
    }

    #[test]
    fn multiline_reports_normalize_crlf_and_escape_lone_carriage_returns() {
        let text = "first\r\nsecond\roverwrite\r\nthird\nlast\r";
        assert_eq!(report(text), "first\nsecond\\roverwrite\nthird\nlast\\r");
        assert_eq!(shown("file\r\nname", &[]), "file\\r\\nname");
    }

    #[test]
    fn osinfo_controls_round_trip_as_json_escapes() {
        let info = serde_json::json!({"name": "OS\x1b\u{9b}\u{202e}\x7f"});
        let pretty = serde_json::to_string_pretty(&info).unwrap();
        let output = json(&pretty);
        assert!(!output.chars().any(|c| steers(c) && c != '\n'));
        let parsed: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(parsed, info);
    }
}
