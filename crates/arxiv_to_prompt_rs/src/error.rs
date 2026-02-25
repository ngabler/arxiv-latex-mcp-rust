use thiserror::Error;

pub type Result<T> = std::result::Result<T, ArxivToPromptError>;

#[derive(Debug, Error)]
pub enum ArxivToPromptError {
    #[error("invalid input: {0}")]
    InvalidInput(String),

    #[error("network error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("source not available for arXiv paper: {0}")]
    SourceUnavailable(String),

    #[error("archive error: {0}")]
    Archive(String),

    #[error("cache error: {0}")]
    Cache(String),

    #[error("could not determine main .tex file")]
    NoMainTex,

    #[error("parse error: {0}")]
    Parse(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}
