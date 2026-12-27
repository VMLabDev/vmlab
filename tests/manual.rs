use miette::Diagnostic;
use std::fs;

fn escape_offset(body: &str, escape: &str) -> Option<usize> {
    let mut chars = body.char_indices();
    while let Some((pos, ch)) = chars.next() {
        if ch == '\\' {
            if body[pos..].starts_with(escape) {
                return Some(pos);
            }
            // Consume the pair so a literal backslash cannot start another escape.
            chars.next();
        }
    }
    None
}

fn report(error: &dyn Diagnostic, name: &str, source: &str, faults: &mut Vec<String>) {
    let message = error.to_string();
    let mut offset = error
        .labels()
        .and_then(|mut labels| labels.next())
        .map_or(0, |l| l.offset());
    // WCL labels the start of a heredoc body for an invalid escape inside it.
    if let Some(escape) = message
        .strip_prefix("invalid escape '")
        .and_then(|s| s.strip_suffix('\''))
        && let Some(body) = source.get(offset..)
        && let Some(pos) = escape_offset(body, escape)
    {
        offset += pos;
    }
    let line = source.bytes().take(offset).filter(|&b| b == b'\n').count() + 1;
    faults.push(format!("{name}:{line}: {message}"));
    if let Some(related) = error.related() {
        for other in related {
            report(other, name, source, faults);
        }
    }
}

#[test]
fn heredoc_error_skips_escaped_backslashes() {
    let source = r"page shares {
  p <<DOC
    C:\\data
    D:\data
  DOC
}";
    let Err(error) = wcl_lang::parse_for_edit(source, "shares.wcl") else {
        panic!("expected an invalid escape");
    };
    let mut faults = Vec::new();
    report(&error, "shares.wcl", source, &mut faults);
    assert_eq!(faults, [r"shares.wcl:4: invalid escape '\d'"]);
}

// Parse each source independently, including pages the book doesn't import yet.
// The wdoc build still checks the assembled book.
#[test]
fn manual_files_parse() {
    let mut faults = Vec::new();
    let mut count = 0;
    for path in glob::glob("docs/manual/**/*.wcl").unwrap() {
        let path = path.unwrap();
        let name = path.to_str().unwrap();
        let source = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
        if let Err(error) = wcl_lang::parse_for_edit(&source, name) {
            report(&error, name, &source, &mut faults);
        }
        count += 1;
    }
    assert!(count > 0, "no manual sources found");
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}
