# sas-language-server

A language server for SAS, DS2 and CASL. It parses files with the SAS, DS2 and CASL grammars of [tree-sitter-sas](https://github.com/ThomasThelen/tree-sitter-sas-lang) and speaks the Language Server Protocol on standard input and output.

## Building and installing

The server needs a Rust toolchain. The parsers are compiled from `src/parser.c` of the three grammars, so no tree-sitter CLI is needed.

The grammar crates are path dependencies on `../tree-sitter-sas`, so the [tree-sitter-sas](https://github.com/ThomasThelen/tree-sitter-sas-lang) repository is checked out next to this one. The corpus tests parse the probe programs and the external corpus of that repository. `cargo xtask fetch` in tree-sitter-sas checks out the external corpus, and `TREE_SITTER_SAS_DIR` names another location of the repository.

```sh
git clone https://github.com/ThomasThelen/tree-sitter-sas-lang ../tree-sitter-sas
(cd ../tree-sitter-sas && cargo xtask fetch)
cargo build --release              # target/release/sas-language-server
cargo install --path .             # installs sas-language-server into ~/.cargo/bin
cargo test
```

A tag that starts with `v` builds the server for x86_64 and aarch64 Linux, x86_64 and aarch64 macOS and x86_64 Windows, and `.github/workflows/release.yml` attaches one archive per platform to the GitHub release.

`sas-language-server --version` prints the version. The server takes no other options. `--stdio` is accepted for clients that pass it.

## Features

| Feature | What the server provides |
|---|---|
| Diagnostics | ERROR and MISSING nodes of the SAS tree and of the DS2 and CASL programs inside PROC DS2 and PROC CAS, a `%MACRO` without `%MEND`, a `%MEND` name that differs from the macro name, GOTO and LINK labels that the DATA step does not define, macro variables that no file of the workspace defines, and `%LOCAL` macro variables that the macro does not use |
| Code actions | quick fixes that insert a missing token and correct a `%MEND` name |
| Semantic tokens | token types from `queries/highlights.scm` of the three grammars, with DS2 and CASL highlighting inside PROC DS2 and PROC CAS |
| Document symbols | DATA and PROC steps, macro definitions, FCMP functions, IML modules, COMPUTE blocks, formats of PROC FORMAT, tables of CREATE TABLE, `%LET`, LIBNAME, FILENAME and statement labels, and the DS2 programs and methods and CASL functions and SOURCE blocks, nested as in the source |
| Workspace symbols | macros, global macro variables, data sets, librefs, filerefs, formats, FCMP functions, DS2 packages, threads and package methods, and CASL functions of every `.sas`, `.ds2` and `.casl` file in the workspace folders and the autocall directories |
| Go to definition, references, document highlights | macros, macro variables, data sets, librefs, formats, FCMP functions and IML modules across the workspace, arrays and statement labels inside their step, and DS2 packages, threads, methods and variables and CASL functions and variables |
| Call hierarchy | the callers and callees of macros, FCMP functions, DS2 methods and CASL functions |
| Rename | the same entities, with a check that the new name is a valid SAS name |
| Hover | the signature and leading comment of a macro or FCMP function, the value of a `%LET`, the variables of a data set, and descriptions of built-in functions, CALL routines, macro functions, automatic macro variables, procedures, statements and formats |
| Completion | statements by step, procedure names after `PROC`, functions, macros after `%`, macro variables after `&`, data sets after SET, MERGE, FROM, `data=` and `out=`, members after `lib.`, formats, the variables of the data sets that the current step reads, and the names used in the current step |
| Signature help | built-in functions, CALL routines and macro functions, and the macros and FCMP functions of the workspace. A keyword argument such as `by=x` selects the parameter of that name |
| Inlay hints | the parameter name before each positional argument of a call of a macro of the workspace |
| Document links | the quoted paths of %INCLUDE, LIBNAME and FILENAME statements that name an existing file or directory, resolved against the directory of the document |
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
- A file that computes macro variable names, as in `call symputx(cats('v', i), x)` or `%let &name = 1;`, gets no diagnostics for undefined macro variables, because its references can name variables that only exist when the program runs. Each undefined name is reported once per file, with information severity.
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
| `diagnostics.undefinedMacroVariables` | `true` | reports macro variables that no file of the workspace defines |
| `diagnostics.unusedLocalMacroVariables` | `true` | marks `%LOCAL` macro variables that the macro does not use |

```json
{ "autocall": ["macros", "/opt/sas/shared/macros"], "macroVariables": ["env", "run_date"] }
```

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

`editors/vscode` contains a client extension that registers the `sas`, `ds2` and `casl` languages, contains TextMate grammars of the three languages and starts the server. Its README describes the features and the settings for users. When the setting `sasLanguageServer.path` is empty, the extension starts the executable in its `server` directory, or `sas-language-server` on the PATH when that directory has no executable. The settings `sasLanguageServer.autocall`, `sasLanguageServer.macroVariables` and `sasLanguageServer.diagnostics.*` are the settings of the server, and `sasLanguageServer.log` sets its log level.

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

## Layout

| File | Contents |
|---|---|
| `src/server.rs` | capabilities, the initialize handshake, document synchronisation, background indexing, cancellation and the dispatch of requests |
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
| `src/diagnostics.rs` | diagnostics and quick fixes |
| `src/semantic.rs` | semantic tokens |
| `src/completion.rs`, `src/context.rs` | completion and the context of the cursor |
| `src/hover.rs`, `src/signature.rs` | hover and signature help |
| `src/formatting.rs` | the formatter |
| `src/builtins.rs` | names and descriptions of built-in functions, CALL routines, procedures, statements, macro language elements, automatic macro variables and formats |
| `tests/protocol.rs` | a session of requests on an in-memory connection |
| `tests/corpus.rs` | every feature at many positions of the probe programs and the external corpus, with UTF-8 and UTF-16 positions |
| `tests/incremental.rs` | random edits through incremental parsing, compared with fresh parses |
| `editors/vscode` | the VS Code client extension |

## Limitations

- No macro is expanded. Code that a macro generates is not analysed, and a name that contains a macro reference is not resolved.
- The variables of a data set are known only when a step of the workspace creates it or it is one of the built-in SASHELP data sets. Procedures other than PROC SORT and PROC SQL are not followed.
- The descriptions of built-in elements are short summaries. They cover the common functions, procedures and statements, not every one.
