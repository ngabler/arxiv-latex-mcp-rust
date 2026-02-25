#!/usr/bin/env bash
set -euo pipefail

# Package an .mcpb (MCP Bundle) / .dxt-style zip for Claude Desktop Extensions.
#
# Output:
#   dist/arxiv-latex-mcp.mcpb

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
MANIFEST="$ROOT_DIR/packaging/mcpb/manifest.json"
TARGET_DIR="${CARGO_TARGET_DIR:-target}"
BINARY_PATH="$TARGET_DIR/release/arxiv-latex-mcp"

cd "$ROOT_DIR"

cargo build --release -p arxiv_latex_mcp --bin arxiv-latex-mcp

rm -rf dist/bundle
mkdir -p dist/bundle/server

# Copy manifest
cp "$MANIFEST" dist/bundle/manifest.json

# Copy binary (macOS/Linux). For Windows you would copy the .exe into the same path.
cp "$BINARY_PATH" dist/bundle/server/arxiv-latex-mcp

# Bundle as .mcpb (zip)
cd dist/bundle
zip -r ../arxiv-latex-mcp.mcpb .

echo "Wrote dist/arxiv-latex-mcp.mcpb"
