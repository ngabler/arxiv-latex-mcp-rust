use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

use regex::Regex;
use walkdir::WalkDir;

use crate::{ArxivToPromptError, Result};

/// Heuristic main-tex discovery intended to match the Python `arxiv-to-prompt` behavior.
///
/// Strategy:
///  1) Recursively check preferred filenames (`main.tex`, `paper.tex`, `index.tex`) for `\documentclass`.
///  2) Otherwise choose the largest `.tex` file (by line count) that contains `\documentclass`.
pub fn detect_main_tex(source_dir: &Path) -> Result<PathBuf> {
    let common = ["main.tex", "paper.tex", "index.tex"];

    for name in common {
        for entry in WalkDir::new(source_dir)
            .sort_by_file_name()
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            if entry.file_name() != OsStr::new(name) {
                continue;
            }

            let data = match read_text_lossy(entry.path()) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if contains_documentclass(&data) {
                return Ok(entry.path().to_path_buf());
            }
        }
    }

    let mut best: Option<(usize, PathBuf)> = None;
    for entry in WalkDir::new(source_dir)
        .sort_by_file_name()
        .into_iter()
        .filter_map(|e| e.ok())
    {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("tex") {
            continue;
        }

        let data = match read_text_lossy(path) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if !contains_documentclass(&data) {
            continue;
        }

        let line_count = data.lines().count();
        match &best {
            None => best = Some((line_count, path.to_path_buf())),
            Some((best_lines, _)) if line_count > *best_lines => {
                best = Some((line_count, path.to_path_buf()))
            }
            _ => {}
        }
    }

    best.map(|(_, p)| p).ok_or(ArxivToPromptError::NoMainTex)
}

fn contains_documentclass(s: &str) -> bool {
    if !s.contains("\\documentclass") {
        return false;
    }

    // Avoid false positives from commented-out documentclass lines.
    let re = Regex::new(r"(?m)^\s*\\documentclass").expect("valid regex");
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
    let mut active_stack: HashSet<PathBuf> = HashSet::new();
    expand_file(source_dir, main_tex, &mut active_stack, keep_comments)
}

fn expand_file(
    source_dir: &Path,
    file_path: &Path,
    active_stack: &mut HashSet<PathBuf>,
    _keep_comments: bool,
) -> Result<String> {
    let canon = file_path
        .canonicalize()
        .unwrap_or_else(|_| file_path.to_path_buf());

    if !active_stack.insert(canon.clone()) {
        // Cycle detected.
        return Ok(String::new());
    }

    let result = (|| {
        let text = read_text_lossy(file_path)?;
        let re = Regex::new(
            r"(?x)
            \\\s*(?:input|include)
            (?:\s*\[[^\]]*\])?
            \s*\{(?P<path>[^}]+)\}
        ",
        )
        .expect("valid regex");

        let mut out = String::with_capacity(text.len());
        let mut last = 0usize;

        for cap in re.captures_iter(&text) {
            let m = cap.get(0).expect("match");
            out.push_str(&text[last..m.start()]);
            last = m.end();

            if is_command_commented_out(&text, m.start()) {
                out.push_str(m.as_str());
                continue;
            }

            let rel = cap.name("path").expect("path capture").as_str().trim();
            if let Some(include_path) = resolve_include(source_dir, rel) {
                let included =
                    expand_file(source_dir, &include_path, active_stack, _keep_comments)?;
                out.push_str(&included);
            }
            // If we cannot resolve include path, match Python parity by substituting empty text.
        }

        out.push_str(&text[last..]);
        Ok(out)
    })();

    active_stack.remove(&canon);
    result
}

fn resolve_include(source_dir: &Path, rel: &str) -> Option<PathBuf> {
    let rel = rel.trim().trim_matches('"');
    if rel.is_empty() {
        return None;
    }

    let rel_path = Path::new(rel);
    if rel_path.extension().is_none() {
        let tex_path = source_dir.join(rel_path).with_extension("tex");
        if tex_path.is_file() {
            return Some(tex_path);
        }
        let bare_path = source_dir.join(rel_path);
        if bare_path.is_file() {
            return Some(bare_path);
        }
        return None;
    }

    let candidate = source_dir.join(rel_path);
    candidate.is_file().then_some(candidate)
}

fn is_command_commented_out(text: &str, match_start: usize) -> bool {
    let line_start = text[..match_start].rfind('\n').map_or(0, |i| i + 1);
    let line_prefix = &text[line_start..match_start];
    has_unescaped_percent(line_prefix)
}

fn has_unescaped_percent(prefix: &str) -> bool {
    let bytes = prefix.as_bytes();
    for (idx, b) in bytes.iter().enumerate() {
        if *b == b'%' && !is_escaped_percent(bytes, idx) {
            return true;
        }
    }
    false
}

fn is_escaped_percent(bytes: &[u8], idx: usize) -> bool {
    let mut backslash_count = 0usize;
    let mut j = idx;
    while j > 0 && bytes[j - 1] == b'\\' {
        backslash_count += 1;
        j -= 1;
    }
    backslash_count % 2 == 1
}

/// Remove line comments (starting with `%`) while preserving escaped `\%`.
///
/// Note: this is intentionally pragmatic; LaTeX comment handling has edge cases.
pub fn strip_comments(s: &str) -> String {
    let s = remove_iffalse_blocks(s);

    let mut out: Vec<String> = Vec::new();
    for line in s.split('\n') {
        if line.trim_start().starts_with('%') {
            continue;
        }

        let bytes = line.as_bytes();
        let mut cut_at = line.len();
        for (idx, b) in bytes.iter().enumerate() {
            if *b == b'%' && !is_escaped_percent(bytes, idx) {
                cut_at = idx;
                break;
            }
        }
        out.push(line[..cut_at].trim_end().to_string());
    }

    out.join("\n")
}

/// Remove `\iffalse ... \fi` blocks (non-nested).
///
/// This matches the most common conditional-comment pattern seen in arXiv sources.
pub fn remove_iffalse_blocks(s: &str) -> String {
    let re = Regex::new(r"(?s)\\iffalse\b.*?\\fi\b").expect("valid regex");
    re.replace_all(s, "").to_string()
}

/// Remove everything from the first `\appendix` command onward.
pub fn remove_appendix_section(s: &str) -> String {
    if let Some(idx) = s.find("\\appendix") {
        return s[..idx].trim_end().to_string();
    }
    s.to_string()
}

/// Extract content inside a `\begin{abstract} ... \end{abstract}` environment.
///
/// Returns the inner content (trimmed) if found.
pub fn extract_abstract(s: &str) -> Option<String> {
    let re =
        Regex::new(r"(?s)\\begin\{abstract\}(?P<body>.*?)\\end\{abstract\}").expect("valid regex");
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
    .expect("valid regex");

    let mut seen = HashSet::<String>::new();
    let mut out = Vec::new();
    for cap in re.captures_iter(s) {
        let p = cap
            .name("path")
            .expect("path capture")
            .as_str()
            .trim()
            .to_string();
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
        assert_eq!(remove_appendix_section(s), "Intro");
    }

    #[test]
    fn abstract_extract() {
        let s = "\\begin{abstract} hello \\end{abstract}";
        assert_eq!(extract_abstract(s).expect("abstract"), "hello");
    }

    #[test]
    fn detect_main_tex_prefers_known_names_recursively() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let root = dir.path();
        let sub = root.join("paper");
        std::fs::create_dir_all(&sub).expect("create subdir");

        std::fs::write(
            root.join("manuscript.tex"),
            "\\documentclass{article}\nline\nline\nline\n",
        )
        .expect("write manuscript");
        std::fs::write(sub.join("main.tex"), "\\documentclass{article}\n").expect("write main");

        let main = detect_main_tex(root).expect("main tex");
        assert!(main.ends_with(Path::new("paper").join("main.tex")));
    }

    #[test]
    fn detect_main_tex_ignores_commented_documentclass() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let root = dir.path();

        std::fs::write(root.join("main.tex"), "% \\documentclass{article}\n")
            .expect("write commented main");
        std::fs::write(
            root.join("real.tex"),
            "\\documentclass{article}\n\\begin{document}\nHi\n\\end{document}\n",
        )
        .expect("write real");

        let main = detect_main_tex(root).expect("main tex");
        assert!(main.ends_with(Path::new("real.tex")));
    }

    #[test]
    fn flatten_inlines_input() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let root = dir.path();

        let mut main = std::fs::File::create(root.join("main.tex")).expect("create main");
        writeln!(
            main,
            "\\documentclass{{article}}\n\\begin{{document}}\n\\section{{Main}}\nHello.\n\\input{{sec1}}\n\\end{{document}}\n"
        )
        .expect("write main");

        let mut sec1 = std::fs::File::create(root.join("sec1.tex")).expect("create sec1");
        writeln!(sec1, "\\section{{Included}}\nIncluded text.\n").expect("write sec1");

        let merged = flatten_latex(root, &root.join("main.tex"), true).expect("flatten");
        assert!(merged.contains("\\section{Included}"));
        assert!(merged.contains("Included text."));
    }

    #[test]
    fn flatten_inlines_spaced_input() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let root = dir.path();

        std::fs::write(
            root.join("main.tex"),
            "\\documentclass{article}\n\\input {sec1}\n",
        )
        .expect("write main");
        std::fs::write(root.join("sec1.tex"), "Included text.\n").expect("write sec1");

        let merged = flatten_latex(root, &root.join("main.tex"), true).expect("flatten");
        assert!(merged.contains("Included text."));
        assert!(!merged.contains("\\input {sec1}"));
    }

    #[test]
    fn flatten_repeats_non_cyclic_include() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let root = dir.path();
        std::fs::write(
            root.join("main.tex"),
            "\\documentclass{article}\n\\input{sec}\n\\input{sec}\n",
        )
        .expect("write main");
        std::fs::write(root.join("sec.tex"), "Included text.\n").expect("write sec");

        let merged = flatten_latex(root, &root.join("main.tex"), true).expect("flatten");
        assert_eq!(merged.match_indices("Included text.").count(), 2);
    }

    #[test]
    fn flatten_detects_cycle_without_infinite_recursion() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let root = dir.path();
        std::fs::write(
            root.join("main.tex"),
            "\\documentclass{article}\n\\input{a}\n",
        )
        .expect("write main");
        std::fs::write(root.join("a.tex"), "A\n\\input{b}\n").expect("write a");
        std::fs::write(root.join("b.tex"), "B\n\\input{a}\n").expect("write b");

        let merged = flatten_latex(root, &root.join("main.tex"), true).expect("flatten");
        assert_eq!(merged.match_indices("\nA\n").count(), 1);
        assert_eq!(merged.match_indices("\nB\n").count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn flatten_propagates_include_read_error() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::TempDir::new().expect("temp dir");
        let root = dir.path();
        std::fs::write(
            root.join("main.tex"),
            "\\documentclass{article}\n\\input{secret}\n",
        )
        .expect("write main");
        let secret_path = root.join("secret.tex");
        std::fs::write(&secret_path, "secret\n").expect("write secret");
        std::fs::set_permissions(&secret_path, std::fs::Permissions::from_mode(0o000))
            .expect("chmod 000");

        let err = flatten_latex(root, &root.join("main.tex"), true).expect_err("must fail");

        // Restore permissions so TempDir cleanup remains reliable.
        let _ = std::fs::set_permissions(&secret_path, std::fs::Permissions::from_mode(0o644));

        assert!(matches!(err, ArxivToPromptError::Io(_)));
    }

    #[test]
    fn flatten_does_not_expand_commented_include() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let root = dir.path();
        std::fs::write(
            root.join("main.tex"),
            "\\documentclass{article}\n% \\input{hidden}\n",
        )
        .expect("write main");
        std::fs::write(root.join("hidden.tex"), "SECRET\n").expect("write hidden");

        let merged = flatten_latex(root, &root.join("main.tex"), true).expect("flatten");
        assert!(merged.contains("% \\input{hidden}"));
        assert!(!merged.contains("SECRET"));
    }

    #[test]
    fn flatten_preserves_iffalse_when_comments_kept() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let root = dir.path();
        std::fs::write(
            root.join("main.tex"),
            "\\documentclass{article}\n\\iffalse\n\\input{hidden}\n\\fi\n",
        )
        .expect("write main");
        std::fs::write(root.join("hidden.tex"), "SECRET\n").expect("write hidden");

        let merged = flatten_latex(root, &root.join("main.tex"), true).expect("flatten");
        assert!(merged.contains("\\iffalse"));
        assert!(merged.contains("\\fi"));
        assert!(merged.contains("SECRET"));
    }

    #[test]
    fn resolve_include_uses_root_tex_then_bare() {
        let dir = tempfile::TempDir::new().expect("temp dir");
        let root = dir.path();
        std::fs::write(
            root.join("main.tex"),
            "\\documentclass{article}\n\\input{foo}\n\\input{bar.bbl}\n",
        )
        .expect("write main");
        std::fs::write(root.join("foo.tex"), "FROM_TEX\n").expect("write foo.tex");
        std::fs::write(root.join("foo"), "FROM_BARE\n").expect("write foo");
        std::fs::write(root.join("bar.bbl"), "FROM_BBL\n").expect("write bar.bbl");

        let merged = flatten_latex(root, &root.join("main.tex"), true).expect("flatten");
        assert!(merged.contains("FROM_TEX"));
        assert!(!merged.contains("FROM_BARE"));
        assert!(merged.contains("FROM_BBL"));
    }
}
