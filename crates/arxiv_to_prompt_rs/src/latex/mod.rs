use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use regex::Regex;
use walkdir::WalkDir;

use crate::{ArxivToPromptError, Result};

/// Heuristic main-tex discovery intended to match the Python `arxiv-to-prompt` behavior.
///
/// Strategy:
///  1) Check a small set of common filenames for `\documentclass`.
///  2) Otherwise choose the *largest* `.tex` file that contains `\documentclass`.
pub fn detect_main_tex(source_dir: &Path) -> Result<PathBuf> {
    let common = [
        "main.tex",
        "paper.tex",
        "ms.tex",
        "manuscript.tex",
        "arxiv.tex",
        "article.tex",
        "root.tex",
        "index.tex",
    ];

    for name in common {
        let p = source_dir.join(name);
        if p.is_file() {
            let data = read_text_lossy(&p)?;
            if contains_documentclass(&data) {
                return Ok(p);
            }
        }
    }

    let mut best: Option<(usize, PathBuf)> = None;

    for entry in WalkDir::new(source_dir).into_iter().filter_map(|e| e.ok()) {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("tex") {
            continue;
        }

        let data = read_text_lossy(path).unwrap_or_default();
        if !contains_documentclass(&data) {
            continue;
        }

        let len = data.len();
        match &best {
            None => best = Some((len, path.to_path_buf())),
            Some((best_len, _)) if len > *best_len => best = Some((len, path.to_path_buf())),
            _ => {}
        }
    }

    best.map(|(_, p)| p).ok_or(ArxivToPromptError::NoMainTex)
}

fn contains_documentclass(s: &str) -> bool {
    // fast substring check first
    if !s.contains("\\documentclass") {
        return false;
    }

    // avoid false positives inside comments for common cases
    let re = Regex::new(r"(?m)^\s*\\documentclass").unwrap();
    re.is_match(s)
}

fn read_text_lossy(path: &Path) -> Result<String> {
    let bytes = fs::read(path)?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

/// Flatten a LaTeX project by inlining `\input{}` and `\include{}` recursively.
///
/// This is a best-effort expansion (not a full TeX engine).
pub fn flatten_latex(source_dir: &Path, main_tex: &Path, keep_comments: bool) -> Result<String> {
    let mut visited: HashSet<PathBuf> = HashSet::new();
    expand_file(source_dir, main_tex, &mut visited, keep_comments)
}

fn expand_file(
    source_dir: &Path,
    file_path: &Path,
    visited: &mut HashSet<PathBuf>,
    keep_comments: bool,
) -> Result<String> {
    let canon = file_path
        .canonicalize()
        .unwrap_or_else(|_| file_path.to_path_buf());

    if !visited.insert(canon.clone()) {
        // Cycle detected.
        return Ok(String::new());
    }

    let raw = read_text_lossy(file_path).unwrap_or_default();

    // Remove \iffalse ... \fi blocks early to avoid accidentally expanding includes inside them.
    let mut text = remove_iffalse_blocks(&raw);

    if !keep_comments {
        text = strip_comments(&text);
    }

    // Inline input/include commands.
    let re = Regex::new(
        r"(?x)
        \\\s*(input|include)
        (?:\s*\[[^\]]*\])?   # optional [..]
        \s*\{(?P<path>[^}]+)\}
    ",
    )
    .unwrap();

    let mut out = String::with_capacity(text.len());
    let mut last = 0usize;

    for cap in re.captures_iter(&text) {
        let m = cap.get(0).unwrap();
        out.push_str(&text[last..m.start()]);
        last = m.end();

        let rel = cap.name("path").unwrap().as_str().trim();

        if let Some(include_path) = resolve_include(source_dir, file_path, rel) {
            let included = expand_file(source_dir, &include_path, visited, keep_comments)?;
            out.push_str(&included);
        } else {
            // If we can't resolve, keep the original command.
            out.push_str(m.as_str());
        }
    }

    out.push_str(&text[last..]);
    Ok(out)
}

fn resolve_include(source_dir: &Path, current_file: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.trim().trim_matches('"');
    if rel.is_empty() {
        return None;
    }

    let current_dir = current_file.parent().unwrap_or(source_dir);
    let rel_path = Path::new(rel);

    let mut candidates: Vec<PathBuf> = Vec::new();

    // Prefer current file's directory, then the root.
    candidates.push(current_dir.join(rel_path));
    candidates.push(source_dir.join(rel_path));

    if rel_path.extension().is_none() {
        candidates.push(current_dir.join(rel_path).with_extension("tex"));
        candidates.push(source_dir.join(rel_path).with_extension("tex"));
    }

    candidates.into_iter().find(|p| p.is_file())
}

/// Remove line comments (starting with `%`) while preserving escaped `\%`.
///
/// Note: this is intentionally pragmatic; LaTeX comment handling has edge cases.
pub fn strip_comments(s: &str) -> String {
    let mut out = String::with_capacity(s.len());

    for line in s.lines() {
        let mut buf = String::new();
        let mut prev_backslash = false;
        for c in line.chars() {
            if c == '%' && !prev_backslash {
                break;
            }
            prev_backslash = c == '\\';
            buf.push(c);
        }
        out.push_str(buf.trim_end());
        out.push('\n');
    }

    out
}

/// Remove `\iffalse ... \fi` blocks (non-nested).
///
/// This matches the most common conditional-comment pattern seen in arXiv sources.
pub fn remove_iffalse_blocks(s: &str) -> String {
    let re = Regex::new(r"(?s)\\iffalse.*?\\fi").unwrap();
    re.replace_all(s, "").to_string()
}

/// Remove everything from the first `\appendix` command onward.
pub fn remove_appendix_section(s: &str) -> String {
    if let Some(idx) = s.find("\\appendix") {
        return s[..idx].to_string();
    }
    s.to_string()
}

/// Extract content inside a `\begin{abstract} ... \end{abstract}` environment.
///
/// Returns the inner content (trimmed) if found.
pub fn extract_abstract(s: &str) -> Option<String> {
    let re = Regex::new(r"(?s)\\begin\{abstract\}(?P<body>.*?)\\end\{abstract\}").unwrap();
    re.captures(s)
        .and_then(|c| c.name("body"))
        .map(|m| m.as_str().trim().to_string())
}

/// Extract `\includegraphics` paths (best-effort).
///
/// Returns unique paths in appearance order.
pub fn extract_figure_paths(s: &str) -> Vec<String> {
    let re = Regex::new(
        r"(?x)
        \\\s*includegraphics
        (?:\s*\[[^\]]*\])?
        \s*\{(?P<path>[^}]+)\}
    ",
    )
    .unwrap();

    let mut seen = HashSet::<String>::new();
    let mut out = Vec::new();
    for cap in re.captures_iter(s) {
        let p = cap.name("path").unwrap().as_str().trim().to_string();
        if seen.insert(p.clone()) {
            out.push(p);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn strip_comments_respects_escaped_percent() {
        let s = "a% comment\n\\% not comment\n";
        let got = strip_comments(s);
        assert!(got.contains("a\n"));
        assert!(got.contains("\\% not comment"));
        assert!(!got.contains("% comment"));
    }

    #[test]
    fn remove_appendix() {
        let s = "Intro\n\\appendix\nAppendix\n";
        assert_eq!(remove_appendix_section(s), "Intro\n");
    }

    #[test]
    fn abstract_extract() {
        let s = "\\begin{abstract} hello \\end{abstract}";
        assert_eq!(extract_abstract(s).unwrap(), "hello");
    }

    #[test]
    fn flatten_inlines_input() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = dir.path();

        let mut main = std::fs::File::create(root.join("main.tex")).unwrap();
        writeln!(
            main,
            "\\documentclass{{article}}\n\\begin{{document}}\n\\section{{Main}}\nHello.\n\\input{{sec1}}\n\\end{{document}}\n"
        )
        .unwrap();

        let mut sec1 = std::fs::File::create(root.join("sec1.tex")).unwrap();
        writeln!(sec1, "\\section{{Included}}\nIncluded text.\n").unwrap();

        let merged = flatten_latex(root, &root.join("main.tex"), true).unwrap();
        assert!(merged.contains("\\section{Included}"));
        assert!(merged.contains("Included text."));
    }
}
