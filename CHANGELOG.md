# Changelog

## Unreleased

- `sas-language-server spec [--format text|json] PROGRAM SPECDIR` compares a QC program with the spec data of a folder, and the MCP tool `check_spec` does the same inside the workspace roots.
- `sas-language-server scaffold SPECDIR` prints the `ATTRIB` statement, parameter assignments, `KEEP` list and the `spec_var` and `param_lk` DATALINES blocks of a dataset from its spec data.
- New warnings for SAS files: SAS031 (numeric value compared as text with an identifier) and SAS032 (selection that depends on an unordered row number).
- `sas-language-server --mcp [--root <dir>]...` speaks the Model Context Protocol on standard input and output and offers 25 tools, one for each request of the language server and `sas_diagnostics`. The tools return the results of the language server unchanged, in UTF-16 or UTF-8 positions, and read files again when they change on disk.
- The VS Code extension registers the MCP server for agents in VS Code 1.101 and later, and the setting `sasLanguageServer.lsp.enabled` turns the language client of the editor off without removing the MCP server.
- `.mcp.json`, `.codex/config.toml` and `.agents/mcp_config.json` register the MCP server for Claude Code, Codex CLI and Antigravity.
