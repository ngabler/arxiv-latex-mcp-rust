use std::path::PathBuf;

/// Runtime configuration for the MCP server.
#[derive(Debug, Clone)]
pub struct Config {
    /// If set, enables a persistent on-disk cache under this directory.
    pub cache_dir: Option<PathBuf>,
    /// Whether to use the on-disk cache.
    ///
    /// Parity note: the upstream Python `arxiv-to-prompt` default is `use_cache = false`.
    /// We keep this default unless explicitly enabled.
    pub use_cache: bool,
    /// Maximum total extracted size (bytes) to guard against zip-bombs.
    pub max_source_bytes: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            cache_dir: None,
            use_cache: false,
            max_source_bytes: 256 * 1024 * 1024, // 256MB
        }
    }
}

impl Config {
    /// Read configuration from environment variables.
    ///
    /// - `ARXIV_LATEX_MCP_CACHE_DIR`: if set, a directory for cached sources.
    /// - `ARXIV_LATEX_MCP_USE_CACHE`: if set to "1"/"true", enables cache reuse.
    /// - `ARXIV_LATEX_MCP_MAX_SOURCE_BYTES`: extracted size limit (bytes).
    pub fn from_env() -> Self {
        let mut cfg = Self::default();

        if let Ok(v) = std::env::var("ARXIV_LATEX_MCP_CACHE_DIR") {
            let v = v.trim();
            if !v.is_empty() {
                cfg.cache_dir = Some(PathBuf::from(v));
            }
        }

        if let Ok(v) = std::env::var("ARXIV_LATEX_MCP_USE_CACHE") {
            let v = v.trim().to_ascii_lowercase();
            if v == "1" || v == "true" || v == "yes" {
                cfg.use_cache = true;
            }
        }

        if let Ok(v) = std::env::var("ARXIV_LATEX_MCP_MAX_SOURCE_BYTES") {
            if let Ok(n) = v.trim().parse::<u64>() {
                cfg.max_source_bytes = n;
            }
        }

        // Convenience: if a cache dir is provided, enable cache unless explicitly disabled.
        if cfg.cache_dir.is_some() {
            // If user explicitly wants no cache, they can set USE_CACHE=0.
            if let Ok(v) = std::env::var("ARXIV_LATEX_MCP_USE_CACHE") {
                let v = v.trim().to_ascii_lowercase();
                if v == "0" || v == "false" || v == "no" {
                    cfg.use_cache = false;
                }
            } else {
                cfg.use_cache = true;
            }
        }

        cfg
    }
}
