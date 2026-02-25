use bytes::Bytes;
use std::time::Duration;
use tokio::time::sleep;

use crate::{ArxivToPromptError, Result};

const USER_AGENT: &str = "arxiv-latex-mcp-rs";
const MAX_ATTEMPTS: usize = 3;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const RETRY_DELAY: Duration = Duration::from_millis(200);

fn make_client() -> Result<reqwest::Client> {
    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(CONNECT_TIMEOUT)
        .build()?;
    Ok(client)
}

async fn check_source_available(client: &reqwest::Client, arxiv_id: &str) -> Result<bool> {
    let url = format!("https://arxiv.org/format/{arxiv_id}");
    let mut last_err: Option<reqwest::Error> = None;

    for attempt in 1..=MAX_ATTEMPTS {
        match client.get(&url).send().await {
            Ok(resp) => match resp.error_for_status() {
                Ok(ok_resp) => {
                    let body = ok_resp.text().await?;
                    return Ok(body.contains("Download source"));
                }
                Err(e) => {
                    last_err = Some(e);
                }
            },
            Err(e) => {
                last_err = Some(e);
            }
        }

        if attempt < MAX_ATTEMPTS {
            sleep(RETRY_DELAY).await;
        }
    }

    match last_err {
        Some(e) => Err(ArxivToPromptError::Http(e)),
        None => Err(ArxivToPromptError::SourceUnavailable(arxiv_id.to_string())),
    }
}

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
    let client = make_client()?;

    if !check_source_available(&client, arxiv_id).await? {
        return Err(ArxivToPromptError::SourceUnavailable(arxiv_id.to_string()));
    }

    let mut last_err: Option<reqwest::Error> = None;
    for attempt in 1..=MAX_ATTEMPTS {
        match client.get(&url).send().await {
            Ok(resp) => match resp.error_for_status() {
                Ok(ok_resp) => {
                    let bytes = ok_resp.bytes().await?;
                    return Ok(bytes);
                }
                Err(e) => {
                    last_err = Some(e);
                }
            },
            Err(e) => {
                last_err = Some(e);
            }
        }

        if attempt < MAX_ATTEMPTS {
            sleep(RETRY_DELAY).await;
        }
    }

    match last_err {
        Some(e) => Err(ArxivToPromptError::Http(e)),
        None => Err(ArxivToPromptError::SourceUnavailable(arxiv_id.to_string())),
    }
}
