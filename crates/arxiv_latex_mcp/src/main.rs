mod config;
mod logging;
mod server;

use crate::{config::Config, logging::init_tracing, server::ArxivLatexMcp};
use rmcp::{transport::io::stdio, ServiceExt};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    init_tracing();

    let cfg = Config::from_env();

    let service = ArxivLatexMcp::new(cfg)
        .serve(stdio())
        .await
        .inspect_err(|e| {
            // stderr only
            eprintln!("Error starting MCP server: {e}");
        })?;

    service.waiting().await?;
    Ok(())
}
