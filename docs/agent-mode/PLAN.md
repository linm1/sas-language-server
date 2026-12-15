# Agent mode plan

This plan merges two independent designs. Plan A wraps `Server` with an in-process LSP client. Plan B (Neon, Gemini 4) extracts a shared `Engine`. The merged plan keeps the parity of plan A and removes the defects that plan B found in it.

## Goal

Every capability that `Server::capabilities()` announces is an agent tool in GitHub Copilot (VS Code agent mode), Claude Code, OpenAI Codex CLI and Google Antigravity. The capabilities are the 24 request methods that `Server::handle_request` answers and `textDocument/publishDiagnostics`. That is 25 capabilities and 100 cells.

## Architecture

- `sas-language-server --mcp` speaks MCP over standard input and output. Messages are JSON-RPC 2.0 objects delimited by newlines. Logs go to standard error only.
- The MCP layer is written with `serde_json` and the standard library. It adds no crate. `rmcp` would add tokio to a synchronous crate.
- The MCP layer owns one `Server` per position encoding. A `Server` is created on the first tool call that uses its encoding and lives until the process exits. The semantic token cache of `semanticTokens/full/delta` therefore persists between calls.
- `Server` gets a constructor for agent use that indexes the workspace roots and the autocall directories synchronously, and a method that loads a file from disk into `workspace.open` when it is new or when its modification time or length changed. LSP mode does not call either, so its behaviour is unchanged.
- Each request tool builds the LSP params of its method from the tool arguments and calls `Server::handle_request`. The tool result contains the LSP result unchanged in `structuredContent` and as JSON text in `content`.
- The diagnostics tool calls `diagnostics::diagnostics(&workspace, document)`, which is the function that `publish_all` calls.
- Workspace roots come from `--root <dir>` arguments, or from the current directory. Paths are made absolute in the way that `source_files` makes them, not with `std::fs::canonicalize`, because that function returns `\\?\` paths on Windows.
- Indexing happens on the first tool call, not in `initialize`. Codex stops a server that does not finish starting within 10 seconds by default.
- Tools accept `file` (absolute or relative to the first root), 0-based `line` and `character`, and `encoding` (`utf-16` by default, or `utf-8`). Positions are converted only with `src/text.rs`.
- Rename, formatting and code actions return edits and never write files. The agent applies the edits with its own edit tools.
- The server answers an unknown method with error -32601, so that a client that sends `server/discover` falls back to `initialize`. It exits when standard input closes.

## Tool surface

One tool per capability, generated from a table that maps each LSP method to a tool name. A test serialises `Server::capabilities()` and fails when a provider has no row in the table.

## Registration

| Agent | Registration | Source |
| --- | --- | --- |
| Copilot in VS Code | `contributes.mcpServerDefinitionProviders` and `vscode.lm.registerMcpServerDefinitionProvider` returning `McpStdioServerDefinition` for the bundled binary with `--mcp`. Needs an engine bump that the spec settles from `@types/vscode`. | https://code.visualstudio.com/api/extension-guides/ai/mcp |
| Claude Code | Checked-in `.mcp.json` with a stdio entry | https://code.claude.com/docs/en/mcp |
| Codex CLI | Checked-in `.codex/config.toml` with `[mcp_servers.sas]`, loaded for trusted projects, and a README snippet for `~/.codex/config.toml` | https://learn.chatgpt.com/docs/extend/mcp?surface=cli |
| Antigravity | Checked-in `.agents/mcp_config.json`. The Antigravity docs do not say whether extension MCP providers reach its agent, so this is tested in Antigravity and recorded in the matrix. | https://antigravity.google/docs/mcp |

## Proof

- `tests/mcp.rs`: for each of the 25 capabilities, the MCP result equals the LSP response of `Server::serve` on `Connection::memory()` for the same request, in UTF-16 and UTF-8, on two files with characters outside ASCII and names in different letter case.
- Smoke transcripts in `docs/agent-mode/transcripts/`: one cross-file rename and one diagnostics call per agent. Claude Code uses `claude -p --strict-mcp-config --mcp-config`. Codex and Antigravity run as real agents. Copilot agent mode has no headless mode, so its transcript needs a manual run.
- A capability by agent matrix in `README.md`.

## Coexistence with other SAS extensions

The extension registers the MCP server definition whether or not its editor language client runs. A setting `sasLanguageServer.lsp.enabled` (default true) turns the editor language client off, so a user who keeps another SAS extension for `.sas` files can install this one for the agent tools without duplicate hovers, completions and diagnostics. The MCP server runs in its own process and does not interact with any language client.

## Open items for the specification

- The VS Code version that added `registerMcpServerDefinitionProvider`, and the constructor of `McpStdioServerDefinition`.
- Whether project `.codex/config.toml` accepts `mcp_servers`, checked with `codex mcp list` in a trusted checkout.
- The MCP protocol versions that `initialize` accepts.
