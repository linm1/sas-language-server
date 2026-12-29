use rust_xlsxwriter::Workbook;
use serde_json::json;

use super::{ExpectedFinding, Workspace, assert_findings, study_settings};

fn validate(name: &str, code: &str, expected: &[ExpectedFinding<'_>]) {
    let ws = Workspace::with_workbook(name);
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_findings(&result, expected);
}

#[test]
fn rename_statement_with_macro_names_skips_output_checks() {
    validate(
        "recheck-rename-statement",
        r#"data adxx;
rename &old=studyid;
keep tmp_id paramcd;
run;
data adxx;
label studyid="Temp";
rename studyid=&new;
run;
data adxx;
label studyid="Temp";
rename studyid=%new();
run;"#,
        &[],
    );
}

#[test]
fn output_rename_option_with_macro_names_skips_only_its_output() {
    validate(
        "recheck-output-rename",
        r#"data adxx(keep=tmp_id paramcd rename=(&old=studyid))
  dm(keep=tmp_id paramcd);
label studyid="Temp";
run;
data adxx(keep=tmp_id paramcd rename=(%old()=studyid));
label studyid="Temp";
run;"#,
        &[
            ("SAS043", 2, 6, &["DM", "STUDYID"]),
            ("SAS042", 2, 11, &["DM", "TMP_ID"]),
            ("SAS044", 3, 15, &["DM", "STUDYID"]),
        ],
    );
}

#[test]
fn rename_with_numbered_lists_skips_output_checks() {
    validate(
        "recheck-rename-list",
        r#"data adxx;
rename a1-a2=b1-b2;
keep a1 paramcd;
label studyid="Temp";
run;
data adxx(keep=a1 paramcd rename=(a1-a2=b1-b2));
label studyid="Temp";
run;"#,
        &[],
    );
}

#[test]
fn input_rename_option_with_macro_code_keeps_other_checks() {
    validate(
        "recheck-input-rename",
        r#"data adxx;
set clin.dm(rename=(typo=&new) keep=badkeep);
label studyid="Temp";
run;"#,
        &[("SAS040", 2, 37, &["DM", "BADKEEP"]), ("SAS044", 3, 15, &["ADXX", "STUDYID"])],
    );
}

#[test]
fn sql_select_case_with_macro_code_skips_codelist_checks_in_select_list() {
    validate(
        "recheck-select-case-codelist",
        "proc sql;
select case when a.paramcd='BAD' and &cond then 'Y' end as flag from clin.dm as a
where a.paramcd='BAD';
select case when &neg (a.paramcd='BAD') then 'Y' end as flag from clin.dm as a;
quit;",
        &[("SAS041", 3, 17, &["PARAMCD"])],
    );
}

#[test]
fn sql_select_case_with_macro_code_skips_column_checks_in_select_list() {
    validate(
        "recheck-select-case-column",
        "proc sql;
select case when a.typo='Y' and &cond then 'Y' end as flag from clin.dm as a
where a.badwhere='Y';
quit;",
        &[("SAS040", 3, 9, &["DM", "BADWHERE"])],
    );
}

#[test]
fn sql_order_by_with_macro_code_skips_column_and_codelist_checks() {
    validate(
        "recheck-order-by",
        "proc sql;
/* 🧪 */ select a.badselect from clin.dm as a order by a.typo, &ord.;
select a.studyid from clin.dm as a order by a.typo, %ord();
select a.studyid from clin.dm as a
order by case when a.paramcd='BAD' and &cond then 1 else 2 end;
quit;",
        &[("SAS040", 2, 19, &["DM", "BADSELECT"])],
    );
}

#[test]
fn sql_column_with_attached_macro_code_skips_column_check() {
    validate(
        "recheck-sql-column-macro",
        "proc sql;
select dm.bad%suffix from clin.dm;
select %prefix()dm.bad from clin.dm;
quit;",
        &[],
    );
}

#[test]
fn sql_alias_with_attached_macro_code_does_not_bind_the_plain_alias() {
    validate(
        "recheck-sql-alias-macro",
        "proc sql;
select a.bad from clin.dm as a%str(_source), work.scratch as a;
quit;",
        &[],
    );
}

#[test]
fn sql_double_quoted_macro_code_skips_column_check_in_select_list() {
    validate(
        "recheck-sql-double-quoted-macro",
        r#"proc sql;
select a.bad, "&extra" as flag from clin.dm a;
select a.bad, "%upcase(flag)" as flag from clin.dm a;
quit;"#,
        &[],
    );
}

#[test]
fn sql_literal_percent_keeps_column_check_in_select_list() {
    validate(
        "recheck-sql-literal-percent",
        r#"proc sql;
/* 🧪 */ select a.bad, "n (%)" as lbl from clin.dm a;
quit;"#,
        &[("SAS040", 2, 19, &["DM", "BAD"])],
    );
}

#[test]
fn sql_single_quoted_ampersand_keeps_column_check_in_select_list() {
    validate(
        "recheck-sql-single-quoted-ampersand",
        "proc sql;
select a.bad, '&x' as flag from clin.dm a;
quit;",
        &[("SAS040", 2, 10, &["DM", "BAD"])],
    );
}

#[test]
fn sql_select_into_checks_codelist_at_opening_quote() {
    validate(
        "recheck-sql-select-into",
        "proc sql;
select 'BAD' as paramcd into :code from clin.dm;
quit;",
        &[("SAS041", 2, 8, &["PARAMCD"])],
    );
}

#[test]
fn sql_create_table_with_macro_prefix_skips_target_name_as_column() {
    validate(
        "recheck-create-table-macro",
        "proc sql;
create table %prefix()dm.adxx as select dm.studyid from clin.dm;
quit;",
        &[],
    );
}

#[test]
fn if_then_action_with_macro_code_skips_codelist_check() {
    validate(
        "recheck-if-then",
        "data adxx;
if paramcd='BAD' then &action;
if paramcd='BAD' then %action();
if paramcd='BAD' then y=&value;
run;",
        &[],
    );
}

#[test]
fn label_statement_with_macro_code_skips_attribute_check() {
    validate(
        "recheck-label-macro",
        r#"data adxx;
label studyid="Temp" &more_labels;
run;"#,
        &[],
    );
}

#[test]
fn label_with_double_quoted_macro_code_skips_attribute_checks() {
    validate(
        "recheck-label-double-quoted-macro",
        r#"data adxx;
label studyid="&lbl" paramcd="Wrong";
label studyid="%upcase(x)" paramcd="Wrong";
label studyid="&&pre&i" paramcd="Wrong";
run;"#,
        &[],
    );
}

#[test]
fn label_literal_ampersand_keeps_attribute_checks() {
    validate(
        "recheck-label-literal-ampersand",
        r#"data adxx;
label paramcd="Signs & Symptoms" studyid="Wrong";
run;"#,
        &[("SAS044", 2, 15, &["ADXX", "PARAMCD"]), ("SAS044", 2, 42, &["ADXX", "STUDYID"])],
    );
}

#[test]
fn attrib_literal_percent_keeps_attribute_checks() {
    validate(
        "recheck-attrib-literal-percent",
        r#"data adxx;
attrib studyid label="Change (%)" paramcd label="Wrong";
attrib x label="50% done" studyid label="Wrong";
run;"#,
        &[
            ("SAS044", 2, 22, &["ADXX", "STUDYID"]),
            ("SAS044", 2, 49, &["ADXX", "PARAMCD"]),
            ("SAS044", 3, 41, &["ADXX", "STUDYID"]),
        ],
    );
}

#[test]
fn proc_inest_option_skips_column_checks() {
    validate(
        "recheck-proc-inest",
        "proc logistic data=work.source inest=clin.dm(keep=bad);
model outcome = predictor;
run;",
        &[],
    );
}

#[test]
fn proc_datasets_append_data_skips_column_checks() {
    validate(
        "recheck-proc-append-data",
        "proc datasets library=work;
append base=work.scratch data=clin.dm(keep=bad);
run;
quit;",
        &[],
    );
}

#[test]
fn macro_local_let_prevents_resolution_of_global_let() {
    validate(
        "recheck-macro-local-let",
        "%let src=clin.dm;
%macro m;
%local src;
%let src=work.x;
%mend;
data s;
set &src(keep=bad);
run;",
        &[],
    );
}

#[test]
fn sql_set_operators_keep_codelist_checks_in_first_query() {
    let ws = Workspace::new("recheck-sql-set-operators");
    let mut book = Workbook::new();
    let variables = book.add_worksheet().set_name("Variable Metadata").unwrap();
    variables.write_row(0, 0, ["Dataset Name", "Variable Name"]).unwrap();
    variables.write_row(1, 0, ["ADXX", "ID"]).unwrap();
    variables.write_row(2, 0, ["ADXX", "FLAG"]).unwrap();
    let codes = book.add_worksheet().set_name("Codelist").unwrap();
    codes.write_row(0, 0, ["Codelist Name", "Code"]).unwrap();
    codes.write_row(1, 0, ["ADXX.FLAG", "A"]).unwrap();
    book.save(ws.root.join("study.xlsx")).unwrap();

    let code = "proc sql;
select a.id from adam.adxx a where a.flag='BAD'
intersect select b.id from adam.adxx b;
select a.id from adam.adxx a where a.flag='BAD'
union select b.id from adam.adxx b;
select a.id from adam.adxx a where a.flag='BAD'
except select b.id from adam.adxx b;
quit;";
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_findings(
        &result,
        &[("SAS041", 2, 43, &["FLAG"]), ("SAS041", 4, 43, &["FLAG"]), ("SAS041", 6, 43, &["FLAG"])],
    );
}

#[test]
fn where_also_checks_codelist_at_opening_quote() {
    validate(
        "recheck-where-also",
        "data scratch;
set adam.adxx;
where paramcd='MARKA';
where also paramcd='BAD';
run;",
        &[("SAS041", 4, 20, &["PARAMCD"])],
    );
}
