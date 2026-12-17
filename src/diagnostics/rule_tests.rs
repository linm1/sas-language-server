//! Positive and negative programs for every rule of `docs/validation/CONTRACT.md`.

use std::fs;

use lsp_types::{CodeActionOrCommand, NumberOrString, Position, Range, Url};

use super::{Finding, code_actions, diagnostics, findings};
use crate::document::Document;
use crate::language::Dialect;
use crate::roots::Roots;
use crate::text::Encoding;
use crate::workspace::Workspace;

fn parse(uri: &str, text: &str) -> Document {
    let uri = Url::parse(uri).unwrap();
    Document::new(uri, Dialect::Sas, 1, text.to_string(), Encoding::Utf16)
}

/// The findings of one rule in a program, checked in a workspace that holds other files.
fn found_in(others: &[&str], text: &str, rule: &str) -> Vec<Finding> {
    let mut workspace = Workspace::default();
    for (index, other) in others.iter().enumerate() {
        let document = parse(&format!("file:///other{index}.sas"), other);
        workspace.indexed.insert(document.uri, document.symbols);
    }
    let document = parse("file:///a.sas", text);
    findings(&workspace, &document).into_iter().filter(|finding| finding.rule == rule).collect()
}

fn found(text: &str, rule: &str) -> Vec<Finding> {
    found_in(&[], text, rule)
}

/// The 1-based lines and columns of the findings of a rule.
fn at(text: &str, rule: &str) -> Vec<(u32, u32)> {
    found(text, rule).iter().map(|f| (f.range.start.line + 1, f.range.start.character + 1)).collect()
}

fn count(text: &str, rule: &str) -> usize {
    found(text, rule).len()
}

fn none(programs: &[&str], rule: &str) {
    for program in programs {
        let found = found(program, rule);
        assert!(found.is_empty(), "{rule} in {program:?}: {:?}", found.iter().map(|f| &f.message).collect::<Vec<_>>());
    }
}

#[test]
fn every_finding_has_a_rule_id_a_hint_and_the_id_as_the_lsp_code() {
    let document = parse("file:///a.sas", "%macro a;\n%mend b;\ndata x;\n  y = (1 + 2;\nrun;\n");
    let workspace = Workspace::default();
    let all = findings(&workspace, &document);
    assert!(all.iter().all(|finding| finding.rule.starts_with("SAS") && !finding.hint.is_empty()), "{all:?}");
    let published = diagnostics(&workspace, &document);
    assert_eq!(published.len(), all.len());
    for (diagnostic, finding) in published.iter().zip(&all) {
        assert_eq!(diagnostic.code, Some(NumberOrString::String(finding.rule.to_string())));
        assert_eq!(diagnostic.severity, Some(finding.severity()));
    }
    let actions = code_actions(&document, Range::new(Position::new(0, 0), Position::new(9, 0)), &published);
    let titles: Vec<&str> = actions
        .iter()
        .filter_map(|a| match a {
            CodeActionOrCommand::CodeAction(a) => Some(a.title.as_str()),
            CodeActionOrCommand::Command(_) => None,
        })
        .collect();
    assert_eq!(titles, ["Change the %MEND name to a", "Insert `)`"]);
}

#[test]
fn a_document_publishes_at_most_200_diagnostics() {
    let text = "data a; goto x; run;\n".repeat(250);
    let document = parse("file:///a.sas", &text);
    assert_eq!(diagnostics(&Workspace::default(), &document).len(), 200);
}

#[test]
fn sas001_to_sas005_existing_checks() {
    assert_eq!(count("data a;\n  x = 'a' +* ;\nrun;\n) ) );\n", "SAS001").min(1), 1);
    assert_eq!(at("data a;\n  x = (1 + 2;\nrun;\n", "SAS002"), [(2, 13)]);
    assert_eq!(count("%if 1 %then %do;\n", "SAS002"), 1);
    assert_eq!(at("%macro report(ds);\n  %put x;\n", "SAS003"), [(1, 1)]);
    assert_eq!(count("%macro a;\n%mend b;\n", "SAS004"), 1);
    assert_eq!(count("data x;\n  goto nowhere;\nrun;\n", "SAS005"), 1);
    none(&["data x;\n  goto done;\n  done: return;\nrun;\n", "data x;\n  goto lbl;\n  %lbls;\nrun;\n"], "SAS005");
}

#[test]
fn sas006_and_sas007_existing_checks() {
    assert_eq!(count("%put &missing;\n", "SAS006"), 1);
    assert_eq!(found("%put &missing;\n", "SAS006")[0].severity(), lsp_types::DiagnosticSeverity::WARNING);
    assert!(found_in(&["%let missing = 1;\n"], "%put &missing;\n", "SAS006").is_empty());
    assert_eq!(count("%macro m; %local unused; %mend;\n", "SAS007"), 1);
}

#[test]
fn sas010_proc_sort_without_by_or_key() {
    assert_eq!(at("proc sort data=adam.adsl out=a;\nrun;\n", "SAS010"), [(1, 6)]);
    assert_eq!(count("PROC SORT data=a nodupkey; where x = 1; run;\n", "SAS010"), 1);
    none(
        &[
            "proc sort data=a; by usubjid descending aval; run;\n",
            "proc sort data=a; key x / descending; run;\n",
            "proc sort data=a; KEY x; run;\n",
            "proc sort data=a; &bystmt; run;\n",
            "proc sort data=a; %sortkeys; run;\n",
            "proc sort data=a; %if &x %then %do; by y; %end; run;\n",
            "proc sort data=a; %include 'by.sas'; run;\n",
            "%macro s; proc sort data=a; by x; run; %mend;\n",
        ],
        "SAS010",
    );
}

#[test]
fn sas011_end_without_do() {
    assert_eq!(at("data a; run;\n%end;\n", "SAS011"), [(2, 1)]);
    assert_eq!(count("%macro m; %end; %mend;\n", "SAS011"), 1);
    none(
        &[
            "%if &x %then %do;\n  %put a;\n%end;\n",
            "%macro m; %do i = 1 %to 3; data d&i; run; %end; %mend;\n",
            "%macro m(a);\n%if &a %then %do;\n  %put x;\n%end;\n",
        ],
        "SAS011",
    );
}

#[test]
fn sas012_macro_statements_in_open_code() {
    assert_eq!(at("%if &a %then %if &b %then %do; %end;\n", "SAS012"), [(1, 14)]);
    assert_eq!(count("%if &a %then %do; %if &b %then %do; %end; %end;\n", "SAS012"), 1);
    assert_eq!(count("%if &a %then %put x;\n", "SAS012"), 1);
    assert_eq!(count("%if &a %then %do; %end;\n%else %put y;\n", "SAS012"), 1);
    assert_eq!(count("%do;\n  %put x;\n%end;\n", "SAS012"), 1);
    assert_eq!(count("%do i = 1 %to 3;\n%end;\n", "SAS012"), 1);
    assert_eq!(count("%do %while (&x);\n%end;\n", "SAS012"), 1);
    assert_eq!(count("%do %until (&x);\n%end;\n", "SAS012"), 1);
    assert_eq!(count("%if &a %then %do i = 1 %to 3; %end;\n", "SAS012"), 1);
    assert_eq!(count("data a; set %if &x %then b; %else c;; run;\n", "SAS012"), 2);
    none(
        &[
            "%if %sysfunc(exist(a)) %then %do;\n  proc print data=a; run;\n%end;\n%else %do;\n  %put none;\n%end;\n",
            "%if &x = 1 %then %do; data a; set b; run; %end;\n",
            "%macro m; %if &a %then %if &b %then %put x; %do i = 1 %to 3; %end; %mend;\n",
            "%macro m(a);\n%if &a %then %put x;\n",
        ],
        "SAS012",
    );
}

#[test]
fn sas013_unknown_procedures() {
    assert_eq!(at("proc frq data=a; run;\n", "SAS013"), [(1, 6)]);
    none(
        &[
            "proc lifereg data=a; run;\n",
            "PROC LifeTest data=a; run;\n",
            "proc sql; quit;\n",
            "proc iml; quit;\n",
            "proc sgplot data=a; run;\n",
            "proc mianalyze; run;\n",
            "proc power; run;\n",
            "proc cdisc model=sdtm; run;\n",
        ],
        "SAS013",
    );
    let mut workspace = Workspace::default();
    workspace.settings.procedures = vec!["FRQ".to_string()];
    let document = parse("file:///a.sas", "proc frq data=a; run;\n");
    assert!(findings(&workspace, &document).iter().all(|finding| finding.rule != "SAS013"));
}

#[test]
fn sas020_reference_in_the_step_of_its_symput() {
    let text = "data _null_;\n  call symputx('n', 5);\n  x = &n;\n  y = \"é &N.\";\nrun;\n";
    assert_eq!(at(text, "SAS020"), [(3, 7), (4, 10)]);
    assert_eq!(count("data _null_; CALL SYMPUT(\"tot\", x); y = &tot; run;\n", "SAS020"), 1);
    assert_eq!(
        count("%macro m;\n%local k;\ndata _null_; call symputx('k', 1); x = \"&k\"; run;\n%mend m;\n", "SAS020"),
        1
    );
    none(
        &[
            "data _null_; call symputx('n', 5); run;\n%put &n;\n",
            "data _null_; call symputx('n', 5); x = '&n'; y = symget('n'); z = &m; run;\n",
            "data _null_; call symputx(cats('n', i), 5); x = &n; run;\n",
            "data _null_; call symputx('n', 5); run;\ndata b; x = &n; run;\n",
            "%let n = 1;\ndata _null_; old = &n; call symputx('n', 5); run;\n",
            "%macro m(n);\ndata _null_; if x = \"&n\" then call symput('n', x); run;\n%mend m;\n",
        ],
        "SAS020",
    );
}

#[test]
fn sas020_a_parameter_of_another_macro_is_not_an_earlier_value() {
    let text = "%macro m(n); %put &n; %mend;\ndata _null_; call symputx('n', 5); x = &n; run;\n";
    assert_eq!(count(text, "SAS020"), 1);
}

#[test]
fn sas011_a_do_in_a_comment_does_not_open_a_block() {
    for comment in ["%* %do;", "* %do;", "/* %do */"] {
        assert_eq!(count(&format!("%macro m;\n{comment}\n%end;\n%mend m;\n"), "SAS011"), 1, "{comment}");
    }
}

#[test]
fn sas023_destinations_are_told_apart_by_id() {
    let open = "ods pdf (id=a) file='a.pdf';\nods pdf (id=b) file='b.pdf';\nods pdf (id=a) close;\n";
    assert_eq!(at(open, "SAS023"), [(2, 1)]);
    assert_eq!(count("ods pdf(id=a) file='a.pdf';\nods pdf close;\n", "SAS023"), 1);
    assert_eq!(count("ods pdf file='a.pdf';\nods pdf(id=a) close;\n", "SAS023"), 1);
    let options = "ods excel (id=a) file='a.xlsx' options(sheet_name='Exposure');\n";
    assert_eq!(count(&format!("{options}ods excel (id=a) close;\n"), "SAS023"), 0);
    assert_eq!(count(&format!("{options}ods excel close;\n"), "SAS023"), 1);
    none(
        &["ods pdf(id=a) file='a.pdf';\nods pdf(ID=A) close;\n", "ods pdf(id=a) file='a.pdf';\nods _all_ close;\n"],
        "SAS023",
    );
}

#[test]
fn sas025_text_with_a_semicolon_is_not_taken_for_code() {
    assert_eq!(at("%let study = 1;\nfootnote 'Study &study; final analysis';\n", "SAS025"), [(2, 17)]);
    assert_eq!(count("%let set = 1;\ntitle 'settings &set; 5\" wide';\n", "SAS025"), 1);
    none(&["%let t = 1;\ndata _null_; put '%let a = &t;'; put ' data x; set &t; run;'; run;\n"], "SAS025");
}

#[test]
fn sas021_first_and_last_without_the_by_variable() {
    assert_eq!(at("data b; set a; by usubjid;\n  if first.paramcd then n = 0;\nrun;\n", "SAS021"), [(2, 6)]);
    assert_eq!(count("data b; set a; if LAST.usubjid; run;\n", "SAS021"), 1);
    assert_eq!(count("data b; set a; by x; y = ifn(last.z, 1, 0); run;\n", "SAS021"), 1);
    none(
        &[
            "data b; set a; by usubjid paramcd; if first.paramcd then n = 0; if Last.USUBJID; run;\n",
            "data b; set a; by descending dt notsorted; if first.dt; run;\n",
            "data b; do until (last.id); set a; by id; end; if first.id then x = 1; run;\n",
            "data b; set a; by &byvars; if first.usubjid; run;\n",
            "data b; set a; by x: ; if first.xa; run;\n",
            "data b; set a; %bystmt; if first.usubjid; run;\n",
            "data b; set a; x = 'first.y'n; run;\n",
            "data b; declare hash first(); rc = first.find(); run;\n",
            "proc report data=a; column x; compute x; y = first.sum; endcomp; run;\n",
        ],
        "SAS021",
    );
}

#[test]
fn sas022_merge_without_by() {
    assert_eq!(at("data c;\n  merge a b;\nrun;\n", "SAS022"), [(2, 3)]);
    assert_eq!(count("data c; merge d1-d3; run;\n", "SAS022"), 1);
    assert_eq!(count("data c; merge d: ; run;\n", "SAS022"), 1);
    assert_eq!(count("data c; merge a(in=x) b(where=(y > 1)); if x; run;\n", "SAS022"), 1);
    assert!(found("data c; merge a b; run;\n", "SAS022")[0].hint.contains("MERGENOBY"));
    none(
        &[
            "data c; merge a b; by usubjid; run;\n",
            "data c; merge a(in=x); run;\n",
            "data c; merge a b; %byvars; run;\n",
            "data c; merge a b; &bystmt; run;\n",
            "data c; merge a b; %if &x %then %do; by y; %end; run;\n",
            "data c; set a b; run;\n",
        ],
        "SAS022",
    );
}

#[test]
fn sas023_ods_destination_left_open() {
    assert_eq!(at("ods rtf file='a.rtf';\nproc print; run;\n", "SAS023"), [(1, 1)]);
    for program in [
        "ods pdf file='a.pdf' style=journal;\n",
        "ods excel file='a.xlsx' options(sheet_name='x');\n",
        "ods html body='a.html';\nods rtf close;\n",
        "ods powerpoint file=ppt;\n",
        "ods word file='a.docx';\n",
        "ods tagsets.excelxp file='a.xml' style=minimal;\n",
        "ods rtf close;\nods rtf file='a.rtf';\n",
        "ods rtf file='a.rtf';\n%put done;\n",
    ] {
        assert_eq!(count(program, "SAS023"), 1, "{program}");
    }
    none(
        &[
            "ods rtf file='a.rtf' bodytitle startpage=no;\nproc print; run;\nods rtf close;\n",
            "ods RTF file='a.rtf';\nods _all_ close;\n",
            "ods tagsets.excelxp body='a.xml';\nods tagsets.excelxp close;\n",
            "ods pdf(id=a) file='a.pdf';\nods pdf(id=a) close;\n",
            "ods listing close;\nods rtf;\nods select all;\nods html;\n",
            "ods listing file='x.lst';\nods output summary=a;\n",
            "ods rtf file='a.rtf';\n%report;\n%closertf;\n",
            "ods rtf file='a.rtf';\n%include 'close.sas';\n",
            "%macro c; ods rtf close; %mend;\nods rtf file='a.rtf';\n%c;\n",
        ],
        "SAS023",
    );
}

#[test]
fn sas024_missing_include_files() {
    let base = std::env::temp_dir().join(format!("sas-include-{}", std::process::id()));
    let root = base.join("root");
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::write(root.join("setup.sas"), "").unwrap();
    fs::write(root.join("sub").join("near.sas"), "").unwrap();
    fs::write(base.join("outside.sas"), "").unwrap();
    let workspace = Workspace { roots: Roots::new(std::slice::from_ref(&root)), ..Workspace::default() };
    let uri = Url::from_file_path(root.join("sub").join("main.sas")).unwrap();
    let text = "%include 'setup.sas';\n%inc \"near.sas\";\n%include 'gone.sas';\n%include \"&p/x.sas\";\n\
                %include '%x.sas';\n%include myref(a);\n%include myref;\n%include 'C:\\abs\\gone.sas';\n\
                %include '../../nowhere.sas';\n%include '../gone2.sas';\n";
    let document = Document::new(uri, Dialect::Sas, 1, text.to_string(), Encoding::Utf16);
    let lines: Vec<u32> = findings(&workspace, &document)
        .into_iter()
        .filter(|finding| finding.rule == "SAS024")
        .map(|finding| finding.range.start.line + 1)
        .collect();
    assert_eq!(lines, [3, 10]);
    assert!(findings(&Workspace::default(), &document).iter().all(|finding| finding.rule != "SAS024"));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn sas025_reference_in_single_quotes() {
    assert_eq!(at("%let dt = 1;\ndata a; x = '&dt'd; run;\n", "SAS025"), [(2, 14)]);
    assert_eq!(count("%let t = 1;\ntitle 'Study &t é &t.';\n", "SAS025"), 2);
    assert_eq!(count("data a; x = '&sysdate9'; run;\n", "SAS025"), 1);
    assert_eq!(found_in(&["%let study = x;\n"], "footnote '&study';\n", "SAS025").len(), 1);
    none(
        &[
            "%let t = 1;\ntitle \"Study &t\";\n",
            "title 'R&D and AT&T &nobody';\n",
            "%let t = 1;\ndata a; x = symget('&t'); y = resolve('&t'); z = prxmatch('/&t/', s); run;\n",
            "%let t = 1;\ndata _null_; call symputx('&t', 1); call symput('a', '&t'); call execute('%m(&t)'); run;\n",
            "%let t = 1;\ndata _null_; call prxchange(re, -1, '&t'); run;\n",
            "%let t = 1;\n%put %nrstr('&t') %str('&t');\n",
            "%let t = 1;\n/* '&t' */\n* it is '&t';\n",
            "%let t = 1;\n%put '&t';\n%let u = '&t';\nfilename f %unquote(%nrbquote('&t'));\n%m(x='&t');\n",
            "%let t = 1;\ndata _null_; put 'connect host=\"&t\"'; put 'filename f \"&t\";'; run;\n",
        ],
        "SAS025",
    );
}

#[test]
fn sas026_undefined_macros() {
    assert_eq!(at("%let x = 1;\n%nothere(a)\n", "SAS026"), [(2, 1)]);
    assert_eq!(found("%nothere(a)\n", "SAS026")[0].severity(), lsp_types::DiagnosticSeverity::WARNING);
    assert!(found_in(&["%macro nothere; %mend;\n"], "%NotHere\n", "SAS026").is_empty());
    none(
        &[
            "%macro m; %mend;\n%m\n%m;\n",
            "%let y = %sysfunc(today()) %upcase(a) %trim(&a) %left(b) %lowcase(C) %eval(1+1) %str(;) %qscan(a,1);\n",
            "%if %symexist(a) %then %do; %put %sysevalf(1.5) %cmpres(a) %verify(a,b) %datatyp(1); %end;\n",
            "data a; x = \"%m&i\"; run;\n",
        ],
        "SAS026",
    );
}

#[test]
fn sas027_unknown_keyword_argument() {
    let definition = "%macro tbl(ds, where=, n=5); %mend;\n";
    let call = |call: &str| found_in(&[definition], call, "SAS027").len();
    assert_eq!(at(&format!("{definition}%tbl(a, wher=x>1)\n"), "SAS027"), [(2, 9)]);
    assert_eq!(call("%tbl(a, order=1)\n"), 1);
    assert_eq!(call("%tbl(ds=a, WHERE=x=1, N=)\n"), 0);
    assert_eq!(call("%tbl(a, x<=1)\n"), 0);
    let other = "%macro tbl(ds, order=); %mend;\n";
    assert!(found_in(&[definition, other], "%tbl(wher=1)\n", "SAS027").is_empty());
    // One definition that is reachable twice, such as a file under two spellings, is one definition.
    assert_eq!(found_in(&[definition, definition], "%tbl(order=1)\n", "SAS027").len(), 1);
    assert!(found_in(&["%macro p(a) / parmbuff; %mend;\n"], "%p(order=1)\n", "SAS027").is_empty());
    assert!(found_in(&["%macro p / PARMBUFF; %mend;\n"], "%p(order=1)\n", "SAS027").is_empty());
    assert!(found_in(&[], "%elsewhere(order=1)\n", "SAS027").is_empty());
}

#[test]
fn clinical_programs_have_no_findings_above_information() {
    let program = r#"%let study = ABC-1;
proc sql noprint;
  select count(*), count(*) into :n1-:n2 from adsl group by trt01pn;
quit;
ods escapechar='^';
ods rtf file="t_14_1.rtf" style=journal nogtitle nogfootnote;
title1 j=l "&study" j=r "Page ^{thispage} of ^{lastpage}";
proc report data=final nowd headline split='|' style(report)={width=100%};
  column param trt1 trt2;
  define param / group "Parameter" style(column)={cellwidth=40%};
  define trt1 / display "Drug|(N=&n1)";
  compute before param;
    if first.param then line ' ';
    line @1 param $40.;
  endcomp;
run;
ods rtf close;
%if &n1 > 0 %then %do;
  proc sort data=final; by param; run;
%end;
data adae; merge ae(in=a) adsl; by usubjid; if a; if first.usubjid then n + 1; run;
"#;
    let document = parse("file:///a.sas", program);
    let found: Vec<(&str, u32)> = findings(&Workspace::default(), &document)
        .iter()
        .filter(|finding| {
            !matches!(
                finding.severity(),
                lsp_types::DiagnosticSeverity::INFORMATION | lsp_types::DiagnosticSeverity::HINT
            )
        })
        .map(|finding| (finding.rule, finding.range.start.line + 1))
        .collect();
    assert_eq!(found, []);
}

#[test]
fn does_not_report_the_end_of_a_do_that_the_tree_lost() {
    let text = "%macro m;\nproc cas;\n%do i = 1 %to 2;\n  proc ds2;\n  data t; method run(); end; enddata;\n  quit;\n%end;\n%mend m;\n";
    none(&[text], "SAS011");
}

/// The 1-based lines of the syntax findings of a program with their rules.
fn syntax_at(text: &str) -> Vec<(&'static str, u32)> {
    let document = parse("file:///a.sas", text);
    findings(&Workspace::default(), &document)
        .iter()
        .filter(|f| matches!(f.rule, "SAS001" | "SAS002" | "SAS003" | "SAS008"))
        .map(|f| (f.rule, f.range.start.line + 1))
        .collect()
}

#[test]
fn a_missing_macro_end_is_reported_at_its_do_and_fixed_where_the_token_is_missing() {
    let text = "%macro m;\n  %if &x %then %do;\n    %put b;\n\n  %put c;\n%mend m;\n";
    assert_eq!(syntax_at(text), [("SAS002", 2)]);
    let finding = &found(text, "SAS002")[0];
    assert_eq!(finding.message, "Missing `%end` for the `%do` block that opens on line 2");
    let document = parse("file:///a.sas", text);
    let published = diagnostics(&Workspace::default(), &document);
    let actions = code_actions(&document, Range::new(Position::new(0, 0), Position::new(9, 0)), &published);
    let CodeActionOrCommand::CodeAction(action) = &actions[0] else { panic!("a code action") };
    let edits = action.edit.as_ref().unwrap().changes.as_ref().unwrap();
    assert_eq!(edits[&document.uri][0].range.start.line, 4);
}

#[test]
fn a_missing_end_is_reported_at_its_do_or_select() {
    let do_if = "data a;\n  set b;\n  if x then do;\n    y = 1;\n  z = 2;\nrun;\ndata c;\nrun;\n";
    assert_eq!(syntax_at(do_if), [("SAS002", 3)]);
    assert_eq!(syntax_at("data a;\n  do i = 1 to 3;\n    y = 1;\nrun;\nproc print;\nrun;\n"), [("SAS002", 2)]);
    assert_eq!(syntax_at("data a;\n  select (x);\n    when (1) y = 1;\n    otherwise;\nrun;\n"), [("SAS002", 2)]);
    let in_macro = "%macro m;\ndata a;\n  do i = 1 to 3;\n    y = 1;\nrun;\n%mend m;\n";
    assert_eq!(syntax_at(in_macro), [("SAS002", 3)]);
}

#[test]
fn the_indentation_of_an_end_picks_the_block_that_has_no_end() {
    let text = "%macro m;\n%do i = 1 %to 3;\n  %if 1 %then %do;\n    %put q;\n  data a; set b; run;\n%end;\n%mend m;\n";
    assert_eq!(syntax_at(text), [("SAS002", 3)]);
}

#[test]
fn a_macro_with_a_mend_is_not_reported_as_unclosed() {
    let text = "%macro m(a=1 ;\n  %put x;\n%mend m;\n";
    assert!(!syntax_at(text).is_empty());
    assert_eq!(count(text, "SAS003"), 0);
}

#[test]
fn a_step_reports_one_syntax_error_until_a_statement_parses_again() {
    assert_eq!(syntax_at("data a;\n  x = 1 +* ;\n  y = ) ;\nrun;\n").len(), 1);
    assert_eq!(syntax_at("data a;\n  x = ) ;\n  z = 1;\n  keep z;\n  y = ) ;\nrun;\n").len(), 2);
    assert_eq!(syntax_at("data a;\n  x = ) ;\nrun;\ndata b;\n  y = ) ;\nrun;\n").len(), 2);
}

#[test]
fn an_unknown_procedure_has_no_syntax_errors_in_its_body() {
    let text = "proc erport data=a;\n  define x / 'X' (;\n  compute after; line @1 ) ; endcomp;\nrun;\n";
    assert_eq!(count(text, "SAS013"), 1);
    assert_eq!(syntax_at(text), []);
}

#[test]
fn sas008_a_string_that_runs_over_statements() {
    let text = "data a;\n  x = \"Y ;\n  z = 1;\nrun;\ndata b;\n  w = \"q\";\nrun;\n";
    assert_eq!(at(text, "SAS008"), [(2, 7)]);
    assert_eq!(syntax_at(text), [("SAS008", 2)]);
    none(
        &[
            "data a;\n  x = 'one;\n two';\nrun;\n",
            "proc cas;\n  code = \"\n    data a; set b;\n    run;\";\nquit;\n",
            "data a;\n  /* it's ; \n run */\n  x = 1;\nrun;\n",
            "data a;\n  input x $;\n  datalines;\nit's\nrun\n;\nrun;\n",
        ],
        "SAS008",
    );
}

#[test]
fn an_embedded_program_keeps_errors_that_a_parsed_statement_separates() {
    let text = "proc ds2;\n  data _null_;\n    method a(); x = ; end;\n    method b(); dcl int y; y = 1; end;\n    method c(); z = ; end;\n  enddata;\nrun;\nquit;\n";
    let lines: Vec<u32> = syntax_at(text).iter().map(|finding| finding.1).collect();
    assert_eq!(lines, [3, 5]);
}

#[test]
fn the_published_diagnostics_keep_an_error_after_200_warnings() {
    let text = "data a; goto x; run;\n".repeat(250) + "proc sort data=a; run;\n";
    let document = parse("file:///a.sas", &text);
    let published = diagnostics(&Workspace::default(), &document);
    assert_eq!(published.len(), 200);
    assert!(published.iter().any(|diagnostic| diagnostic.code == Some(NumberOrString::String("SAS010".into()))));
}
