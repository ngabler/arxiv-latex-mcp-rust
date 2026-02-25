# arxiv-latex-mcp

Rust-native MCP server for fetching and flattening arXiv LaTeX sources.

## Features

- MCP server over stdio using the Rust MCP SDK (`rmcp`)
- Tools:
  - `get_paper_prompt`
  - `get_paper_abstract`
  - `list_paper_sections`
  - `get_paper_section`
- Core arXiv pipeline in `crates/arxiv_to_prompt_rs`:
  - download `https://arxiv.org/e-print/{id}`
  - safe tar extraction (rejects absolute paths, `..`, and symlink/hardlink entries)
  - main TeX detection via `\\documentclass`
  - recursive flattening of `\\input{}` / `\\include{}`
  - abstract extraction and section parsing helpers

## Workspace layout

- `crates/arxiv_latex_mcp` - MCP server binary (`arxiv-latex-mcp`)
- `crates/arxiv_to_prompt_rs` - Rust arXiv/LaTeX processing library
- `packaging/mcpb/manifest.json` - MCP bundle manifest

## Build

```bash
cargo build --release
```

Binary path:

```bash
./target/release/arxiv-latex-mcp
```

## Run tests

```bash
cargo test --workspace
```

## Create MCP bundle (.mcpb)

```bash
./scripts/package_mcpb.sh
```

Bundle output:

```bash
dist/arxiv-latex-mcp.mcpb
```

## Environment variables

- `ARXIV_LATEX_MCP_CACHE_DIR`: persistent cache directory
- `ARXIV_LATEX_MCP_USE_CACHE`: `1|true` to reuse cache, `0|false` to force fresh download
- `ARXIV_LATEX_MCP_MAX_SOURCE_BYTES`: extracted source size limit in bytes
