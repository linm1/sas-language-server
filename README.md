# sas-language-server

A language server for SAS, DS2 and CASL. It parses files with the SAS, DS2 and CASL grammars of [tree-sitter-sas-lang](https://crates.io/crates/tree-sitter-sas-lang) and speaks the Language Server Protocol on standard input and output. With `--mcp` it speaks the Model Context Protocol instead and offers the same features as tools to coding agents, as described in [Agent mode](#agent-mode).

## Building and installing

The server needs Rust 1.90, which `rust-toolchain.toml` pins, so rustup installs it at the first `cargo` command in this folder. The grammar crates `tree-sitter-sas-lang`, `tree-sitter-ds2` and `tree-sitter-casl` come from crates.io, and their parsers are compiled from `src/parser.c`, so no tree-sitter CLI and no other repository is needed.

The grammar tests read the probe programs in `tests/fixtures/grammar/probes`, which are committed. They also read the external corpus in `tests/fixtures/grammar/external` when it exists. The corpus is not committed. It is 8 public repositories at the pinned commits of `tests/fixtures/grammar/sources.txt`, which `tests/fixtures/grammar/README.md` shows how to check out, and which the server job of `.github/workflows/ci.yml` checks out. `tests/incremental.rs` asserts more than 100 compared edits with the corpus and more than 20 with the probe programs alone. `TREE_SITTER_SAS_DIR` names a tree-sitter-sas repository whose `test/fixtures` replaces `tests/fixtures/grammar`.

```sh
cargo build --release              # target/release/sas-language-server
cargo install --path .             # installs sas-language-server into ~/.cargo/bin
cargo test
```

A tag that starts with `v` runs `.github/workflows/release.yml`, which runs the tests of `.github/workflows/ci.yml` on Linux and Windows and then builds the server on a runner of each architecture. It builds for x86_64 Windows with the C runtime linked statically and for x86_64 and arm64 Linux with musl, so the Linux executables are static. Each executable runs the smoke test `scripts/smoke_test.py` before and after it is packaged. The tag must equal the versions of `Cargo.toml` and `editors/vscode/package.json`. The GitHub release holds one archive per platform with the executable, `LICENSE` and `THIRD_PARTY_NOTICES.md`, a VS Code extension for each of `win32-x64`, `linux-x64` and `linux-arm64` that contains the server, and `SHA256SUMS.txt`. The files are not signed. A manual run of the workflow builds the same files as the artifact `release-files` and publishes no release.

`sas-language-server --version` prints the version and `--help` prints the usage text. Without `--mcp` the server speaks the Language Server Protocol, and `--stdio` is accepted for clients that pass it. `--mcp` and `--root <dir>` start the MCP server of [Agent mode](#agent-mode), and `check` [checks files](#checking-files).

```
Usage: sas-language-server [--stdio]
       sas-language-server --mcp [--root <dir>]... [--legacy-tools]
       sas-language-server check [--root <dir>]... [--format text|json] [--fail-on error|warning] [--include-info] [FILE]...
       sas-language-server check --hook claude|codex|copilot|antigravity [--root <dir>]...
```

## Features

| Feature | What the server provides |
|---|---|
| Diagnostics | ERROR and MISSING nodes of the SAS tree and of the DS2 and CASL programs inside PROC DS2 and PROC CAS, a `%MACRO` without `%MEND`, a `%MEND` name that differs from the macro name, GOTO and LINK labels that the DATA step does not define, macro variables that no file of the workspace defines, `%LOCAL` macro variables that the macro does not use, and names on a PROC statement that are not options of the procedure |
| Code actions | quick fixes that insert a missing token and correct a `%MEND` name |
| Semantic tokens | token types from `queries/highlights.scm` of the three grammars, with DS2 and CASL highlighting inside PROC DS2 and PROC CAS |
| Document symbols | DATA and PROC steps, macro definitions, FCMP functions, IML modules, COMPUTE blocks, formats of PROC FORMAT, tables of CREATE TABLE, `%LET`, LIBNAME, FILENAME and statement labels, and the DS2 programs and methods and CASL functions and SOURCE blocks, nested as in the source |
| Workspace symbols | macros, global macro variables, data sets, librefs, filerefs, formats, FCMP functions, DS2 packages, threads and package methods, and CASL functions of every `.sas`, `.ds2` and `.casl` file in the workspace folders and the autocall directories |
| Go to definition, references, document highlights | macros, macro variables, data sets, librefs, formats, FCMP functions and IML modules across the workspace, arrays and statement labels inside their step, and DS2 packages, threads, methods and variables and CASL functions and variables |
| Call hierarchy | the callers and callees of macros, FCMP functions, DS2 methods and CASL functions |
| Rename | the same entities, with a check that the new name is a valid SAS name |
| Hover | the signature and leading comment of a macro or FCMP function, the value of a `%LET`, the variables of a data set, and descriptions of built-in functions, CALL routines, macro functions, automatic macro variables, procedures, statements and formats |
| Completion | statements by step, procedure names after `PROC`, functions, macros after `%`, macro variables after `&`, data sets after SET, MERGE, FROM, `data=` and `out=`, members after `lib.`, formats, the variables of the data sets that the current step reads, and the names used in the current step |
| Signature help | built-in functions, CALL routines and macro functions, the macros and FCMP functions of the workspace, and the macros of macro catalogues. A keyword argument such as `by=x` selects the parameter of that name |
| Inlay hints | the parameter name before each positional argument of a call of a macro of the workspace |
| Document links | the quoted paths of %INCLUDE, LIBNAME and FILENAME statements that name an existing file or directory, resolved against the directory of the document |
| Study checks | a program compared with the specification workbooks of a study and with macro catalogues, as described in [Study mode](#study-mode) |
| Folding and selection ranges | folds from `queries/folds.scm`, and the chain of enclosing nodes |
| Formatting | indentation of steps, DO and SELECT groups, macro blocks, COMPUTE blocks and continued statements, and removal of trailing white space, for the document, a range, or the current line after `;` is typed |

The server reads the workspace folders and the autocall directories in a background thread when it starts, and reports the progress when the client supports work done progress. The server reads a file again when the client reports a change through `workspace/didChangeWatchedFiles`, and asks the client for these notifications when the client supports dynamic registration. An open document replaces the file on disk.

Each request runs to completion before the next one starts. A request whose `$/cancelRequest` notification arrives before the request starts is answered with the RequestCancelled error. When a request panics, the server answers it with an InternalError response, writes the panic message to standard error and continues. Semantic tokens can be requested as a delta against the previous result.

## How names are resolved

- Names are compared without letter case.
- A one-level data set name such as `a` is the data set `work.a`. A DATA statement, CREATE TABLE, CREATE VIEW and the PROC options `out=`, `outest=`, `outstat=` and `dupout=` define data sets. Every other data set reference is a reference. Names that contain macro references are not resolved.
- A macro parameter and a name of a `%LOCAL` statement are local to their macro definition. Other macro variables are global. A macro variable reference resolves to the definitions in its own file when the file has any, and otherwise to the definitions in the workspace.
- `&name` and `&name.` are resolved. References that are built from several pieces, such as `&&v&i`, are not resolved.
- `%LET`, `%GLOBAL`, `%LOCAL`, `%DO`, macro parameters, `call symput` and `call symputx` with a quoted name, and the `INTO :name` clause of PROC SQL define macro variables. `symget` with a quoted name refers to one. A numbered range such as `INTO :v1 - :v9` defines the names in between for the check of undefined macro variables.
- A file that computes macro variable names, as in `call symputx(cats('v', i), x)` or `%let &name = 1;`, gets no diagnostics for undefined macro variables, because its references can name variables that only exist when the program runs. Each undefined name is reported once per file, with warning severity. A call of a workspace macro defines the macro variables that the macro creates from the value of a parameter, as `docs/validation/CONTRACT.md` describes for SAS006.
- A call such as `v(1)` refers to an array when the step has an ARRAY statement for `v`, and otherwise to a function.
- In DS2, a variable is local to the method or program that declares it. An undeclared variable belongs to its program. A method of a package is named with its package, so that `p.add()` after `dcl package pkg p();` refers to the method `add` of the package `pkg` in any file. In CASL, a function parameter and a variable that a function assigns are local to the function.

## Variables of data sets

The server derives the variables of a data set from the steps of the workspace that create it.

- A DATA step gives its output data sets the variables of the data sets of its SET, MERGE, UPDATE and MODIFY statements, and the variables of its assignments, sum statements, INPUT, LENGTH, RETAIN and ARRAY statements and iterative DO loops. The KEEP, DROP and RENAME statements and the KEEP=, DROP= and RENAME= data set options apply.
- `CREATE TABLE ... AS SELECT` gives the table the aliases and column names of its select list, and the columns of the tables of `*` and `t.*`.
- PROC SORT with OUT= gives the output data set the variables of the DATA= data set.
- The variables of the SASHELP data sets AIR, CARS, CLASS, FISH, HEART, IRIS, PRDSALE, SHOES and STOCKS are built in.

## Settings

The client sends the settings as initialization options and in `workspace/didChangeConfiguration`. The server accepts the settings object itself or an object with the settings under the key `sasLanguageServer`.

| Setting | Default | Meaning |
|---|---|---|
| `autocall` | `[]` | directories whose `.sas` files define autocall macros, without their subdirectories. A relative directory is resolved against the first workspace folder |
| `macroVariables` | `[]` | names of macro variables that are defined outside the workspace, such as in an autoexec file |
| `procedures` | `[]` | names of procedures that are not in the list of the server and are not reported as unknown |
| `procedureOptions` | `{}` | an object from procedure names to lists of option names that are not reported as unknown, such as `{ "print": ["myoption"] }` |
| `diagnostics.undefinedMacroVariables` | `true` | reports macro variables that no file of the workspace defines |
| `diagnostics.unusedLocalMacroVariables` | `true` | marks `%LOCAL` macro variables that the macro does not use |
| `diagnostics.procedureOptions` | `true` | reports names on a PROC statement that are not options of the procedure |
| `diagnostics.spec` | `true` | compares programs with the specification workbooks |
| `specWorkbooks` | `[]` | the `.xlsx` specification workbooks of a study. Each item is a path, or an object with `path` and `librefs`. A relative path is resolved against the first workspace folder |
| `macroCatalogs` | `[]` | JSON files that describe macros whose source is not in the workspace. A relative path is resolved against the first workspace folder |

```json
{ "autocall": ["macros", "/opt/sas/shared/macros"], "macroVariables": ["env", "run_date"] }
```

## Study mode

Study mode checks SDTM, ADaM and TLF programs against the specification workbooks of a clinical study, and macro calls against macro catalogues. [`docs/study/SPEC.md`](docs/study/SPEC.md) describes the workbook sheets, the catalogue format and the rules SAS033 and SAS040 to SAS044. A rule reports nothing where the program text does not decide the answer. Hover, signature help and completion also describe the macros of the catalogues.

```json
{ "specWorkbooks": [{ "path": "specs/adam.xlsx", "librefs": ["adam"] }], "macroCatalogs": ["specs/macros.json"] }
```

In agent mode, the tools `spec_lookup`, `scaffold_dataset` and `macro_lookup` give an agent the variables, a starting DATA step and the macro parameters before it writes a program, and `validate_sas` and `diagnose` check the program afterwards. The VS Code extension does not declare `specWorkbooks` and `macroCatalogs` and does not pass them to its MCP server.

`python scripts/build_macro_catalog.py <markdown folder> <output.json>` writes a macro catalogue from one Markdown file for each macro.

## Logging and problem reports

The server writes messages to standard error. The environment variable `SAS_LANGUAGE_SERVER_LOG` sets the level to `error`, `warn`, `info` or `debug`, and the default level is `warn`. At the level `info` the server logs the workspace folders, the settings and the time that indexing takes. At the level `debug` it also logs the duration of every request and notification. Editors show standard error in the log of the language server, such as the output channel of the VS Code extension, `:LspLog` in Neovim and `hx --log` in Helix.

A problem report is most useful with the smallest SAS program that shows the problem, the request that fails, and the log at the level `debug`.

## Formatting

Formatting changes only the white space at the start and the end of lines. The text of data lines, SUBMIT blocks, pass-through SQL, DS2 and CASL programs, multi-line comments, strings and macro values is not changed, and neither are lines inside ERROR nodes. A statement that continues on the next line is indented one more level. ELSE and %ELSE stand at the indentation of their IF, and the line that ends data lines, such as `;;;;` after DATALINES4, is not indented. The indentation unit is the `tabSize` and `insertSpaces` of the request.

## Editor setup

### Neovim 0.11 and later

```lua
vim.filetype.add({ extension = { sas = 'sas', ds2 = 'ds2', casl = 'casl' } })
vim.lsp.config('sas_ls', {
  cmd = { 'sas-language-server' },
  filetypes = { 'sas', 'ds2', 'casl' },
  root_markers = { '.git' },
  init_options = { autocall = { 'macros' } },
})
vim.lsp.enable('sas_ls')
```

### Helix

```toml
# languages.toml
[language-server.sas-language-server]
command = "sas-language-server"

[language-server.sas-language-server.config]
autocall = ["macros"]

[[language]]
name = "sas"
scope = "source.sas"
file-types = ["sas"]
block-comment-tokens = { start = "/*", end = "*/" }
language-servers = ["sas-language-server"]

[[language]]
name = "ds2"
scope = "source.ds2"
file-types = ["ds2"]
block-comment-tokens = { start = "/*", end = "*/" }
language-servers = ["sas-language-server"]

[[language]]
name = "casl"
scope = "source.casl"
file-types = ["casl"]
block-comment-tokens = { start = "/*", end = "*/" }
language-servers = ["sas-language-server"]
```

### Emacs

```elisp
(add-to-list 'eglot-server-programs '(sas-mode . ("sas-language-server")))
```

### VS Code

`editors/vscode` contains a client extension that registers the `sas`, `ds2` and `casl` languages, contains TextMate grammars of the three languages and starts the server. Its README describes the features and the settings for users. When the setting `sasLanguageServer.path` is empty, the extension starts the executable in its `server` directory, or `sas-language-server` on the PATH when that directory has no executable. The settings `sasLanguageServer.autocall`, `sasLanguageServer.macroVariables`, `sasLanguageServer.procedures`, `sasLanguageServer.procedureOptions` and `sasLanguageServer.diagnostics.*` are the settings of the server, and `sasLanguageServer.log` sets its log level. `sasLanguageServer.lsp.enabled` set to false stops the language client of the editor, so that another SAS extension can serve the editor, and keeps the MCP server definition for agents.

```sh
cargo build
cd editors/vscode
npm install
npm run copy-server                # copies target/debug/sas-language-server into server/
npm run compile
npm test                           # runs the extension tests in a downloaded VS Code
npm run package -- --target darwin-arm64   # writes a .vsix file that includes the server
```

The launch configuration "VS Code extension" in `.vscode/launch.json` at the repository root builds the server and the extension and opens a VS Code window with the extension loaded. The extension is not published. It is used to test the server in VS Code.

The semantic tokens of the server replace the colours of the TextMate grammars once the server has started.

## Agent mode

`sas-language-server --mcp` speaks the [Model Context Protocol](https://modelcontextprotocol.io/specification/2025-06-18) over standard input and output, with one JSON-RPC message per line. It lists 11 tools for agents, which count lines and columns from 1 and are described in [`docs/validation/CONTRACT.md`](docs/validation/CONTRACT.md): `validate_sas`, `diagnose`, `find_symbol`, `references`, `rename_edits`, `outline`, `explain_at`, `check_spec`, `spec_lookup`, `scaffold_dataset` and `macro_lookup`. Every path that they read is inside a workspace root, except that the paths of the settings `specWorkbooks`, `macroCatalogs` and `autocall` may be outside the roots. With `--legacy-tools` it also lists 25 tools, one for each request of the language server and `sas_diagnostics` for the diagnostics that the server publishes, and they can be called without the flag too. Each of the 25 tools builds the parameters of its LSP request from its arguments and returns the result of the language server unchanged in `structuredContent.result` and as JSON text. `tools/list` describes the arguments of every tool.

| Tools | LSP requests |
|---|---|
| `sas_hover`, `sas_completion`, `sas_signature_help` | hover, completion and signature help |
| `sas_definition`, `sas_references`, `sas_document_highlight` | definition, references and document highlights |
| `sas_document_symbols`, `sas_workspace_symbols`, `sas_document_links` | document symbols, workspace symbols and document links |
| `sas_prepare_rename`, `sas_rename` | prepare rename and rename |
| `sas_format_document`, `sas_format_range`, `sas_format_on_type` | formatting, range formatting and on-type formatting |
| `sas_code_actions`, `sas_diagnostics` | code actions and the diagnostics of `textDocument/publishDiagnostics` |
| `sas_folding_ranges`, `sas_selection_ranges`, `sas_inlay_hints` | folding ranges, selection ranges and inlay hints |
| `sas_prepare_call_hierarchy`, `sas_incoming_calls`, `sas_outgoing_calls` | the call hierarchy |
| `sas_semantic_tokens`, `sas_semantic_tokens_delta`, `sas_semantic_tokens_range` | semantic tokens |

- `--root <dir>` names a workspace folder and can be given more than once. Without it the current directory is the only root. A relative `file` argument is resolved against the first root, and a `file` can also be an absolute path or a `file:` URI.
- Lines and characters are 0-based. The `encoding` argument of every tool is `utf-16`, the default, or `utf-8`, and it applies to the positions of the arguments and of the result.
- The first tool call in an encoding reads every `.sas`, `.ds2` and `.casl` file of the roots and of the autocall directories. Every call reads the files again whose modification time or length changed, so edits that an agent makes on disk are seen by the next call.
- No tool changes a file. Rename, formatting and code actions return edits that the agent applies.
- The environment variable `SAS_LANGUAGE_SERVER_SETTINGS` holds the [settings](#settings) as JSON, and `SAS_LANGUAGE_SERVER_LOG` sets the log level. Logs go to standard error.

The agents start `sas-language-server` from the PATH, for example after `cargo install --path .`, except VS Code, which starts the executable of the extension.

### GitHub Copilot in VS Code

The VS Code extension in `editors/vscode` registers the MCP server with [`vscode.lm.registerMcpServerDefinitionProvider`](https://code.visualstudio.com/api/extension-guides/ai/mcp) for VS Code 1.101 and later. The definition runs the executable that the language client uses with `--mcp` and one `--root` for each workspace folder, and passes `sasLanguageServer.log` and the settings of the server in the environment. A window without a folder on disk gets no MCP server. The label of the definition is "SAS language server".

### Claude Code

`.mcp.json` at the root of this repository registers the server for [Claude Code](https://code.claude.com/docs/en/mcp). Claude Code asks for approval before it uses a project server in an interactive session, and `claude -p` loads it without asking.

```json
{ "mcpServers": { "sas": { "type": "stdio", "command": "sas-language-server", "args": ["--mcp"] } } }
```

```sh
claude -p --strict-mcp-config --mcp-config .mcp.json "List the diagnostics of main.sas"
```

Claude Code warns when the output of a tool exceeds 10,000 tokens and limits it to 25,000 tokens by default. `MAX_MCP_OUTPUT_TOKENS` raises the limit for large semantic token results.

### Codex CLI

`.codex/config.toml` of this repository registers the server for the [Codex CLI](https://learn.chatgpt.com/docs/extend/mcp?surface=cli). Codex reads the project file only in trusted projects. The same table in `~/.codex/config.toml` registers the server for every project, and `codex mcp list` shows the registered servers.

```toml
[mcp_servers.sas]
command = "sas-language-server"
args = ["--mcp"]
```

Codex waits `startup_timeout_sec`, 10 seconds by default, for the server to start and `tool_timeout_sec`, 60 seconds by default, for a tool call. The server answers `initialize` without reading files, and the first tool call reads the roots.

### Antigravity

`.agents/mcp_config.json` of this repository registers the server for the workspace in [Antigravity](https://antigravity.google/docs/mcp). `~/.gemini/config/mcp_config.json` registers it for all projects.

```json
{ "mcpServers": { "sas": { "command": "sas-language-server", "args": ["--mcp"] } } }
```

Antigravity loads MCP tools lazily. It writes the tool schemas to `~/.gemini/antigravity-cli/mcp/sas` and the agent calls the tools through `call_mcp_tool`. MCP tools run in Ask mode by default, so `agy -p` needs an allow rule such as `--settings '{"permissions":{"allow":["mcp(sas/*)"]}}'`. `agy mcp list` lists only the servers of `~/.gemini/config/mcp_config.json`, not those of the workspace file.

### Coverage by agent

The transcripts in `docs/agent-mode/transcripts` record one headless session per agent on the fixtures of `docs/agent-mode/SPEC.md`, started in the fixture folder with the configuration files of this repository and `sas-language-server` 0.1.0 on the PATH. In each session the agent calls all 25 tools, reports the diagnostics of `main.sas`, renames the macro `Report` to `Summary` across `macros.sas` and `main.sas`, applies the edits and checks the references afterwards. A cell is "yes" when the transcript of the agent shows a successful call of the tool. GitHub Copilot in VS Code has no headless mode, so its cells are "pending" until a session in VS Code agent mode is recorded. The extension tests show that the MCP server definition is registered.

| Tool | Copilot in VS Code | Claude Code 2.1.339 | Codex CLI 0.174.0 | Antigravity CLI 1.5.22 |
|---|---|---|---|---|
| `sas_hover` | pending | yes | yes | yes |
| `sas_completion` | pending | yes | yes | yes |
| `sas_signature_help` | pending | yes | yes | yes |
| `sas_definition` | pending | yes | yes | yes |
| `sas_references` | pending | yes | yes | yes |
| `sas_document_highlight` | pending | yes | yes | yes |
| `sas_document_symbols` | pending | yes | yes | yes |
| `sas_document_links` | pending | yes | yes | yes |
| `sas_workspace_symbols` | pending | yes | yes | yes |
| `sas_code_actions` | pending | yes | yes | yes |
| `sas_format_document` | pending | yes | yes | yes |
| `sas_format_range` | pending | yes | yes | yes |
| `sas_format_on_type` | pending | yes | yes | yes |
| `sas_prepare_rename` | pending | yes | yes | yes |
| `sas_rename` | pending | yes | yes | yes |
| `sas_folding_ranges` | pending | yes | yes | yes |
| `sas_selection_ranges` | pending | yes | yes | yes |
| `sas_prepare_call_hierarchy` | pending | yes | yes | yes |
| `sas_incoming_calls` | pending | yes | yes | yes |
| `sas_outgoing_calls` | pending | yes | yes | yes |
| `sas_inlay_hints` | pending | yes | yes | yes |
| `sas_semantic_tokens` | pending | yes | yes | yes |
| `sas_semantic_tokens_delta` | pending | yes | yes | yes |
| `sas_semantic_tokens_range` | pending | yes | yes | yes |
| `sas_diagnostics` | pending | yes | yes | yes |

Antigravity reads the configuration files of the workspace. Whether the MCP server definition of the VS Code extension reaches the agent of the Antigravity IDE is not stated in the [Antigravity documentation](https://antigravity.google/docs/mcp) and is not tested.

## Checking files

`sas-language-server check [FILE]...` reports the findings of files and exits with 0 without a finding at or above `--fail-on`, 1 with one and 2 for a usage error or a file that it cannot read. `check --hook <agent>` reads the hook input of a coding agent after an edit and reports the errors and warnings of the edited SAS files in the form that the agent expects. The rules, the output formats and the paths that are read are described in [`docs/validation/CONTRACT.md`](docs/validation/CONTRACT.md). The `procedures` setting names procedures that the SAS013 rule accepts in addition to its list, and the `procedureOptions` setting names options that the SAS034 rule accepts.

The hook configuration files are `.claude/settings.json`, `.codex/hooks.json`, `.github/hooks/sas-check.json` and `.agents/hooks.json`. Codex runs its hook after it is trusted with `/hooks`, as `.codex/config.toml` describes. Each command finds `sas-language-server` on the `PATH` and takes the current directory as the workspace root.

## Layout

| File | Contents |
|---|---|
| `src/main.rs` | the command line |
| `src/server.rs` | capabilities, the initialize handshake, document synchronisation, background indexing, cancellation and the dispatch of requests |
| `src/mcp/mod.rs` | the MCP mode, its JSON-RPC messages, `initialize` and `tools/call` |
| `src/mcp/tools.rs` | the tools and the LSP parameters that each tool builds |
| `src/mcp/agent.rs` | the 11 agent tools |
| `src/mcp/arguments.rs` | the parameters of the tools, their schemas and the check of the arguments |
| `src/mcp/session.rs` | one language server state per position encoding and the run of a tool call |
| `src/mcp/documents.rs` | the files that the MCP mode reads again when they change on disk |
| `src/settings.rs` | the settings of the client |
| `src/logging.rs` | messages on standard error |
| `src/document.rs` | open documents, incremental parsing and the embedded DS2 and CASL programs |
| `src/text.rs` | conversions between byte offsets and UTF-8 or UTF-16 positions |
| `src/analysis.rs` | definitions and references of macros, macro variables, data sets, librefs, filerefs, formats, functions, arrays and labels, indexed by kind and name |
| `src/analysis/program.rs` | definitions and references of DS2 and CASL programs |
| `src/analysis/tables.rs` | the variables of the data sets that a file creates |
| `src/workspace.rs` | the open documents and the symbols of the files in the workspace folders |
| `src/navigation.rs` | definition, references, highlights, rename and workspace symbols |
| `src/hierarchy.rs` | the call hierarchy |
| `src/inlay.rs` | inlay hints |
| `src/structure.rs` | document symbols, folding ranges and selection ranges |
| `src/links.rs` | document links |
| `src/diagnostics.rs`, `src/diagnostics/rules.rs` | diagnostics, their rules and quick fixes |
| `src/diagnostics/recovery.rs` | the position of syntax errors, unbalanced quotes and the suppression of follow-up errors |
| `src/diagnostics/semantic.rs`, `src/diagnostics/semantic/` | SAS031 and SAS032, which read the program as statements and steps |
| `src/diagnostics/options.rs` | SAS034, the unknown option of a PROC statement |
| `src/procedures.rs` | the procedures and options of the option table |
| `src/functions.rs` | the signatures of the functions that `src/builtins.rs` lacks |
| `data/functions/signatures.json` | the generated signatures of these functions |
| `data/procedures/options.json` | the generated options of the PROC statement of each procedure |
| `data/procedures/sas94.json` | the options of SAS 9.4 that the source of the option table lacks |
| `src/check.rs` | the `check` command and the hooks |
| `src/study.rs` | the specification workbooks and macro catalogues of the settings, read once for each change of a file |
| `src/study/workbook.rs` | the reader of a specification workbook |
| `src/study/catalog.rs` | the reader of a macro catalogue and the check of a call of a catalogue macro |
| `src/study/program.rs`, `src/study/program/` | the data sets, variables, constants and attributes of a program |
| `src/study/rules.rs` | SAS040 to SAS044 |
| `src/study/tools.rs` | the results of `spec_lookup`, `scaffold_dataset` and `macro_lookup` |
| `src/spec/`, `src/scaffold.rs` | the `spec` and `scaffold` commands |
| `src/validate.rs` | the findings as `check` and the agent tools report them, and the files that a check needs |
| `src/roots.rs` | the workspace roots and the check that a path is inside them |
| `src/semantic.rs` | semantic tokens |
| `src/completion.rs`, `src/context.rs` | completion and the context of the cursor |
| `src/hover.rs`, `src/signature.rs` | hover and signature help |
| `src/formatting.rs` | the formatter |
| `src/builtins.rs` | names and descriptions of built-in functions, CALL routines, procedures, statements, macro language elements, automatic macro variables and formats |
| `tests/protocol.rs` | a session of requests on an in-memory connection |
| `scripts/smoke_test.py` | the version and one language server session of a built executable |
| `scripts/release_gate.sh` | the check that every job of a release run succeeded before it is published |
| `scripts/build_macro_catalog.py` | a macro catalogue from Markdown files |
| `scripts/build_procedure_options.py` | writes `data/procedures/options.json` |
| `scripts/build_function_signatures.py` | writes `data/functions/signatures.json` |
| `tests/check_cli.rs` | the `check` command and the hook input of each agent |
| `tests/corpus.rs` | every feature at many positions of the probe programs and, when it is checked out, the external corpus, with UTF-8 and UTF-16 positions |
| `tests/incremental.rs` | random edits through incremental parsing, compared with fresh parses |
| `tests/fixtures/grammar/` | the probe programs of the grammar tests, the pinned commits of the external corpus and the folder that the corpus is checked out into |
| `tests/mcp_parity.rs` | every tool in both encodings, compared with the response of the language server to the same request |
| `tests/mcp_behaviour.rs` | the command line, the MCP messages, the errors, the cross-file results and the reading of files that change on disk |
| `.mcp.json`, `.codex/config.toml`, `.agents/mcp_config.json` | the MCP server for Claude Code, Codex CLI and Antigravity |
| `docs/agent-mode` | the plan and the specification of the agent mode, and in `transcripts` one recorded session per agent |
| `editors/vscode` | the VS Code client extension and the MCP server definition provider |

## Data sources

The option table `data/procedures/options.json` comes from the [SAS extension for VS Code](https://github.com/sassoftware/vscode-sas-extension) of SAS Institute Inc., under the Apache License 2.0, and from the SAS 9.4 documentation that `data/procedures/sas94.json` names. `THIRD_PARTY_NOTICES.md` names the commit and the changes. `python scripts/build_procedure_options.py <checkout of the extension>` writes the file again. [`docs/validation/PROCEDURE_OPTIONS.md`](docs/validation/PROCEDURE_OPTIONS.md) describes the table and the rule SAS034.

The names and parameters of the further functions in `data/functions/signatures.json` come from the same extension, and `python scripts/build_function_signatures.py <checkout of the extension>` writes the file again.

## Limitations

- An edit that keeps the size and modification time of a file, or one made through another hard link, is not seen until the stamp of the file changes.
- To tell whether a path is inside a root, its symbolic links and junctions are resolved. A link inside a root that leads to a network share therefore contacts that share once before the path is refused. If a root folder is replaced after the server starts, its files are listed but none is read.
- `FIRST.` and `LAST.` variables written as name literals, such as `'first.x'n`, are not checked by SAS021.
- No macro is expanded. Code that a macro generates is not analysed, and a name that contains a macro reference is not resolved.
- The variables of a data set are known only when a step of the workspace creates it or it is one of the built-in SASHELP data sets. Procedures other than PROC SORT and PROC SQL are not followed.
- The descriptions of built-in elements are short summaries. They cover the common functions, procedures and statements, not every one. 530 further functions have a signature or only a name, without a description.

## Spec data

`sas-language-server spec [--format text|json] PROGRAM SPECDIR` compares a QC program with the spec data in a folder of JSON files, and `sas-language-server scaffold SPECDIR` prints the `ATTRIB` statement, parameter assignments, `KEEP` list and the `spec_var` and `param_lk` DATALINES blocks of the dataset. In agent mode the tool `check_spec` (`file`, `spec_dir`) returns the JSON of `spec`. `docs/validation/CONTRACT.md` describes the files, the output and the exit codes, and the rules SAS031 and SAS032 of `check`. The source is in `src/spec/`, `src/scaffold.rs` and `src/diagnostics/semantic/`.
