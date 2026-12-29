# Study mode specification

This specification describes how the server checks SDTM, ADaM and TLF programs against the specification workbooks of a clinical study and against a catalogue of macros whose source is not in the workspace. Test agents write tests from this file and from `docs/validation/CONTRACT.md` alone. The source code of the change is not read.

The goal is that a coding agent that writes a study program calls a few tools at fixed moments and gets findings that are correct. Every rule below therefore prefers silence to a guess: a rule is not reported where the program text does not decide the answer.

## References

| Topic | Source |
| --- | --- |
| Define-XML 2.1 data types (`text`, `integer`, `float`, `date`, `datetime`, `time`) | CDISC Define-XML Specification Version 2.1, section 4.3.2 `ItemDef` `DataType` |
| ADaM variable metadata | CDISC ADaMIG v1.1, section 3 |
| SAS names and letter case | SAS 9.4 Language Reference Concepts, "Rules for Words and Names in the SAS Language" |
| Data set options KEEP=, DROP=, RENAME=, WHERE= | SAS 9.4 Data Set Options: Reference |
| KEEP, LABEL, LENGTH, ATTRIB, FORMAT statements | SAS 9.4 DATA Step Statements: Reference |
| WHERE expression operators | SAS 9.4 Language Reference Concepts, "WHERE-Expression Processing" |
| Macro parameters | SAS 9.4 Macro Language Reference, `%MACRO` statement |

## 1. The specification workbook

A study has one workbook for SDTM and one for ADaM. Both are `.xlsx` files with the same layout. The server reads these sheets and ignores the others.

| Sheet | Columns that are read |
| --- | --- |
| `Dataset Metadata` | `Dataset Name`, `Dataset Label`, `Dataset Structure`, `Class of Dataset` |
| `Variable Metadata` | `Dataset Name`, `Parameter Identifier`, `Variable Name`, `Variable Position`, `Key / Unused Variable`, `Sort Variables`, `Variable Label`, `Variable Type`, `Length`, `Display Format`, `Codelist`, `Source / Derivation / Comment`, `Comments / Mapping instructions` |
| `Codelist` | `Codelist Name`, `Code`, `Decode` |
| `Methods and Comments` | `Method Name`, `OID`, `Description` |

- The first row of a sheet is its header. A column is found by its header, not by its place. A header is compared after taking its first line (the text before the first line break), removing white space at both ends, joining runs of white space into one space, and lowering the letter case. `Key / Unused Variable \n(1/NOT USED/...)` is therefore the column `key / unused variable`. A header whose first line starts with the name of a column and goes on with ` (` matches it too, so `Source / Derivation / Comment\n(presented in define.xml)` and `Source / Derivation / Comment (presented in define.xml)` both match.
- A cell that holds a formula is read as the value that the workbook saved for it. An empty cell, and a cell whose text is empty after removing white space, has no value. A number that is whole is written without a decimal point, so `1.0` is `1`.
- A workbook without the sheet `Variable Metadata`, or whose `Variable Metadata` has no `Dataset Name` or `Variable Name` column, is unusable. The error names the file and the missing sheet or column. A missing other sheet or column gives no error. Its information is empty.
- A row of `Variable Metadata` without a dataset name or a variable name is skipped.
- Dataset names and variable names are compared without letter case and stored in upper case.
- A row whose `Key / Unused Variable` is `NOT USED`, compared without letter case, describes a variable that the dataset does not have. It is kept in the metadata with `"unused": true` and counts as absent for every rule.
- A variable can have several rows in one dataset, one for each `Parameter Identifier` (value level metadata such as `~WHERE PARAMCD ~EQ X`). The variable is the first of its rows. The `Parameter Identifier` of every row is kept. A variable is unused only when all its rows are unused.
- The SAS type of a variable is `num` for the types `integer` and `float`, and `char` for `text`, `date`, `datetime`, `time` and every other value, compared without letter case. A type that is empty gives no type, and the rules that need a type skip the variable.
- The length is a whole number of bytes when the `Length` cell holds one. Any other value, such as `~ASDATA`, gives no length.
- The display format is the `Display Format` text with a trailing `.` removed and in upper case, such as `DATE9` or `8.2`. A message and `scaffold_dataset` write it with a `.` added when it holds no `.`, as `DATE9.` and `8.2`.
- The codelist of a variable of dataset D with name V is found in this order, and the first one that the `Codelist` sheet has with at least one code is taken.
  1. the text of the `Codelist` cell of one of its rows,
  2. the codelist named `D.V`,
  3. the codelist named `V`.
  A codelist that has no code in the `Codelist` sheet, such as an external dictionary `~EXTERNAL:MedDRA`, gives no codelist. When the rows of one variable name different codelists in the `Codelist` cell, the codes of all of them form its codelist. Codelist names are compared without letter case. Codes are compared exactly, after removing white space at the end. Codes and decodes are stored with the white space at their end removed.
- Workbooks are named in the setting `specWorkbooks` (section 4). Several workbooks are merged. A dataset that two workbooks define is taken from the first one that defines it.
- A workbook is read again when its modification time or size changes. Otherwise the server keeps what it read.

## 2. Datasets of a program

Rules of section 3 need the datasets that a program reads and the datasets that it writes.

- A data set reference is a name in a DATA statement, in SET, MERGE, UPDATE or MODIFY, in an option of a PROC statement, and after FROM and JOIN or in CREATE TABLE of PROC SQL. The options of a PROC statement that name a data set that the step reads are `data=`, `base=`, `compare=` and `cntlin=`. Those that name a data set that it writes are `out=`, `outest=`, `outstat=`, `outcov=`, `outmodel=`, `outp=`, `outs=`, `dupout=` and `cntlout=`. The statements inside a procedure step are read for the same options, such as `out=` of the TABLES statement of PROC FREQ, except in PROC DATASETS and PROC COPY, whose statements, such as APPEND, name no data set reference. Other options, such as `inest=`, name no data set reference.
- `&name` and `&name.` in a data set name are replaced by the value of `%LET name = value;` when the file has exactly one `%LET` of `name` (compared without case) and that `%LET` is outside any `%MACRO` definition, and its value is one SAS name or a two-level name without `&` or `%`. A name that still holds `&` or `%` after this is not resolved and names no dataset. So does a name that a macro reference is written directly before or after, without white space, such as `adxx%suffix`.
- The member of a reference is the part after the dot of a two-level name and the whole name of a one-level name. The libref of a one-level name is `WORK`.
- A **spec reference** is a reference that the program reads (not a DATA statement output, `out=`, or CREATE TABLE) whose libref is not `WORK`, `SASHELP` or `SASUSER`, whose member is a dataset of the merged workbooks, and whose libref is one of the `librefs` of the workbook that defines the dataset when that workbook gives `librefs` (section 4).
- A **target** of a program is a dataset of the workbooks that the program writes: the member of a DATA statement output, of `out=`, or of CREATE TABLE, with any libref. A WORK data set is not a target when the program also reads the same member through a spec reference, because it is then a copy of an input, as in `data adsl; set adam.adsl; run;`. The `dataset` argument of `validate_sas` and `diagnose`, when given, is the only target. It is checked in the DATA steps that write a data set of that name. When nothing in the program writes a data set of that name, neither a DATA statement, nor `out=`, nor CREATE TABLE, the last DATA step that writes a data set stands for the target, as in a program that writes the dataset under another name. When CREATE TABLE or `out=` writes it, no DATA step stands for it. A program whose writes name no dataset of the workbooks and that has no `dataset` argument has no target.

## 3. Rules

SAS040 to SAS044 run when `specWorkbooks` names at least one usable workbook and `diagnostics.spec` is true. SAS033 runs when `macroCatalogs` names at least one usable catalogue, whatever `specWorkbooks` and `diagnostics.spec` are. All of them run on SAS files only. Positions follow `docs/validation/CONTRACT.md`. A rule skips a statement, data set option or SQL clause that holds `&` or `%` in the part it checks, unless a step says otherwise. Macro code is a `&` directly followed by a letter, `_` or another `&`, or a `%` directly followed by a letter or `_`, outside single quotation marks. A `&` or `%` that is not so followed, as in the label `"Change (%)"` or `"Signs & Symptoms"`, is no macro code, and a `&` that stands alone is the operator AND in every expression that a rule reads. Where a rule or step says that a text holds `&` or `%`, it means that the text holds macro code. The clauses of a PROC SQL query are its select list, FROM, WHERE, GROUP BY, HAVING and ORDER BY, and the ON condition of each join. A name that a macro reference is written directly before or after, without white space, is skipped. The rules are not exhaustive. A construct that the server does not read, such as a comparison it does not find, gives no finding, and such a miss is a known limit, not a false finding. A subquery belongs to the clause that holds it, so a clause that holds macro code is skipped with its subqueries. A comparison is found when the variable or `alias.V` and the constant are each bounded by a token that does not extend them: a comparison operator, arithmetic or concatenation operator, a `(` of a function call or a `.` of a name part extends an operand, and any other token or the start or end of the clause bounds it. In PROC SQL, the column modifiers `label=`, `format=`, `informat=`, `length=` and `transcode=` bound a select item and are no comparison. The data set options in parentheses after a table name are no comparison either, except the expression of `where=`. An UPDATE, INSERT or ALTER TABLE statement that holds macro code is skipped as a whole. The data set options of an input apply in the order of SAS, KEEP= and DROP=, then RENAME=, then WHERE=, so the variables of `WHERE=` are checked under the old names of RENAME=. A column of a PROC SQL alias that RENAME= of its table gives a new name is not checked under either name, and when that RENAME= holds macro code or a name list, no column of the alias is checked. A RENAME= that holds a name literal, such as `'flag'n`, is treated like one that holds macro code, so its new names are unknown and no column of the alias, and no variable of the step that reads the input, is checked against a codelist. A format or informat in `WHERE=`, such as `date9.`, is no variable, and neither is the alignment `-L`, `-R` or `-C` written after it, as in `put(adt, best12.-L)`. The new name that RENAME= gives a column is not checked against the variable of that name in the workbook, even when DROP= removed the old variable of that name, as in `clin.dm(drop=flag rename=(result=flag))`. The parenthesized group after the table name of CREATE TABLE or CREATE VIEW is skipped as a whole when it holds macro code. A PROC SQL query whose FROM clause holds a join in parentheses that is not a subquery, as in `from (clin.ae as b join clin.dm as a on b.id = a.id)`, gives no SAS040 or SAS041 finding for its `alias.column` and `table.column` names, because the server does not resolve the tables of such a group. The arguments of a macro call and the parameters of a `%MACRO` statement are split at the commas outside quotation marks and outside parentheses. Brackets and braces do not nest, so `%str([)` is one complete argument. A comment between `%STR` or `%NRSTR` and its `(` is ignored. In the arguments of a macro call and the parameters of a `%MACRO` statement, `%'`, `%"`, `%(`, `%)` and `%%` inside `%STR(...)` or `%NRSTR(...)` open or close nothing. The arguments of a function call outside macro code keep nesting brackets and braces, as in `a[i, j]`. A DATA step with several outputs is checked against each output that is a target, and the statements of the step apply to every output. SAS042, SAS043 and SAS044 check a variable of the step under the name that a RENAME statement of the step or the `RENAME=` option of the output gives it, because SAS renames variables when it writes the output and applies KEEP before RENAME. Their messages name the new name. A RENAME statement of the step or a `RENAME=` option of the output that holds `&`, `%`, a name literal such as `'flag'n`, or a name list with `-`, `--` or `:` leaves the names of the output unknown, and SAS042, SAS043 and SAS044 give no finding for that output. Each rule reports one finding for each name or constant at its position. The message names the dataset and the variable in upper case.

| ID | Severity | Finding |
| --- | --- | --- |
| SAS033 | warning | Call of a macro of a catalogue (section 5) that gives no value for a parameter that the catalogue marks `required`. A parameter is given by `name=` (compared without case), or by position when the catalogue marks it `positional` and the call has an argument without `=` at its place. A parameter given as `name=` with an empty value gives no value. Not reported when an argument of the call is only `&name` or `%name(...)` without `=`, because it can expand into several arguments, nor when a file of the workspace or the autocall folders defines the macro. Comments between the macro name and `(` are ignored. One finding for each missing parameter, at the `%` of the call. |
| SAS040 | warning | A variable that a spec reference names and that its dataset does not have, or has only as unused. The names are those of the data set options `KEEP=`, `DROP=`, the old names of `RENAME=`, and the variables of `WHERE=` of the reference, and in PROC SQL the `alias.column` and `table.column` names whose alias or table is a spec reference of the same query. The table names of `CREATE TABLE`, `CREATE VIEW` and `INSERT INTO` are not column names. The variables of a `WHERE=` expression are its names outside quotation marks that are not followed by `(`, are not one of the operators and keywords `AND OR NOT IN EQ NE GT LT GE LE LIKE BETWEEN IS NULL MISSING CONTAINS SAME ALSO`, and do not follow a `.` or start with a digit. A name list with `-`, `--` or `:` is skipped. Reported at the name, and for `alias.column` at the column after the dot. |
| SAS041 | warning | A quoted constant that is compared with, or assigned to, a variable whose codelist does not hold it. The comparisons are `=`, `EQ`, `^=`, `~=`, `¬=`, `NE` and `IN (...)` / `NOT IN (...)`, with the variable alone on the other side, written as `V` or `alias.V`. In a DATA step, `object.attribute`, such as `h.num_items` of a hash object, is no variable and is not checked, because the DATA step has no table aliases. The assignments are `V = "constant";` statements in a DATA step and `"constant" as V` in a PROC SQL select list. The codelist of V is the union of the codelists of V in the targets of the program and in the datasets of its spec references. A variable that none of these datasets gives a codelist is not checked. A constant that the `Source / Derivation / Comment` or `Comments / Mapping instructions` text of V in one of these datasets holds in double or single quotation marks is accepted. A `'` after a letter or digit is an apostrophe and opens no quoted text. The quoted texts are read from left to right, each from an opening mark to the next mark of the same kind, so the text between two quoted values is not one. Such a constant is accepted because the workbook names it as a value. A comparison that selects records to remove is not checked, because its values are those that the data must not hold: the operators `^=`, `~=`, `¬=`, `NE` and `NOT IN`, a comparison inside `NOT (...)`, `^(...)` or `~(...)`, and a comparison in the condition of an IF-THEN statement whose action is DELETE or holds `&` or `%`, because macro code can expand to DELETE. A constant that holds `&` or `%` is not checked. A constant that is empty after removing white space at the end is not checked. Reported at the opening quotation mark of the constant. The message names the variable. |
| SAS042 | warning | In a DATA step whose output is a target, or in the `KEEP=` option of a target in a DATA statement, a name of a KEEP statement or `KEEP=` option that the target does not have, or has only as unused. A KEEP list that holds `&`, `%`, `:`, `-` or `--` is skipped. Reported at the name. |
| SAS043 | warning | The same KEEP list leaves out variables that the target has and that are not unused. One finding at the KEEP keyword, whose message lists the missing names in the order of the workbook, at most 20 and then `and N more`. Not reported when the step has two or more KEEP lists for the target, or when the KEEP list holds `&`, `%`, `:`, `-` or `--`. |
| SAS044 | warning | An attribute that a DATA step whose output is a target gives a variable of the target and that differs from the workbook: a label of a LABEL statement or of `LABEL=` in ATTRIB that is not equal to `Variable Label` after removing white space at the end; a length of a LENGTH statement or of `LENGTH=` in ATTRIB whose `$` does not agree with the SAS type, or whose number differs from a whole `Length`; a format of a FORMAT statement or of `FORMAT=` in ATTRIB that differs, without letter case and without the trailing `.`, from a `Display Format` that is not empty. One finding for each attribute, at the start of the value: the opening quotation mark of a label, the `$` or first digit of a length, the first character of a format. |

A target that is a one-level name such as `data adxx;` is a target too, so a program that builds its output in `WORK` is checked in the same way as one that writes it to a library.

SAS040 to SAS044 run in the LSP diagnostics, `check`, `validate_sas` and `diagnose` alike, because they read only the program and the workbooks.

## 4. Settings

Three settings are added to those of `README.md`. The MCP server and `check` read them from `SAS_LANGUAGE_SERVER_SETTINGS`, and the language server from its initialization options and configuration, as for the other settings.

| Setting | Default | Meaning |
| --- | --- | --- |
| `specWorkbooks` | `[]` | The specification workbooks. Each item is a path, or an object `{"path": "...", "librefs": ["adam", "analysis"]}`. A relative path is resolved against the first workspace root. `librefs`, compared without case, limits the spec references of the datasets of that workbook to those librefs. |
| `macroCatalogs` | `[]` | The macro catalogues of section 5. A relative path is resolved against the first workspace root. |
| `diagnostics.spec` | `true` | Runs SAS040 to SAS044. |

A path of these settings may be outside the workspace roots, as the `autocall` folders may. A workbook or catalogue that cannot be read or is unusable gives no findings of the rules that need it, writes a warning to standard error once for each change of the file, and is named in the `not_checked` member of the result of `spec_lookup`. It never makes `check` exit with code 2.

## 5. Macro catalogue

A macro catalogue describes macros whose source is not in the workspace, such as a company library of standard macros. It is a JSON file.

```json
{
  "schema": 1,
  "macros": [
    {
      "name": "mxTrimLen",
      "description": "Trim the length of character variables.",
      "parameters": [
        { "name": "dataIn", "required": true, "description": "Input data set." },
        { "name": "excludeVars", "default": "" },
        { "name": "selectType", "default": "ABORT", "values": ["E", "ERROR", "ABORT"] }
      ],
      "creates": [ { "prefix_parameter": "codeOutPrefix" }, { "name": "_sortvar_" } ]
    }
  ]
}
```

- `schema` is 1. Another value, a file that is not JSON, or a macro without a `name` makes the file unusable, and the error names the file.
- `name` is compared without letter case. When two catalogues, or one catalogue twice, describe a macro, the first description is used.
- A parameter has `name` and may have `required` (default false), `positional` (default false), `default`, `values` and `description`. Positional parameters come first in their list, as in a `%MACRO` statement.
- `creates` lists the global macro variables that a call of the macro defines. `{"name": "x"}` defines `x`. `{"prefix_parameter": "p"}` defines every name that starts with the value of `p` in the call, or with the `default` of `p` when the call does not give `p`. A value that holds `&` or `%`, or that is empty, defines nothing.
- A catalogue macro is a known macro: SAS026 is not reported for its calls. SAS027 is reported for a keyword argument that is not one of its parameters, unless a definition in the workspace or the autocall folders also defines the macro, in which case the rules of the definitions apply. SAS033 is reported as in section 3. A call of a catalogue macro anywhere in the workspace defines the macro variables of `creates` for SAS006, in the same way as a call of a workspace macro does.
- Hover on a call of a catalogue macro shows its signature in the form `%name(param=default, ...)`, where a parameter without a default is written `param=`, and its description. Signature help shows the parameters. Completion after `%` offers catalogue macros.

`python scripts/build_macro_catalog.py <markdown folder> <output.json>` writes a catalogue from a folder of Markdown files, one per macro, that each have a level 1 heading with the macro name and a `## Parameters` table with the columns `Parameter`, `Description`, `Acceptable Values` and `Default Value`. A `Default Value` of `REQUIRED` marks the parameter required and gives no default. `Acceptable Values` becomes `values` only when it is a list of upper case words separated by `|` or `, ` that all match `^[A-Z][A-Z0-9_]*$`. `\|` in a table cell is a `|`. The description of a macro is the first paragraph under a `## Purpose` heading when the file has one, and otherwise the first paragraph after the level 1 heading. The script needs only the Python 3 standard library. The catalogue that it writes from a private library is not committed.

## 6. Agent tools

`tools/list` holds 11 tools: the 8 of `docs/validation/CONTRACT.md` and these 3. Positions are 1-based as for the other agent tools.

### 6.1 `spec_lookup`

Arguments: `dataset` (string, optional), `variables` (array of strings, optional), `spec` (string or array of strings, optional).

- `spec` names workbooks to read instead of the setting `specWorkbooks`. Each path follows the path rules of the contract, so it must be inside a workspace root. Without `spec`, the setting is used. An empty `spec` array names no workbook, and the setting is not used. Without both, the call fails with `No specification workbook: set specWorkbooks or pass spec.`
- Without `dataset` the result lists the datasets: `{"datasets": [{"name", "label", "structure", "class", "variables": n}], "not_checked": [...]}` in the order of the workbooks and of their `Dataset Metadata` sheets, followed by datasets that only `Variable Metadata` names, in the order of their first row. `n` counts the variables that are not unused.
- With `dataset` (compared without case) the result is:

```json
{
  "dataset": "ADXX", "label": "...", "structure": "...", "class": "...",
  "keys": ["STUDYID", "USUBJID", "PARAMCD"],
  "variables": [
    { "name": "PARAMCD", "label": "Parameter Code", "type": "char", "length": 8, "format": null,
      "codelist": "ADXX.PARAMCD", "derivation": "...", "mapping": "...", "parameters": ["*ALL*"] }
  ],
  "codelists": { "ADXX.PARAMCD": [ { "code": "MARKA", "decode": "Marker A" } ] },
  "methods": [ { "oid": "...", "name": "...", "description": "..." } ],
  "not_checked": []
}
```

  - `variables` holds the variables that are not unused, in the order of `Variable Position`, then of their rows. `type`, `length`, `format` and `codelist` are null when the workbook gives none. When the rows of a variable name several codelists, `codelist` is their names in the order of the rows, joined by `, `. `derivation` is the text of `Source / Derivation / Comment` and `mapping` of `Comments / Mapping instructions`, joined over the rows of the variable with a line break when they differ, or null.
  - `keys` are the variables with a `Sort Variables` number, in the order of that number.
  - `codelists` holds every codelist of the listed variables.
  - `methods` holds the methods of the `Methods and Comments` sheet whose `OID` or `Method Name` occurs, compared without case, in the `derivation` or `mapping` of a listed variable.
  - With `variables`, only those variables are listed, in the order given, and a name that the dataset does not have is listed as `{"name": "X", "missing": true}`.
- An unknown dataset fails with `Unknown dataset: X. Datasets: A, B, ...` (all names, in the order above). X is the given name in upper case, and so is the `name` of a missing variable.

### 6.2 `scaffold_dataset`

Arguments: `dataset` (string, required), `spec` as in 6.1, `output` (string, optional, the name of the output data set, default the dataset name in lower case).

The result is `{"code": "<SAS text>"}`. The text is a DATA step that a program completes:

```sas
data adxx;
    attrib
        STUDYID length=$20 label="Study Identifier"
        ADT label="Analysis Date" format=date9.
        ...
    ;
    /* derivations */
    keep STUDYID ... ;
run;
```

- One ATTRIB line for each variable that is not unused, in the order of 6.1. `length=` is `$n` for a char variable with a whole length, `n` for a num variable with a whole length up to 8, and left out otherwise. `label=` is the label in double quotation marks, with each `"` doubled, and left out when there is none. `format=` is the display format written as in section 1, and is left out when there is none.
- The KEEP statement names the same variables. Lines are at most 100 characters, and a list that is longer goes on in the next line indented by 8 spaces.
- The text passes `validate_sas` without errors, and SAS042, SAS043 and SAS044 give no finding for it with the same workbook.

### 6.3 `macro_lookup`

Arguments: `name` (string, required).

The result is `{"name", "source": "catalog" | "workspace", "file": <relative path or null, null for a catalogue macro>, "line": <1-based or null, null for a catalogue macro>, "description": text or null, "parameters": [{"name", "required", "positional", "default", "values", "description"}]}`. `default`, `values` and `description` are null when absent. A macro of the workspace or the autocall folders comes first, with `file`, `line` and `description` null when its file is outside the workspace roots, with its parameters from its `%MACRO` statement (`required` false, `positional` for the parameters without `=`, `default` its default text) and its leading comment as description. Otherwise the catalogue description is used. An unknown name fails with `Unknown macro: X.` and lists at most 10 known names that start with the same three letters, compared without case.

### 6.4 `validate_sas` and `diagnose`

Both take `dataset` (string, optional), the target of section 2. The result is unchanged otherwise.

### 6.5 When an agent calls the tools

The `instructions` of `initialize` and the descriptions of the tools state this order, so that an agent calls each tool once at its moment and never reads a whole workbook:

1. Before it writes a dataset program: `spec_lookup` without `dataset` once per session, then `spec_lookup` with the dataset, then `scaffold_dataset`.
2. Before it calls a macro that it has not called before in the session: `macro_lookup`.
3. After each edit of a program: `validate_sas` with the file, and the `dataset` when the program writes it under another name.
4. Before it reports the work as done: `diagnose` without `file`.

## 7. Evaluation

### 7.1 Committed tests

The committed tests use synthetic data only. A test builds its workbook at run time with the dev-dependency `rust_xlsxwriter`, including a `Variable Position` cell that is a formula with a saved result. No workbook, program, catalogue or text of a real study is committed, and no test names a real sponsor, study, drug or person.

### 7.2 Study evaluation

`tests/study_eval.rs` runs when the environment variable `SAS_STUDY_EVAL` names a JSON file, and passes with a note on standard error when it does not.

```json
{
  "root": "C:/studies/abc",
  "programs": ["adam/qc_adxx.sas", "..."],
  "exclude": ["pool/"],
  "settings": { "specWorkbooks": ["..."], "macroCatalogs": ["..."] },
  "known": [ { "file": "adam/qc_adxx.sas", "line": 120, "rule": "SAS028" } ]
}
```

- **Clean run.** `check --format json` runs on every program with the settings. Every error and warning that is not in `known` is a false finding and fails the test.
- **Seeded run.** For each program the test makes mutants, one defect each, keeps the line count and checks each mutant as a sibling of its program:
  - `spec_variable`: a name of a `KEEP=`, `DROP=` or `WHERE=` option of a spec reference with its last letter replaced (expects SAS040 on that line),
  - `codelist_value`: a quoted constant that SAS041 would check and that the codelist holds, with one letter changed (expects SAS041),
  - `catalog_keyword`: a keyword argument of a catalogue macro call with a letter changed (expects SAS027),
  - `catalog_required`: a required keyword argument of a catalogue macro call removed with its `=` and value, when the call keeps other arguments (expects SAS033).
  A seed is only made where a conforming server must report it: the dataset, the libref and the workbook follow section 2, the constant follows every condition of SAS041, and the macro comes from a usable catalogue. A mutant is detected when a finding of the expected rule is on its anchor line or up to two lines below it. The anchor is the mutated line, and for `catalog_required` the line of the `%` of the call. At most one finding counts as the detection of a seed.
  A mutant is the program with one edit, written next to the program in a copy of the whole `root` folder with every file in it, so includes and other workspace files stay the same. The new findings of a mutant are those that the clean program does not have, compared by rule, message and position, where positions after the edit on the same line move with the edit.
- **Report.** The test writes `target/study-eval.json` with every finding, every seed and the timings, and prints per program the false findings, and per class the seeds, the detected seeds and the recall. It asserts no false findings, a recall of at least 0.95 for each class with 5 or more seeds, and a precision of 1.0 over the seeded findings: a new finding of a mutant other than the expected one is counted against precision.
- **Timing.** The test measures with the release binary, when `target/release` has one, the time of `check` per program and the time of a `spec_lookup` call with a dataset through `--mcp`, warm (after a first call), and prints the median and the maximum. It also prints the bytes of the workbooks and of each `spec_lookup` result, so that the cost of a lookup can be compared with reading the workbook. It asserts nothing about time.
- The evaluation file, its results and the study material stay outside git. `target/` is ignored.
