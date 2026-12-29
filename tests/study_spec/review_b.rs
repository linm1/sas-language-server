use std::path::Path;

use rust_xlsxwriter::{Formula, Workbook};
use serde_json::{Value, json};

use super::{ExpectedFinding, Workspace, assert_findings, study_settings};

fn write_decimal_format_workbook(path: &Path) {
    let mut book = Workbook::new();

    let datasets = book.add_worksheet().set_name("Dataset Metadata").unwrap();
    for (col, header) in ["Dataset Name", "Dataset Label", "Dataset Structure", "Class of Dataset"].iter().enumerate() {
        datasets.write_string(0, col as u16, *header).unwrap();
    }
    datasets.write_string(1, 0, "ADXX").unwrap();
    datasets.write_string(1, 1, "Synthetic markers").unwrap();
    datasets.write_string(1, 2, "One row per marker").unwrap();
    datasets.write_string(1, 3, "BDS").unwrap();

    let variables = book.add_worksheet().set_name("Variable Metadata").unwrap();
    let headers = [
        "Dataset Name",
        "Variable Name",
        "Variable Position",
        "Variable Label",
        "Variable Type",
        "Length",
        "Display Format",
    ];
    for (col, header) in headers.iter().enumerate() {
        variables.write_string(0, col as u16, *header).unwrap();
    }

    variables.write_string(1, 0, "ADXX").unwrap();
    variables.write_string(1, 1, "STUDYID").unwrap();
    variables.write_number(1, 2, 1.0).unwrap();
    variables.write_string(1, 3, "Study Identifier").unwrap();
    variables.write_string(1, 4, "text").unwrap();
    variables.write_number(1, 5, 7.0).unwrap();

    variables.write_string(2, 0, "ADXX").unwrap();
    variables.write_string(2, 1, "AVAL").unwrap();
    variables.write_formula(2, 2, Formula::new("=C2+1").set_result("2")).unwrap();
    variables.write_string(2, 3, "Analysis Value").unwrap();
    variables.write_string(2, 4, "float").unwrap();
    variables.write_number(2, 5, 8.0).unwrap();
    variables.write_string(2, 6, "8.2").unwrap();

    variables.write_string(3, 0, "ADXX").unwrap();
    variables.write_string(3, 1, "ADT").unwrap();
    variables.write_number(3, 2, 3.0).unwrap();
    variables.write_string(3, 3, "Analysis Date").unwrap();
    variables.write_string(3, 4, "integer").unwrap();
    variables.write_number(3, 5, 8.0).unwrap();
    variables.write_string(3, 6, "date9.").unwrap();

    book.save(path).unwrap();
}

fn assert_no_syntax_errors(result: &Value) {
    let syntax_errors: Vec<_> = result["findings"]
        .as_array()
        .expect("findings array")
        .iter()
        .filter(|finding| matches!(finding["rule"].as_str(), Some("SAS001" | "SAS002")))
        .collect();
    assert!(syntax_errors.is_empty(), "unexpected syntax errors: {result}");
}

#[test]
fn scaffold_dataset_writes_decimal_format_without_extra_dot_and_keeps_date9_dot() {
    let ws = Workspace::new("review-b-scaffold-decimal-format");
    write_decimal_format_workbook(&ws.root.join("formats.xlsx"));
    let settings = json!({"specWorkbooks": ["formats.xlsx"]});

    let mut mcp = ws.mcp(settings);

    let lookup = mcp.ok("spec_lookup", json!({"dataset": "ADXX"}));
    assert_eq!(lookup["variables"][1]["format"], "8.2", "{lookup}");
    assert_eq!(lookup["variables"][2]["format"], "DATE9", "{lookup}");

    let scaffold = mcp.ok("scaffold_dataset", json!({"dataset": "ADXX"}));
    let code = scaffold["code"].as_str().unwrap();
    assert!(
        code.lines().any(|line| line.trim() == "AVAL length=8 label=\"Analysis Value\" format=8.2"),
        "expected format=8.2 without trailing dot:\n{code}"
    );
    assert!(!code.contains("format=8.2."), "must not append an extra dot to 8.2:\n{code}");
    assert!(
        code.lines().any(|line| line.trim() == "ADT length=8 label=\"Analysis Date\" format=DATE9."),
        "expected format=DATE9. with trailing dot:\n{code}"
    );
    assert!(!code.contains("DATE9.."), "must not double the trailing dot on DATE9.:\n{code}");

    let validated = mcp.ok("validate_sas", json!({"code": code, "dataset": "ADXX"}));
    assert_eq!(validated["valid"], true, "{code}\n{validated}");
    assert_eq!(validated["summary"]["errors"], 0, "{validated}");
    assert_findings(&validated, &[]);
}

#[test]
fn sas044_messages_preserve_decimal_format_and_date9_dot() {
    let ws = Workspace::new("review-b-sas044-decimal-format");
    write_decimal_format_workbook(&ws.root.join("formats.xlsx"));
    let settings = json!({"specWorkbooks": ["formats.xlsx"]});

    ws.write("formats.sas", "data adxx;\nformat aval 8.2 adt date9.;\nformat aval 8.3;\nformat adt yymmdd10.;\nrun;\n");
    let (_, report, _) = ws.check(settings, &["formats.sas"]);
    assert_no_syntax_errors(&report["files"][0]);
    assert_findings(
        &report["files"][0],
        &[("SAS044", 3, 13, &["ADXX", "AVAL", "8.2"]), ("SAS044", 4, 12, &["ADXX", "ADT", "DATE9."])],
    );
    let findings = report["files"][0]["findings"].as_array().unwrap();
    let aval_msg =
        findings.iter().find(|f| f["rule"] == "SAS044" && f["line"] == 3).unwrap()["message"].as_str().unwrap();
    assert!(!aval_msg.contains("8.2."), "8.2 must not gain an extra dot in message: {aval_msg}");
    let adt_msg =
        findings.iter().find(|f| f["rule"] == "SAS044" && f["line"] == 4).unwrap()["message"].as_str().unwrap();
    assert!(!adt_msg.contains("DATE9.."), "DATE9. must not double the trailing dot in message: {adt_msg}");
}

#[test]
fn sas040_ignores_sql_target_table_names_and_checks_columns() {
    let ws = Workspace::with_workbook("review-b-sql-targets");
    ws.write(
        "clean_targets.sas",
        r#"proc sql;
  create table dm.adxx as select dm.studyid from clin.dm;
  create view dm.v as select dm.studyid from clin.dm;
  insert into dm.out select dm.studyid from clin.dm;
  create table adam.out as select adam.studyid from clin.dm as adam;
quit;
"#,
    );
    ws.write(
        "bad_columns.sas",
        r#"proc sql;
  create table dm.adxx as select dm.badcol from clin.dm;
  create view dm.v as select dm.badviewcol from clin.dm;
  insert into dm.out select dm.badinscol from clin.dm;
  create table adam.out as select adam.badaliascol from clin.dm as adam;
quit;
"#,
    );
    let (_, report, _) = ws.check(study_settings(), &["clean_targets.sas", "bad_columns.sas"]);
    assert_no_syntax_errors(&report["files"][0]);
    assert_no_syntax_errors(&report["files"][1]);
    assert_findings(&report["files"][0], &[]);
    assert_findings(
        &report["files"][1],
        &[
            ("SAS040", 2, 37, &["DM", "BADCOL"]),
            ("SAS040", 3, 33, &["DM", "BADVIEWCOL"]),
            ("SAS040", 4, 32, &["DM", "BADINSCOL"]),
            ("SAS040", 5, 40, &["DM", "BADALIASCOL"]),
        ],
    );
}

#[test]
fn dynamic_macro_suffix_data_step_gives_no_sas040_to_sas043() {
    let ws = Workspace::with_workbook("review-b-dynamic-data");
    ws.write(
        "dynamic_data.sas",
        r#"%macro suffix;
%mend suffix;
data adxx%suffix;
  set clin.dm%suffix;
  paramcd = "NOT_IN_CODELIST";
  keep studyid bogus;
run;
"#,
    );
    ws.write("control.sas", "data scratch; set clin.dm(keep=badcontrol); run;\n");
    let (_, report, _) = ws.check(study_settings(), &["dynamic_data.sas", "control.sas"]);
    assert_findings(&report["files"][0], &[]);
    assert_findings(&report["files"][1], &[("SAS040", 1, 32, &["DM", "BADCONTROL"])]);
}

#[test]
fn dynamic_macro_suffix_sql_gives_no_sas040_to_sas043() {
    let ws = Workspace::with_workbook("review-b-dynamic-sql");
    ws.write(
        "dynamic_sql.sas",
        r#"%macro suffix;
%mend suffix;
proc sql;
  select dm.badcol from clin.dm%suffix;
  select d.badcol from clin.dm%suffix as d;
  select "NOT_IN_CODELIST" as paramcd from clin.dm%suffix;
quit;
"#,
    );
    let (_, report, _) = ws.check(study_settings(), &["dynamic_sql.sas"]);
    assert_findings(&report["files"][0], &[]);
}

#[test]
fn sas043_is_silent_in_data_steps_with_macro_call_if_do_or_include() {
    let ws = Workspace::with_workbook("review-b-sas043-macro-silence");
    ws.write("inc.sas", "/* synthetic include */\n");
    ws.write(
        "macro_steps.sas",
        r#"%macro add_more;
%mend add_more;
data adxx;
  %add_more
  keep studyid;
run;
%macro with_if;
data adxx;
  %if 1 %then x = 1;
  keep studyid;
run;
%mend with_if;
%macro with_do;
data adxx;
  %do i = 1 %to 2;
    x&i = &i;
  %end;
  keep studyid;
run;
%mend with_do;
data adxx;
  %include "inc.sas";
  keep studyid;
run;
data adxx;
  keep studyid;
run;
"#,
    );
    let (_, report, _) = ws.check(study_settings(), &["macro_steps.sas"]);
    assert_no_syntax_errors(&report["files"][0]);
    assert_findings(
        &report["files"][0],
        &[("SAS043", 26, 3, &["ADXX", "ADTC", "PARAMCD", "AVAL", "FLAG", "TERM", "ADT", "PLAIN", "FALLBACK"])],
    );
}

#[test]
fn sas040_skips_where_keywords_same_and_also() {
    let ws = Workspace::with_workbook("review-b-where-same-also");
    ws.write(
        "where_keywords.sas",
        r#"data scratch;
  set clin.dm(where=(same and studyid = "S1"));
  set clin.dm(where=(also and studyid = "S2"));
  set clin.dm(where=(SAME and badsame = "S3"));
  set clin.dm(where=(ALSO and badalso = "S4"));
run;
"#,
    );
    let (_, report, _) = ws.check(study_settings(), &["where_keywords.sas"]);
    assert_no_syntax_errors(&report["files"][0]);
    assert_findings(
        &report["files"][0],
        &[("SAS040", 4, 31, &["DM", "BADSAME"]), ("SAS040", 5, 31, &["DM", "BADALSO"])],
    );
}

#[test]
fn sas040_checks_dataset_options_on_sql_from_and_join_tables() {
    let ws = Workspace::with_workbook("review-b-sql-options");
    ws.write(
        "sql_options.sas",
        r#"proc sql;
  select d.studyid, q.qstestcd
  from clin.dm(keep=studyid badfromkeep) as d
  join clin.qs(drop=badjoindrop) as q
    on d.studyid = q.qstestcd;
  select d.studyid, q.qstestcd
  from clin.dm(rename=(badfromold=newcol paramcd=newparam)) as d
  left join clin.qs(where=(qstestcd = "T1" and badjoinwhere = "T2")) as q
    on d.studyid = q.qstestcd;
  select d.studyid, a.studyid
  from clin.dm(where=(badfromwhere = "X") drop=badfromdrop) as d
  inner join clin.adxx(keep=studyid badjoinkeep rename=(extra=newextra)) as a
    on d.studyid = a.studyid;
quit;
"#,
    );
    let (_, report, _) = ws.check(study_settings(), &["sql_options.sas"]);
    assert_no_syntax_errors(&report["files"][0]);
    assert_findings(
        &report["files"][0],
        &[
            ("SAS040", 3, 29, &["DM", "BADFROMKEEP"]),
            ("SAS040", 4, 21, &["QS", "BADJOINDROP"]),
            ("SAS040", 7, 24, &["DM", "BADFROMOLD"]),
            ("SAS040", 8, 48, &["QS", "BADJOINWHERE"]),
            ("SAS040", 11, 23, &["DM", "BADFROMWHERE"]),
            ("SAS040", 11, 48, &["DM", "BADFROMDROP"]),
            ("SAS040", 12, 37, &["ADXX", "BADJOINKEEP"]),
            ("SAS040", 12, 57, &["ADXX", "EXTRA"]),
        ],
    );
}

#[test]
fn sas041_checks_codelist_constants_inside_where_dataset_options() {
    let ws = Workspace::with_workbook("review-b-sas041-where");
    ws.write(
        "where_codelist.sas",
        r#"data scratch;
  set clin.dm(where=(paramcd = "BADWHERE" and paramcd = "SOURCE"));
  set clin.dm(where=(paramcd eq 'BADEQ' and paramcd in ("SOURCE", 'BADIN')));
  set clin.dm(where=(paramcd ne "SKIPNE" and paramcd not in ("SKIPNOTIN") and not (paramcd = "SKIPNOT")));
run;
proc sql;
  select studyid from clin.dm(where=(paramcd = "SQLWHERE" and paramcd = "SOURCE"));
quit;
"#,
    );
    let (_, report, _) = ws.check(study_settings(), &["where_codelist.sas"]);
    assert_no_syntax_errors(&report["files"][0]);
    assert_findings(
        &report["files"][0],
        &[
            ("SAS041", 2, 32, &["PARAMCD"]),
            ("SAS041", 3, 33, &["PARAMCD"]),
            ("SAS041", 3, 67, &["PARAMCD"]),
            ("SAS041", 7, 48, &["PARAMCD"]),
        ],
    );
}

#[test]
fn dataset_argument_replaces_inferred_targets_for_sas041_and_sas044() {
    let ws = Workspace::with_workbook("review-b-dataset-arg");
    let dm_codelist = "data work.dm;\n  paramcd = \"SOURCE\";\n  paramcd = \"MARKA\";\nrun;\n";
    let scratch_codelist = "data scratch;\n  paramcd = \"SOURCE\";\n  paramcd = \"MARKA\";\nrun;\n";
    let dm_attrs = "data work.dm;\n  label paramcd = \"Source Parameter\";\n  length studyid $20;\n  format adt yymmdd10.;\nrun;\n";
    let adxx_attrs =
        "data work.adxx;\n  label paramcd = \"Parameter Code\";\n  length studyid $7;\n  format adt date9.;\nrun;\n";
    ws.write("dm_codelist.sas", dm_codelist);
    ws.write("dm_attrs.sas", dm_attrs);
    ws.write("adxx_attrs.sas", adxx_attrs);

    let mut mcp = ws.mcp(study_settings());

    let dm_cl_expected: &[ExpectedFinding<'_>] = &[("SAS041", 3, 13, &["PARAMCD"])];
    let adxx_cl_expected: &[ExpectedFinding<'_>] = &[("SAS041", 2, 13, &["PARAMCD"])];
    assert_findings(&mcp.ok("validate_sas", json!({"code": dm_codelist})), dm_cl_expected);
    assert_findings(&mcp.ok("validate_sas", json!({"code": scratch_codelist})), &[]);
    assert_findings(&mcp.ok("validate_sas", json!({"code": scratch_codelist, "dataset": "ADXX"})), adxx_cl_expected);
    for tool in ["validate_sas", "diagnose"] {
        assert_findings(&mcp.ok(tool, json!({"file": "dm_codelist.sas", "dataset": "adxx"})), adxx_cl_expected);
    }

    let adxx_attr_expected: &[ExpectedFinding<'_>] = &[
        ("SAS044", 2, 19, &["ADXX", "PARAMCD"]),
        ("SAS044", 3, 18, &["ADXX", "STUDYID"]),
        ("SAS044", 4, 14, &["ADXX", "ADT"]),
    ];
    assert_findings(&mcp.ok("validate_sas", json!({"code": dm_attrs})), &[]);
    assert_findings(&mcp.ok("validate_sas", json!({"code": dm_attrs, "dataset": "ADXX"})), adxx_attr_expected);
    for tool in ["validate_sas", "diagnose"] {
        assert_findings(&mcp.ok(tool, json!({"file": "dm_attrs.sas", "dataset": "ADXX"})), adxx_attr_expected);
    }

    assert_findings(&mcp.ok("validate_sas", json!({"file": "adxx_attrs.sas"})), &[]);
    assert_findings(
        &mcp.ok("validate_sas", json!({"file": "adxx_attrs.sas", "dataset": "DM"})),
        &[("SAS044", 2, 19, &["DM", "PARAMCD"])],
    );

    let all = mcp.ok("diagnose", json!({"dataset": "ADXX"}));
    let files = all["files"].as_array().unwrap();
    let cl_file = files.iter().find(|entry| entry["file"] == "dm_codelist.sas").expect("dm_codelist.sas in diagnose");
    let attr_file = files.iter().find(|entry| entry["file"] == "dm_attrs.sas").expect("dm_attrs.sas in diagnose");
    assert_findings(cl_file, adxx_cl_expected);
    assert_findings(attr_file, adxx_attr_expected);
    assert!(files.iter().all(|entry| entry["file"] != "adxx_attrs.sas"), "{all}");
}

#[test]
fn rename_statement_and_option_pass_clean_and_check_mapped_sas044() {
    let ws = Workspace::with_workbook("review-b-rename-mapped");
    ws.write(
        "rename_clean.sas",
        r#"data adxx;
  set work.raw;
  length tmp_id $7;
  label tmp_id = "Study Identifier";
  format tmp_adt date9.;
  rename tmp_id=studyid tmp_adt=adt;
  keep tmp_id adtc paramcd aval flag term tmp_adt plain fallback;
run;
data adxx(keep=tmp_id adtc paramcd aval flag term tmp_adt plain fallback
          rename=(tmp_id=studyid tmp_adt=adt));
  set work.raw;
  length tmp_id $7;
  label tmp_id = "Study Identifier";
  format tmp_adt date9.;
run;
"#,
    );
    ws.write(
        "rename_bad_attrs.sas",
        r#"data adxx;
  set work.raw;
  length tmp_id $6;
  label tmp_id = "Wrong Label";
  format tmp_adt yymmdd10.;
  rename tmp_id=studyid tmp_adt=adt;
  keep tmp_id adtc paramcd aval flag term tmp_adt plain fallback;
run;
data adxx(keep=tmp_id adtc paramcd aval flag term tmp_adt plain fallback
          rename=(tmp_id=studyid tmp_adt=adt));
  set work.raw;
  length tmp_id $6;
  label tmp_id = "Wrong Label";
  format tmp_adt yymmdd10.;
run;
"#,
    );
    let (_, report, _) = ws.check(study_settings(), &["rename_clean.sas", "rename_bad_attrs.sas"]);
    assert_no_syntax_errors(&report["files"][0]);
    assert_no_syntax_errors(&report["files"][1]);
    assert_findings(&report["files"][0], &[]);
    assert_findings(
        &report["files"][1],
        &[
            ("SAS044", 3, 17, &["ADXX", "STUDYID"]),
            ("SAS044", 4, 18, &["ADXX", "STUDYID"]),
            ("SAS044", 5, 18, &["ADXX", "ADT"]),
            ("SAS044", 12, 17, &["ADXX", "STUDYID"]),
            ("SAS044", 13, 18, &["ADXX", "STUDYID"]),
            ("SAS044", 14, 18, &["ADXX", "ADT"]),
        ],
    );
}

#[test]
fn rename_away_from_spec_name_reports_sas042_and_sas043_without_sas044() {
    let ws = Workspace::with_workbook("review-b-rename-away");
    ws.write(
        "rename_away.sas",
        r#"data adxx;
  set work.raw;
  label studyid = "Wrong Label";
  rename studyid=not_in_spec;
  keep studyid adtc paramcd aval flag term adt plain fallback;
run;
data adxx(keep=studyid adtc paramcd aval flag term adt plain fallback
          rename=(studyid=not_in_spec));
  set work.raw;
  label studyid = "Wrong Label";
run;
"#,
    );
    let (_, report, _) = ws.check(study_settings(), &["rename_away.sas"]);
    assert_no_syntax_errors(&report["files"][0]);
    assert_findings(
        &report["files"][0],
        &[
            ("SAS043", 5, 3, &["ADXX", "STUDYID"]),
            ("SAS042", 5, 8, &["ADXX", "NOT_IN_SPEC"]),
            ("SAS043", 7, 11, &["ADXX", "STUDYID"]),
            ("SAS042", 7, 16, &["ADXX", "NOT_IN_SPEC"]),
        ],
    );
}

#[test]
fn utf16_columns_for_sas042_to_sas044_with_non_ascii_comments() {
    let ws = Workspace::with_workbook("review-b-utf16");
    ws.write(
        "utf16.sas",
        "data adxx;\n\
/* é😀 */ keep /* é😀 */ bogus;\n\
run;\n\
data adxx(/* é😀 */ keep=/* é😀 */ bogus);\n\
run;\n\
data adxx;\n\
label /* é😀 */ studyid=\"Wrong\";\n\
length /* é😀 */ studyid $6;\n\
length /* é😀 */ aval 4;\n\
format /* é😀 */ adt yymmdd10.;\n\
attrib /* é😀 */ studyid length=$6 label=\"Wrong\";\n\
attrib /* é😀 */ adt length=4 format=yymmdd10.;\n\
run;\n",
    );
    let (_, report, _) = ws.check(study_settings(), &["utf16.sas"]);
    assert_no_syntax_errors(&report["files"][0]);
    assert_findings(
        &report["files"][0],
        &[
            ("SAS043", 2, 11, &["ADXX", "STUDYID"]),
            ("SAS042", 2, 26, &["ADXX", "BOGUS"]),
            ("SAS043", 4, 21, &["ADXX", "STUDYID"]),
            ("SAS042", 4, 36, &["ADXX", "BOGUS"]),
            ("SAS044", 7, 25, &["ADXX", "STUDYID"]),
            ("SAS044", 8, 26, &["ADXX", "STUDYID"]),
            ("SAS044", 9, 23, &["ADXX", "AVAL"]),
            ("SAS044", 10, 22, &["ADXX", "ADT"]),
            ("SAS044", 11, 33, &["ADXX", "STUDYID"]),
            ("SAS044", 11, 42, &["ADXX", "STUDYID"]),
            ("SAS044", 12, 29, &["ADXX", "ADT"]),
            ("SAS044", 12, 38, &["ADXX", "ADT"]),
        ],
    );
}
