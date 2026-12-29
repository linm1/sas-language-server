use std::thread;
use std::time::Duration;

use lsp_server::{Connection, Message, Notification, Request, RequestId, Response};
use lsp_types::Url;
use sas_language_server::server::Server;
use serde_json::{Value, json};

use super::{Workspace, assert_findings, study_settings, workbook};

#[test]
fn sas040_checks_input_options_and_qualified_sql_columns() {
    let ws = Workspace::with_workbook("input-options");
    ws.write("inputs.sas", r#"data scratch;
/* é😀 */ set clin.dm(keep=studyid badkeep);
set clin.dm(drop=baddrop);
set clin.adxx(rename=(extra=studyid studyid=brandnew));
set clin.dm(where=(upcase(studyid) = "NOPE" and missing(studyid) is null and missingvar ge 1.25));
set clin.dm(where=(studyid not in ("A", "B") or studyid between "C" and "D" or studyid contains "E" or studyid like "F" or studyid is missing));
run;
data scratch;
merge clin.dm(keep=badmerge) clin.qs;
by studyid;
run;
data scratch;
update clin.dm(keep=badupdate) clin.qs;
by studyid;
run;
data scratch;
modify clin.dm(keep=badmodify);
run;
proc sort data=clin.dm(keep=badproc) out=work.copy;
by studyid;
run;
proc sql;
  select d.badselect, qs.badtable, unqualified, w.ignored
  from clin.dm as d join clin.qs on d.studyid = qs.qstestcd
  join work.dm as w on d.studyid = w.studyid;
  select d.ignored from work.dm as d;
quit;
data scratch;
set clin.dm(where=(studyid.ignored = "ABC"));
run;
proc compare base=work.copy compare=clin.dm(keep=badcompare);
run;
"#);
    let (_, report, _) = ws.check(study_settings(), &["inputs.sas"]);
    assert_findings(
        &report["files"][0],
        &[
            ("SAS040", 2, 36, &["DM", "BADKEEP"]),
            ("SAS040", 3, 18, &["DM", "BADDROP"]),
            ("SAS040", 4, 23, &["ADXX", "EXTRA"]),
            ("SAS040", 5, 78, &["DM", "MISSINGVAR"]),
            ("SAS040", 9, 20, &["DM", "BADMERGE"]),
            ("SAS040", 13, 21, &["DM", "BADUPDATE"]),
            ("SAS040", 17, 21, &["DM", "BADMODIFY"]),
            ("SAS040", 19, 29, &["DM", "BADPROC"]),
            ("SAS040", 23, 12, &["DM", "BADSELECT"]),
            ("SAS040", 23, 26, &["QS", "BADTABLE"]),
            ("SAS040", 31, 50, &["DM", "BADCOMPARE"]),
        ],
    );
}

#[test]
fn lsp_publishes_sas040_with_its_rule_code_from_initialization_options() {
    let ws = Workspace::with_workbook("lsp-diagnostics");
    let root_uri = Url::from_file_path(&ws.root).unwrap();
    let uri = Url::from_file_path(ws.root.join("opened.sas")).unwrap();
    let (server, client) = Connection::memory();
    let server = thread::spawn(move || Server::serve(&server).unwrap());
    let send = |message: Message| client.sender.send(message).unwrap();
    let notify = |method: &str, params| send(Notification::new(method.into(), params).into());
    let receive = || loop {
        match client.receiver.recv_timeout(Duration::from_secs(10)).expect("the server answers") {
            Message::Request(request) => send(Response::new_ok(request.id, Value::Null).into()),
            message => break message,
        }
    };
    let request = |id, method: &str, params| {
        let id = RequestId::from(id);
        send(Request::new(id.clone(), method.into(), params).into());
        loop {
            if let Message::Response(response) = receive()
                && response.id == id
            {
                assert!(response.error.is_none(), "{method}: {response:?}");
                break;
            }
        }
    };
    request(
        1,
        "initialize",
        json!({"capabilities": {}, "rootUri": root_uri, "initializationOptions": study_settings()}),
    );
    notify("initialized", json!({}));
    notify(
        "textDocument/didOpen",
        json!({"textDocument": {"uri": uri, "languageId": "sas", "version": 1,
            "text": "data scratch; set clin.dm(keep=absent); run;\n"}}),
    );
    let diagnostics = loop {
        if let Message::Notification(notification) = receive()
            && notification.method == "textDocument/publishDiagnostics"
            && notification.params["uri"] == uri.as_str()
        {
            break notification.params;
        }
    };
    request(2, "shutdown", Value::Null);
    notify("exit", Value::Null);
    server.join().unwrap();
    assert!(
        diagnostics["diagnostics"].as_array().unwrap().iter().any(|item| item["code"] == "SAS040"),
        "{diagnostics}"
    );
}

#[test]
fn sas040_limits_spec_references_by_libref_and_skips_dynamic_options() {
    let ws = Workspace::with_workbook("librefs");
    ws.write(
        "librefs.sas",
        r#"data scratch;
set dm(keep=onelevel) work.dm(keep=workonly);
set sashelp.dm(keep=help) sasuser.dm(keep=useronly);
set staging.dm(keep=otherlib) clin.nosuch(keep=unknown);
set clin.dm(keep=a-z drop=a--z) clin.dm(keep=a:);
set clin.dm(keep=typo &names drop=typo %names());
set clin.dm(where=(typo = &value)) clin.dm(rename=(typo=&newname));
set CLIN.dM(keep=reported);
run;
data clin.dm(drop=outputonly);
run;
proc print data=clin.dm(keep=procinput);
run;
"#,
    );
    let settings = json!({
        "specWorkbooks": [{"path": "study.xlsx", "librefs": ["ClIn", "WORK", "SASHELP", "SASUSER"]}]
    });
    let (_, report, _) = ws.check(settings, &["librefs.sas"]);
    assert_findings(
        &report["files"][0],
        &[("SAS040", 8, 18, &["DM", "REPORTED"]), ("SAS040", 12, 30, &["DM", "PROCINPUT"])],
    );
}

#[test]
fn resolves_only_unique_top_level_literal_let_values() {
    let ws = Workspace::with_workbook("let");
    ws.write(
        "macro.sas",
        r#"%let Member = DM;
%let Src = clin.dm;
%let target = work.adxx;
%let duplicate = dm;
%let DUPLICATE = dm;
%let chained = &Member;
%let computed = %upcase(dm);
%let multiple = dm qs;
%macro hidden;
  %let local = dm;
%mend hidden;
data &target.;
set clin.&member.(keep=memberbad);
set &SRC(keep=sourcebad);
set clin.&duplicate.(keep=dupebad);
set clin.&chained.(keep=chainbad);
set clin.&computed.(keep=funcbad);
set clin.&multiple.(keep=multibad);
set clin.&local.(keep=localbad);
set clin.&unset.(keep=unsetbad);
set %choose()(keep=macrobad);
keep studyid paramcd aval adtc flag term adt plain fallback extra;
run;
"#,
    );
    let (_, report, _) = ws.check(study_settings(), &["macro.sas"]);
    assert_findings(
        &report["files"][0],
        &[
            ("SAS040", 13, 24, &["DM", "MEMBERBAD"]),
            ("SAS040", 14, 15, &["DM", "SOURCEBAD"]),
            ("SAS042", 22, 61, &["ADXX", "EXTRA"]),
        ],
    );
}

#[test]
fn sas041_checks_literal_assignments_and_comparisons_but_skips_unknown_values() {
    let ws = Workspace::with_workbook("codelist");
    ws.write(
        "codelist.sas",
        r#"data adxx;
paramcd = "bad1";
if paramcd EQ 'bad2' then x=1;
if paramcd ^= "bad3" then x=1;
if paramcd ~= "bad4" then x=1;
if paramcd ¬= "bad5" then x=1;
if paramcd NE "bad6" then x=1;
if paramcd in ("MARKA", "bad7", "bad8") then x=1;
if paramcd not in ("bad9") then x=1;
if "bad10" = paramcd then x=1;
paramcd = "marka";
paramcd = "MARKA  ";
paramcd = "";
paramcd = "  ";
paramcd = "bad&value";
paramcd = "bad%value";
if upcase(paramcd) = "notbare" then x=1;
if trim(paramcd) = "notbare" then x=1;
if paramcd = cat("notbare", "literal") then x=1;
plain = "no codelist";
term = "external codelist";
flag = "A";
flag = "B";
flag = "C";
fallback = "1";
fallback = "wrong";
paramcd = " MARKA";
extra = "unused list";
run;
"#,
    );
    let (_, report, _) = ws.check(study_settings(), &["codelist.sas"]);
    assert_findings(
        &report["files"][0],
        &[
            ("SAS041", 2, 11, &["PARAMCD"]),
            ("SAS041", 3, 15, &["PARAMCD"]),
            ("SAS041", 8, 25, &["PARAMCD"]),
            ("SAS041", 8, 33, &["PARAMCD"]),
            ("SAS041", 10, 4, &["PARAMCD"]),
            ("SAS041", 11, 11, &["PARAMCD"]),
            ("SAS041", 24, 8, &["FLAG"]),
            ("SAS041", 26, 12, &["FALLBACK"]),
            ("SAS041", 27, 11, &["PARAMCD"]),
        ],
    );
}

#[test]
fn sas041_accepts_quoted_derivation_and_mapping_values_for_relevant_variables() {
    let ws = Workspace::with_workbook("quoted-spec-values");
    ws.write(
        "mapped.sas",
        r#"data adxx;
set clin.dm;
paramcd = 'DERIVED';
if paramcd in ("MAPPED", "UNQUOTED", 'MARKA') then output;
paramcd = 'OTHER';
run;
"#,
    );
    ws.write("target.sas", "data dm;\nparamcd = 'DERIVED';\nparamcd = 'MAPPED';\nrun;\n");
    ws.write(
        "without_read.sas",
        r#"data adxx;
paramcd = 'DERIVED';
paramcd = 'MAPPED';
run;
"#,
    );
    let (_, report, _) = ws.check(study_settings(), &["mapped.sas", "target.sas", "without_read.sas"]);
    assert_findings(&report["files"][2], &[("SAS041", 2, 11, &["PARAMCD"]), ("SAS041", 3, 11, &["PARAMCD"])]);
    assert_findings(&report["files"][0], &[("SAS041", 4, 26, &["PARAMCD"]), ("SAS041", 5, 11, &["PARAMCD"])]);
    assert_findings(&report["files"][1], &[]);
}

#[test]
fn sas041_skips_negated_groups_and_delete_conditions() {
    let ws = Workspace::with_workbook("exclude-records");
    ws.write(
        "exclude.sas",
        r#"data adxx;
if not (paramcd = "DROP1") then output;
if ^(paramcd in ("DROP2")) then output;
if ~(paramcd = "DROP3") then output;
if paramcd = "DROP4" then delete;
if (paramcd in ("DROP5") or "DROP6" = paramcd) then delete;
/* é😀 */ if paramcd = "BAD1" then output;
if paramcd in ("BAD2") then paramcd = "BAD3";
if paramcd = "DROP7" then delete; else paramcd = "BAD4";
if not (paramcd = "DROP8") and paramcd = "BAD5" then output;
run;
"#,
    );
    let (_, report, _) = ws.check(study_settings(), &["exclude.sas"]);
    assert_findings(
        &report["files"][0],
        &[
            ("SAS041", 7, 24, &["PARAMCD"]),
            ("SAS041", 8, 16, &["PARAMCD"]),
            ("SAS041", 8, 39, &["PARAMCD"]),
            ("SAS041", 9, 50, &["PARAMCD"]),
            ("SAS041", 10, 42, &["PARAMCD"]),
        ],
    );
}

#[test]
fn sas041_unions_spec_reads_and_targets_including_proc_out_and_create_table() {
    let ws = Workspace::with_workbook("sql-codelist");
    ws.write(
        "sort.sas",
        r#"proc sort data=clin.dm out=work.adxx;
by studyid;
run;
data scratch;
paramcd = "MARKA";
paramcd = "SOURCE";
paramcd = "SHADOWED";
run;
"#,
    );
    ws.write(
        "query.sas",
        r#"proc sql;
create table work.adxx as
  select "MARKA" as paramcd, "SOURCE" as paramcd2
  from clin.dm as d
  where d.paramcd in ("SOURCE", "MARKA", "BOGUS");
select "SOURCE" as paramcd from clin.dm;
select "SQLBAD" as paramcd from clin.dm;
quit;
"#,
    );
    ws.write("scratch.sas", "data scratch; paramcd = \"BOGUS\"; run;\n");
    let (_, report, _) = ws.check(study_settings(), &["sort.sas", "query.sas", "scratch.sas"]);
    assert_findings(&report["files"][0], &[("SAS041", 7, 11, &["PARAMCD"])]);
    assert_findings(&report["files"][1], &[("SAS041", 5, 42, &["PARAMCD"]), ("SAS041", 7, 8, &["PARAMCD"])]);
    assert_findings(&report["files"][2], &[]);
}

#[test]
fn sas042_and_sas043_check_data_output_keep_lists() {
    let ws = Workspace::with_workbook("keep");
    ws.write(
        "keep.sas",
        r#"data adxx;
keep studyid typo extra;
run;
data nowhere.adxx(keep=studyid bogus extra);
run;
data work.adxx;
keep StudyID ADTC ParamCD AVAL flag term adt plain Fallback;
run;
data scratch;
keep studyid typo extra;
run;
data adxx(keep=studyid);
keep paramcd phantom;
run;
data adxx;
keep studyid;
keep paramcd;
run;
data adxx;
keep studyid &names typo;
run;
data adxx(keep=studyid %names() typo);
run;
data adxx;
keep studyid-adtc unknown_range;
run;
data adxx;
keep studyid--adtc unknown_order;
run;
data adxx;
keep studyid: unknown_prefix;
run;
"#,
    );
    let (_, report, _) = ws.check(study_settings(), &["keep.sas"]);
    let missing: &[&str] = &["ADXX", "ADTC", "PARAMCD", "AVAL", "FLAG", "TERM", "ADT", "PLAIN", "FALLBACK"];
    assert_findings(
        &report["files"][0],
        &[
            ("SAS043", 2, 1, missing),
            ("SAS042", 2, 14, &["ADXX", "TYPO"]),
            ("SAS042", 2, 19, &["ADXX", "EXTRA"]),
            ("SAS043", 4, 19, missing),
            ("SAS042", 4, 32, &["ADXX", "BOGUS"]),
            ("SAS042", 4, 38, &["ADXX", "EXTRA"]),
            ("SAS042", 13, 14, &["ADXX", "PHANTOM"]),
        ],
    );
}

#[test]
fn sas043_lists_20_missing_names_in_workbook_order_and_counts_the_rest() {
    let ws = Workspace::new("keep-cap");
    workbook::wide(&ws.root.join("wide.xlsx"));
    ws.write("wide.sas", "data wide;\nkeep VAR00;\nrun;\n");
    let (_, report, _) = ws.check(json!({"specWorkbooks": ["wide.xlsx"]}), &["wide.sas"]);
    assert_findings(&report["files"][0], &[("SAS043", 2, 1, &["WIDE", "and 2 more"])]);
    let finding =
        &report["files"][0]["findings"].as_array().unwrap().iter().find(|finding| finding["rule"] == "SAS043").unwrap()
            ["message"];
    let message = finding.as_str().unwrap();
    let names: Vec<_> =
        message.split(|ch: char| !ch.is_ascii_alphanumeric()).filter(|word| word.starts_with("VAR")).collect();
    assert_eq!(
        names,
        [
            "VAR22", "VAR21", "VAR20", "VAR19", "VAR18", "VAR17", "VAR16", "VAR15", "VAR14", "VAR13", "VAR12", "VAR11",
            "VAR10", "VAR09", "VAR08", "VAR07", "VAR06", "VAR05", "VAR04", "VAR03",
        ],
        "{message}"
    );
}

#[test]
fn sas044_checks_label_length_and_format_values_in_both_statement_forms() {
    let ws = Workspace::with_workbook("attributes");
    ws.write(
        "attributes.sas",
        r#"data adxx;
label studyid="study Identifier" adtc="ISO Date   " extra="Ignored" newvar="Ignored";
length studyid $6 adtc 10 aval $8 flag $21 plain $12;
format adt yymmdd10. adtc $char10.;
run;
data work.adxx;
attrib adtc length=$9 label="Bad date"
       aval length=4 label='Marker "value"'
       adt format=mmddyy10.;
run;
data adxx;
length term 8 flag $4;
format adt dAtE9.;
run;
data adxx;
label studyid="Wrong&title";
attrib adtc length=$10 label="Wrong%title";
format adt %makefmt();
run;
data scratch;
length studyid $6;
label studyid="Wrong";
format adt yymmdd10.;
run;
"#,
    );
    let (_, report, _) = ws.check(study_settings(), &["attributes.sas"]);
    assert_findings(
        &report["files"][0],
        &[
            ("SAS044", 2, 15, &["ADXX", "STUDYID"]),
            ("SAS044", 3, 16, &["ADXX", "STUDYID"]),
            ("SAS044", 3, 24, &["ADXX", "ADTC"]),
            ("SAS044", 3, 32, &["ADXX", "AVAL"]),
            ("SAS044", 4, 12, &["ADXX", "ADT"]),
            ("SAS044", 7, 20, &["ADXX", "ADTC"]),
            ("SAS044", 7, 29, &["ADXX", "ADTC"]),
            ("SAS044", 8, 20, &["ADXX", "AVAL"]),
            ("SAS044", 9, 19, &["ADXX", "ADT"]),
            ("SAS044", 12, 13, &["ADXX", "TERM"]),
        ],
    );
}

#[test]
fn sas044_skips_work_copies_of_spec_inputs() {
    let ws = Workspace::with_workbook("work-copies");
    ws.write(
        "copied.sas",
        "data adxx;\nset adam.adxx;\nformat adt e8601da.;\nrun;\n\
         data WoRk.AdXx;\nset adam.adxx;\nformat adt e8601da.;\nrun;\n",
    );
    ws.write("derived.sas", "data adxx;\nset clin.dm;\n/* é😀 */ format adt e8601da.;\nrun;\n");
    ws.write("permanent.sas", "data output.adxx;\nset adam.adxx;\nformat adt e8601da.;\nrun;\n");
    ws.write("unlisted.sas", "data work.adxx;\nset staging.adxx;\nformat adt e8601da.;\nrun;\n");
    let settings = json!({"specWorkbooks": [{"path": "study.xlsx", "librefs": ["adam", "clin"]}]});
    let (_, report, _) = ws.check(settings, &["copied.sas", "derived.sas", "permanent.sas", "unlisted.sas"]);
    assert_findings(&report["files"][1], &[("SAS044", 3, 22, &["ADXX", "ADT"])]);
    assert_findings(&report["files"][2], &[("SAS044", 3, 12, &["ADXX", "ADT"])]);
    assert_findings(&report["files"][3], &[("SAS044", 3, 12, &["ADXX", "ADT"])]);
    assert_findings(&report["files"][0], &[]);
}
