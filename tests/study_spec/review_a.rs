use rust_xlsxwriter::Workbook;
use serde_json::json;

use super::{Workspace, assert_findings, study_settings};

fn flag_workspace(name: &str) -> Workspace {
    let ws = Workspace::new(name);
    let mut book = Workbook::new();
    let variables = book.add_worksheet().set_name("Variable Metadata").unwrap();
    variables
        .write_row(0, 0, ["Dataset Name", "Variable Name", "Variable Type", "Source / Derivation / Comment", "Length"])
        .unwrap();
    variables.write_row(1, 0, ["ADXX", "FLAG", "text", "Use 'Y'/'N' for FLAG"]).unwrap();
    variables.write_row(2, 0, ["ADXX", "ID", "integer"]).unwrap();
    variables.write_row(3, 0, ["ADYY", "FLAG", "text"]).unwrap();
    variables.write_number(1, 4, 1).unwrap();
    variables.write_number(2, 4, 8).unwrap();
    variables.write_number(3, 4, 5).unwrap();
    let codes = book.add_worksheet().set_name("Codelist").unwrap();
    codes.write_row(0, 0, ["Codelist Name", "Code"]).unwrap();
    codes.write_row(1, 0, ["FLAG", "Y"]).unwrap();
    book.save(ws.root.join("study.xlsx")).unwrap();
    ws
}

#[test]
fn data_step_checks_each_target_output() {
    let ws = flag_workspace("review-a-outputs");
    let code = "data adxx adyy;\nlength flag $1;\nflag='Y';\nid=1;\nkeep flag id;\nrun;";
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_findings(&result, &[("SAS044", 2, 13, &["ADYY", "FLAG"]), ("SAS042", 5, 11, &["ADYY", "ID"])]);
}

#[test]
fn sas041_skips_where_options_with_macro_code() {
    let ws = flag_workspace("review-a-where-option");
    let code = r#"data scratch;
set adam.adxx(where=(flag='BAD'));
set adam.adxx(where=(flag='BAD' and &predicate.));
set adam.adxx(where=(flag='BAD' and %predicate()));
run;"#;
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_findings(&result, &[("SAS041", 2, 27, &["FLAG"])]);
}

#[test]
fn sas040_skips_sql_where_clauses_with_macro_code() {
    let ws = flag_workspace("review-a-sql-where");
    let code = r#"proc sql;
select a.flag from adam.adxx a where a.typo='Y';
select a.flag from adam.adxx a where a.typo='Y' and &predicate.;
select a.flag from adam.adxx a where a.typo='Y' and %predicate();
quit;"#;
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_findings(&result, &[("SAS040", 2, 40, &["ADXX", "TYPO"])]);
}

#[test]
fn sas041_accepts_quoted_derivation_values_without_the_separator() {
    let ws = flag_workspace("review-a-derivation");
    let code = "data adxx;\n/* 🧪 */ flag='/';\nflag='N';\nrun;";
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_findings(&result, &[("SAS041", 2, 15, &["FLAG"])]);
}

#[test]
fn sas041_checks_unique_and_distinct_select_assignments() {
    let ws = flag_workspace("review-a-select");
    let code = r#"proc sql;
create table work.adxx as
  select unique 'BAD' as flag from work.source;
create table work.adxx as
  select distinct 'BAD' as flag from work.source;
quit;"#;
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_findings(&result, &[("SAS041", 3, 17, &["FLAG"]), ("SAS041", 5, 19, &["FLAG"])]);
}

#[test]
fn spec_lookup_empty_override_uses_no_workbooks() {
    let ws = Workspace::with_workbook("review-a-empty-spec");
    let mut mcp = ws.mcp(study_settings());
    assert_eq!(mcp.ok("spec_lookup", json!({"dataset": "adxx"}))["dataset"], "ADXX");
    assert_eq!(
        mcp.error("spec_lookup", json!({"spec": []})),
        "No specification workbook: set specWorkbooks or pass spec."
    );
}
