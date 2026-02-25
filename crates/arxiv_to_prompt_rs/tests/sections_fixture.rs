use std::fs;

use arxiv_to_prompt_rs::tex::sections::{extract_section, list_sections};

#[test]
fn fixture_sections_roundtrip() {
    let tex = fs::read_to_string("tests/fixtures/minimal_paper/main.tex").unwrap();

    let secs = list_sections(&tex);
    assert_eq!(secs, vec!["Intro".to_string(), "Methods".to_string()]);

    let bg = extract_section(&tex, "Background").unwrap().unwrap();
    assert!(bg.contains("BG text."));

    let methods = extract_section(&tex, "Methods").unwrap().unwrap();
    assert!(methods.contains("Methods text."));
}
