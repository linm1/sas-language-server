# Changelog

## Unreleased

- The MCP server definition provider `sasLanguageServer.mcp`, which runs the server with `--mcp` for agents in VS Code 1.101 and later
- The setting `sasLanguageServer.lsp.enabled`, which turns the language client off and keeps the MCP server
- Platform-specific packages that include the server executable
- TextMate grammars for SAS, DS2 and CASL, and highlighting of their code blocks in Markdown
- The command SAS: Restart Language Server
- A notification with a link to the `sasLanguageServer.path` setting when the server does not start
- Indentation rules and the continuation of block comments
- Untitled DS2 and CASL documents are sent to the server
