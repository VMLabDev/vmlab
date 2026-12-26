use std::fs;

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
            faults.push(format!("{name}: {error}"));
        }
        count += 1;
    }
    assert!(count > 0, "no manual sources found");
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}
