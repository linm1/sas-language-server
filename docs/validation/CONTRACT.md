# Offline validation contract

This file fixes the interface of the offline validator before the code exists, so the rules and the tests are written by different agents against the same contract. A change to this file is a decision of the lead and is made before the code that depends on it.

## Positions

Every new tool and the `check` command use 1-based lines and 1-based columns. A column counts UTF-16 code units, which is one per character for ASCII text. The 25 earlier `sas_*` MCP tools keep 0-based positions.

## Rule IDs

Every finding has a rule ID, a severity (`error`, `warning`, `info`, `hint`), a message and a hint that says how to fix it. LSP diagnostics carry the rule ID in `code`.

| ID | Severity | Finding |
|---|---|---|
| SAS001 | error | Syntax error (an ERROR node of the tree). |
| SAS002 | error | Missing token (a MISSING node), such as `;`, `)` or `%end`. |
| SAS003 | error | `%MACRO` without `%MEND`. |
| SAS004 | warning | `%MEND` names a different macro. |
| SAS005 | warning | GOTO or LINK label not defined in the DATA step. |
| SAS006 | warning | Macro variable not defined in the workspace. A call of a workspace macro in any file defines the macro variables that the macro creates from a parameter `p` with `%LET &p`, `%GLOBAL &p`, `INTO :&p` or a double-quoted first argument of CALL SYMPUT, SYMPUTX or SYMPUTN. The call defines the variable that the value of `p` names when the target is `&p` alone and the value is one SAS name. A double-quoted `"&p"` in CALL SYMPUT, SYMPUTX or SYMPUTN is `&p` alone only when only white space follows its closing quotation mark before the next `,` or `)`. It defines every variable whose name starts with the leading SAS name of the value when the target adds text to `&p` or the name is followed by `&` or `%`. The default value of `p` counts when the call does not give `p`. A value that starts with `&` or `%` defines nothing, and so does a parameter that a `%LOCAL` statement names as `&p` alone. A `%LOCAL` name that only starts with `&p`, as `&p._tmp`, changes nothing. SAS006 is not reported in a document that has a SAS001, SAS002, SAS003 or SAS008 finding, because the error can hide the definitions that follow it. Other files of the workspace still report it. |
| SAS007 | hint | `%LOCAL` macro variable not used. |
| SAS008 | error | Possible unbalanced quotation mark: in a file with a syntax error, a quoted string over several lines that holds a `;` and a later line that starts with a step or statement keyword, such as `run`, `quit`, `data`, `proc`, `%macro`, `%mend`, `%let`, `set`, `if` or `end`. |
| SAS010 | error | PROC SORT with neither a BY nor a KEY statement. |
| SAS011 | error | `%END` without an open `%DO`. |
| SAS012 | error | Macro statement not valid in open code (outside `%MACRO`): a nested open-code `%IF`; a `%THEN` or `%ELSE` action that is not a `%DO` block; a `%DO` block that is not the action of `%THEN` or `%ELSE`; an iterative `%DO`, `%DO %WHILE` or `%DO %UNTIL`. Rules of SAS 9.4M5 and later. |
| SAS013 | warning | Procedure name that SAS does not have (curated list; names from the `procedures` setting count as known). |
| SAS020 | warning | `&name` in the same DATA step that creates `name` with CALL SYMPUT or CALL SYMPUTX. The reference resolves when the step compiles, before the CALL runs. |
| SAS021 | warning | `FIRST.x` or `LAST.x` where `x` is not a variable of the step's BY statement, or the step has no BY statement. |
| SAS022 | warning | MERGE of two or more data sets (a data set list such as `d1-d3` counts as several) with no BY statement. |
| SAS023 | warning | ODS RTF, PDF, EXCEL, HTML, POWERPOINT, WORD or TAGSETS destination opened with FILE= or BODY= and not closed (`ods <dest> close;`, with the same `(id=...)` when the statement that opened it has one, or `ods _all_ close;`) later in the file. |
| SAS024 | warning | `%INCLUDE` of a quoted literal relative path without `&` or `%` that does not exist relative to the workspace root or the including file's folder. Paths outside the roots are not checked. |
| SAS025 | warning | `&name` inside a single-quoted string where `name` is a known macro variable, so SAS does not resolve it. Not reported in the arguments of SYMGET, SYMPUT, SYMPUTX, RESOLVE, CALL EXECUTE, PRX functions, `%NRSTR` or `%STR`, nor in a string that looks like generated code: a double-quoted part that holds `&`, or a `;` in text that starts with a statement or step keyword. |
| SAS026 | warning | Call of a macro that no file of the workspace or the autocall folders defines. |
| SAS027 | warning | Macro call with a keyword argument that is not a parameter of the macro, when the definitions of the workspace are all equal (name, parameters, `/ PARMBUFF`) and have no `/ PARMBUFF`. |
| SAS028 | warning | IF-THEN/ELSE statement whose THEN and ELSE actions have the same tokens after comments are removed, with letters outside quoted strings compared without case. Not reported when the ELSE action is an IF statement, an action is empty, or an action holds a macro node or a `%` or `&` followed by a letter or `_` outside single-quoted strings. |
| SAS029 | warning | Character constant cut by the length of a variable whose first occurrence in the DATA step assigns a shorter character constant. Both constants are ASCII. Not reported when the step names the variable in a LENGTH, ATTRIB, FORMAT, INFORMAT, ARRAY, RETAIN or INPUT statement, or reads, before that assignment, a data set whose variables are not known. A data set is known when the data sets from which the step or query that creates it takes variables are known and named, that step generates no statements and, as for every data set of the chain, the variable does not occur in it. A column that PROC SQL ALTER TABLE adds later is not seen, so such a data set can give a false finding. |
| SAS030 | warning | Invisible or look-alike character: curly quotation marks, en and em dashes, minus sign, no-break space, zero-width characters and direction controls outside comments, quoted strings and data lines, and zero-width characters and direction controls inside quoted strings. A byte order mark at the start of the file is not reported. |

A rule skips a step or block that contains macro calls, `%IF` or `%DO` that could generate the missing part. For SAS021 and SAS022, a macro call does not count when every definition of the macro in the workspace has a body without the word `by`, `%INCLUDE`, a call of a macro other than those of SAS (also inside double-quoted strings) a statement that starts with `&` and is not an assignment, or `%'` or `%"` anywhere, and the arguments of the call hold no `&`, `%` or word `by`. Each file reports at most 200 findings. When there are more, errors are kept before warnings and warnings before the rest, the kept findings stay in the order of their positions, and the result of the file has `"truncated": true`. `valid`, the summaries, the `errors` and `warnings` counts and the exit code of `check` count every finding.

## MCP tools

`tools/list` lists 7 tools. The 25 `sas_*` tools stay callable by name, and `--legacy-tools` lists them too.

- `validate_sas` arguments: `file` (path) or `code` (text), exactly one. With `code`: `context_file` (path) and `at_line` (1-based line of `context_file` before which `code` is inserted; without it `code` is appended after the whole file). `include_info` (boolean, default false) adds `info` and `hint` findings.
  - Result: `{"valid": bool, "summary": {"errors": n, "warnings": n, "info": n}, "findings": [Finding]}`. `valid` is true when there are no errors. `truncated` is present and true only when findings were left out.
  - With `code`, finding lines count from the first line of `code` (line 1), and only findings inside `code` are returned.
- `diagnose` arguments: `file` (optional). Without `file`, every source file of the workspace: `{"files": [{"file": relative path, "errors": n, "warnings": n, "findings": [Finding]}]}` (plus `truncated` as above), files without findings left out. A path is relative to the root that contains the file, unless an earlier root holds a file of the same relative path; then it is absolute. A relative `file` argument names the file under the first root that has it (a path with `..` names it under the first root). With `file`, the result of `validate_sas` for it.
- `find_symbol` (`query`, or `file` + `line` + `column`), `references` (`file`, `line`, `column`), `rename_edits` (`file`, `line`, `column`, `new_name`), `outline` (`file`), `explain_at` (`file`, `line`, `column`): 1-based positions in arguments and results. `references` leaves out locations in files outside the roots. `rename_edits` fails with `Cannot rename: the symbol is also defined or used in files outside the workspace roots, which the edits would leave unchanged.` when any edit would fall outside them.

Finding: `{"rule": "SAS020", "severity": "warning", "line": 12, "column": 5, "end_line": 12, "end_column": 11, "message": "...", "hint": "..."}`.

## Paths

Every path that a tool, `check` or a hook reads is inside a workspace root after resolving `..`, symbolic links and junctions. Roots come from `--root` (default: the current directory) and never from tool arguments or hook input. A path outside the roots gives the error `Path is outside the workspace roots: <path as given>`, whether the file exists or not. Autocall folders from the settings are read only for macro definitions: a file of theirs whose real path is outside the roots gives the names and signatures of its macros and nothing else, and `diagnose` and `find_symbol` list only files whose real path is inside a root. The check is made again before each read.

## `check` command

```
sas-language-server check [--root DIR]... [--format text|json] [--fail-on error|warning] [--include-info] [FILE]...
sas-language-server check --hook claude|codex|copilot|antigravity [--root DIR]...
```

- Without `--hook`: exit 0 when no finding is at or above `--fail-on` (default `warning`), 1 when one is, 2 for a usage error or a file that cannot be read.
- Text format, one line per finding: `path:line:column: severity RULE message (hint: ...)`.
- JSON format: `{"files": [{"path": "<as given>", "findings": [Finding]}], "summary": {"errors": n, "warnings": n, "info": n}}`. Every file given is listed, with or without findings, with `truncated` as above.
- `--hook` reads the hook JSON of the agent on standard input, takes the `.sas`, `.ds2` and `.casl` paths from it and checks them. It reports errors and warnings only. It never fails because of its own problems: bad input, no SAS path, a path outside the roots or a missing file all give exit 0 and no output. A hook writes nothing to standard error but the findings of `claude` and `codex`; settings that do not decode are ignored without a warning.
  - `claude`: paths from `tool_input.file_path`. Findings: exit 2 and the findings on standard error.
  - `codex`: paths from the `*** Add File:`, `*** Update File:` and `*** Move to:` lines of the patch in `tool_input` (any string field). A relative path is relative to `tool_input.workdir` below `cwd`, as far as the input has them, and otherwise to the current directory. Findings: exit 2 and the findings on standard error.
  - `copilot`: only when `toolName` or `tool_name` is an edit tool, compared without letter case: `create`, `edit`, `create_file`, `replace_string_in_file`, `multi_replace_string_in_file`, `insert_edit_into_file`, `editFiles`, `apply_patch` or `write`. Paths from `toolArgs` or `tool_input` fields `filePath`, `file_path`, `path`, those of the items of `replacements[]` and `files[]`, or the patch lines in `input`. Findings: exit 0 and `{"additionalContext": "<findings>"}` on standard output.
  - `antigravity`: paths from `toolCall.args.Path` or `toolCall.args.path`. Findings: exit 0 and `{"overwriteResult": "<result field if present>\n\n<findings>"}`; no findings: `{}`.
