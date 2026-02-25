use rmcp::{
    model::{LoggingLevel, LoggingMessageNotificationParam},
    service::{RequestContext, RoleServer},
};
use serde_json::json;
use std::sync::{
    atomic::{AtomicU8, Ordering},
    Arc,
};

/// Initialize stderr logging.
///
/// IMPORTANT: stdout is reserved for MCP JSON-RPC traffic (stdio transport).
pub fn init_tracing() {
    let filter = std::env::var("RUST_LOG").unwrap_or_else(|_| "info".to_string());
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
}

#[derive(Clone, Debug)]
pub struct McpLogger {
    level_rank: Arc<AtomicU8>,
    logger_name: Option<String>,
}

impl Default for McpLogger {
    fn default() -> Self {
        Self {
            level_rank: Arc::new(AtomicU8::new(rank(LoggingLevel::Info))),
            logger_name: Some("arxiv-latex-mcp".to_string()),
        }
    }
}

impl McpLogger {
    pub fn set_level(&self, level: LoggingLevel) {
        self.level_rank.store(rank(level), Ordering::Relaxed);
    }

    pub fn enabled(&self, level: LoggingLevel) -> bool {
        rank(level) >= self.level_rank.load(Ordering::Relaxed)
    }

    pub async fn log<S: AsRef<str>>(
        &self,
        req_ctx: &RequestContext<RoleServer>,
        level: LoggingLevel,
        msg: S,
    ) {
        if !self.enabled(level) {
            return;
        }

        let _ = req_ctx
            .peer
            .notify_logging_message(LoggingMessageNotificationParam {
                level,
                logger: self.logger_name.clone(),
                data: json!(msg.as_ref()),
            })
            .await;
    }
}

fn rank(level: LoggingLevel) -> u8 {
    match level {
        LoggingLevel::Debug => 10,
        LoggingLevel::Info => 20,
        LoggingLevel::Notice => 25,
        LoggingLevel::Warning => 30,
        LoggingLevel::Error => 40,
        LoggingLevel::Critical => 50,
        LoggingLevel::Alert => 60,
        LoggingLevel::Emergency => 70,
    }
}
