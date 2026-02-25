use bytes::Bytes;

use crate::{ArxivToPromptError, Result};

/// Download the arXiv source tarball for an id.
///
/// arXiv serves source at `https://arxiv.org/e-print/{id}`.
pub async fn download_source_tarball(arxiv_id: &str) -> Result<Bytes> {
    let arxiv_id = arxiv_id.trim();
    if arxiv_id.is_empty() {
        return Err(ArxivToPromptError::InvalidInput(
            "arxiv_id cannot be empty".into(),
        ));
    }

    let url = format!("https://arxiv.org/e-print/{arxiv_id}");

    // NOTE: reqwest's default redirect policy is usually sufficient.
    let client = reqwest::Client::builder()
        .user_agent("arxiv-latex-mcp-rs")
        .build()?;

    let resp = client.get(url).send().await?.error_for_status()?;
    let bytes = resp.bytes().await?;
    Ok(bytes)
}
