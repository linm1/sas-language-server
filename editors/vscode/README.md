# SAS, DS2 and CASL language support

This extension registers the `sas`, `ds2` and `casl` languages for `.sas`, `.ds2` and `.casl` files and runs `sas-language-server`, a language server built on tree-sitter grammars of the three languages.

## Features

- Diagnostics for syntax errors, undefined macro variables, unused `%LOCAL` macro variables and unknown options of PROC statements
- Go to definition, find references, hover, document and workspace symbols, and completion for macros, macro variables, data sets, librefs, filerefs, formats and functions
- Semantic highlighting, and a TextMate grammar that colours files before the server starts and colours `sas`, `ds2` and `casl` code blocks in Markdown
- The program text of PROC DS2 and PROC CAS is highlighted as DS2 and CASL
- The MCP server "SAS language server" for agents in VS Code, such as GitHub Copilot, which offers the features of the server as tools
- Indentation after `do;`, `%do;`, `data`, `proc`, `%macro` and `method` statements, and before `end;`, `run;`, `quit;` and `%mend;`

The language server README lists every feature.

## Server executable

Each platform-specific package includes the server executable. The `sasLanguageServer.path` user setting replaces it with another executable. An installation from a package without an executable uses `sas-language-server` on the PATH, which `cargo install --path .` installs from the repository.

## Settings

| Setting | Description |
|---|---|
| `sasLanguageServer.lsp.enabled` | Starts the language server for the editor. The MCP server for agents is registered whether or not this setting is on. |
| `sasLanguageServer.path` | The path of the server executable. Empty uses the included executable. |
| `sasLanguageServer.autocall` | Directories whose `.sas` files define autocall macros |
| `sasLanguageServer.macroVariables` | Macro variables defined outside the workspace, such as in an autoexec file |
| `sasLanguageServer.procedures` | Procedure names that are not reported as unknown |
| `sasLanguageServer.procedureOptions` | Option names that are not reported as unknown, as lists by procedure name, such as `{ "print": ["myoption"] }` |
| `sasLanguageServer.diagnostics.undefinedMacroVariables` | Reports references to macro variables that no workspace file defines |
| `sasLanguageServer.diagnostics.unusedLocalMacroVariables` | Marks `%LOCAL` macro variables that the macro does not use |
| `sasLanguageServer.diagnostics.procedureOptions` | Reports names on a PROC statement that are not options of the procedure |
| `sasLanguageServer.log` | The log level of the server output channel |
| `sasLanguageServer.trace.server` | Traces the messages between VS Code and the server |

The command **SAS: Restart Language Server** restarts the server.

## The SAS extension of SAS Institute

The SAS extension of SAS Institute also registers the `sas` language. With both extensions installed, both language servers run on `.sas` files and both report diagnostics and completions. Disable one of the two extensions in a workspace to keep one set of results, or set `sasLanguageServer.lsp.enabled` to false to keep the editor features of the SAS Institute extension and the MCP server of this one.
