//! Tests of the SAS021 and SAS022 macro exception and of SAS029, the rules that need other files of the workspace.

use lsp_types::Url;

use super::{Finding, findings};
use crate::document::Document;
use crate::language::Dialect;
use crate::text::Encoding;
use crate::workspace::Workspace;

fn parse_in(uri: &str, text: &str, encoding: Encoding) -> Document {
    Document::new(Url::parse(uri).unwrap(), Dialect::Sas, 1, text.to_string(), encoding)
}

fn parse(uri: &str, text: &str) -> Document {
    parse_in(uri, text, Encoding::Utf16)
}

/// A workspace that holds other files, as open documents when `open` is true and as files on disk otherwise.
fn workspace(others: &[&str], open: bool) -> Workspace {
    let mut workspace = Workspace::default();
    for (index, other) in others.iter().enumerate() {
        let document = parse(&format!("file:///other{index}.sas"), other);
        if open {
            workspace.open.insert(document.uri.clone(), document);
        } else {
            workspace.indexed.insert(document.uri, document.symbols);
        }
    }
    workspace
}

/// The findings of one rule in a program, with the other files on disk.
fn found_in(others: &[&str], text: &str, rule: &str) -> Vec<Finding> {
    let document = parse("file:///a.sas", text);
    findings(&workspace(others, false), &document).into_iter().filter(|finding| finding.rule == rule).collect()
}

/// The 1-based start line, start column, end line and end column of each finding.
fn spans(found: &[Finding]) -> Vec<(u32, u32, u32, u32)> {
    found
        .iter()
        .map(|f| (f.range.start.line + 1, f.range.start.character + 1, f.range.end.line + 1, f.range.end.character + 1))
        .collect()
}

fn none_in(others: &[&str], programs: &[&str], rule: &str) {
    for program in programs {
        let found = found_in(others, program, rule);
        assert!(
            found.is_empty(),
            "{rule} in {program:?} with {others:?}: {:?}",
            found.iter().map(|f| &f.message).collect::<Vec<_>>()
        );
    }
}

// SAS021 and SAS022 with a macro call whose definitions cannot write a BY statement.

const M_DT: &str = "%macro m_dt(dtc=, dt=, flg=);\n  &dt = input(&dtc, ?? yymmdd10.);\n  %if %length(&flg) > 0 %then %do;\n    &flg = \"D\";\n  %end;\n  format &dt date9.;\n%mend m_dt;\n";

const MERGE: &str = "data x;\n  merge a b;\n  %m_dt(dtc=aestdtc, dt=astdt);\nrun;\n";

const MERGE_MESSAGE: &str = "MERGE of several data sets without a BY statement joins the observations by position";

const FIRST: &str = "data y;\n  set a;\n  %m_dt(dtc=aestdtc, dt=astdt);\n  if first.usubjid then n = 0;\nrun;\n";

/// A definition of `m_dt` whose body holds a statement in place of the FORMAT statement of `M_DT`.
fn m_dt_with(statement: &str) -> String {
    M_DT.replace("format &dt date9.;", statement)
}

#[test]
fn sas022_reports_merge_when_the_macro_is_defined_in_a_file_on_disk() {
    let found = found_in(&[M_DT], MERGE, "SAS022");
    assert_eq!(spans(&found), [(2, 3, 2, 8)]);
    assert_eq!(found[0].message, MERGE_MESSAGE);
    assert!(found[0].hint.contains("MERGENOBY"), "{}", found[0].hint);
}

#[test]
fn sas022_reports_merge_when_the_macro_is_defined_in_an_open_document() {
    let document = parse("file:///a.sas", MERGE);
    let found: Vec<Finding> =
        findings(&workspace(&[M_DT], true), &document).into_iter().filter(|f| f.rule == "SAS022").collect();
    assert_eq!(spans(&found), [(2, 3, 2, 8)]);
    assert_eq!(found[0].message, MERGE_MESSAGE);
}

#[test]
fn sas022_compares_the_macro_name_without_letter_case() {
    let upper = "data x;\n  merge a b;\n  %M_DT(dtc=aestdtc, dt=astdt);\nrun;\n";
    assert_eq!(spans(&found_in(&[M_DT], upper, "SAS022")), [(2, 3, 2, 8)]);
    let definition = M_DT.replace("%macro m_dt(", "%MACRO M_Dt(").replace("%mend m_dt;", "%MEND M_Dt;");
    assert_eq!(spans(&found_in(&[&definition], MERGE, "SAS022")), [(2, 3, 2, 8)]);
}

#[test]
fn sas022_ignores_by_in_comments_and_strings_of_the_body() {
    let definition = m_dt_with("/* sorted by usubjid */ label &dt = \"Date by ISO 8601\";");
    assert_eq!(spans(&found_in(&[&definition], MERGE, "SAS022")), [(2, 3, 2, 8)]);
}

#[test]
fn sas022_has_no_finding_when_the_body_holds_by() {
    for statement in ["by usubjid;", "BY usubjid;", "by &byvars;"] {
        let definition = m_dt_with(statement);
        none_in(&[&definition], &[MERGE], "SAS022");
    }
}

#[test]
fn sas022_has_no_finding_when_the_body_includes_a_file_or_calls_another_macro() {
    for statement in ["%include 'by.sas';", "%other_macro;", "%other_macro(&dt);"] {
        let definition = m_dt_with(statement);
        none_in(&[&definition], &[MERGE], "SAS022");
    }
}

#[test]
fn sas022_has_no_finding_when_no_file_defines_the_macro() {
    none_in(&[], &[MERGE], "SAS022");
    none_in(&["%macro other(dtc=, dt=);\n  &dt = 1;\n%mend other;\n"], &[MERGE], "SAS022");
}

#[test]
fn sas022_has_no_finding_when_the_arguments_hold_an_ampersand_a_percent_sign_or_by() {
    none_in(
        &[M_DT],
        &[
            "data x;\n  merge a b;\n  %m_dt(dtc=&src, dt=astdt);\nrun;\n",
            "data x;\n  merge a b;\n  %m_dt(dtc=aestdtc, dt=astdt, flg=by);\nrun;\n",
            "data x;\n  merge a b;\n  %m_dt(dtc=aestdtc, dt=astdt, flg=BY);\nrun;\n",
            "data x;\n  merge a b;\n  %m_dt(dtc=%str(aestdtc), dt=astdt);\nrun;\n",
        ],
        "SAS022",
    );
}

#[test]
fn sas022_has_no_finding_when_a_second_definition_holds_by() {
    let second = m_dt_with("by usubjid;");
    none_in(&[M_DT, &second], &[MERGE], "SAS022");
}

#[test]
fn sas022_keeps_the_other_skips_of_the_step() {
    none_in(
        &[M_DT],
        &[
            "data x;\n  merge a b;\n  %m_dt(dtc=aestdtc, dt=astdt);\n  %if &x %then %do; by usubjid; %end;\nrun;\n",
            "data x;\n  merge a b;\n  %m_dt(dtc=aestdtc, dt=astdt);\n  %undefined_macro;\nrun;\n",
            "data x;\n  merge a b;\n  %m_dt(dtc=aestdtc, dt=astdt);\n  &bystmt;\nrun;\n",
            "data x;\n  merge a b;\n  %m_dt(dtc=aestdtc, dt=astdt);\n  %include 'by.sas';\nrun;\n",
        ],
        "SAS022",
    );
}

#[test]
fn sas021_reports_first_dot_when_the_macro_cannot_write_by() {
    let found = found_in(&[M_DT], FIRST, "SAS021");
    assert_eq!(spans(&found), [(4, 6, 4, 19)]);
    assert_eq!(found[0].message, "first.usubjid is used but the step has no BY statement");
    let upper = FIRST.replace("%m_dt(", "%M_Dt(");
    assert_eq!(spans(&found_in(&[M_DT], &upper, "SAS021")), [(4, 6, 4, 19)]);
}

#[test]
fn sas021_has_no_finding_when_the_macro_can_write_by() {
    let definition = m_dt_with("by usubjid;");
    none_in(&[&definition], &[FIRST], "SAS021");
    none_in(&[], &[FIRST], "SAS021");
    none_in(&[M_DT], &[&FIRST.replace("dtc=aestdtc", "dtc=&src")], "SAS021");
}

#[test]
fn sas005_keeps_the_skip_for_every_macro_call() {
    none_in(&[M_DT], &["data x;\n  goto nowhere;\n  %m_dt(dtc=aestdtc, dt=astdt);\nrun;\n"], "SAS005");
}

// SAS029, a character value truncated by the length of the first assignment.

const AGEGR1: &str = "data adsl;\n  if age < 65 then agegr1 = \"<65\";\n  else agegr1 = \">=65\";\n  output;\nrun;\n";

const AGEGR1_MESSAGE: &str =
    "The length of `agegr1` is 3 from its first assignment, so \">=65\" is truncated to \">=6\"";

const AGEGR1_HINT: &str =
    "Add a LENGTH statement for agegr1 before its first use, with the length of the longest value.";

#[test]
fn sas029_reports_the_longer_constant_of_a_later_assignment() {
    let found = found_in(&[], AGEGR1, "SAS029");
    assert_eq!(spans(&found), [(3, 17, 3, 23)]);
    assert_eq!(found[0].message, AGEGR1_MESSAGE);
    assert_eq!(found[0].hint, AGEGR1_HINT);
}

#[test]
fn sas029_reports_the_example_of_the_sas_documentation() {
    let found = found_in(&[], "data test;\n  if 0 then a = 'No';\n  a = 'Yes';\nrun;\n", "SAS029");
    assert_eq!(spans(&found), [(3, 7, 3, 12)]);
    assert_eq!(found[0].message, "The length of `a` is 2 from its first assignment, so \"Yes\" is truncated to \"Ye\"");
    assert_eq!(
        found[0].hint,
        "Add a LENGTH statement for a before its first use, with the length of the longest value."
    );
}

#[test]
fn sas029_compares_names_without_letter_case_and_names_the_first_spelling() {
    let text = "data adsl;\n  if age < 65 then AgeGr1 = \"<65\";\n  else AGEGR1 = \">=65\";\nrun;\n";
    let found = found_in(&[], text, "SAS029");
    assert_eq!(spans(&found), [(3, 17, 3, 23)]);
    assert_eq!(
        found[0].message,
        "The length of `AgeGr1` is 3 from its first assignment, so \">=65\" is truncated to \">=6\""
    );
    assert_eq!(
        found[0].hint,
        "Add a LENGTH statement for AgeGr1 before its first use, with the length of the longest value."
    );
}

#[test]
fn sas029_reports_each_later_constant_that_is_too_long() {
    let text = "data a;\n  x = \"ab\";\n  x = \"abc\";\n  x = \"cd\";\n  x = \"abcd\";\nrun;\n";
    let found = found_in(&[], text, "SAS029");
    assert_eq!(spans(&found), [(3, 7, 3, 12), (5, 7, 5, 13)]);
    assert_eq!(found[0].message, "The length of `x` is 2 from its first assignment, so \"abc\" is truncated to \"ab\"");
    assert_eq!(
        found[1].message,
        "The length of `x` is 2 from its first assignment, so \"abcd\" is truncated to \"ab\""
    );
}

#[test]
fn sas029_counts_a_doubled_quote_as_one_character() {
    let text = "data a;\n  x = 'it''s';\n  x = 'abcd';\n  x = 'abcde';\nrun;\n";
    let found = found_in(&[], text, "SAS029");
    assert_eq!(spans(&found), [(4, 7, 4, 14)]);
    assert_eq!(
        found[0].message,
        "The length of `x` is 4 from its first assignment, so \"abcde\" is truncated to \"abcd\""
    );
}

#[test]
fn sas029_reports_when_the_data_set_is_read_after_the_first_assignment() {
    let text = "data a;\n  x = \"ab\";\n  set dm;\n  x = \"abc\";\nrun;\n";
    assert_eq!(spans(&found_in(&[], text, "SAS029")), [(4, 7, 4, 12)]);
}

#[test]
fn sas029_reports_when_the_data_set_read_first_is_known_without_the_variable() {
    let base = "data work.base;\n  usubjid = \"01\";\n  age = 70;\nrun;\n";
    let text = "data adsl;\n  set work.base;\n  if age < 65 then agegr1 = \"<65\";\n  else agegr1 = \">=65\";\nrun;\n";
    assert_eq!(spans(&found_in(&[base], text, "SAS029")), [(4, 17, 4, 23)]);
}

#[test]
fn sas029_counts_columns_in_utf16_code_units_and_in_bytes() {
    let text = "data adsl;\n  if age < 65 then agegr1 = \"<65\";\n  /* é😀 */ else agegr1 = \">=65\";\nrun;\n";
    let found = found_in(&[], text, "SAS029");
    assert_eq!(spans(&found), [(3, 27, 3, 33)]);
    let document = parse_in("file:///a.sas", text, Encoding::Utf8);
    let found: Vec<Finding> =
        findings(&Workspace::new(Encoding::Utf8), &document).into_iter().filter(|f| f.rule == "SAS029").collect();
    assert_eq!(spans(&found), [(3, 30, 3, 36)]);
}

#[test]
fn sas029_has_no_finding_for_the_cases_of_the_specification() {
    none_in(
        &[],
        &[
            "data adsl;\n  length agegr1 $5;\n  if age < 65 then agegr1 = \"<65\";\n  else agegr1 = \">=65\";\nrun;\n",
            "data adsl;\n  set dm;\n  if age < 65 then agegr1 = \"<65\";\n  else agegr1 = \">=65\";\nrun;\n",
            "data adsl;\n  if age < 65 then agegr1 = \"<65\";\n  else agegr1 = \">=6\";\nrun;\n",
            "data adsl;\n  agegr1 = put(age, 3.);\n  agegr1 = \">=65\";\nrun;\n",
            "data adsl;\n  agegr1 = catx(\" \", a, b);\n  agegr1 = \">=65\";\nrun;\n",
            "data adsl;\n  if age < 65 then agegr1 = \"<65\";\n  else agegr1 = \"Älter\";\nrun;\n",
        ],
        "SAS029",
    );
}

#[test]
fn sas029_has_no_finding_when_the_workspace_creates_the_data_set_with_the_variable() {
    let base = "data work.base;\n  usubjid = \"01\";\n  agegr1 = \"18-64\";\nrun;\n";
    let text = "data adsl;\n  set work.base;\n  if age < 65 then agegr1 = \"<65\";\n  else agegr1 = \">=65\";\nrun;\n";
    none_in(&[base], &[text], "SAS029");
}

#[test]
fn sas029_has_no_finding_when_the_first_occurrence_is_not_the_assignment() {
    none_in(
        &[],
        &[
            "data a;\n  if agegr1 = \"\" then agegr1 = \"<65\";\n  agegr1 = \">=65\";\nrun;\n",
            "data a;\n  keep usubjid agegr1;\n  agegr1 = \"<65\";\n  agegr1 = \">=65\";\nrun;\n",
            "data a;\n  n = length(agegr1);\n  agegr1 = \"<65\";\n  agegr1 = \">=65\";\nrun;\n",
        ],
        "SAS029",
    );
}

#[test]
fn sas029_has_no_finding_for_special_constants() {
    none_in(
        &[],
        &[
            "data a;\n  x = '41'x;\n  x = 'ABC';\nrun;\n",
            "data a;\n  x = 'AB';\n  x = '414243'x;\nrun;\n",
            "data a;\n  x = '01JAN2020'd;\n  x = 'abcdefghijk';\nrun;\n",
            "data a;\n  x = 'AB';\n  x = '10:00't;\nrun;\n",
            "data a;\n  x = 'AB';\n  x = '01JAN2020:10:00'dt;\nrun;\n",
            "data a;\n  x = 'AB';\n  x = 'my var'n;\nrun;\n",
        ],
        "SAS029",
    );
}

#[test]
fn sas029_has_no_finding_when_a_statement_declares_the_variable() {
    let declarations = [
        "attrib agegr1 label='Age group';",
        "format agegr1 $5.;",
        "informat agegr1 $5.;",
        "array groups{*} agegr1;",
        "retain agegr1;",
        "input agegr1 $;",
        "LENGTH AGEGR1 $5;",
    ];
    for declaration in declarations {
        let text = format!(
            "data adsl;\n  if age < 65 then agegr1 = \"<65\";\n  else agegr1 = \">=65\";\n  {declaration}\nrun;\n"
        );
        none_in(&[], &[&text], "SAS029");
    }
}

#[test]
fn sas029_has_no_finding_when_the_step_generates_statements_or_has_an_error() {
    none_in(
        &[],
        &[
            "data a;\n  x = \"ab\";\n  %setup;\n  x = \"abc\";\nrun;\n",
            "data a;\n  x = \"ab\";\n  %if &y %then %do; z = 1; %end;\n  x = \"abc\";\nrun;\n",
            "data a;\n  x = \"ab\";\n  &stmt;\n  x = \"abc\";\nrun;\n",
            "data a;\n  x = \"ab\";\n  %include 'more.sas';\n  x = \"abc\";\nrun;\n",
            "data a;\n  x = \"ab\";\n  y = (1 + 2;\n  x = \"abc\";\nrun;\n",
        ],
        "SAS029",
    );
}

#[test]
fn sas029_looks_at_one_data_step_only() {
    none_in(&[], &["data a;\n  x = \"ab\";\nrun;\ndata b;\n  x = \"abc\";\nrun;\n"], "SAS029");
}

#[test]
fn sas022_counts_a_definition_in_the_document_that_is_checked() {
    let text = format!("{M_DT}{MERGE}");
    assert_eq!(spans(&found_in(&[], &text, "SAS022")), [(9, 3, 9, 8)]);
}

#[test]
fn sas022_matches_by_only_as_a_whole_word() {
    for statement in ["bydt = 1;", "by_grp = 2;"] {
        let definition = m_dt_with(statement);
        assert_eq!(spans(&found_in(&[&definition], MERGE, "SAS022")), [(2, 3, 2, 8)], "{statement}");
    }
    let call = "data x;\n  merge a b;\n  %m_dt(dtc=aestdtc, dt=astdt, flg=bydt);\nrun;\n";
    assert_eq!(spans(&found_in(&[M_DT], call, "SAS022")), [(2, 3, 2, 8)]);
}

#[test]
fn sas029_resolves_a_one_level_name_to_the_work_library() {
    let text = "data adsl;\n  set base;\n  if age < 65 then agegr1 = \"<65\";\n  else agegr1 = \">=65\";\nrun;\n";
    let without = "data base;\n  usubjid = \"01\";\n  age = 70;\nrun;\n";
    assert_eq!(spans(&found_in(&[without], text, "SAS029")), [(4, 17, 4, 23)]);
    let with = "data base;\n  usubjid = \"01\";\n  agegr1 = \"18-64\";\nrun;\n";
    none_in(&[with], &[text], "SAS029");
}

#[test]
fn sas022_keeps_the_skip_for_a_body_with_an_iterative_do_by() {
    let definition = m_dt_with("%do i=1 %to 3 %by 1; %end;");
    none_in(&[&definition], &[MERGE], "SAS022");
}

#[test]
fn sas022_keeps_the_skip_for_a_qualifying_call_in_a_step_with_a_syntax_error() {
    none_in(&[M_DT], &["data x;\n  merge a b;\n  %m_dt(dtc=aestdtc, dt=astdt);\n  y = (1 + 2;\nrun;\n"], "SAS022");
}

#[test]
fn sas010_keeps_the_skip_for_a_qualifying_call() {
    none_in(&[M_DT], &["proc sort data=a;\n  %m_dt(dtc=aestdtc, dt=astdt);\nrun;\n"], "SAS010");
}

#[test]
fn sas021_reports_first_dot_when_the_defining_file_is_open() {
    let document = parse("file:///a.sas", FIRST);
    let found: Vec<Finding> =
        findings(&workspace(&[M_DT], true), &document).into_iter().filter(|f| f.rule == "SAS021").collect();
    assert_eq!(spans(&found), [(4, 6, 4, 19)]);
    assert_eq!(found[0].message, "first.usubjid is used but the step has no BY statement");
}

#[test]
fn sas029_leaves_out_a_double_quoted_constant_with_a_macro_trigger() {
    none_in(
        &[],
        &["data a;\n  x = \"A\";\n  x = \"&x\";\nrun;\n", "data a;\n  x = \"A\";\n  x = \"%x\";\nrun;\n"],
        "SAS029",
    );
    let found = found_in(&[], "data a;\n  x = 'A';\n  x = 'R&D';\nrun;\n", "SAS029");
    assert_eq!(spans(&found), [(3, 7, 3, 12)]);
    assert_eq!(found[0].message, "The length of `x` is 1 from its first assignment, so \"R&D\" is truncated to \"R\"");
}

#[test]
fn sas029_has_no_finding_when_merge_or_update_reads_an_unknown_data_set_first() {
    none_in(
        &[],
        &[
            "data a;\n  merge dm ex;\n  x = \"ab\";\n  x = \"abc\";\nrun;\n",
            "data a;\n  update dm trans;\n  x = \"ab\";\n  x = \"abc\";\nrun;\n",
        ],
        "SAS029",
    );
}

#[test]
fn sas029_has_no_finding_when_one_of_two_data_sets_read_first_is_unknown() {
    let base = "data work.base;\n  usubjid = \"01\";\nrun;\n";
    none_in(&[base], &["data a;\n  set work.base dm;\n  x = \"ab\";\n  x = \"abc\";\nrun;\n"], "SAS029");
}

#[test]
fn sas029_compares_data_set_names_without_letter_case() {
    let base = "data WORK.Base;\n  usubjid = \"01\";\n  age = 70;\nrun;\n";
    let text = "data adsl;\n  set work.BASE;\n  if age < 65 then agegr1 = \"<65\";\n  else agegr1 = \">=65\";\nrun;\n";
    assert_eq!(spans(&found_in(&[base], text, "SAS029")), [(4, 17, 4, 23)]);
}

/// The agegr1 program that reads a data set first.
fn reading(dataset: &str) -> String {
    format!("data adsl;\n  set {dataset};\n  if age < 65 then agegr1 = \"<65\";\n  else agegr1 = \">=65\";\nrun;\n")
}

#[test]
fn sas029_reports_when_the_creating_step_is_known_without_the_variable() {
    let base = "data base;\n  set sashelp.class;\n  x = 1;\nrun;\n";
    assert_eq!(spans(&found_in(&[base], &reading("base"), "SAS029")), [(4, 17, 4, 23)]);
}

#[test]
fn sas029_has_no_finding_when_the_creating_step_generates_statements_or_names_the_variable() {
    for statement in [
        "%derive;",
        "%include 'derive.sas';",
        "&derive;",
        "attrib agegr1 length=$5;",
        "format agegr1 $5.;",
        "call missing(agegr1);",
    ] {
        let base = format!("data base;\n  set sashelp.class;\n  {statement}\nrun;\n");
        none_in(&[&base], &[&reading("base")], "SAS029");
    }
}

#[test]
fn sas029_has_no_finding_when_the_creating_step_reads_a_data_set_that_is_not_known() {
    for creator in [
        "data base;\n  set &inds;\nrun;\n",
        "data base;\n  set raw.dm_&study;\nrun;\n",
        "data base;\n  merge sashelp.class &extra;\nrun;\n",
        "data base;\n  set _last_;\nrun;\n",
        "proc sql;\n  create table base as select * from &inds;\nquit;\n",
        "proc sql;\n  create table base as select * from (select name, age from sashelp.class);\nquit;\n",
    ] {
        none_in(&[creator], &[&reading("base")], "SAS029");
    }
}

#[test]
fn sas022_treats_a_body_statement_that_starts_with_an_ampersand_as_able_to_write_by() {
    none_in(&[&m_dt_with("&bystmt;")], &[MERGE], "SAS022");
    let assignment = m_dt_with("&dt = input(&dtc, ?? yymmdd10.);");
    assert_eq!(spans(&found_in(&[&assignment], MERGE, "SAS022")), [(2, 3, 2, 8)]);
}

#[test]
fn sas022_reads_a_quotation_mark_after_a_percent_sign_as_text() {
    for statement in ["%put %str(Don%'t);\n  by usubjid;", "%let q = %str(%\");\n  by usubjid;"] {
        none_in(&[&m_dt_with(statement)], &[MERGE], "SAS022");
    }
}

#[test]
fn sas022_counts_a_macro_call_in_a_double_quoted_string_of_the_body() {
    none_in(&[&m_dt_with("x = \"%other\";")], &[MERGE], "SAS022");
    assert_eq!(spans(&found_in(&[&m_dt_with("x = '%other';")], MERGE, "SAS022")), [(2, 3, 2, 8)]);
}

#[test]
fn sas022_treats_a_percent_sign_before_a_quotation_mark_as_able_to_write_by() {
    none_in(&[&m_dt_with("x = 'a%''';")], &[MERGE], "SAS022");
    none_in(&[&m_dt_with("label &dt = \"50%\";\n  by usubjid;")], &[MERGE], "SAS022");
}
