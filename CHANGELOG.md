# Changelog

## Unreleased

- New warning for SAS files: SAS034 (unknown option of a PROC statement), checked for 27 procedures. The setting `procedureOptions` names further options, and `diagnostics.procedureOptions` turns the warning off.
- SAS013 accepts the procedures of the option table, such as PROC DOWNLOAD, PROC BART and PROC GAMMOD. Recovery from syntax errors in the body of their steps changes with this. These errors are now reported, and a file with such an error can lose SAS006 warnings.
- The VS Code extension declares the settings `sasLanguageServer.procedures`, `sasLanguageServer.procedureOptions` and `sasLanguageServer.diagnostics.procedureOptions`.
- Each release archive and each `.vsix` file holds `LICENSE` and `THIRD_PARTY_NOTICES.md`.
- Completion, hover and signature help know 530 more functions by their names and parameters, without descriptions.
- Completion no longer offers the names of CALL routines, hash object methods and called PROC FCMP functions as variables.
- Study mode compares SAS programs with the specification workbooks named in the setting `specWorkbooks`, with the new warnings SAS040 to SAS044. The setting `diagnostics.spec` turns these warnings off.
- Macro catalogues named in the setting `macroCatalogs` describe macros whose source is not in the workspace. They affect SAS006, SAS026 and SAS027, add the warning SAS033, and give hover, signature help and completion for these macros.
- The MCP server lists three new tools, `spec_lookup`, `scaffold_dataset` and `macro_lookup`, and `validate_sas` and `diagnose` take a `dataset` argument.
- `python scripts/build_macro_catalog.py <markdown folder> <output.json>` writes a macro catalogue from Markdown files.
- `sas-language-server spec [--format text|json] PROGRAM SPECDIR` compares a QC program with the spec data of a folder, and the MCP tool `check_spec` does the same inside the workspace roots.
- `sas-language-server scaffold SPECDIR` prints the `ATTRIB` statement, parameter assignments, `KEEP` list and the `spec_var` and `param_lk` DATALINES blocks of a dataset from its spec data.
- New warnings for SAS files: SAS031 (numeric value compared as text with an identifier) and SAS032 (selection that depends on an unordered row number).
- `sas-language-server --mcp [--root <dir>]...` speaks the Model Context Protocol on standard input and output and offers 25 tools, one for each request of the language server and `sas_diagnostics`. The tools return the results of the language server unchanged, in UTF-16 or UTF-8 positions, and read files again when they change on disk.
- The VS Code extension registers the MCP server for agents in VS Code 1.101 and later, and the setting `sasLanguageServer.lsp.enabled` turns the language client of the editor off without removing the MCP server.
- `.mcp.json`, `.codex/config.toml` and `.agents/mcp_config.json` register the MCP server for Claude Code, Codex CLI and Antigravity.
