# Agent mode specification

This specification describes the behaviour of `sas-language-server --mcp`, its tools, its registration in four coding agents and the tests that prove it. It follows `docs/agent-mode/PLAN.md`. A test agent writes tests from this file alone. The source code of the change is not needed and is not read.

The words MUST, SHOULD and MAY in quotations are those of the cited documents. Every other sentence states required behaviour.

## References

| Topic | Source |
| --- | --- |
| MCP stdio transport | https://modelcontextprotocol.io/specification/2025-06-18/basic/transports |
| MCP lifecycle and version negotiation | https://modelcontextprotocol.io/specification/2025-06-18/basic/lifecycle |
| MCP tools | https://modelcontextprotocol.io/specification/2025-06-18/server/tools |
| MCP changes in 2025-11-25 | https://modelcontextprotocol.io/specification/2025-11-25/changelog |
| LSP 3.17 | https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/ |
| VS Code MCP extension guide | https://code.visualstudio.com/api/extension-guides/ai/mcp |
| VS Code MCP API types | `@types/vscode` 1.101.0, `index.d.ts` |
| VS Code `onMcpCollection` activation event | `src/vs/workbench/services/extensions/common/extensionsRegistry.ts` in https://github.com/microsoft/vscode |
| Claude Code MCP | https://code.claude.com/docs/en/mcp |
| Codex CLI MCP | https://learn.chatgpt.com/docs/extend/mcp?surface=cli |
| Antigravity MCP | https://antigravity.google/docs/mcp |
| SAS %MACRO statement | https://documentation.sas.com/doc/en/mcrolref/9.4/p1nypovnwon4uyn159rst8pgzqrl.htm |
| SAS %MEND statement | https://documentation.sas.com/doc/en/mcrolref/9.4/n01mgvwt7f9smen159ad334ts4ha.htm |
| SAS %LET statement | https://documentation.sas.com/doc/en/mcrolref/9.4/p18wszyqagt1qcn1t6vo5piib1bq.htm |
| SAS %INCLUDE statement | SAS 9.4 Global Statements Reference, https://documentation.sas.com/api/collections/pgmsascdc/9.4_3.3/docsets/lestmtsglobal/content/lestmtsglobal.pdf |
| SAS names and letter case | SAS 9.4 Language Reference Concepts, chapter "Rules for Words and Names in the SAS Language", https://documentation.sas.com/api/docsets/lrcon/9.4/content/lrcon.pdf |

## 1. Command line

```
sas-language-server [--stdio]
sas-language-server --mcp [--root <dir>]... [--legacy-tools]
sas-language-server check [--root <dir>]... [--format text|json] [--fail-on error|warning] [--include-info] [FILE]...
sas-language-server check --hook claude|codex|copilot|antigravity [--root <dir>]...
```

- Without `--mcp` the executable behaves as it does today. It speaks the Language Server Protocol, and `--stdio` is accepted and changes nothing.
- `--mcp` makes the executable speak MCP on standard input and output as described in section 2.
- `check` and its arguments are described in `docs/validation/CONTRACT.md`.
- `--legacy-tools` lists the tools of section 3 in `tools/list` in addition to the tools of section 2.4. Without `--mcp` it is a usage error.
- `--root <dir>` names a workspace root of the MCP server. It can be given more than once. The first root is the base of relative `file` arguments.
- A relative root is made absolute against the current directory with `std::path::absolute`. The path is not canonicalised, so a Windows path keeps its drive letter as written and never gets a `\\?\` prefix. `--root .` is the current directory.
- Without `--root` the only root is the current directory.
- `--root` without `--mcp`, `--mcp` together with `--stdio`, `--root` as the last argument without a value, and a root that is not an existing directory are usage errors. The executable writes a message and the usage text to standard error and exits with code 2 without reading standard input.
- The arguments are read in order. `--help` and `-h` print the usage text to standard output and exit with code 0 when they are reached. `--version` and `-V` print `sas-language-server <version>` and exit with code 0 when they are reached. An argument before them that is a usage error ends the process first, as today.
- The usage text is exactly the following.

```
Usage: sas-language-server [--stdio]
       sas-language-server --mcp [--root <dir>]... [--legacy-tools]
       sas-language-server check [--root <dir>]... [--format text|json] [--fail-on error|warning] [--include-info] [FILE]...
       sas-language-server check --hook claude|codex|copilot|antigravity [--root <dir>]...

Runs the SAS, DS2 and CASL language server on standard input and output, or checks files.

Options:
  --stdio         Speak the Language Server Protocol. This is the default.
  --mcp           Speak the Model Context Protocol and offer the features of the server as tools.
  --root <dir>    A workspace folder of the MCP server or of check. The default is the current directory.
  --legacy-tools  List the 25 sas_* tools of the MCP server in addition to its agent tools.
  check           Check files and exit with 0 without findings, 1 with findings and 2 when a file cannot be checked.
  --format        The output of check, text by default.
  --fail-on       The lowest severity that makes check exit with 1, warning by default.
  --include-info  Report information and hints too.
  --hook <agent>  Check the files that the hook input of an agent on standard input names.
  --version       Print the version.
  --help          Print this text.

```

## 2. MCP protocol

### 2.1 Transport

The transport is the stdio transport of MCP 2025-06-18.

- Each message is one JSON-RPC 2.0 object encoded in UTF-8 on one line. The server reads lines from standard input and writes one line per response to standard output. A response contains no line break inside it.
- The server writes nothing to standard output except JSON-RPC responses. Logs go to standard error, controlled by `SAS_LANGUAGE_SERVER_LOG` as in LSP mode.
- An empty line or a line of white space is ignored. A `\r` at the end of a line is removed before the line is parsed.
- The server handles one message at a time and answers requests in the order in which they arrive.
- The server exits with code 0 when standard input reaches its end. It finishes the request that it is handling and writes its response first.
- The server sends no requests and no notifications. It does not send `notifications/tools/list_changed`.

### 2.2 Messages

| Incoming message | Response |
| --- | --- |
| A line that is not valid UTF-8 or not valid JSON | Error -32700 with `"id": null` |
| A JSON array | Error -32600 with `"id": null`. Batches were removed in MCP 2025-06-18 |
| An object without a string `method`, or whose `jsonrpc` is not `"2.0"` | Error -32600 with the `id` of the object, or `null` when it has none |
| An object with a `method` and an `id` that is not a string or an integer, such as `null`, `true`, `1.5` or an object | Error -32600 with `"id": null` |
| A request `initialize` | The result of section 2.3 |
| A request `ping` | The result `{}` |
| A request `tools/list` | The result of section 2.4 |
| A request `tools/call` | Section 2.5 |
| A request with any other method, including `server/discover`, `resources/list` and `prompts/list` | Error -32601 with the message `Method not found: <method>` |
| A notification, such as `notifications/initialized` or `notifications/cancelled` | No response |
| A JSON-RPC response from the client | No response |

An object that has an `id` and a `result` or `error` member and no `method` is a JSON-RPC response from the client. The row for responses applies to it before the row for objects without a string `method`.

The server does not require `initialize` before other requests. A client that sends `tools/list` first gets its answer.

An error response has the form `{"jsonrpc":"2.0","id":<id>,"error":{"code":<code>,"message":<text>}}`. Every success response has the form `{"jsonrpc":"2.0","id":<id>,"result":<result>}`. The `id` is the `id` of the request unchanged, a number or a string.

### 2.3 initialize

The accepted protocol versions are `2024-11-05`, `2025-03-26`, `2025-06-18` and `2025-11-25`. The latest is `2025-11-25`.

When `params.protocolVersion` is one of the accepted versions, the response echoes it. Otherwise, including when it is missing or not a string, the response carries `2025-11-25`, as the lifecycle page requires ("the server MUST respond with another protocol version it supports. This SHOULD be the latest version supported by the server"). The server answers `initialize` immediately and does not index files in it, because Codex stops a server that does not start within `startup_timeout_sec`, 10 seconds by default.

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "result": {
    "protocolVersion": "2025-06-18",
    "capabilities": { "tools": {} },
    "serverInfo": { "name": "sas-language-server", "version": "<CARGO_PKG_VERSION>" },
    "instructions": "<non-empty text>"
  }
}
```

The `instructions` text tells the agent to call `validate_sas` after it writes a program, which tools count lines and columns from 1 and which count from 0, that `encoding` selects UTF-16 or UTF-8 positions of the `sas_*` tools, and that no tool changes files. Tests check only that it is a non-empty string. `capabilities` has the key `tools` and no other key, and `tools` is the empty object.

### 2.4 tools/list

The result is `{"tools":[...]}` and no `nextCursor`. It holds the 11 tools `validate_sas`, `diagnose`, `find_symbol`, `references`, `rename_edits`, `outline`, `explain_at`, `check_spec`, `spec_lookup`, `scaffold_dataset` and `macro_lookup`, whose arguments and results `docs/validation/CONTRACT.md` and `docs/study/SPEC.md` describe. With `--legacy-tools` the 25 tools of section 3 follow them in the order of the table in section 3.2. The 25 tools can be called with or without the flag. A `params.cursor` is ignored. Each tool object has these keys.

- `name`, the name in the table.
- `title`, a short human readable name.
- `description`, a non-empty text that names the LSP method that the tool calls. The description of `sas_semantic_tokens`, `sas_semantic_tokens_delta` and `sas_semantic_tokens_range` also lists the token types and then the token modifiers of the legend in `Server::capabilities()`, in legend order and separated by commas, because an agent needs the legend to read the data.
- `inputSchema`, a JSON Schema object of `"type": "object"` as given in section 3. The schemas use only the keywords `type`, `properties`, `required`, `items`, `enum`, `minimum`, `maximum`, `default` and `description`, and no `$schema`, so that they read the same in JSON Schema draft 7 and 2020-12.
- `annotations` with `"readOnlyHint": true`, because no tool changes a file.

No tool has an `outputSchema`.

### 2.5 tools/call

The request has `params.name` and `params.arguments`. A missing `arguments` is the empty object.

- A `params` that is not an object, a `params.name` that is missing or not a string, or an `arguments` that is not an object gives error -32602 with a message that starts with `Invalid params`.
- A `params.name` that is not one of the 36 tool names gives error -32602 with the message `Unknown tool: <name>`, as in the error example of the tools page.
- Every other outcome is a result with `isError`. This follows the tools page, where invalid input data is a tool execution error, and the 2025-11-25 changelog, which states that "input validation errors should be returned as Tool Execution Errors rather than Protocol Errors to enable model self-correction".

A successful call returns this result.

```json
{
  "content": [ { "type": "text", "text": "{\"result\":<LSP result>}" } ],
  "structuredContent": { "result": <LSP result> },
  "isError": false
}
```

- `structuredContent` is always the object `{"result": R}`. R is the `result` of the `Response` that `Server::handle_request` returns for the LSP request of section 3, unchanged, including `null`, `[]` and arrays. The wrapper exists because LSP results can be `null` or arrays and the tools page defines structured content as "a JSON object".
- `content` holds exactly one text item. Its `text` parses as JSON to a value equal to `structuredContent`. Tests compare parsed values and never compare the text as a string.

A failed call returns this result, without `structuredContent`.

```json
{ "content": [ { "type": "text", "text": "<message>" } ], "isError": true }
```

## 3. Tools

### 3.1 Common arguments

| Argument | Schema | Meaning |
| --- | --- | --- |
| `file` | string | The document. An absolute path, a path relative to the first root, or a `file:` URI as it appears in results |
| `line` | integer, minimum 0 | 0-based line |
| `character` | integer, minimum 0 | 0-based character offset in the code units of `encoding` |
| `encoding` | string, enum `["utf-16", "utf-8"]`, default `"utf-16"` | The unit of every `character` in the arguments and the results |
| `start_line`, `start_character`, `end_line`, `end_character` | integers, minimum 0 | A range. They form the LSP `Range` `{"start":{"line":start_line,"character":start_character},"end":{"line":end_line,"character":end_character}}` |

In the table below, "position" means the arguments `file`, `line` and `character`, all required, and they form `{"textDocument":{"uri":U},"position":{"line":line,"character":character}}`. "range" means the four range arguments, all required. Every tool also takes `encoding`, which is optional. U is the URI of section 4.2.

### 3.2 Tool table

| # | Tool | LSP method | Arguments | LSP params built from the arguments |
| --- | --- | --- | --- | --- |
| 1 | `sas_hover` | `textDocument/hover` | position | position params |
| 2 | `sas_completion` | `textDocument/completion` | position | position params |
| 3 | `sas_signature_help` | `textDocument/signatureHelp` | position | position params |
| 4 | `sas_definition` | `textDocument/definition` | position | position params |
| 5 | `sas_references` | `textDocument/references` | position, `include_declaration` boolean default `true` | position params with `"context":{"includeDeclaration":include_declaration}` |
| 6 | `sas_document_highlight` | `textDocument/documentHighlight` | position | position params |
| 7 | `sas_document_symbols` | `textDocument/documentSymbol` | `file` required | `{"textDocument":{"uri":U}}` |
| 8 | `sas_document_links` | `textDocument/documentLink` | `file` required | `{"textDocument":{"uri":U}}` |
| 9 | `sas_workspace_symbols` | `workspace/symbol` | `query` string default `""` | `{"query":query}` |
| 10 | `sas_code_actions` | `textDocument/codeAction` | `file`, range, `diagnostics` array of objects default `[]` | `{"textDocument":{"uri":U},"range":R,"context":{"diagnostics":diagnostics}}` |
| 11 | `sas_format_document` | `textDocument/formatting` | `file`, `tab_size` integer minimum 1 maximum 64 default 4, `insert_spaces` boolean default `true` | `{"textDocument":{"uri":U},"options":{"tabSize":tab_size,"insertSpaces":insert_spaces}}` |
| 12 | `sas_format_range` | `textDocument/rangeFormatting` | `file`, range, `tab_size`, `insert_spaces` as in 11 | as in 11 with `"range":R` |
| 13 | `sas_format_on_type` | `textDocument/onTypeFormatting` | position, `ch` string default `";"`, `tab_size`, `insert_spaces` as in 11 | position params with `"ch":ch` and `"options"` as in 11 |
| 14 | `sas_prepare_rename` | `textDocument/prepareRename` | position | position params |
| 15 | `sas_rename` | `textDocument/rename` | position, `new_name` string required | position params with `"newName":new_name` |
| 16 | `sas_folding_ranges` | `textDocument/foldingRange` | `file` required | `{"textDocument":{"uri":U}}` |
| 17 | `sas_selection_ranges` | `textDocument/selectionRange` | position | `{"textDocument":{"uri":U},"positions":[{"line":line,"character":character}]}` |
| 18 | `sas_prepare_call_hierarchy` | `textDocument/prepareCallHierarchy` | position | position params |
| 19 | `sas_incoming_calls` | `callHierarchy/incomingCalls` | `item` object required | `{"item":item}` |
| 20 | `sas_outgoing_calls` | `callHierarchy/outgoingCalls` | `item` object required | `{"item":item}` |
| 21 | `sas_inlay_hints` | `textDocument/inlayHint` | `file`, range | `{"textDocument":{"uri":U},"range":R}` |
| 22 | `sas_semantic_tokens` | `textDocument/semanticTokens/full` | `file` required | `{"textDocument":{"uri":U}}` |
| 23 | `sas_semantic_tokens_delta` | `textDocument/semanticTokens/full/delta` | `file`, `previous_result_id` string required | `{"textDocument":{"uri":U},"previousResultId":previous_result_id}` |
| 24 | `sas_semantic_tokens_range` | `textDocument/semanticTokens/range` | `file`, range | `{"textDocument":{"uri":U},"range":R}` |
| 25 | `sas_diagnostics` | none, see 3.4 | `file` required | none |

The params contain exactly the keys shown. No `workDoneToken` or `partialResultToken` is added. Every tool name matches `^sas_[a-z_]+$`, is at most 64 characters long and therefore satisfies both the 64 character limit of common model APIs and the tool name guidance of MCP 2025-11-25 (SEP-986).

### 3.3 Results that feed later calls

- `sas_code_actions` takes its `diagnostics` from the `structuredContent.result` of `sas_diagnostics` for the same file and the same `encoding`. The objects are passed to the LSP request unchanged, including their `data` field. The server does not fill in diagnostics when the argument is missing.
- `sas_incoming_calls` and `sas_outgoing_calls` take `item` as one element of the `structuredContent.result` array of `sas_prepare_call_hierarchy`, or as the `from` or `to` object of an earlier incoming or outgoing result. The item is passed unchanged. The call uses the same `encoding` as the call that produced the item, because the server matches `selectionRange` exactly and the ranges of an item depend on the encoding. When `item.uri` is a `file:` URI of an existing file, that file is loaded as in section 4.3 before the request.
- `sas_semantic_tokens_delta` takes `previous_result_id` from the `resultId` of an earlier `sas_semantic_tokens` or `sas_semantic_tokens_delta` result for the same file and encoding. Result IDs are the decimal strings of a counter per encoding that starts at 1 and grows by one for every full or delta result of any document. `sas_semantic_tokens_range` uses no ID. When `previous_result_id` equals the last ID that the server gave for that document in that encoding, the result is `{"resultId":<new>,"edits":[...]}`. Otherwise the result is the full `{"resultId":<new>,"data":[...]}`. The last tokens of a document are kept when the file is loaded again from disk, so a delta after an edit on disk describes that edit.

### 3.4 sas_diagnostics

`structuredContent` is `{"result":[Diagnostic, ...]}`. The array equals the `diagnostics` array of the `textDocument/publishDiagnostics` notification that the LSP server sends for the same document text with the same workspace and settings. It is computed by the same function as that notification. The result is an empty array when the document has no diagnostics.

### 3.5 Rename, formatting and code actions

These tools return edits and change nothing on disk. No tool of the server writes, creates, renames or deletes a file. A test reads the bytes and the modification time of every fixture file before and after a session of all 25 tools and expects them unchanged.

## 4. Documents and workspace

### 4.1 Servers per encoding

The MCP server keeps one language server state per encoding. The state for an encoding is created at the first `tools/call` that uses that encoding and lives until the process exits. `tools/list`, `initialize` and `ping` create no state and read no files.

### 4.2 The file argument and its URI

- A `file` that starts with `file:` is parsed as a URI and converted to a path.
- A relative path is joined to the first root. The join is lexical. No component is resolved and no symbolic link is followed.
- U is `Url::from_file_path` of the resulting absolute path. Parity tests build the URI of the LSP session with `Url::from_file_path` of the same absolute path. Tests use paths without `.` and `..` components. The URI of a path with such components is not specified.
- On Windows, paths are compared without letter case, as the file system does. Each character is mapped on its own to its simple uppercase form when that form is one character, and kept otherwise, with no rule that depends on the neighbouring characters. So `AΣ-.sas` and `aσ-.sas` are the same path. The server keeps the first spelling of each file path that it meets, in the listing of a root or in a `file` or `item.uri` argument, and uses the URI of that spelling for every later spelling of the same path. A file therefore has one URI in the state and in every result except the targets of `sas_document_links`, whatever letter case the agent or a root uses for it or for its drive letter. On other systems paths are compared with letter case. A document link target is built by the LSP server from the text of the `%include` and the directory of the document, as in LSP mode, so it keeps the letter case of the `%include` text.
- Every path has to be inside a root after `..`, symbolic links and junctions are resolved. A `file` or `item.uri` outside every root is a tool error with the text `Path is outside the workspace roots: <path as given>`, whether the file exists or not. An `item.uri` of a file in an autocall directory is accepted, and the file is not opened.
- The dialect comes from the extension. `.ds2` is DS2, `.casl` is CASL, and every other extension is SAS, compared without letter case.

### 4.3 Loading and refreshing

Before it answers a `tools/call`, the server brings its state for the encoding of the call up to date with the disk.

1. At the first call in an encoding the server reads every `.sas`, `.ds2` and `.casl` file below each root, skipping hidden directories and `node_modules`, `target`, `build` and `dist` as the LSP server does, and every such file directly in each autocall directory. This happens synchronously within that call.
2. At every later call the server lists the same files again. It reads a file that is new or whose modification time or length, as the listing of its directory reports them, differs from the last read, and it removes a file that no longer exists.
3. At every call the server also checks each open document of the state. An open document whose file has a different modification time or length than at its last read is read again and replaces the open document. When that read fails, the open document keeps its previous text, no stamp is recorded, and the next call tries again. An open document whose file no longer exists is closed and removed from the state.
4. The file of the `file` argument, or of `item.uri` for the call hierarchy tools, is read when the server has not read it yet or when its modification time or length differs from the last read. It then becomes an open document of the state, as after `textDocument/didOpen` with the text of the file. A file stays open in the state for the rest of the process unless it is deleted.
5. A file whose metadata can be read but whose content cannot be read is treated as not read. Its stamp is not recorded, so the next call tries to read it again.
6. File bytes are decoded as UTF-8, and an invalid byte sequence becomes U+FFFD, as the LSP server does for files on disk.

Edits that an agent makes on disk are therefore seen by the next call, in the file of the call and in every other file of the roots. Tests that edit a file change its length, because the modification time of some file systems has a granularity of one or two seconds.

### 4.4 Settings

The server reads the environment variable `SAS_LANGUAGE_SERVER_SETTINGS` once at start. Its value is JSON in the format of the LSP initialization options in `README.md`, either the settings object or an object with the settings under `sasLanguageServer`. An unset or empty variable gives the default settings. A value that is not a JSON object gives the default settings and a warning on standard error. A value that is not valid JSON, or that does not decode, gives the default settings and a warning on standard error. Relative autocall directories are resolved against the first root. Without the variable the autocall list is empty and only the roots are read.

### 4.5 Letter case

Names are compared without letter case, as the LSP server does and as SAS treats names (see "Rules for Words and Names in the SAS Language"). The fixtures of section 7 define `%macro Report` and call `%REPORT` and `%report`. Definition, references, rename, call hierarchy and inlay hints treat them as one macro.

## 5. Positions

- `encoding` `"utf-16"` counts UTF-16 code units and `"utf-8"` counts bytes, as `positionEncoding` does in LSP 3.17. The encoding applies to every position in the arguments, including `item` and `diagnostics`, and to every position in the result, including the positions in other files.
- Conversions are those of `src/text.rs`. Arguments are parsed as JSON numbers in IEEE double precision, so a literal such as `64.000000000000001` is the number 64, and a literal outside the range of a double, such as `1e400`, makes the whole line invalid JSON with error -32700. An integer argument is any JSON number with no fractional part, so `1` and `1.0` are the same value, and a number too large for an unsigned 64-bit integer is an integer above every range. A `character` beyond the end of its line is passed to the LSP request as a `character` that `src/text.rs` clamps to the end of the line, as in LSP mode, and gives no error. The result of such a request equals the result of the LSP request with the same `character` in LSP mode. This includes a `character` beyond the range of an unsigned 32-bit integer. A `line`, `start_line` or `end_line` beyond that range is a position outside the document.
- A position whose `line` is greater than or equal to the number of lines of the document is an error (section 6). The number of lines counts the line after a final line break, so a text of `a\n` has 2 lines and line 1 is valid.

Worked example. The line `/* é😀 */ %let x = 1;` has these offsets of the name `x`.

| Count | Before `x` | Offset of `x` |
| --- | --- | --- |
| UTF-16 code units | `/* ` 3, `é` 1, `😀` 2, ` */ ` 4, `%let ` 5 | 15 |
| UTF-8 bytes | `/* ` 3, `é` 2, `😀` 4, ` */ ` 4, `%let ` 5 | 18 |
| Unicode scalar values, for comparison and never used | 3, 1, 1, 4, 5 | 14 |

## 6. Errors

| Case | Response |
| --- | --- |
| `tools/call` with an unknown tool name | JSON-RPC error -32602, message `Unknown tool: <name>` |
| `params.name` missing or not a string, `params` or `arguments` not an object | JSON-RPC error -32602, message starts with `Invalid params` |
| A required argument is missing | `isError: true`, text starts with ``Invalid arguments: `<argument>` `` and contains `is required` |
| An argument of the wrong JSON type, below its minimum or above its maximum | `isError: true`, text starts with ``Invalid arguments: `<argument>` `` |
| `encoding` other than `"utf-16"` or `"utf-8"` | `isError: true`, text starts with ``Invalid arguments: `encoding` `` and contains `utf-16` and `utf-8` |
| The file does not exist or is not a regular file | `isError: true`, text starts with `File not found: ` followed by the absolute path |
| A `line`, `start_line` or `end_line` at or after the line count | `isError: true`, text starts with `Position outside the document: ` and contains the line and the line count |
| The LSP request returns an error response, such as prepareRename or rename with no symbol at the position, a symbol without a definition, or an invalid new name | `isError: true`, text equal to the `message` of the LSP error |
| The handler panics | `isError: true`, text starts with `Internal error: `. The server keeps running |

Unknown arguments are ignored. The LSP error messages are those of `src/navigation.rs`, for example `There is no symbol at the cursor.`. Parity tests compare such a text with the `message` of the LSP error response for the same request.

## 7. Fixtures

The tests write two files into a new temporary directory that is the only root. Each file ends with one line break. The text is exact.

`macros.sas`

```sas
/* é😀 */ %macro Report(ds, n=5);
  proc print data=&ds(obs=&n); run;
%mend Report;
/* é😀 */ %let cutoff = 10;
%macro Wrapper;
  %report(sashelp.class)
%mend Wrapper;
```

`main.sas`

```sas
/* Übersicht */ %include 'macros.sas';
/* é😀 */ %let x = 1;
data work.big;
  set sashelp.class;
  if age > &cutoff then do;
    flag = &x;
  end;
run;
/* é😀 */ %REPORT(work.big, n=3)
data bad;
  y = (1 + 2;
run;
```

`macros.sas` has 8 lines and `main.sas` has 13 lines by the count of section 5.

SAS semantics of the fixtures, from the SAS documentation.

- `%macro Report(ds, n=5);` defines a macro with the positional parameter `ds` and the keyword parameter `n` whose default is 5. `%mend Report;` ends it. A call passes positional values in order and keyword values by name (%MACRO and %MEND pages).
- `%let cutoff = 10;` outside a macro creates the macro variable in the closest enclosing scope, which is the global scope (%LET page). `&cutoff` in `main.sas` resolves to it, and `&x` resolves to the `%let x` of `main.sas`.
- `%include 'macros.sas';` brings the statements of the file into the program (%INCLUDE statement, Global Statements Reference). The server resolves the quoted relative path against the directory of the document and reports a document link to it.
- `if ... then do; ... end;` is a DO group. `y = (1 + 2;` lacks a closing parenthesis and is the deliberate syntax error.

### 7.1 Expected values written by hand

The parity tests of section 8 are the main oracle. These values are derived by hand from the fixtures and from the LSP behaviour that `tests/protocol.rs` already checks on the same constructs. The specification agent could not run the server, so a test agent that finds a difference between a value here and the LSP response reports it to the specification agent instead of changing either.

Positions are written as `line:character` and given as UTF-16 then UTF-8 where they differ.

| Request | Expected |
| --- | --- |
| `sas_diagnostics` of `main.sas` | exactly one diagnostic, `severity` 1, `range.start` `10:12` |
| `sas_diagnostics` of `macros.sas` | `[]` |
| `sas_code_actions` on `main.sas` with the range and the array of that diagnostic | first action titled ``Insert `)` `` |
| `sas_definition` in `main.sas` at `8:12` UTF-16 or `8:15` UTF-8, inside `REPORT` | one location in `macros.sas`, range `0:17` to `0:23` in UTF-16 and `0:20` to `0:26` in UTF-8 |
| `sas_definition` in `main.sas` at `4:13`, inside `cutoff` | one location in `macros.sas`, range `3:15` to `3:21` in UTF-16 and `3:18` to `3:24` in UTF-8 |
| `sas_definition` in `main.sas` at `1:15` UTF-16 or `1:18` UTF-8, on `x` | one location in `main.sas` on line 1 starting at character 15 in UTF-16 and 18 in UTF-8 |
| `sas_references` with `include_declaration` true at the same `REPORT` position | four locations, in this order, `macros.sas` lines 0, 2 and 5 then `main.sas` line 8. The ranges on lines 2 and 5 of `macros.sas` are `2:6` to `2:12` and `5:3` to `5:9` in both encodings |
| `sas_rename` at the same position with `new_name` `Summary` | `changes` with three edits for `macros.sas` and one for `main.sas`, each with `newText` `Summary` |
| `sas_rename` with `new_name` `1bad` | `isError: true` |
| `sas_prepare_rename` at `3:0` of `main.sas`, white space before `set` | `isError: true` with text `There is no symbol at the cursor.` |
| `sas_document_links` of `main.sas` | one link, range `0:26` to `0:36` in UTF-16 and `0:27` to `0:37` in UTF-8, `target` the URI of `macros.sas` |
| `sas_inlay_hints` of `main.sas` over `0:0` to `12:0` | a hint with label `ds:` at `8:18` in UTF-16 and `8:21` in UTF-8 |
| `sas_prepare_call_hierarchy` at the same `REPORT` position | one item with `name` `%Report` and `uri` of `macros.sas` |
| `sas_incoming_calls` with that item | two calls, one from `%Wrapper` in `macros.sas` with `fromRanges` `[5:3 to 5:9]` and one from the item named `main.sas` |
| `sas_outgoing_calls` with the `%Wrapper` item | one call to `%Report` |
| `sas_workspace_symbols` with `query` `REPORT` | contains a symbol named `%Report` |
| `sas_semantic_tokens` then `sas_semantic_tokens_delta` with its `resultId` and no change on disk | the delta result has `"edits": []` |
| `sas_folding_ranges` of `main.sas` | not empty |

## 8. Proof

### 8.1 Driving the MCP server in tests

`tests/mcp_parity.rs` and `tests/mcp_behaviour.rs` start the executable `env!("CARGO_BIN_EXE_sas-language-server")` with `--mcp --root <temporary directory>`, writes request lines to its standard input and reads response lines from its standard output. Every line of standard output parses as a JSON-RPC response. The tests close standard input at the end and expect exit code 0 within 10 seconds.

### 8.2 Parity with the LSP server

For every tool and in both encodings, for positions inside the document, `structuredContent.result` equals the `result` of the LSP response for the same request, and an `isError` text from an LSP error equals the LSP error `message`.

The LSP reference session runs `Server::serve` on `lsp_server::Connection::memory()` as `tests/protocol.rs` does.

- `initialize` carries `workspaceFolders` with the root, `initializationOptions` with the same settings as `SAS_LANGUAGE_SERVER_SETTINGS` or none, `capabilities.window.workDoneProgress` true, and `capabilities.general.positionEncodings` `["utf-8"]` for the UTF-8 session and no `general` for the UTF-16 session.
- The session waits for the `$/progress` end of indexing.
- It sends `textDocument/didOpen` for each fixture file that the MCP session has loaded through a `file` or `item` argument, with the text of the file, the language ID `sas` and the URI of section 4.2, in the order in which the MCP session first loaded them.
- It sends the same sequence of requests as the MCP session. The semantic token result IDs then agree.
- For `sas_diagnostics` the reference is the `diagnostics` array of the last `textDocument/publishDiagnostics` notification for the URI after the didOpen notifications and the end of indexing.

Section 6 covers positions outside the document, where the MCP server answers with an error and the LSP server clamps. Values are compared as parsed JSON. Two results are compared without regard to order because the LSP server builds them from a hash map of files. These are the items of `sas_completion`, compared after sorting by their serialised JSON, and the symbols of `sas_workspace_symbols`, compared the same way. The fixtures define each name once, so the other results do not depend on that order.

### 8.3 Other required tests

- The 25 `sas_*` tool names of `tools/list --legacy-tools` equal the table of section 3.2, and every `inputSchema` has `"type": "object"`.
- The coverage guard serialises `Server::capabilities(Encoding::Utf16)` to JSON. For every key that ends with `Provider` and is not null, a hand-written map in the test names the tools of that provider, and the test fails for a key that the map does not contain or whose tools are missing from `tools/list`. The map is `hoverProvider` to `sas_hover`, `completionProvider` to `sas_completion`, `signatureHelpProvider` to `sas_signature_help`, `definitionProvider` to `sas_definition`, `referencesProvider` to `sas_references`, `documentHighlightProvider` to `sas_document_highlight`, `documentSymbolProvider` to `sas_document_symbols`, `documentLinkProvider` to `sas_document_links`, `workspaceSymbolProvider` to `sas_workspace_symbols`, `codeActionProvider` to `sas_code_actions`, `documentFormattingProvider` to `sas_format_document`, `documentRangeFormattingProvider` to `sas_format_range`, `documentOnTypeFormattingProvider` to `sas_format_on_type`, `renameProvider` to `sas_rename`, `foldingRangeProvider` to `sas_folding_ranges`, `selectionRangeProvider` to `sas_selection_ranges`, `callHierarchyProvider` to `sas_prepare_call_hierarchy`, `sas_incoming_calls` and `sas_outgoing_calls`, `inlayHintProvider` to `sas_inlay_hints`, and `semanticTokensProvider` to `sas_semantic_tokens`. The guard also requires `sas_semantic_tokens_delta` when `semanticTokensProvider.full.delta` is true, `sas_semantic_tokens_range` when `semanticTokensProvider.range` is true, and `sas_prepare_rename` when `renameProvider.prepareProvider` is true. `sas_diagnostics` is required unconditionally.
- Cross-file refresh. After a definition call in `main.sas`, the test inserts a line `* moved;` at the start of `macros.sas` and calls `sas_definition` at the same position again. The location moves down by one line.
- Cross-file refresh of an open document. The test first calls `sas_document_symbols` on `macros.sas`, so that it is open, and then repeats the previous test. The location moves down by one line.
- A new file. The test writes a third file `extra.sas` containing `%report(x)` into the root after the first call. `sas_references` on `REPORT` then contains a location in `extra.sas`.
- A file outside the root. An absolute path, a relative path with `..`, a `file:` URI, a percent-encoded `%2e%2e` and a path through a junction or symbolic link give the error of section 4.2, with the same text whether the file exists or not.
- A relative `file` and a `file:` URI give the same result as the absolute path.
- No file changes, as in section 3.5.
- Every row of section 6.
- `initialize` with each accepted version echoes it, and with `1999-01-01` answers `2025-11-25`. `ping` returns `{}`. `server/discover` returns -32601. A notification produces no output line.

## 9. Registration

### 9.1 VS Code and GitHub Copilot

The minimum VS Code version is 1.101.0. `registerMcpServerDefinitionProvider` and `McpStdioServerDefinition` are absent from `index.d.ts` of `@types/vscode` 1.100.0 and present in 1.101.0. The constructor in 1.101.0 is the following, and it is unchanged in 1.150.0.

```ts
constructor(label: string, command: string, args?: string[], env?: Record<string, string | number | null>, version?: string);
```

The class also has a writable `cwd?: Uri`. The registration function is `vscode.lm.registerMcpServerDefinitionProvider(id: string, provider: McpServerDefinitionProvider): Disposable`, and the provider has `provideMcpServerDefinitions(token)` and an optional `onDidChangeMcpServerDefinitions: Event<void>`.

Changes to `editors/vscode/package.json`.

- `engines.vscode` becomes `^1.101.0` and the dev dependency `@types/vscode` becomes `~1.101.0`.
- `contributes.mcpServerDefinitionProviders` is `[{"id": "sasLanguageServer.mcp", "label": "SAS language server"}]`. The VS Code guide states that the ID "should match the one used in the implementation".
- `activationEvents` contains `onMcpCollection:sasLanguageServer.mcp`. VS Code describes this event in `extensionsRegistry.ts` as "An activation event emitted whenever a tool from the MCP server is requested". In the current VS Code source, `mcpConfiguration.ts` builds the event as `onMcpCollection:` followed by the contributed `id` and generates it from the `mcpServerDefinitionProviders` contribution, so the explicit entry is redundant there. It is kept because the published activation events page does not list the event and the source does not show since which version the generation exists.
- A new setting `sasLanguageServer.lsp.enabled`, boolean, default `true`, described as "Starts the language server for the editor. The MCP server for agents is registered whether or not this setting is on."

Behaviour of the extension.

- `activate` registers the provider with the ID `sasLanguageServer.mcp` before it starts the language client, and whatever the value of `sasLanguageServer.lsp.enabled`. A failure to start the language client does not affect the registration.
- `provideMcpServerDefinitions` returns exactly one `McpStdioServerDefinition`.
  - `label` is `SAS language server`.
  - `command` is the executable that the language client uses, resolved in the same order. That order is `sasLanguageServer.path`, then the executable in the `server` directory of the extension, then `sas-language-server` on the PATH.
  - `args` is `["--mcp"]` followed by `"--root", <fsPath>` for each workspace folder whose URI scheme is `file`, in folder order.
- A window without a workspace folder of scheme `file` gets an empty array from `provideMcpServerDefinitions`. The definition sets no `cwd`, and the working directory of the extension host is not documented, so a server without a root could walk an unknown directory tree.
  - `env` has `SAS_LANGUAGE_SERVER_LOG` set to `sasLanguageServer.log` and `SAS_LANGUAGE_SERVER_SETTINGS` set to the JSON text of `{"autocall": ..., "macroVariables": ..., "procedures": ..., "procedureOptions": ..., "diagnostics": ...}` from the same settings that the language client sends as initialization options.
  - `version` is the version of the extension.
- `onDidChangeMcpServerDefinitions` fires when the workspace folders change, and after a configuration change under `sasLanguageServer` when the definitions that `provideMcpServerDefinitions` would now return differ from the definitions it returned before. A change of only `sasLanguageServer.lsp.enabled` or `sasLanguageServer.trace.server` therefore fires nothing, and one edit that changes `sasLanguageServer.lsp.enabled` together with a setting of the definition fires the event.
- `sasLanguageServer.lsp.enabled` controls only the language client. When it is false at activation, no language client starts. When it changes to false the client stops, and when it changes to true the client starts. The change does not fire `onDidChangeMcpServerDefinitions` and does not change the definition. The restart command starts no client while the setting is false.

Test surface. VS Code 1.101 has no API that lists the registered providers, so the controller that `activate` returns exposes two methods that the tests call.

- `isMcpProviderRegistered(): boolean` returns true after the registration call returned a disposable.
- `onDidChangeMcpServerDefinitions: vscode.Event<void>` is the event that the provider gives to VS Code, so a test can count its firings.
- `mcpServerDefinitions(): vscode.McpStdioServerDefinition[]` returns what the registered provider returns.

The test instance gets one workspace folder. The directory `editors/vscode/test-workspace` contains `main.sas` with the text `%put hello;` and a line break, and `.vscode-test.mjs` names it in its `workspaceFolder` option. Expectations of `npm test` follow.

- After activation `isMcpProviderRegistered()` is true and `mcpServerDefinitions()` has one definition with label `SAS language server`, `args` `["--mcp", "--root", <fsPath of test-workspace>]` and `command` equal to the included executable `server/sas-language-server` (with `.exe` on Windows) of the extension.
- With `sasLanguageServer.path` set to `/nonexistent/sas-language-server`, the command of the definition is that path.
- With `sasLanguageServer.lsp.enabled` false, after a restart, `isRunning()` is false, `isMcpProviderRegistered()` is true and `mcpServerDefinitions()` returns a definition equal in label, command, args and env to the one before. Setting it back to true makes `isRunning()` true and leaves the definition unchanged.
- `env.SAS_LANGUAGE_SERVER_SETTINGS` parses as JSON with the keys `autocall`, `macroVariables`, `procedures`, `procedureOptions` and `diagnostics`.
- The tests restore every setting they change.

The VS Code guide says that extension definitions "can be forwarded to Copilot sessions" and that registration "requires a connected editor and its extension host". The guide does not name Copilot agent mode. Reachability in Copilot is therefore proven by a manual transcript, not assumed.

### 9.2 Claude Code

The repository root gets `.mcp.json`.

```json
{ "mcpServers": { "sas": { "type": "stdio", "command": "sas-language-server", "args": ["--mcp"] } } }
```

Claude Code reads project servers from `.mcp.json` at the project root and asks for approval before it uses them in interactive sessions. `claude -p` loads them without asking. The command must be on the PATH, for example after `cargo install --path .`. The root is the working directory in which Claude Code starts the server. That it is the project directory is checked by the transcript. Claude Code warns at 10,000 tokens of tool output and limits it to 25,000 tokens by default (`MAX_MCP_OUTPUT_TOKENS`), which large semantic token results can reach.

### 9.3 Codex CLI

The repository gets `.codex/config.toml`.

```toml
[mcp_servers.sas]
command = "sas-language-server"
args = ["--mcp"]
```

The Codex documentation states that MCP servers can be scoped "to a project with `.codex/config.toml` (trusted projects only)". The user-level alternative is the same table in `~/.codex/config.toml`, which `README.md` shows. The default `startup_timeout_sec` is 10 and the default `tool_timeout_sec` is 60. The first tool call indexes the roots and must finish within the tool timeout.

### 9.4 Antigravity

The repository gets `.agents/mcp_config.json`.

```json
{ "mcpServers": { "sas": { "command": "sas-language-server", "args": ["--mcp"] } } }
```

The Antigravity documentation names `<workspace>/.agents/mcp_config.json` for the workspace and `~/.gemini/config/mcp_config.json` for all projects. It does not say whether MCP server definition providers of VS Code extensions reach its agent. That is recorded in the matrix after a test in Antigravity.

## 10. Matrix

`README.md` gets a table with one row per capability of section 3.2, 25 rows, and one column per agent, Copilot in VS Code, Claude Code, Codex CLI and Antigravity. That is 100 cells.

- A cell is "yes" when an end-to-end transcript in `docs/agent-mode/transcripts/` shows the agent calling that tool and receiving a result that is not `isError`. A registration test alone does not make a cell "yes".
- A cell is "pending" when nothing in the documentation of the agent prevents the call but no transcript exists yet.
- A cell is "blocked" when the documentation of the agent prevents the call. A blocked cell names the vendor documentation link and the exact limitation, quoted or described in one sentence.
- The transcripts contain at least one cross-file rename and one diagnostics call per agent. Claude Code runs as `claude -p --strict-mcp-config --mcp-config .mcp.json`. Copilot in VS Code has no headless mode, so its transcript comes from a manual run.

## Settled questions

- The values in section 7.1 match the LSP server in both encodings. `lsp_responses_match_the_hand_written_values` in `tests/mcp_parity.rs` checks them.
- Claude Code, Codex and Antigravity start the stdio server in the directory of the session, so the configuration files need no `--root`. The URIs of the transcripts are all in the fixture folder.
- The existing extension tests pass with the `test-workspace` folder.

## Open questions

- Completion and workspace symbol order depend on hash map order in the LSP server. Section 8.2 compares them without order. Making the order deterministic would change LSP behaviour and is outside this change.
- The VS Code version since which `onMcpCollection` is generated from the contribution is not documented. The explicit activation event makes the question irrelevant.
- Whether the Antigravity IDE gives the MCP server definition of a VS Code extension to its agent is not documented and is not tested.
