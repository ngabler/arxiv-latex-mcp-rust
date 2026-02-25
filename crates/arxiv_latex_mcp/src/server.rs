use crate::{config::Config, logging::McpLogger};
use arxiv_to_prompt_rs::{process_latex_source, ProcessOptions};
use rmcp::{
    handler::server::{tool::ToolRouter, wrapper::Parameters},
    model::*,
    service::{RequestContext, RoleServer},
    tool, tool_handler, tool_router, ErrorData as McpError, ServerHandler,
};
use std::sync::Arc;

const LATEX_RENDER_INSTRUCTIONS: &str = r#"

IMPORTANT INSTRUCTIONS FOR RENDERING:
When discussing this paper, please use dollar sign notation ($...$) for inline equations and double dollar signs ($$...$$) for display equations when providing responses that include LaTeX mathematical expressions.
"#;

#[derive(Clone)]
pub struct ArxivLatexMcp {
    cfg: Arc<Config>,
    logger: McpLogger,
    tool_router: ToolRouter<Self>,
}

impl ArxivLatexMcp {
    pub fn new(cfg: Config) -> Self {
        Self {
            cfg: Arc::new(cfg),
            logger: McpLogger::default(),
            tool_router: Self::tool_router(),
        }
    }

    fn process_options(&self) -> ProcessOptions {
        ProcessOptions {
            cache_dir: self.cfg.cache_dir.clone(),
            use_cache: self.cfg.use_cache,
            max_source_bytes: self.cfg.max_source_bytes,
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
pub struct ArxivIdArgs {
    /// The arXiv ID of the paper (e.g., "2403.12345" or "hep-th/9901001").
    pub arxiv_id: String,
}

#[derive(Debug, Clone, serde::Deserialize, schemars::JsonSchema)]
pub struct SectionArgs {
    pub arxiv_id: String,
    pub section_path: String,
}

#[tool_router]
impl ArxivLatexMcp {
    #[tool(
        name = "get_paper_prompt",
        description = "Get a flattened LaTeX code of a paper from arXiv ID for precise interpretation of mathematical expressions"
    )]
    async fn get_paper_prompt(
        &self,
        params: Parameters<ArxivIdArgs>,
        req_ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let arxiv_id = params.0.arxiv_id;

        self.logger
            .log(
                &req_ctx,
                LoggingLevel::Info,
                format!("Processing arXiv paper: {arxiv_id}"),
            )
            .await;

        let mut opts = self.process_options();
        opts.abstract_only = false;

        let result = match process_latex_source(&arxiv_id, &opts).await {
            Ok(prompt) => {
                self.logger
                    .log(
                        &req_ctx,
                        LoggingLevel::Info,
                        format!("Successfully processed arXiv paper: {arxiv_id}"),
                    )
                    .await;
                format!("{prompt}{LATEX_RENDER_INSTRUCTIONS}")
            }
            Err(e) => {
                let error_msg = format!("Error processing arXiv paper {arxiv_id}: {e}");
                self.logger
                    .log(&req_ctx, LoggingLevel::Error, error_msg.clone())
                    .await;
                error_msg
            }
        };

        Ok(CallToolResult::success(vec![Content::text(result)]))
    }

    #[tool(
        name = "get_paper_abstract",
        description = "Get just the abstract of an arXiv paper (faster and cheaper than fetching the full paper)"
    )]
    async fn get_paper_abstract(
        &self,
        params: Parameters<ArxivIdArgs>,
        req_ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let arxiv_id = params.0.arxiv_id;

        self.logger
            .log(
                &req_ctx,
                LoggingLevel::Info,
                format!("Getting abstract for arXiv paper: {arxiv_id}"),
            )
            .await;

        let mut opts = self.process_options();
        opts.abstract_only = true;

        let result = match process_latex_source(&arxiv_id, &opts).await {
            Ok(abs) => {
                self.logger
                    .log(
                        &req_ctx,
                        LoggingLevel::Info,
                        format!("Successfully got abstract for: {arxiv_id}"),
                    )
                    .await;
                abs
            }
            Err(e) => {
                let error_msg = format!("Error processing arXiv paper {arxiv_id}: {e}");
                self.logger
                    .log(&req_ctx, LoggingLevel::Error, error_msg.clone())
                    .await;
                error_msg
            }
        };

        Ok(CallToolResult::success(vec![Content::text(result)]))
    }

    #[tool(
        name = "list_paper_sections",
        description = "List section headings of an arXiv paper to see its structure"
    )]
    async fn list_paper_sections(
        &self,
        params: Parameters<ArxivIdArgs>,
        req_ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let arxiv_id = params.0.arxiv_id;

        self.logger
            .log(
                &req_ctx,
                LoggingLevel::Info,
                format!("Listing sections for arXiv paper: {arxiv_id}"),
            )
            .await;

        let opts = self.process_options();

        let result = match process_latex_source(&arxiv_id, &opts).await {
            Ok(text) => {
                let sections = arxiv_to_prompt_rs::tex::sections::list_sections(&text);
                self.logger
                    .log(
                        &req_ctx,
                        LoggingLevel::Info,
                        format!("Successfully listed sections for: {arxiv_id}"),
                    )
                    .await;
                sections.join("\n")
            }
            Err(e) => {
                let error_msg = format!("Error processing arXiv paper {arxiv_id}: {e}");
                self.logger
                    .log(&req_ctx, LoggingLevel::Error, error_msg.clone())
                    .await;
                error_msg
            }
        };

        Ok(CallToolResult::success(vec![Content::text(result)]))
    }

    #[tool(
        name = "get_paper_section",
        description = "Get a specific section of an arXiv paper by section path (use list_paper_sections first to find available sections)"
    )]
    async fn get_paper_section(
        &self,
        params: Parameters<SectionArgs>,
        req_ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, McpError> {
        let arxiv_id = params.0.arxiv_id;
        let section_path = params.0.section_path;

        self.logger
            .log(
                &req_ctx,
                LoggingLevel::Info,
                format!("Getting section '{section_path}' for arXiv paper: {arxiv_id}"),
            )
            .await;

        let opts = self.process_options();

        let result = match process_latex_source(&arxiv_id, &opts).await {
            Ok(text) => {
                match arxiv_to_prompt_rs::tex::sections::extract_section(&text, &section_path) {
                    Ok(Some(sec)) => {
                        self.logger
                            .log(
                                &req_ctx,
                                LoggingLevel::Info,
                                format!("Successfully got section for: {arxiv_id}"),
                            )
                            .await;
                        format!("{sec}{LATEX_RENDER_INSTRUCTIONS}")
                    }
                    Ok(None) => {
                        self.logger
                            .log(
                                &req_ctx,
                                LoggingLevel::Info,
                                format!("Successfully got section for: {arxiv_id}"),
                            )
                            .await;
                        format!(
                            "Section '{section_path}' not found. Use list_paper_sections to see available sections."
                        )
                    }
                    Err(e) => {
                        let error_msg = format!("Error processing arXiv paper {arxiv_id}: {e}");
                        self.logger
                            .log(&req_ctx, LoggingLevel::Error, error_msg.clone())
                            .await;
                        error_msg
                    }
                }
            }
            Err(e) => {
                let error_msg = format!("Error processing arXiv paper {arxiv_id}: {e}");
                self.logger
                    .log(&req_ctx, LoggingLevel::Error, error_msg.clone())
                    .await;
                error_msg
            }
        };

        Ok(CallToolResult::success(vec![Content::text(result)]))
    }
}

#[tool_handler]
impl ServerHandler for ArxivLatexMcp {
    fn get_info(&self) -> ServerInfo {
        ServerInfo {
            protocol_version: ProtocolVersion::V_2025_06_18,
            capabilities: ServerCapabilities::builder()
                .enable_tools()
                .enable_logging()
                .build(),
            server_info: Implementation {
                name: "arxiv-latex-mcp".into(),
                title: None,
                version: env!("CARGO_PKG_VERSION").into(),
                description: None,
                icons: None,
                website_url: None,
            },
            instructions: Some(
                "MCP tools for fetching and flattening arXiv LaTeX sources (prompt, abstract, sections)."
                    .into(),
            ),
        }
    }

    fn set_level(
        &self,
        request: SetLevelRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> impl std::future::Future<Output = Result<(), McpError>> + Send + '_ {
        let logger = self.logger.clone();
        async move {
            logger.set_level(request.level);
            tracing::info!("MCP logging level set to: {:?}", request.level);
            Ok(())
        }
    }
}
