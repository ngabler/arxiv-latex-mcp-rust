//! Rust port of the core logic behind `arxiv-to-prompt`.
//!
//! This crate intentionally focuses on the subset used by the Python MCP server:
//!   - download arXiv source tarball
//!   - extract source safely
//!   - detect main `.tex`
//!   - flatten `\\input` / `\\include`
//!   - extract abstract and sections

mod arxiv;
mod cache;
mod error;
mod latex;

pub mod tex;

pub use error::{ArxivToPromptError, Result};

/// Options that control how LaTeX is processed.
///
/// Modeled after the Python `process_latex_source(...)` signature.
#[derive(Debug, Clone)]
pub struct ProcessOptions {
    /// If true, keep `% ...` comments; otherwise strip them.
    pub keep_comments: bool,
    /// If true, remove everything after `\\appendix`.
    pub remove_appendix_section: bool,
    /// If true, return only figure paths (`\\includegraphics{...}`) instead of full LaTeX.
    pub figure_paths_only: bool,
    /// If true, return only the abstract.
    pub abstract_only: bool,
    /// Optional cache directory for downloaded/extracted sources.
    pub cache_dir: Option<std::path::PathBuf>,
    /// Whether to reuse cached sources.
    pub use_cache: bool,
    /// Safety limit for total extracted bytes.
    pub max_source_bytes: u64,
}

impl Default for ProcessOptions {
    fn default() -> Self {
        Self {
            // Match `arxiv-to-prompt` defaults.
            keep_comments: false,
            remove_appendix_section: false,
            figure_paths_only: false,
            abstract_only: false,
            cache_dir: None,
            use_cache: false,
            // 256MB guardrail; configurable by callers.
            max_source_bytes: 256 * 1024 * 1024,
        }
    }
}

/// Process LaTeX source from arXiv and return a flattened LaTeX string (or abstract / figures).
///
/// High-level flow:
///  1) Materialize arXiv source dir (temp or disk cache)
///  2) Detect main `.tex`
///  3) Flatten `\\input`/`\\include`
///  4) Transform according to options
pub async fn process_latex_source(arxiv_id: &str, opts: &ProcessOptions) -> Result<String> {
    let arxiv_id = arxiv_id.trim();
    if arxiv_id.is_empty() {
        return Err(ArxivToPromptError::InvalidInput(
            "arxiv_id cannot be empty".into(),
        ));
    }

    let source_dir = cache::materialize_source_dir(
        arxiv_id,
        opts.cache_dir.as_ref(),
        opts.use_cache,
        opts.max_source_bytes,
    )
    .await?;

    let source_path = source_dir.path();

    let main_tex = latex::detect_main_tex(source_path)?;
    let mut merged = latex::flatten_latex(source_path, &main_tex, opts.keep_comments)?;

    if !opts.keep_comments {
        // `flatten_latex` already strips comments per-file, but run a final pass for safety.
        merged = latex::strip_comments(&merged);
    }

    if opts.remove_appendix_section {
        merged = latex::remove_appendix_section(&merged);
    }

    if opts.abstract_only {
        return latex::extract_abstract(&merged)
            .ok_or_else(|| ArxivToPromptError::Parse("abstract not found".into()));
    }

    if opts.figure_paths_only {
        let figs = latex::extract_figure_paths(&merged);
        return Ok(figs.join("\n"));
    }

    Ok(merged)
}
