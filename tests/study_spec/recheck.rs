use rust_xlsxwriter::Workbook;
use serde_json::{Value, json};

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
fn sql_select_item_comparisons_check_codelists() {
    let ws = flag_workbook("recheck-sql-select-comparisons");
    let code = "proc sql; select a.flag='BAD' as invalid from clin.dm a; quit;
proc sql; select distinct a.flag='BAD' as x from clin.dm a; quit;
proc sql; select unique a.flag='BAD' as x from clin.dm a; quit;
proc sql; select a.id, a.flag='BAD' as y from clin.dm a; quit;";
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_findings(
        &result,
        &[
            ("SAS041", 1, 25, &["FLAG"]),
            ("SAS041", 2, 34, &["FLAG"]),
            ("SAS041", 3, 32, &["FLAG"]),
            ("SAS041", 4, 31, &["FLAG"]),
        ],
    );
}

fn flag_workbook(name: &str) -> Workspace {
    workbook(
        name,
        &[
            ["DM", "ID", "text"],
            ["DM", "FLAG", "text"],
            ["DM", "LABEL", "text"],
            ["DM", "COMPRESS", "text"],
            ["DM", "ADT", "integer"],
            ["ADX", "FLAG", "text"],
            ["ADXX", "ID", "text"],
            ["ADXX", "FLAG", "text"],
            ["ADXX", "LABEL", "text"],
        ],
        &[["FLAG", "A"], ["LABEL", "Other"], ["COMPRESS", "NO"]],
    )
}

fn workbook(name: &str, variables: &[[&str; 3]], codelists: &[[&str; 2]]) -> Workspace {
    let ws = Workspace::new(name);
    let mut book = Workbook::new();
    let metadata = book.add_worksheet().set_name("Variable Metadata").unwrap();
    metadata.write_row(0, 0, ["Dataset Name", "Variable Name", "Variable Type"]).unwrap();
    for (row, &fields) in variables.iter().enumerate() {
        metadata.write_row(row as u32 + 1, 0, fields).unwrap();
    }
    let codes = book.add_worksheet().set_name("Codelist").unwrap();
    codes.write_row(0, 0, ["Codelist Name", "Code"]).unwrap();
    for (row, &fields) in codelists.iter().enumerate() {
        codes.write_row(row as u32 + 1, 0, fields).unwrap();
    }
    book.save(ws.root.join("study.xlsx")).unwrap();
    ws
}

#[test]
fn sql_dataset_options_do_not_check_codelists() {
    let ws = flag_workbook("recheck-sql-dataset-options");
    let code = "proc sql;
create table adxx(label='Analysis Dataset') as select label from clin.dm;
select * from clin.dm(label='Demographics');
select * from clin.dm(compress='YES');
quit;";
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_findings(&result, &[]);
}

#[test]
fn sql_subquery_in_from_clause_with_macro_code_is_skipped() {
    let ws = flag_workbook("recheck-sql-subquery-macro-alias");
    let code = "proc sql;
select s.renamed from (select a.renamed from adam.adx(rename=(flag=renamed)) as a) as s,
    work.extra as &extra_alias;
select s.id from (select a.typo as id from adam.adx as a) as s, work.extra as &extra_alias;
quit;";
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_findings(&result, &[]);
}

#[test]
fn sql_select_can_use_renamed_input_column() {
    let ws = flag_workbook("recheck-sql-renamed-input");
    let code = "proc sql;
select a.renamed from adam.adx(rename=(flag=renamed)) as a;
quit;";
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_findings(&result, &[]);
}

#[test]
fn sql_update_and_alter_expressions_with_macro_code_skip_codelists() {
    let ws = flag_workbook("recheck-sql-update-alter-macro");
    let code = "data adxx; set clin.dm; run;
proc sql;
update adxx set id = case when &neg (flag='BAD') then 'Y' end;
alter table adxx add constraint ck check (flag='BAD' and &cond);
quit;";
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_findings(&result, &[]);
}

#[test]
fn dataset_where_option_does_not_treat_put_formats_as_variables() {
    let ws = flag_workbook("recheck-where-put-formats");
    let code = "data scratch;
set clin.dm(where=(put(adt, date9.) = '01JAN2020'));
set clin.dm(where=(put(adt, best12.) = '42'));
set clin.dm(where=(put(id, $char8.) = 'ABC'));
set clin.dm(where=(flag='BAD'));
run;";
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_findings(&result, &[("SAS041", 5, 25, &["FLAG"])]);
}

#[test]
fn sql_column_modifiers_preserve_comparison_checks() {
    let ws = flag_workbook("recheck-sql-column-modifiers");
    let code = "proc sql;
/* 🧪 */ select a.flag='BAD' label='x' from clin.dm a;
select a.flag='BAD' format=8. from clin.dm a;
select a.flag='BAD' informat=8. from clin.dm a;
select a.flag='BAD' length=4 from clin.dm a;
quit;";
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_findings(
        &result,
        &[
            ("SAS041", 2, 24, &["FLAG"]),
            ("SAS041", 3, 15, &["FLAG"]),
            ("SAS041", 4, 15, &["FLAG"]),
            ("SAS041", 5, 15, &["FLAG"]),
        ],
    );
}

#[test]
fn sql_transcode_preserves_creation_assignment_check() {
    validate(
        "recheck-sql-transcode",
        "proc sql;
create table adxx as select 'BAD' as flag transcode=no from clin.dm;
quit;",
        &[("SAS041", 2, 29, &["FLAG"])],
    );
}

#[test]
fn sql_order_and_group_by_check_comparisons() {
    let ws = flag_workbook("recheck-sql-order-group");
    let code = "proc sql;
select a.id from clin.dm a order by a.flag='BAD';
select a.id from clin.dm a group by a.flag='BAD';
quit;";
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_findings(&result, &[("SAS041", 2, 44, &["FLAG"]), ("SAS041", 3, 44, &["FLAG"])]);
}

#[test]
fn iterative_do_checks_while_and_until_comparisons() {
    let ws = flag_workbook("recheck-iterative-do");
    let code = "data scratch;
set clin.dm;
do i=1 to 2 while (flag='BAD');
end;
do i=1 to 2 until (flag='BAD');
end;
run;";
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_findings(&result, &[("SAS041", 3, 25, &["FLAG"]), ("SAS041", 5, 25, &["FLAG"])]);
}

#[test]
fn explicit_dataset_created_by_sql_does_not_check_scratch_keep() {
    let ws = Workspace::with_workbook("recheck-dataset-create-table");
    let code = "data scratch; flag='A'; keep flag; run;
proc sql; create table adxx as select flag from scratch; quit;";
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code, "dataset": "ADXX"}));
    assert_findings(&result, &[]);
}

#[test]
fn explicit_dataset_written_by_proc_sort_does_not_check_scratch_keep() {
    let ws = Workspace::with_workbook("recheck-dataset-proc-sort");
    let code = "data scratch; keep flag; run;
proc sort data=scratch out=adxx; by flag; run;";
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code, "dataset": "ADXX"}));
    assert_findings(&result, &[]);
}

#[test]
fn sql_where_with_macro_source_skips_its_subquery() {
    let ws = flag_workbook("recheck-sql-where-macro-subquery");
    let code = "%let ds=clin.dm;
proc sql; select a.id from clin.dm a where a.id in (select b.bogus from &ds b); quit;";
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_findings(&result, &[]);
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
fn proc_datasets_append_base_skips_column_checks() {
    validate("recheck-proc-append-base", "proc datasets; append base=clin.dm data=work.x(keep=bad); run;", &[]);
}

#[test]
fn proc_freq_data_option_checks_input_columns() {
    validate("recheck-proc-freq-data", "proc freq data=clin.dm(keep=bad); run;", &[("SAS040", 1, 29, &["DM", "BAD"])]);
}

#[test]
fn proc_freq_tables_out_supplies_target_codelist() {
    validate(
        "recheck-proc-freq-tables-out",
        "data work.src;
flag='A';
label flag='Source flag';
scratch=1;
keep flag scratch;
run;
proc freq data=work.src; tables flag / out=work.adxx; run;
proc sql; select 'BAD' as flag from work.src; quit;",
        &[("SAS041", 8, 18, &["FLAG"])],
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

fn assert_rule(mut result: Value, rule: &str, expected: &[ExpectedFinding<'_>]) {
    result["findings"].as_array_mut().unwrap().retain(|finding| finding["rule"] == rule);
    assert_findings(&result, expected);
}

fn validate_codelist(name: &str, code: &str, expected: &[ExpectedFinding<'_>]) {
    let ws = workbook(
        name,
        &[
            ["DM", "ID", "text"],
            ["DM", "FLAG", "text"],
            ["DM", "RESULT", "text"],
            ["DM", "COMPRESS", "text"],
            ["ADXX", "COMPRESS", "text"],
        ],
        &[["DM.FLAG", "A"], ["DM.COMPRESS", "NO"], ["ADXX.COMPRESS", "NO"]],
    );
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_rule(result, "SAS041", expected);
}

#[test]
fn sas041_sql_rename_after_drop_does_not_use_dropped_codelist() {
    validate_codelist(
        "sql-rename-after-drop",
        "proc sql; select a.flag from clin.dm(drop=flag rename=(result=flag)) as a where a.flag='B'; quit;",
        &[],
    );
}

#[test]
fn sas041_data_step_rename_after_drop_does_not_use_dropped_codelist() {
    validate_codelist(
        "data-rename-after-drop",
        "data x; set clin.dm(drop=flag rename=(result=flag)); if flag='B' then y=1; run;",
        &[],
    );
}

#[test]
fn sas041_sql_rename_swap_does_not_use_codelist_of_new_name() {
    validate_codelist(
        "sql-rename-swap",
        "proc sql; select a.flag from clin.dm(rename=(flag=result result=flag)) as a where a.flag='B'; quit;",
        &[],
    );
}

#[test]
fn sas041_sql_subquery_rename_name_literal_skips_codelist() {
    validate_codelist(
        "sql-subquery-rename-name-literal",
        "options validvarname=any; proc sql; select a.id from (clin.dm as a inner join work.extra as b on a.id=b.id) where exists (select t.id from work.temp(drop=flag rename=(result='flag'n)) as t where t.flag='B'); quit;",
        &[],
    );
}

#[test]
fn sas041_sql_rename_name_literal_skips_codelist() {
    validate_codelist(
        "sql-rename-name-literal",
        "proc sql; select a.flag from clin.dm(drop=flag rename=(result='flag'n)) as a where a.flag='B'; quit;",
        &[],
    );
}

#[test]
fn sas041_data_step_rename_name_literal_skips_codelist() {
    validate_codelist(
        "data-rename-name-literal",
        "data x; set clin.dm(drop=flag rename=(result='flag'n)); if flag='B' then y=1; run;",
        &[],
    );
}

#[test]
fn sas041_sql_unrenamed_column_checks_codelist_at_quote() {
    validate_codelist(
        "sql-unrenamed-codelist",
        "proc sql; select a.flag from clin.dm as a where a.flag='B'; quit;",
        &[("SAS041", 1, 56, &["FLAG"])],
    );
}

#[test]
fn sas041_data_step_unrenamed_variable_checks_codelist_at_quote() {
    validate_codelist(
        "data-unrenamed-codelist",
        "data x; set clin.dm; if flag='B' then y=1; run;",
        &[("SAS041", 1, 30, &["FLAG"])],
    );
}

fn validate_num_items_codelist(name: &str, code: &str, expected: &[ExpectedFinding<'_>]) {
    let ws = workbook(
        name,
        &[["DM", "ID", "text"], ["DM", "RESULT", "text"], ["DM", "NUM_ITEMS", "text"]],
        &[["DM.NUM_ITEMS", "A"]],
    );
    let result = ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}));
    assert_rule(result, "SAS041", expected);
}

#[test]
fn sas041_num_items_hash_attribute_with_input_options_is_ignored() {
    validate_num_items_codelist(
        "hash-attribute-input-options",
        "options validvarname=any; data work.want; set clin.dm(drop=num_items rename=(result=num_items id='subject id'n)); if _n_ = 1 then do; declare hash h(); h.defineKey('num_items'); h.defineDone(); end; if h.num_items = '0' then output; run;",
        &[],
    );
}

#[test]
fn sas041_num_items_hash_attribute_is_ignored() {
    validate_num_items_codelist(
        "hash-attribute",
        "options validvarname=any; data work.want; set clin.dm; if _n_ = 1 then do; declare hash h(); h.defineKey('num_items'); h.defineDone(); end; if h.num_items = '0' then output; run;",
        &[],
    );
}

#[test]
fn sas041_num_items_data_step_variable_is_checked_at_quote() {
    validate_num_items_codelist(
        "num-items-data-step-variable",
        "data work.want; set clin.dm; if num_items = '0' then output; run;",
        &[("SAS041", 1, 45, &["NUM_ITEMS"])],
    );
}

#[test]
fn sas041_num_items_sql_alias_is_checked_at_quote() {
    validate_num_items_codelist(
        "num-items-sql-alias",
        "proc sql; select a.id from clin.dm as a where a.num_items='0'; quit;",
        &[("SAS041", 1, 59, &["NUM_ITEMS"])],
    );
}

#[test]
fn sas041_create_table_skips_option_group_with_macro_variable() {
    validate_codelist(
        "sql-create-table-macro-variable",
        "%let opts = bufsize=64k; proc sql; create table adxx(&opts compress='YES') as select id from clin.dm; quit;",
        &[],
    );
}

#[test]
fn sas041_create_view_skips_option_group_with_macro_variable() {
    validate_codelist(
        "sql-create-view-macro-variable",
        "%let opts = bufsize=64k; proc sql; create view work.v(&opts compress='YES') as select id from clin.dm; quit;",
        &[],
    );
}

#[test]
fn sas041_create_table_skips_option_group_with_macro_call() {
    validate_codelist(
        "sql-create-table-macro-call",
        "proc sql; create table adxx(%dsopts() compress='YES') as select id from clin.dm; quit;",
        &[],
    );
}

fn check_parenthesized_join(name: &str, code: &str) {
    let ws = workbook(name, &[["DM", "ID", "text"]], &[]);
    ws.write("query.sas", code);
    let (_, report, _) = ws.check(study_settings(), &["query.sas"]);
    assert_rule(report["files"][0].clone(), "SAS040", &[]);
}

#[test]
fn sas040_parenthesized_join_does_not_bind_alias_as_library() {
    check_parenthesized_join(
        "sql-group-alias",
        "proc sql; select a.id from (a.scratch as b inner join clin.dm as a on b.id = a.id); quit;",
    );
}

#[test]
fn sas040_parenthesized_join_does_not_bind_table_as_library() {
    check_parenthesized_join(
        "sql-group-table",
        "proc sql; select dm.id from (dm.scratch join clin.dm on scratch.id = dm.id); quit;",
    );
}

fn validate_where_format(name: &str, expression: &str) -> Value {
    let ws = workbook(name, &[["DM", "ADT", "integer"]], &[]);
    let code = format!("data scratch;\nset clin.dm(where=({expression}));\nrun;");
    ws.mcp(study_settings()).ok("validate_sas", json!({"code": code}))
}

#[test]
fn sas040_where_format_ignores_left_alignment() {
    let result = validate_where_format("where-format-left", "put(adt, best12.-L) = '1'");
    assert_rule(result, "SAS040", &[]);
}

#[test]
fn sas040_where_format_ignores_left_alignment_after_space() {
    let result = validate_where_format("where-format-left-space", "put(adt, best12. -L) = '1'");
    assert_rule(result, "SAS040", &[]);
}

#[test]
fn sas040_where_numeric_format_ignores_right_alignment() {
    let result = validate_where_format("where-format-right", "put(adt, 8.-R) = '1'");
    assert_rule(result, "SAS040", &[]);
}

#[test]
fn sas040_where_numeric_format_ignores_center_alignment() {
    let result = validate_where_format("where-format-center", "put(adt, 8.-C) = '1'");
    assert_rule(result, "SAS040", &[]);
}

#[test]
fn sas040_where_format_still_checks_put_input_variable() {
    let mut result = validate_where_format("where-format-unknown-variable", "put(adtx, best12.-L)='1'");
    result["findings"].as_array_mut().unwrap().retain(|finding| finding["line"] == 2 && finding["column"] == 24);
    assert_rule(result, "SAS040", &[("SAS040", 2, 24, &["DM", "ADTX"])]);
}
