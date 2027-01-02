# Options of the PROC statement and signatures of functions

This file is the specification of SAS034, of the option table behind it and of the function signatures that come from the same source. [CONTRACT.md](CONTRACT.md) lists the rule with the others, and [EVAL.md](EVAL.md) describes how it is measured.

SAS stops a procedure with `ERROR 22-322` or `ERROR 202-322` when the PROC statement holds an option that the procedure does not have. SAS034 reports such a name before the program runs.

## Sources

- Base SAS 9.4 Procedures Guide, SAS/STAT, ODS Graphics and ODS documentation at [documentation.sas.com](https://documentation.sas.com/doc/en/pgmsascdc/9.4_3.5/proc/titlepage.htm). The syntax section of each procedure lists the options of its PROC statement.
- SAS Note [1566](https://support.sas.com/kb/1/566.html) for `NODUPRECS` and `NODUP` of PROC SORT.
- The [SAS extension for VS Code](https://github.com/sassoftware/vscode-sas-extension) at commit `fbb748e7cb5ef5a1dac5ed440f0a2ea2bce4d8fb`, folder `server/pubsdata`, Apache License 2.0, SAS Institute Inc. It describes SAS Viya and lacks options of SAS 9.4, such as `NOWD` and `HEADLINE` of PROC REPORT.
- Language Server Protocol 3.17, [Diagnostic](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/#diagnostic), [signature help](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/#textDocument_signatureHelp), [hover](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/#textDocument_hover) and [completion](https://microsoft.github.io/language-server-protocol/specifications/lsp/3.17/specification/#textDocument_completion).

## SAS034

### The finding

`proc print data=sashelp.class zzbogus=1; run;` gives one finding.

| Field | Value |
|---|---|
| rule | `SAS034` |
| severity | `warning` (LSP severity 2) |
| range | the option name only, here `zzbogus`, with `line` 1, `column` 31, `end_line` 1 and `end_column` 38 in `check` and `validate_sas` |
| message | `PROC PRINT has no option zzbogus`, with the procedure name in upper case and the option name as the program writes it |
| hint | `Correct the option name, or add it to the procedureOptions setting when SAS accepts it.` |

The finding has no quick fix. `check`, the hooks of `check`, `validate_sas`, `diagnose` and the published diagnostics of the language server all report it. It applies to SAS files only, in open code and in macro definitions alike.

### The procedures that are checked

`append`, `compare`, `contents`, `corr`, `datasets`, `format`, `freq`, `genmod`, `glm`, `lifetest`, `logistic`, `means`, `mixed`, `phreg`, `print`, `printto`, `rank`, `reg`, `report`, `sgpanel`, `sgplot`, `sgrender`, `sort`, `summary`, `tabulate`, `transpose` and `univariate`. These 27 have the flag `reviewed` in the option table. The options of every other procedure are not checked, such as `proc sql _method;` and `proc ttest data=a zzbogus=1;`. An unknown procedure gives SAS013 and no SAS034, as `proc notaproc x=1;` does.

### The names that are checked

The PROC statement ends at its `;`. Only names directly in the statement are checked.

1. An **option with a value** is a name followed by `=`, or by a group and `=`, as `style(report)={width=100%}` and `formchar(1,2)='|-'`. The name is checked and the value is not. `zzbogus=&x`, `zzbogus=(a b)`, `zzbogus(report)={width=1}` and `zzbogus = 1` give SAS034 for `zzbogus`.
2. A **bare name** is a word without `=`, as `noobs`. A group after it is not checked, so `zzbogus(x)` gives SAS034 for `zzbogus` alone.

Names that the grammar treats as keywords, `data`, `out`, `base`, `outest`, `outstat` and `dupout`, are checked like the others. `proc means data=a out=b;` gives SAS034 for `out`, because PROC MEANS writes data sets with its OUTPUT statement.

Values, data set options in parentheses, quoted strings, numbers, name literals, options after a `/` of the PROC statement and the options of other statements are not checked.

### When a name is known

A name is known when one of these holds. Letter case does not matter.

- The option table has it for the procedure, as an option or as an alias. Whether the table gives the option a value does not matter, so `noobs=1` and a bare `split` are not reported.
- It has three letters or more and an option or alias of the procedure starts with it, as `desc` for `DESCENDING`. `proc print data=a no;` gives SAS034 for `no`, which has two letters.
- The setting `procedureOptions` has it for the procedure. The setting gives whole names, so it does not make abbreviations known.

### When an unknown name is not reported

- The name holds `&` or `%`, as `zz&x=1`, `&x.zz=1` and `zzbogus%sysfunc(x)=1`.
- A bare name follows macro code that is a part of the statement of its own, because the macro code can end with the start of a value. This is a macro variable or a macro call between the options, an option whose name holds `&` or `%`, and a `%IF` or `%DO` in the statement, as in `&opts zzbogus`, `%opts(x=1) zzbogus` and `&a=b zzbogus`. It applies to every bare name up to the end of the statement. An option with a value is still reported there, as in `&opts zzbogus=1`. A macro variable or a macro call in the value of an option is not such macro code, also when it is the end of a range or a later item of a list, so `data=&ds zzbogus`, `timelist=0 to &last zzbogus`, `timelist=1,&last zzbogus`, `out=&lib..b zzbogus` and `data=%ds() zzbogus` are reported. A quoted string is not macro code either, whatever it holds, so `'foo%'=1 zzbogus` and `"foo&x"=1 zzbogus` are reported for `zzbogus`.
- A bare name starts directly after an option with a value, a number or a string, without white space or a comment between them. It is the rest of a value that the grammar splits, as `G` in `sortsize=25G`. A comment between them does not silence the name, so `noprint/* c */zzbogus` and `zzbogus/* c */` are reported. `sortsize=25 G` is reported for `G`.
- A bare `to` or `by` is followed by a number, by a macro variable or by a macro call, with or without a sign before it. It belongs to a list such as `timelist=0 to 20 by 2` of PROC LIFETEST and `ridge=0 to 0.1 by 0.01` of PROC REG.
- A bare name is next to an operator other than `/`, such as `,`, `*` or `:`. White space between them does not matter, so `zzbogus * zzother` is not reported.
- A bare name comes after a reported name, and no known name and no option with a value stands between them. It can belong to the reported name. `zzone=a b c` and `zzone zztwo` give one finding, for `zzone`, and `zzone noobs zztwo` gives two. This does not apply to an option with a value, so `zzone zztwo=1` gives two findings.
- The name is in a macro comment, which starts with `%*` and ends with a semicolon. SAS removes the comment, but the grammar reads its words as names of the PROC statement and ends the statement at the semicolon. The names from `%*` on are not checked, and the names before it are checked as if the statement ended there. `proc print data=a %* show the first rows; noobs; run;` gives no SAS034, and `proc print data=a zzbogus %* note; run;` is reported for `zzbogus`. An option after the comment is not checked.
- The statement holds a syntax error or a missing token, or is inside a syntax error. This includes a syntax error that the words of a macro comment cause, such as a `)` without a `(`, and the names before the comment are then not checked either.

`proc sort data=a by x;` has lost a semicolon. It gives SAS034 for `by` and not for `x`, in addition to SAS010.

### Settings

| Setting | Default | Meaning |
|---|---|---|
| `procedureOptions` | `{}` | an object from procedure names to lists of option names that SAS034 accepts, such as `{ "print": ["zzbogus"] }`. Procedure and option names are compared without letter case, and a `=` at the end of an option name is ignored |
| `diagnostics.procedureOptions` | `true` | `false` turns SAS034 off. SAS013 does not depend on it |

The VS Code extension declares `sasLanguageServer.procedures`, `sasLanguageServer.procedureOptions` and `sasLanguageServer.diagnostics.procedureOptions` with these defaults, and `[]` for `procedures`. It forwards `procedures`, `procedureOptions` and `diagnostics` to the language server and to the MCP server with the other settings of the server.

## SAS013

A procedure is known when the curated list of the server, the option table or the setting `procedures` has it. PROC DOWNLOAD, PROC BART and PROC GAMMOD are in the option table and give no SAS013. A procedure of the option table that is not in the curated list is accepted but gets no hover text.

## Programs

| Program | SAS034 |
|---|---|
| `proc sort data=a dedup; by x; run;` | `dedup` |
| `proc means data=a groupby=sex; run;` | `groupby` |
| `proc means data=a out=b; run;` | `out` |
| `proc print data=a zzbogus=&x; run;` | `zzbogus` |
| `PROC PRINT DATA=A ZZBOGUS=1; RUN;` | `ZZBOGUS`, with `PROC PRINT has no option ZZBOGUS` |
| `proc print data=a &opts zzbogus=1; run;` | `zzbogus` |
| `proc print data=&ds zzbogus; run;` | `zzbogus` |
| `proc freq data=a noprint/* c */zzbogus; run;` | `zzbogus` |
| `proc print data=a zzone noobs zztwo; run;` | `zzone` and `zztwo` |
| `proc report data=a nowd headline headskip style(report)={width=100%}; run;` | none |
| `proc sort data=a noduprecs; by x; run;` | none |
| `proc sort data=a sortsize=25G nodupkey; by x; run;` | none |
| `proc means data=a n mean std sum p25; run;` | none |
| `proc lifetest data=a timelist=0 to 20 by 2 notable; time t*c(0); run;` | none |
| `proc reg data=a ridge=0 to 0.1 by 0.01 outest=b; model y=x; run;` | none |
| `proc print data=a &opts; run;` and `proc print data=a &opts zzbogus; run;` | none |
| `proc logistic data=a desc; model y=x; run;` | none |
| `proc print data=a; var x / zzbogus; run;` | none |
| `proc sql _method; quit;` | none |
| `proc notaproc x=1; run;` | none, one SAS013 |

Text outside ASCII before the name, in a string or a comment, moves the range by its UTF-16 code units in `check`, in `validate_sas` and in a language server session with `utf-16` positions, and by its UTF-8 bytes in a session with `utf-8` positions. `proc print data=a split='é😀' zzbogus=1; run;` has a range from the 0-based character 30 to 37 in UTF-16 and from 33 to 40 in UTF-8.

## The option table

`data/procedures/options.json` is generated and committed. The executable includes it, and no build step uses the network or a file outside the repository.

```json
{
  "source": {
    "url": "https://github.com/sassoftware/vscode-sas-extension",
    "commit": "fbb748e7cb5ef5a1dac5ed440f0a2ea2bce4d8fb",
    "path": "server/pubsdata/Procedures/en",
    "licence": "Apache-2.0",
    "copyright": "SAS Institute Inc.",
    "changes": "..."
  },
  "procedures": {
    "append": { "reviewed": true, "options": ["appendver", "base", "..."] },
    "arima": { "reviewed": false, "options": ["..."] }
  }
}
```

- `procedures` has one entry for each procedure of the source folder but the DATA step, whose file is `DATA.json`. The keys are lower case and in alphabetical order.
- `options` holds the options of the PROC statement and their aliases in one list, in lower case without `=`, without duplicates and in alphabetical order. A source name that lists several names with commas gives each of them. The text from the first `=`, `(` or `{` is left out, so `BOUNDARYADJ(ALPHA)=` gives `boundaryadj`. What is then not a SAS name is a placeholder and not an option, such as `statistic-keyword`. A SAS name holds letters, digits and underscores and does not start with a digit.
- The entries of the supplement, also the tolerated ones, are added to the lists of their procedures.
- `changes` says in one sentence what was taken and what was changed. The file holds no description text of SAS.

`data/procedures/sas94.json` is the supplement. It is written by hand and holds the options of SAS 9.4 that the source lacks for the 27 reviewed procedures.

```json
{
  "procedures": {
    "report": {
      "pages": [{ "url": "https://...", "read": "complete" }],
      "options": [{ "names": ["nowindows", "nowd"], "source": "https://..." }],
      "tolerated": [{ "names": ["..."], "reason": "..." }]
    }
  }
}
```

- Each of the 27 procedures has an entry. `pages` names the official pages that were read for the PROC statement, with `complete` or `partial` for how much of its option list could be read.
- `options` holds options and aliases that an official SAS page describes, each with the address of that page.
- `tolerated` holds options that programs use and that no official page confirms, each with the reason.
- Names are lower case without `=`.

`python scripts/build_procedure_options.py <checkout of the extension>` writes `options.json` from the local checkout and the supplement. It uses the Python standard library only, and the same input gives the same bytes on every operating system. It fails when a reviewed procedure has no entry in the source or in the supplement, or when an entry of `options` has no source.

`THIRD_PARTY_NOTICES.md` names the source, its commit, SAS Institute Inc., the Apache License 2.0 and what was changed. Each release archive holds the executable, `LICENSE` and `THIRD_PARTY_NOTICES.md` and nothing else, and the package of the extension takes in `LICENSE` and `THIRD_PARTY_NOTICES.md` from the folder of the extension. `vsce` adds `.txt` to a licence file without a file extension, so the `.vsix` file holds them as `extension/LICENSE.txt` and `extension/THIRD_PARTY_NOTICES.md`.

## Signatures of functions

The server knows the 530 functions of `server/pubsdata/Functions/en/base.json` of the same commit that its own list lacks, in addition to that list. They have a name and, where the syntax text gives them reliably, parameters. They have no description, because the text of SAS is not copied.

- **Signature help** in a call of such a function gives its signature and the active parameter, as for the functions of the list. The label has the form of the list, as `SUBSTR(string, position <, length>)`. A parameter that can be repeated is one parameter that ends with `...`, and it stays active for every further argument. Optional parameters at the end are nested, also when the source writes each in brackets of its own. A function without parameters has `()`.
- **Hover** on the name shows the signature in a `sas` code block.
- **Completion** offers the name in lower case as a function with the insert text `name($0)` and the signature as detail.
- A function with several forms, or whose syntax text cannot be read reliably, has its name only. Hover then shows the name in upper case without parentheses in a `sas` code block, the detail of completion is the same name, and signature help gives no signature.
- At least 400 of the 530 functions have parameters or `()`. A signature holds the name, parameter names of letters, digits, `_` and `-` with an optional `(s)` or `...` after them, and the characters `(`, `)`, `,`, `<`, `>` and space, with the brackets in pairs. It holds no markup of the source.
- A function that PROC FCMP of the workspace defines under the same name keeps its own signature in signature help and is offered once in completion, with its own signature. A variable of the program with such a name is still offered as a variable next to the function. The name in a call, also of a CALL routine or of a method of an object, and the name after FUNCTION or SUBROUTINE in PROC FCMP are not variables, so completion offers no variable for them.
- A name before parentheses that is no built-in function, none of these functions, no PROC FCMP function of the workspace and no module that `START` defines can be an array, so completion still offers it as a variable.
- The name of a PROC IML module after `START`, `FINISH`, `CALL` or `RUN` and in `MODULE=` of `STORE`, `LOAD` and `REMOVE` is not a variable. This holds where the grammar reads the statement as one of PROC IML. A `RUN` directly after `PROC IML;`, `START`, `DO;`, `THEN` or `ELSE`, and a `RUN` with arguments of a module that no `START` defines, can still give a variable.
- No rule uses the functions. A call of an unknown function gives no finding.

| Call | Signature |
|---|---|
| `ipmt(` | `IPMT(rate, period, number-of-periods, principal-amount <, future-amount <, type>>)` |
| `anyupper(` | `ANYUPPER(string <, start>)` |
| `roundz(` | `ROUNDZ(argument <, rounding-unit>)` |
| `prxparen(` | `PRXPAREN(regular-expression-id)` |
| `whichc(` | `WHICHC(string, value...)` |
| `allcomb(` | `ALLCOMB(count, k, variable...)` |
| `pmt(` | `PMT(rate, number-of-periods, principal-amount <, future-amount <, type>>)` |
| `fopen(` | `FOPEN(fileref <, open-mode <, record-length <, record-format>>>)` |
| `iqr(` | `IQR(value...)` |
| `geomean(` | `GEOMEAN(argument...)` |
| `sysmsg(` | `SYSMSG()` |
| `gitfn_pull(` | none, and hover shows `GITFN_PULL` |
| `setlocale(`, `avg(` | none, and hover shows `SETLOCALE` and `AVG` |
