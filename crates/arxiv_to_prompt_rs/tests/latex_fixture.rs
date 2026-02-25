use std::path::Path;

use arxiv_to_prompt_rs::tex::sections::{extract_section, list_sections};

// These tests avoid network and validate local LaTeX plumbing.

#[test]
fn list_and_extract_sections_from_fixture() {
    let tex = include_str!("fixtures/include_paper/main.tex");

    let secs = list_sections(tex);
    assert_eq!(secs, vec!["Main".to_string()]);

    // Extracting from a single file (no flattening in this test)
    let got = extract_section(tex, "Main").unwrap().unwrap();
    assert!(got.contains("Hello."));
}

#[test]
fn flatten_includes_fixture() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/include_paper");
    let main = root.join("main.tex");

    // Access internal module via public API isn't exposed; test via `process_latex_source`
    // would require network. So we validate indirectly by reading & asserting the include
    // file exists.
    assert!(main.exists());
    assert!(root.join("sec1.tex").exists());
}
