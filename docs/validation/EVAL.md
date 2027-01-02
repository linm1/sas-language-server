# Accuracy eval, external sweep and latency benchmark

These measure the offline validator of [CONTRACT.md](CONTRACT.md) from outside. They were written from the contract and
the SAS 9.4 documentation by an author who did not write the rules, and they use only the compiled binary.

SAS was not run. The study in `tests/clinical` is valid SAS 9.4 by review, not by execution, and the same holds for the
claim that each seed is an error.

## Run

```
cargo +1.90.0 test --test clinical_eval -- --nocapture
cargo +1.90.0 test --test clinical_eval seeds_are -- --nocapture    # seed counts only, needs no `check`
cargo +1.90.0 build --release
python scripts/bench_validate.py <baseline binary> <new binary> <workspace dir> <target file>
```

- `clinical_eval` writes `target/clinical-eval.json`: every seed with its class, file, line, anchors, mutated line, new
  findings and whether it was detected.
- `external_sweep` (part of the same test file, not ignored) runs `check --fail-on error` on every `.sas` file under
  `tests/fixtures/grammar`, which are the 22 committed probe programs and, when it is checked out, the external corpus.
  `TREE_SITTER_SAS_DIR` names a tree-sitter-sas repository whose `test/fixtures` is swept instead. It asserts exit code
  0 or 1, the JSON shape, that every file is listed and that no file is truncated. When the external corpus is checked
  out, it also asserts at least 350 external files. It prints the number of files and asserts nothing about findings;
  audit `target/external-sweep.json`, which holds the file, line, column and message of each finding.
- The benchmark needs Python 3, standard library only. Build both binaries with `--release`. The baseline is a build
  from before the validator. The target file is relative to the workspace or absolute inside it. It reports median and
  p95 (nearest rank; with 5 cold runs, p95 is the slowest run). Cold MCP time runs from process start to the first
  result.

## Corpus

`tests/clinical` is a synthetic study "XYZ-101": `setup.sas`, `formats.sas`, `run_all.sas`, `macros/`, `sdtm/`, `adam/`
and `tlf/`. Programs are run from the study root. No real subject data exists. `tests/seeds` holds hand-written seeded
programs, one defect each, marked `/*@class*/` on the defect line.

## Scoring

- Mutations keep the number of lines, so a mutated file is compared with its clean original by rule and line. Only
  `error` and `warning` findings count. One seed per mutated file.
- A finding matches a seed when its rule is accepted and its line is in `[anchor, anchor + 2]`. A class with no accepted
  rule (a gap of the contract) is matched by any error or warning there.
- The first anchor is the defect line. Some classes have further anchors where the same defect may rightly be reported:
  a removed `%mend`, `%end` or `end` (the place of the closer, and for `%end` also the `%mend`, for `end` the `run;`);
  a missing `;` before `by` in PROC SORT (the PROC line, SAS010); a missing `;` of the PROC statement of a reviewed
  procedure (the first word of the next statement, SAS034, which is then a name on the PROC statement); a removed `BY` of a merge (each `first.`/`last.` use, SAS021); a misspelled keyword (the line of the call). The test
  prints how many seeds were detected only through a further anchor.
- Precision: new findings that match an anchor of their seed, over all new findings. A cascade far from the defect
  counts against precision.
- "Covered" means the accepted set of the seed is not empty. A site is a gap when the contract lets the rule skip it:
  a step holding a macro call, `%IF` or `%DO` (for `sort_without_by`, `merge_without_by`, `first_last_not_in_by` and
  `data_do_without_end`). For `merge_without_by` and `first_last_not_in_by` a step is not a gap when its only macro code is calls of corpus macros
  whose bodies hold no word `by`, no `%include` and no call of a macro other than those of SAS, and whose arguments
  hold no `&`, `%` or word `by`, because the contract does not let SAS021 and SAS022 skip such a step.
  An `undefined_macro_var` seed is a gap when its clean file has a SAS001, SAS002, SAS003 or SAS008 finding (the files
  of `KNOWN_GRAMMAR_GAPS`), because the contract does not report SAS006 in such a file.
- Mutants of files that define macros replace the file and are checked alone, so the workspace keeps one definition of
  each macro. Other mutants are siblings of their original in a copy of the study.
- The static classes are scored in two groups. The syntax classes (`missing_semicolon`, `unbalanced_paren`,
  `unbalanced_quote`) depend on where the grammar recovers from the error, so they measure the grammar as much as the
  rules. Every other static class is a rule class.
- Asserted for the rule classes: precision >= 0.98 and recall on covered seeds >= 0.95. The same recall is asserted
  for the rule classes without `unknown_proc_option`, so that its many seeds do not hide a loss of another rule.
- SAS034 is also scored alone, so that the other rules cannot hide it. Its precision is the new SAS034 findings that
  match an anchor that accepts SAS034, over all new SAS034 findings of the seeds of every class. Its recall is the
  detected covered seeds of `unknown_proc_option`, over all covered seeds of that class. A seed of this class counts
  as detected only when a SAS034 finding has exactly the range of the invented name, which is its line, column, end
  line and end column, and a SAS034 finding with another range matches nothing there. Asserted: precision >= 0.98,
  recall >= 0.95 and at least 100 PROC statements of `tests/clinical` with a seed.
- Asserted for the syntax classes: recall >= 0.90 and precision >= 0.75. These floors stop a regression.
- Asserted for the clean study: no error or warning except the findings listed in `KNOWN_GRAMMAR_GAPS` of
  `tests/clinical_eval.rs`. Each of them is valid SAS that the grammar does not parse, and each needs a change in
  tree-sitter-sas. A new finding on a clean file fails the test.
- Asserted for the clean study by `clinical_clean_study_has_no_undefined_macro_variable_or_macro`: no SAS006 and no
  SAS026 finding at any severity. 33 macro variables of the study are created by a corpus macro from a parameter, as
  `%m_count(data=adam.adsl, mvar=n1);` and `%m_trtmeta(prefix=bign);`, and the calls define them.

SAS031 and SAS032 have no class in the catalogue. Their reported and silent programs are in `tests/semantic_rules.rs`.

## Catalogue

Static: decidable from the source text. Runtime: needs the data or a SAS session.

| Class | Kind | Mutation | Accepted rules |
|---|---|---|---|
| missing_semicolon | static | drop `;` of a step-ending `run`/`quit` before a global or step statement, between two assignments, or of a `proc` statement before `by`/`var`/`tables`/`column` | SAS001, SAS002 (PROC SORT before BY: also SAS010 at the PROC; reviewed procedure: also SAS034 with the exact range of the first word of the next statement) |
| unbalanced_paren | static | drop the first `)` of each statement | SAS001, SAS002 |
| unbalanced_quote | static | drop the closing quote of each string | SAS001, SAS002, SAS008 |
| missing_run_before_use | static | drop `run;` of a step whose CALL SYMPUTX variable is used before the next step; gap when `%if`, `%do` or a macro call joins the step | SAS020 |
| macro_without_mend | static | drop each `%mend` | SAS003, SAS002, SAS001 |
| mend_name_mismatch | static | rename the name of each `%mend` | SAS004 |
| macro_do_without_end | static | drop each `%end` | SAS002, SAS001 |
| end_without_do | static | double each `%end` | SAS011, SAS002, SAS001 |
| nested_open_if | static | nest an `%if` in each open-code block | SAS012 |
| open_then_not_do | static | open code: remove `%do` and its `%end` | SAS012 |
| open_iterative_do | static | open code: turn `%do` into an iterative `%do`; hand-written `%while`, `%until`, bare `%do` | SAS012 |
| misspelled_proc | static | swap two letters of each procedure name | SAS013 |
| unknown_proc_option | static | insert ` zzbogus=1` directly before the `;` of each PROC statement of a procedure that SAS034 checks, and ` zzbogus` in a second seed. The second seed is a gap when the statement has macro code outside the values of its options, because the contract does not report a bare name after such code. Hand-written seeds add names at the start of the options, in upper case and after text outside ASCII. Anchor at the invented name | SAS034 |
| sort_without_by | static | drop the BY of each PROC SORT | SAS010 |
| merge_without_by | static | drop the BY of each merge step | SAS022 (SAS021 at the `first.`/`last.` uses) |
| first_last_not_in_by | static | rename each `first.x`/`last.x`; drop the BY of a step that uses them without a merge | SAS021 |
| symputx_same_step | static | reference the created variable in the same step | SAS020 |
| amp_in_single_quotes | static | single-quote each string holding `&var`; gap when no variable in it is defined in the source | SAS025 |
| ods_not_closed | static | drop the last close of a destination opened with FILE=; anchor at the open | SAS023 |
| include_missing_file | static | misspell each literal `%include` path | SAS024 |
| misspelled_keyword_param | static | misspell each keyword of each call of a corpus macro | SAS027 |
| undefined_macro_var | static | misspell a defined `&var`, once per statement | SAS006 |
| undefined_macro_call | static | misspell each macro call | SAS026 |
| goto_missing_label | static | misspell each `goto`/`link` target | SAS005 |
| data_do_without_end | static | drop each `end` of `do`/`select` | SAS002, SAS001 |
| misspelled_function | static | misspell each function call | none |
| identical_branches | static | replace the ELSE action of a DATA step IF-THEN/ELSE by its THEN action, when both are one statement on one line, neither is a DO group or an IF statement and neither holds `&` or `%`. Anchor at the `else` | SAS028 |
| first_assignment_truncation | static | after the DATA statement, on its line, insert `if 0 then v = "x";` for each variable `v` that a later statement assigns a quoted constant of two or more characters, when the step has no macro code, no LENGTH= option and no LENGTH, ATTRIB, FORMAT, INFORMAT, ARRAY, RETAIN or INPUT statement naming `v`, `v` is not on the DATA statement and no double-quoted constant assigned to `v` holds `&` or `%`. Anchor at each longer constant. The corpus has few such steps, so hand-written seeds add the rest | SAS029 |
| lookalike_character | static | insert U+200B, U+2060, U+FEFF or U+202E after the first character of the first string of each step that has two or more characters, no quote, `&` or `%`, no suffix, and is not in a statement with a path, `%`, `&`, ODS or SYMPUT/SYMGET. Hand-written seeds for characters outside strings, which are also syntax errors | SAS030, SAS001, SAS002 |
| misspelled_variable | runtime | misspell the first name of each `keep` | none |
| missing_input_dataset | runtime | misspell each permanent input data set | none |
| type_mismatch | runtime | compare a character value with a number | none |
| by_not_sorted | runtime | swap the first two BY variables of a sort | none |
| many_to_many_merge | runtime | drop `nodupkey` | none |
| duplicate_transpose_id | runtime | drop a BY variable of PROC TRANSPOSE | none |
| length_truncation | runtime | shorten a character length of 8 or more to 2 | none |

The seeding reads the corpus with its own small reader (`tests/seeding/source.rs`), written for the style of this corpus
only.
