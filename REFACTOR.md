Below is a refactor/port plan that assumes you want a **Rust-native, self-contained MCP server binary** that preserves the **exact external MCP interface** (tool names + inputs + outputs) of the current Python server, while also fixing a few obvious implementation issues (blocking calls, cache behavior, unsafe path handling) in a controlled, versioned way.

---

## What the current Python repository actually does (behavioral contract)

### 1) MCP server surface

The repo is essentially a thin MCP wrapper around `arxiv-to-prompt`:

* Transport: **stdio** (Claude Desktop / Cursor style local server)
* MCP capabilities:

  * Tools: 4 tools
  * Logging: supports `logging/setLevel` and emits `notifications/message` logs
  * No prompts/resources/completions

### 2) Tools (names + parameters + outputs)

All tools take `arxiv_id: string`, plus `get_paper_section` takes `section_path: string`.

Tool behavior:

* `get_paper_prompt`

  * Calls `process_latex_source(arxiv_id)`
  * Returns the flattened LaTeX plus a hardcoded “rendering instructions” suffix (dollar-sign guidance).

* `get_paper_abstract`

  * Calls `process_latex_source(arxiv_id, abstract_only=True)`
  * Returns abstract text only (no rendering suffix).

* `list_paper_sections`

  * Calls `process_latex_source(arxiv_id)` then `list_sections(text)`
  * Returns newline-joined list of section names.

* `get_paper_section`

  * Calls `process_latex_source(arxiv_id)` then `extract_section(text, section_path)`
  * If found, appends the rendering suffix; otherwise returns a “not found” message.

### 3) The real “engine”: arxiv-to-prompt (v0.10.0 in your lockfile)

Your server’s semantics are dominated by `arxiv-to-prompt` v0.10.0:

* Downloads arXiv source from `https://arxiv.org/e-print/{arxiv_id}` and checks availability via `https://arxiv.org/format/{arxiv_id}`. ([GitHub][1])
* Uses a cache dir (OS dependent) and a per-paper file lock; extracts a tar safely (rejects `..`, absolute paths, and link entries). ([GitHub][1])
* Finds the “main” `.tex` by:

  * checking common names first, then
  * choosing the longest `.tex` containing `\documentclass`. ([GitHub][1])
* Flattens `\input{}` and `\include{}` recursively.
* `list_sections()` in v0.10.0 matches only `\section{...}` (not subsections), while `extract_section()` uses a section/subsection/subsubsection tree and supports path notation like `"Methods > Background"`. ([GitHub][1])

This means: **“porting your repo” is mostly porting the subset of arxiv-to-prompt used here**.

---

## Rust target state (recommended): stable parity first, then improvements behind flags

You’ll get the best outcome if you explicitly separate:

1. **Parity milestone** (same external behavior as today, warts included)
2. **Hardening milestone** (fix caching default, path sanitization, better section listing, better include resolution) as opt-in, then default in a major version bump.

That avoids breaking existing users/clients unexpectedly.

---

## Rust implementation architecture

### A) Crate/workspace layout

Use a Rust workspace with two crates:

1. `arxiv_latex_mcp` (binary)

   * MCP server wiring (stdio, tool routing, logging/setLevel)
   * No LaTeX logic beyond calling the library

2. `arxiv_to_prompt_rs` (library)

   * A Rust port of the required arxiv-to-prompt v0.10.0 behaviors:

     * download/cache/extract
     * main-tex detection
     * flattening includes
     * abstract extraction
     * section listing + section extraction

This makes testing and future reuse much easier.

### B) MCP server framework choice

Use the **official Rust MCP SDK** `rmcp` for MCP correctness and minimal protocol boilerplate. ([Docs.rs][2])
Optionally use `rmcp_server_builder` if you want composable capability providers, but for 4 tools it’s not strictly necessary. ([Docs.rs][3])

Key points:

* `rmcp` provides tool routing macros (`#[tool]`, `#[tool_router]`) and stdio transport. ([Docs.rs][2])
* You must ensure **no stdout logging** (stdio transport requires stdout to remain protocol-clean); log to stderr via `tracing` or `eprintln!`.

### C) Logging capability parity

Your Python server implements MCP logging with:

* `logging/setLevel` handler
* Filtering outgoing logs by the configured minimum level
* Emitting `notifications/message` events with `{ level, logger, data }`

Implement that per the MCP logging spec (capability declaration + syslog-style levels). ([Model Context Protocol][4])

In Rust:

* Store current MCP log level in an `Arc<AtomicU8>` or `Arc<RwLock<Level>>`.
* Provide a small helper `mcp_log(ctx, level, msg)` that checks threshold then emits notification through the rmcp context/session.

---

## Porting the arxiv-to-prompt subset (what you actually need)

### 1) Download + cache + locking (core correctness + safety)

Recreate these behaviors (v0.10.0):

* Default cache directory:

  * Prefer OS cache dir, fallback to `~/.cache/arxiv-to-prompt` style
* Cache structure:

  * `base_dir/{arxiv_id}/...`
  * marker file `.arxiv_cache_complete`
  * lock file path derived from sha256(arxiv_id) under `base_dir/.locks/`
  * staging dir `base_dir/.staging/` for atomic publish swaps ([GitHub][1])

Rust components:

* HTTP: `reqwest` (async, rustls)
* Tar: `tar` + `flate2` (handle gzipped tar; arXiv can return compressed archives)
* Locking: `fs2` (cross-platform file locks) + a timeout loop
* Hashing: `sha2`
* Paths: rigorous sanitization (see below)

**Security hardening (recommended even for parity):**
The Python version uses `base_dir / arxiv_id` directly; that’s risky if `arxiv_id` contains path separators or traversal sequences. In Rust, do one of:

* **Safe mapping**: directory name = `sha256(arxiv_id)` and store a small metadata file with the original id
* Or **sanitize**: replace `/` with `_`, reject `..`, reject path separators, etc.

I recommend the hash-directory approach because it cleanly supports old-style arXiv IDs that include `/` while eliminating traversal risk.

### 2) Main TeX discovery

Port the two-pass algorithm:

* pass 1: look for `main.tex`, `paper.tex`, `index.tex` containing `\documentclass`
* pass 2: find the longest `.tex` containing `\documentclass` ([GitHub][1])

Implementation detail:

* Read files as bytes and decode as UTF-8 lossy; arXiv sources can have imperfect encodings.
* Track relative paths.

### 3) Flattening `\input` and `\include`

Port the recursive expansion with a processed-set to avoid cycles. ([GitHub][1])

Important decision: **path resolution semantics**

* v0.10.0 resolves inputs relative to the *paper root directory*, not relative to the including file’s directory. ([GitHub][1])
* That is not LaTeX-correct in some layouts, but changing it can change output.

Recommendation:

* **Parity mode**: replicate current behavior.
* **Improved mode** (feature flag): resolve relative to the including file’s directory first, then fall back to root.

### 4) Comments + appendix + abstract extraction

Port:

* comment stripping including `\iffalse ... \fi` blocks
* appendix removal at `\appendix`
* abstract regex extraction from `\begin{abstract}...\end{abstract}` ([GitHub][1])

### 5) Section listing + section extraction

Port exactly what the server uses:

* `list_sections(text)` returns list of `\section{...}` names only in v0.10.0. ([GitHub][1])
* `extract_section(text, section_path)`:

  * builds a tree of section/subsection/subsubsection
  * supports `"A > B > C"` path notation
  * returns the slice from the matched heading start to the next same-or-higher level heading. ([GitHub][1])

**Recommended enhancement (post-parity):**
Change `list_paper_sections` to output an indented tree (matching the upstream tool’s CLI examples) and allow ambiguity detection. Your current Python server doesn’t do this, but the underlying arxiv-to-prompt already has tree formatting helpers (just not used by `list_sections` in v0.10.0). ([GitHub][1])

---

## MCP tool layer in Rust (mapping 1:1)

Define request structs (derive `Deserialize` + JSON schema) and implement these tools with `rmcp` macros. `rmcp` supports schema generation and tool routing. ([Docs.rs][2])

### Output contract details to preserve

* Always return a **single** text content item (same as Python).
* Preserve the exact “rendering instructions” suffix content and whitespace.
* On errors, do what the Python server does:

  * Log an MCP error message (level = error)
  * Return a text response containing `"Error processing arXiv paper {arxiv_id}: ..."`

Even though MCP supports JSON-RPC errors, parity says: return text errors.

---

## Refactor plan (staged, with concrete deliverables)

### Phase 0 — Baseline characterization (must-do before coding)

Deliverables:

* A small “oracle harness” that runs the Python server logic locally (or calls `arxiv-to-prompt` directly) and stores outputs for a fixed set of fixtures.
* Decide fixture strategy:

  * **Preferred**: store a few small arXiv source tarballs in `testdata/` to make tests deterministic.
  * Optional: add one “live network” integration test gated behind an env var.

This phase prevents “quiet drift” in LaTeX flattening behavior.

### Phase 1 — Rust MCP skeleton (no arXiv yet)

Deliverables:

* `arxiv_latex_mcp` binary that:

  * starts with stdio transport
  * lists the 4 tools with correct schemas
  * implements `logging/setLevel` and can emit one test log
* Tool handlers return stub text like “not implemented yet”

Acceptance:

* Claude Desktop / Inspector can connect, list tools, and call them without protocol errors.

### Phase 2 — Port arxiv-to-prompt subset into `arxiv_to_prompt_rs` (offline tests)

Deliverables:

* Library modules:

  * `cache/` (cache dir selection, lock, staging publish)
  * `download/` (HTTP fetch, source availability check)
  * `extract/` (tar safety checks + extraction)
  * `tex/` (main detection, flattening, comment stripping, appendix removal)
  * `sections/` (section parsing + extraction)
* Unit tests using local fixture folders and tarballs:

  * tar traversal rejection
  * `\input` recursion correctness + cycle prevention
  * comment stripping edge cases (`\%`, escaped percent, full-line comments)
  * section slicing correctness on nested sections

### Phase 3 — Wire tools to the library (parity behavior)

Deliverables:

* `get_paper_prompt` calls `process_latex_source(arxiv_id)` and appends suffix
* `get_paper_abstract` calls `process_latex_source(..., abstract_only=true)`
* `list_paper_sections` calls `process_latex_source` then `list_sections`
* `get_paper_section` calls `process_latex_source` then `extract_section`

Acceptance:

* Snapshot comparisons match Python outputs for your chosen fixtures (within defined tolerances, e.g., line endings).

### Phase 4 — Hardening upgrades (feature-flagged first)

Deliverables (recommended):

1. **Cache semantics fix**

   * Today, v0.10.0 defaults `use_cache=False`, which forces re-download in your server’s current usage. ([GitHub][1])
   * Add configuration:

     * default `use_cache=true` in Rust
     * allow opt-out via env var or CLI flag

2. **Safe arXiv ID → cache directory mapping**

   * Hash-based cache subdir naming or strict sanitization.
   * Maintain a mapping file to preserve debuggability.

3. **Include resolution improvement**

   * Optional “relative-to-including-file” resolution mode.

4. **Section listing improvement**

   * Option to return an indented section tree and/or include subsections.

All of these should ship behind flags first, then become defaults after you cut a major version if you care about strict backward compatibility.

### Phase 5 — Packaging: DXT binary extension + CI

Deliverables:

* Update `manifest.json` to a modern manifest schema and set:

  * `server.type = "binary"`
  * `server.entry_point = "server/arxiv-latex-mcp"` (or platform-specific overrides)
  * remove Python runtime requirements ([GitHub][5])
* GitHub Actions:

  * build release binaries for `darwin` + `win32` (and optionally `linux`)
  * package `.dxt` as zip with manifest + binaries
* README update:

  * no `uv`/python instructions; instead point to `.dxt` install and/or direct binary config

---

## Dependency and implementation choices (recommended defaults)

### Rust crates (suggested)

* MCP: `rmcp` ([Docs.rs][2])
* Async runtime: `tokio`
* HTTP: `reqwest` (rustls)
* Tar: `tar`, `flate2`
* Regex: `regex`
* Locking: `fs2`
* Hashing: `sha2`
* Errors: `thiserror` (+ `anyhow` for top-level context)
* Logging to stderr: `tracing`, `tracing-subscriber`

### Error handling policy

* Internal functions return `Result<T, ArxivPromptError>`
* Tool layer converts errors into:

  * MCP log message at `error` level (per current server pattern)
  * Text response: `Error processing arXiv paper ...`

### Performance

* Make downloads async and stream to disk (don’t buffer full tar in memory).
* Avoid quadratic string concatenation in flattening:

  * use `String` with `push_str` and reserve heuristics.

---

## Risk register (what usually goes wrong in this port)

1. **Encoding variability in arXiv sources**

   * Use lossy UTF-8 decoding for robustness (matches Python “best effort” pattern).

2. **Tarball oddities**

   * Must handle gzip/bzip2 variations; sniff headers and fall back gracefully.

3. **LaTeX include edge cases**

   * Real-world sources do weird things (conditional inputs, custom macros, generated `.tex`).
   * Keep behavior parity first; improve with flags.

4. **Protocol correctness**

   * stdio servers must never write to stdout outside MCP frames.
   * Ensure all logs go to stderr or MCP notifications.

---

## Summary: the “optimal” end state

* A **single Rust binary** MCP server built on the **official rmcp SDK** ([Docs.rs][2])
* A small internal Rust library that ports the `arxiv-to-prompt` subset your server uses (download/cache/flatten/sections/abstract) ([GitHub][1])
* Updated DXT packaging as a **binary extension** so users don’t need Python/uv at all ([GitHub][5])
* A parity-first migration path with fixture-based tests to prevent regressions

[1]: https://raw.githubusercontent.com/takashiishida/arxiv-to-prompt/v0.10.0/src/arxiv_to_prompt/core.py "raw.githubusercontent.com"
[2]: https://docs.rs/rmcp "rmcp - Rust"
[3]: https://docs.rs/rmcp-server-builder/latest/rmcp_server_builder/ "rmcp_server_builder - Rust"
[4]: https://modelcontextprotocol.io/specification/2025-06-18/server/utilities/logging "Logging - Model Context Protocol"
[5]: https://raw.githubusercontent.com/anthropics/dxt/refs/heads/main/MANIFEST.md "raw.githubusercontent.com"

---

## Rust workspace file tree

```text
rust/
  Cargo.toml
  README.md
  crates/
    arxiv_latex_mcp/
      Cargo.toml
      src/
        main.rs
        config.rs
        logging.rs
        server.rs
    arxiv_to_prompt_rs/
      Cargo.toml
      src/
        lib.rs
        error.rs
        tex/
          mod.rs
          sections.rs
      tests/
        fixtures/
          minimal_paper/
            main.tex
        sections_fixture.rs
```

This is structured so:

* `arxiv_latex_mcp` stays thin: MCP plumbing + tool definitions.
* `arxiv_to_prompt_rs` becomes the Rust port of `arxiv-to-prompt` (download, untar, main-tex detection, flattening, comment stripping, appendix removal, abstract extraction, etc.).

---

## Key type signatures (the spine of the port)

### Library crate (`arxiv_to_prompt_rs`)

```rust
#[derive(Debug, Clone, Default)]
pub struct ProcessOptions {
    pub keep_comments: bool,
    pub remove_appendix_section: bool,
    pub figure_paths_only: bool,
    pub abstract_only: bool,
    pub cache_dir: Option<PathBuf>,
    pub use_cache: bool,
}

pub async fn process_latex_source(arxiv_id: &str, opts: &ProcessOptions)
  -> Result<String, ArxivToPromptError>;
```

In the skeleton, `process_latex_source(...)` returns a **NotImplemented** error on purpose.

### Server crate (`arxiv_latex_mcp`)

Tool parameter types mirror your Python input schemas:

```rust
#[derive(Deserialize, JsonSchema)]
pub struct ArxivIdParams { pub arxiv_id: String }

#[derive(Deserialize, JsonSchema)]
pub struct PaperSectionParams {
  pub arxiv_id: String,
  pub section_path: String,
}
```

The MCP server implements:

* tool routing via `#[tool_router]`
* MCP handler via `#[tool_handler] impl ServerHandler ...`
* dynamic log-level changes via `ServerHandler::set_level` (the MCP logging/setLevel request) ([Docs.rs][1])

This matches the `rmcp` pattern shown in the official docs.rs examples. ([Docs.rs][2])

---

## Minimal MCP server skeleton (rmcp + stdio) wired to stub library calls

The skeleton server uses:

* `serve_server(..., transport::stdio())` for stdio transport ([Docs.rs][2])
* `ServerCapabilities::builder().enable_tools().enable_logging()` to advertise tools + logging ([Docs.rs][3])

### `crates/arxiv_latex_mcp/src/main.rs` (stdio entrypoint)

```rust
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let log_reload = init_tracing(LoggingLevel::Info);

    let cfg = Arc::new(Config::default());
    let server = ArxivLatexServer::new(cfg, log_reload);

    let transport = stdio();
    let running = serve_server(server, transport).await?;
    running.waiting().await?;
    Ok(())
}
```

### `crates/arxiv_latex_mcp/src/server.rs` (tools + handler)

* Implements the same four tool names you have in Python.
* Returns `CallToolResult::success(...)` on success.
* Returns `CallToolResult::error(...)` (sets `is_error`) with the same error text style as your Python code (e.g., `"Error processing LaTeX source: ..."`). ([Docs.rs][4])

Also includes the same `LATEX_RENDER_INSTRUCTIONS` constant content you ship today.

---

## Implemented now: section listing + section extraction (parity behavior)

In `crates/arxiv_to_prompt_rs/src/tex/sections.rs` the skeleton already ports the behavior of `arxiv-to-prompt`’s `list_sections` and `extract_section`:

* `list_sections(latex)` returns **top-level** `\section{...}` / `\section*{...}` titles.
* `extract_section(latex, section_path)` supports:

  * **simple name lookup**: `"Background"` (first match in DFS)
  * **disambiguation path**: `"Methods > Background"` (hierarchical selection)

That path format matches the upstream `extract_section` logic (and is more precise than the current Python tool description that suggests numeric paths).

---

## Logging/setLevel support

Your Python server handles a string level. In `rmcp`, the protocol request is `SetLevelRequestParams { level: LoggingLevel }`. ([Docs.rs][5])

The skeleton implements `ServerHandler::set_level(...)` and wires it to a `tracing_subscriber::reload` handle so log filtering can change at runtime when clients call `logging/setLevel`. The server advertises logging capability via `enable_logging()`. ([Docs.rs][3])

---

## Test strategy scaffold included

You get both:

* **unit tests** inside `sections.rs` (fast, no I/O)
* a small **fixture-based integration test** `tests/sections_fixture.rs` using `tests/fixtures/minimal_paper/main.tex`

This is the exact pattern you’ll expand as you port:

* comment stripping tests
* LaTeX flattening tests (`\input`, `\include`, cyclic includes, missing files)
* appendix removal tests
* abstract-only tests
* regression fixtures from real arXiv sources (kept small, or mocked)

---

## What you should do next with this skeleton

1. **Drop `rust/` into your repo** (or create a branch) and keep the Python server as reference.
2. Implement `process_latex_source()` in `arxiv_to_prompt_rs` in layers:

   * source fetch (arXiv e-print tarball)
   * tar extraction
   * main `.tex` selection heuristics
   * flatten includes
   * strip comments (optional)
   * remove appendix (optional)
   * abstract-only extraction
3. When functional parity is reached, update packaging (e.g., your `manifest.json` / DXT flow) to point to the Rust binary instead of `server/main.py`.

[1]: https://docs.rs/rmcp/latest/rmcp/handler/server/trait.ServerHandler.html "https://docs.rs/rmcp/latest/rmcp/handler/server/trait.ServerHandler.html"
[2]: https://docs.rs/crate/rmcp/latest "rmcp 0.16.0 - Docs.rs"
[3]: https://docs.rs/rmcp/latest/rmcp/model/struct.ServerCapabilities.html "https://docs.rs/rmcp/latest/rmcp/model/struct.ServerCapabilities.html"
[4]: https://docs.rs/rmcp/latest/rmcp/model/struct.CallToolResult.html "https://docs.rs/rmcp/latest/rmcp/model/struct.CallToolResult.html"
[5]: https://docs.rs/rmcp/latest/rmcp/model/struct.SetLevelRequestParams.html "https://docs.rs/rmcp/latest/rmcp/model/struct.SetLevelRequestParams.html"

## Rust workspace file tree

```text
arxiv-latex-mcp-rust-complete/
  Cargo.toml
  README.md
  .github/
    workflows/
      ci.yml

  crates/
    arxiv_latex_mcp/
      Cargo.toml
      src/
        main.rs
        config.rs
        logging.rs
        server.rs

    arxiv_to_prompt_rs/
      Cargo.toml
      src/
        lib.rs
        error.rs
        arxiv.rs
        cache.rs
        latex/
          mod.rs
        tex/
          mod.rs
          sections.rs
      tests/
        latex_fixture.rs
        sections_fixture.rs
        fixtures/
          minimal_paper/
            main.tex
          include_paper/
            main.tex
            sec1.tex

  packaging/
    mcpb/
      manifest.json

  scripts/
    package_mcpb.sh
```

What lives where:

* `crates/arxiv_latex_mcp`: the **MCP stdio server** binary (`arxiv-latex-mcp`) + tool wiring + MCP logging.
* `crates/arxiv_to_prompt_rs`: the Rust port of the **arXiv → flattened LaTeX** pipeline + section parsing helpers.
* `packaging/mcpb/*` + `scripts/package_mcpb.sh`: a **binary bundle** packaging path (zip bundle with manifest + server binary).
* `.github/workflows/ci.yml`: build + test in CI.

---

## Key type signatures

### Core library API (`crates/arxiv_to_prompt_rs`)

```rust
#[derive(Debug, Clone)]
pub struct ProcessOptions {
    pub keep_comments: bool,
    pub remove_appendix_section: bool,
    pub figure_paths_only: bool,
    pub abstract_only: bool,

    pub cache_dir: Option<PathBuf>,
    pub use_cache: bool,
    pub max_source_bytes: u64,
}

pub async fn process_latex_source(arxiv_id: &str, opts: &ProcessOptions)
  -> Result<String, ArxivToPromptError>;
```

Behavior of `process_latex_source()`:

* Default: returns flattened LaTeX for the detected main `.tex`.
* `abstract_only=true`: returns the abstract extracted from `\begin{abstract}...\end{abstract}`.
* `figure_paths_only=true`: returns `\includegraphics{...}` paths joined by newlines.
* `use_cache=false`: downloads + extracts into a temp directory per call.
* `use_cache=true`: uses a stable on-disk cache keyed by SHA-256 hash of `arxiv_id`.

### Source materialization (`cache.rs`)

```rust
pub async fn materialize_source_dir(
  arxiv_id: &str,
  cache_dir: Option<&PathBuf>,
  use_cache: bool,
  max_source_bytes: u64
) -> Result<SourceDir>;
```

`SourceDir` is:

```rust
pub enum SourceDir {
    Temp(tempfile::TempDir),
    Cached(PathBuf),
}
```

---

## MCP server surface (tools + argument schemas)

### Tool argument types (`crates/arxiv_latex_mcp/src/server.rs`)

```rust
#[derive(Deserialize, JsonSchema)]
pub struct ArxivIdArgs {
  pub arxiv_id: String,
}

#[derive(Deserialize, JsonSchema)]
pub struct SectionArgs {
  pub arxiv_id: String,
  pub section_path: String,
}
```

### Tools (parity with the Python server)

* `get_paper_prompt(arxiv_id)`

  * Calls `process_latex_source(arxiv_id, abstract_only=false)`
  * Appends `LATEX_RENDER_INSTRUCTIONS`

* `get_paper_abstract(arxiv_id)`

  * Calls `process_latex_source(arxiv_id, abstract_only=true)`
  * **Does not** append render instructions

* `list_paper_sections(arxiv_id)`

  * Calls `process_latex_source(arxiv_id)`
  * Runs `tex::sections::list_sections(&latex)`
  * Joins with `\n`

* `get_paper_section(arxiv_id, section_path)`

  * Calls `process_latex_source(arxiv_id)`
  * Runs `tex::sections::extract_section(&latex, &section_path)`
  * If found, appends render instructions; if not found, returns the same “not found” message shape

### MCP transport + routing

* Uses `rmcp` `ServiceExt::serve(stdio())` (stdio transport).
* Uses `#[tool_router]` + `#[tool(...)]` macros to register tools.
* Implements `ServerHandler` to advertise capabilities (`tools` + `logging`) and handle `logging/setLevel`.

---

## Core pipeline modules (`crates/arxiv_to_prompt_rs/src/*`)

### `arxiv.rs` — download source

* Downloads `https://arxiv.org/e-print/{arxiv_id}` via `reqwest`
* Returns the response body as `bytes::Bytes` (currently buffered in memory).

### `cache.rs` — cache, locking, safe extraction

* Cache root default: OS cache dir `.../arxiv-to-prompt` (via `directories`)
* Cache keying: **SHA-256(arxiv_id)** → stable directory name (avoids path traversal / old-style IDs with `/`)
* Locking: `fs2::FileExt::lock_exclusive()` on a lockfile under `cache_root/.locks/`
* Extraction safety:

  * rejects absolute paths and `..` traversal components
  * skips symlink/hardlink entries
  * enforces a total extracted-size limit: `max_source_bytes`
  * supports gzipped tarballs (gzip header sniff)

### `latex/mod.rs` — main tex detection + flattening + transforms

Implements:

* `detect_main_tex(source_dir)`

  * checks common filenames for `\documentclass`
  * else picks the **largest** `.tex` containing `\documentclass`

* `flatten_latex(source_dir, main_tex, keep_comments)`

  * recursively inlines `\input{...}` and `\include{...}`
  * cycle detection via a `HashSet` of canonicalized paths
  * include resolution prefers:

    1. directory of the including file
    2. project root
       (+ `.tex` extension fallbacks)

* Transform helpers:

  * `strip_comments()` (best-effort, respects escaped `\%`)
  * `remove_iffalse_blocks()` for `\iffalse ... \fi` (non-nested)
  * `remove_appendix_section()` drops everything after `\appendix`
  * `extract_abstract()`
  * `extract_figure_paths()`

### `tex/sections.rs` — sections

* `list_sections(latex)` returns **top-level** `\section{...}` and `\section*{...}` titles (intentionally not subsections).
* `extract_section(latex, section_path)` supports:

  * simple lookup by name (first DFS match)
  * hierarchical `"A > B > C"` path for disambiguation

---

## Logging/setLevel parity

### `crates/arxiv_latex_mcp/src/logging.rs`

* `McpLogger` stores the active MCP log level (atomic rank)
* `log(ctx, level, msg)` emits MCP `notifications/message` via:

  * `ctx.request_context.peer.notify_logging_message(...)`
* `data` is a JSON string message (matching the Python server’s “string data” pattern).

### `ServerHandler::set_level(...)`

* Updates the `McpLogger` level when the client calls `logging/setLevel`.

---

## Tests included

### Unit tests

* In `latex/mod.rs`:

  * comment stripping
  * appendix removal
  * abstract extraction
  * basic include flattening

* In `tex/sections.rs`:

  * section listing
  * section extraction (simple + hierarchical path)

### Fixture-based tests (no network)

* `crates/arxiv_to_prompt_rs/tests/sections_fixture.rs`

  * reads `tests/fixtures/minimal_paper/main.tex`

* `crates/arxiv_to_prompt_rs/tests/latex_fixture.rs`

  * uses `tests/fixtures/include_paper/*`

---

## Build/run and packaging

### Build and run

```bash
cargo build --release
./target/release/arxiv-latex-mcp
```

### Environment variables (`crates/arxiv_latex_mcp/src/config.rs`)

* `ARXIV_LATEX_MCP_CACHE_DIR=/path/to/cache`
* `ARXIV_LATEX_MCP_USE_CACHE=1|true` (or `0|false`)
* `ARXIV_LATEX_MCP_MAX_SOURCE_BYTES=...`

Note: if `ARXIV_LATEX_MCP_CACHE_DIR` is set and `ARXIV_LATEX_MCP_USE_CACHE` is **not** set, the config enables caching by default (but the baseline default remains `use_cache=false`).

### Bundle packaging

* `scripts/package_mcpb.sh` builds `--release` and creates:

  * `dist/arxiv-latex-mcp.mcpb`
  * contents: `manifest.json` + `server/arxiv-latex-mcp` binary

