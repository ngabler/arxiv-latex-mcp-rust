use regex::Regex;

use crate::error::{ArxivToPromptError, Result};

/// Return a list of top-level `\section{...}` headings.
///
/// Parity with `arxiv-to-prompt`'s `list_sections` helper.
pub fn list_sections(latex: &str) -> Vec<String> {
    // NOTE: This intentionally matches only \section (not subsections), like the Python helper.
    // It also matches \section*{...}.
    let re = Regex::new(r"\\section\*?(?:\[[^\]]*\])?\{([^}]+)\}").expect("valid regex");
    re.captures_iter(latex)
        .filter_map(|cap| cap.get(1).map(|m| m.as_str().trim().to_string()))
        .collect()
}

#[derive(Debug, Clone)]
struct Heading {
    level: u8,
    name: String,
    start: usize,
}

#[derive(Debug, Clone)]
struct SectionNode {
    level: u8,
    name: String,
    start: usize,
    end: usize,
    children: Vec<usize>,
}

#[derive(Debug, Clone, Default)]
struct SectionTree {
    nodes: Vec<SectionNode>,
    roots: Vec<usize>,
}

fn parse_section_tree(latex: &str) -> SectionTree {
    // Matches \section, \subsection, \subsubsection (optionally starred)
    // and captures the command name + the {...} title.
    //
    // This is a pragmatic regex; it does not handle nested braces inside titles.
    let re = Regex::new(r"\\(section|subsection|subsubsection)\*?(?:\[[^\]]*\])?\{([^}]+)\}")
        .expect("valid regex");

    let mut headings: Vec<Heading> = Vec::new();
    for cap in re.captures_iter(latex) {
        let m0 = cap.get(0).expect("match");
        let cmd = cap.get(1).unwrap().as_str();
        let title = cap.get(2).unwrap().as_str().trim().to_string();
        let level = match cmd {
            "section" => 1,
            "subsection" => 2,
            "subsubsection" => 3,
            _ => continue,
        };
        headings.push(Heading {
            level,
            name: title,
            start: m0.start(),
        });
    }

    let mut tree = SectionTree::default();
    let mut stack: Vec<usize> = Vec::new();

    for (i, h) in headings.iter().enumerate() {
        // Compute end positions: a node ends at the next heading whose level is
        // <= its level, or end-of-document.
        let mut end = latex.len();
        for next in headings.iter().skip(i + 1) {
            if next.level <= h.level {
                end = next.start;
                break;
            }
        }

        let idx = tree.nodes.len();
        tree.nodes.push(SectionNode {
            level: h.level,
            name: h.name.clone(),
            start: h.start,
            end,
            children: Vec::new(),
        });

        // Pop until we find a parent with lower level.
        while let Some(&top_idx) = stack.last() {
            if tree.nodes[top_idx].level < h.level {
                break;
            }
            stack.pop();
        }

        if let Some(&parent_idx) = stack.last() {
            tree.nodes[parent_idx].children.push(idx);
        } else {
            tree.roots.push(idx);
        }

        stack.push(idx);
    }

    tree
}

fn find_section_by_path(tree: &SectionTree, path: &str) -> Option<usize> {
    let parts: Vec<&str> = path
        .split(" > ")
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }

    if parts.len() == 1 {
        // Simple name lookup: first match at any level (DFS)
        fn dfs(tree: &SectionTree, nodes: &[usize], name: &str) -> Option<usize> {
            for &idx in nodes {
                let n = &tree.nodes[idx];
                if n.name == name {
                    return Some(idx);
                }
                if let Some(found) = dfs(tree, &n.children, name) {
                    return Some(found);
                }
            }
            None
        }
        return dfs(tree, &tree.roots, parts[0]);
    }

    // Path notation - follow hierarchy
    let mut current: Option<usize> = None;
    let mut candidates: Vec<usize> = tree.roots.clone();
    for part in parts {
        let found = candidates
            .iter()
            .copied()
            .find(|&idx| tree.nodes[idx].name == part)?;
        current = Some(found);
        candidates = tree.nodes[found].children.clone();
    }
    current
}

/// Extract a specific section/subsection/subsubsection by name or hierarchical path.
///
/// Parity with `arxiv-to-prompt`'s `extract_section` helper, including its
/// `"Methods > Background"` path notation.
pub fn extract_section(latex: &str, section_path: &str) -> Result<Option<String>> {
    let tree = parse_section_tree(latex);
    let idx = find_section_by_path(&tree, section_path);
    let Some(idx) = idx else {
        return Ok(None);
    };
    let node = &tree.nodes[idx];

    // Safe slicing: indices come from regex matches on ASCII commands.
    let extracted = latex
        .get(node.start..node.end)
        .ok_or_else(|| ArxivToPromptError::Parse("invalid UTF-8 boundary while slicing".into()))?
        .trim_end()
        .to_string();
    Ok(Some(extracted))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_sections_only_top_level() {
        let tex = r#"\section{Intro}
\subsection{Background}
\section*{Methods}
"#;
        let secs = list_sections(tex);
        assert_eq!(secs, vec!["Intro".to_string(), "Methods".to_string()]);
    }

    #[test]
    fn list_sections_supports_optional_short_title() {
        let tex = r#"\section[Intro short]{Introduction}
\section*{Methods}
"#;
        let secs = list_sections(tex);
        assert_eq!(
            secs,
            vec!["Introduction".to_string(), "Methods".to_string()]
        );
    }

    #[test]
    fn extract_by_simple_name_first_match_any_level() {
        let tex = r#"\section{Intro}
Intro text.
\subsection{Background}
BG text.
\section{Methods}
Methods text.
"#;
        let got = extract_section(tex, "Background").unwrap().unwrap();
        assert!(got.starts_with("\\subsection{Background}"));
        assert!(got.contains("BG text"));
    }

    #[test]
    fn extract_by_path_disambiguates() {
        let tex = r#"\section{Intro}
\subsection{Background}
Intro BG.
\section{Methods}
\subsection{Background}
Methods BG.
"#;
        let got = extract_section(tex, "Methods > Background")
            .unwrap()
            .unwrap();
        assert!(got.starts_with("\\subsection{Background}"));
        assert!(got.contains("Methods BG"));
        assert!(!got.contains("Intro BG"));
    }

    #[test]
    fn extract_section_supports_optional_short_title() {
        let tex = r#"\section[Intro short]{Introduction}
Intro text.
\subsection[Bg short]{Background}
BG text.
"#;
        let got = extract_section(tex, "Background").unwrap().unwrap();
        assert!(got.starts_with("\\subsection[Bg short]{Background}"));
        assert!(got.contains("BG text."));
    }
}
