//! Black-box tests of SAS034, the unknown option of a PROC statement, as `docs/validation/PROCEDURE_OPTIONS.md`
//! describes it. `procedure_option_settings.rs` tests its settings and data files.

use std::fs;

use serde_json::{Value, json};

#[path = "support/procedure_options.rs"]
mod harness;

use harness::*;

/// The first program of the specification of SAS034.
const FIRST: &str = "proc print data=sashelp.class zzbogus=1; run;";

#[test]
fn check_and_the_agent_tools_give_every_field_of_the_finding() {
    let expected = json!({
        "rule": "SAS034", "severity": "warning", "line": 1, "column": 31, "end_line": 1, "end_column": 38,
        "message": "PROC PRINT has no option zzbogus", "hint": HINT,
    });
    let root = tree("fields", &[("a.sas".to_string(), format!("{FIRST}\n"))]);

    let (code, stdout, _) = run(&root, &["check", "--format", "json", "a.sas"], "", None);
    assert_eq!(code, 1, "{stdout}");
    let report: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(report["files"][0]["findings"], json!([expected]));
    assert_eq!(report["summary"], json!({ "errors": 0, "warnings": 1, "info": 0 }));
    assert_eq!(run(&root, &["check", "--fail-on", "error", "a.sas"], "", None).0, 0);
    let (_, stdout, _) = run(&root, &["check", "a.sas"], "", None);
    let line = format!("a.sas:1:31: warning SAS034 PROC PRINT has no option zzbogus (hint: {HINT})");
    assert_eq!(stdout.lines().collect::<Vec<_>>(), [line]);

    let mut mcp = Mcp::start(&root, None);
    for arguments in [json!({ "file": "a.sas" }), json!({ "code": FIRST })] {
        let result = mcp.ok("validate_sas", arguments);
        assert_eq!(result["findings"], json!([expected]));
        assert_eq!(result["valid"], true);
    }
    assert_eq!(mcp.ok("diagnose", json!({ "file": "a.sas" }))["findings"], json!([expected]));
    assert_eq!(mcp.ok("diagnose", json!({}))["files"][0]["findings"], json!([expected]));
    drop(mcp);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_hooks_of_check_report_the_finding() {
    let root = tree("hooks", &[("a.sas".to_string(), format!("{FIRST}\n"))]);
    let file = root.join("a.sas");
    for (agent, input) in [
        ("claude", json!({ "tool_name": "Edit", "tool_input": { "file_path": file } })),
        ("codex", json!({ "cwd": root, "tool_input": { "command": "*** Update File: a.sas\n" } })),
        ("copilot", json!({ "toolName": "edit", "toolArgs": { "path": file } })),
        ("antigravity", json!({ "toolCall": { "name": "edit_file", "args": { "path": file } } })),
    ] {
        let (_, stdout, stderr) = run(&root, &["check", "--hook", agent], &input.to_string(), None);
        let output = format!("{stdout}{stderr}");
        assert!(output.contains("warning SAS034 PROC PRINT has no option zzbogus"), "{agent}: {output}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn the_language_server_publishes_the_finding_without_a_quick_fix() {
    let mut lsp = Lsp::start("utf-16", json!({}));
    lsp.open(FIRST);
    let found = lsp.published("SAS034");
    assert_eq!(found.len(), 1, "{found:?}");
    let range = json!({ "start": { "line": 0, "character": 30 }, "end": { "line": 0, "character": 37 } });
    assert_eq!(found[0]["range"], range);
    assert_eq!(found[0]["severity"], 2);
    assert_eq!(found[0]["source"], "sas");
    assert_eq!(found[0]["message"], "PROC PRINT has no option zzbogus");
    let actions = lsp.request(
        "textDocument/codeAction",
        json!({ "textDocument": { "uri": URI }, "range": range, "context": { "diagnostics": found } }),
    );
    let actions = actions.result.unwrap_or_default();
    let quick: Vec<&Value> =
        actions.as_array().into_iter().flatten().filter(|action| action["kind"] == "quickfix").collect();
    assert_eq!(quick, Vec::<&Value>::new());
    lsp.finish();
}

#[test]
fn the_programs_of_the_specification() {
    verify(
        "specification",
        None,
        &[
            "proc sort data=a «dedup»; by x; run;",
            "proc means data=a «groupby»=sex; run;",
            "proc means data=a «out»=b; run;",
            "proc print data=a «zzbogus»=&x; run;",
            "PROC PRINT DATA=A «ZZBOGUS»=1; RUN;",
            "proc print data=a &opts «zzbogus»=1; run;",
            "proc print data=&ds «zzbogus»; run;",
            "proc freq data=a noprint/* c */«zzbogus»; run;",
            "proc print data=a «zzone» noobs «zztwo»; run;",
            "proc report data=a nowd headline headskip style(report)={width=100%}; run;",
            "proc sort data=a noduprecs; by x; run;",
            "proc sort data=a sortsize=25G nodupkey; by x; run;",
            "proc means data=a n mean std sum p25; run;",
            "proc lifetest data=a timelist=0 to 20 by 2 notable; time t*c(0); run;",
            "proc reg data=a ridge=0 to 0.1 by 0.01 outest=b; model y=x; run;",
            "proc print data=a &opts; run;",
            "proc print data=a &opts zzbogus; run;",
            "proc logistic data=a desc; model y=x; run;",
            "proc print data=a; var x / zzbogus; run;",
            "proc sql _method; quit;",
            "proc notaproc x=1; run;",
        ],
    );
}

#[test]
fn options_with_a_value_and_bare_names_are_checked() {
    verify(
        "names",
        None,
        &[
            "proc print data=a «zzbogus»=(a b); run;",
            "proc print data=a «zzbogus»(report)={width=1}; run;",
            "proc print data=a «zzbogus» = 1; run;",
            "proc print data=a «zzbogus»(x); run;",
            "proc print data=a\n  «zzbogus»=1\n  noobs;\nrun;",
            "proc print data=a\r\n  «zzbogus»;\r\nrun;",
            "proc print data=a «zzbogus»; run; proc means data=b «zzbogus»=1; run;",
            "proc printto «data»=a; run;",
            "proc print data=a «base»=b; run;",
            "proc print data=a «outest»=b; run;",
            "proc print data=a «outstat»=b; run;",
            "proc print data=a «dupout»=b; run;",
            "proc print data=a «base»; run;",
            "proc print data=a «dupout»; run;",
            "proc print data=a «outest»; run;",
            "proc freq data=a formchar(1,2,7)='|-+'; run;",
        ],
    );
}

#[test]
fn values_and_other_statements_are_not_checked() {
    verify(
        "values",
        None,
        &[
            "proc print data=a(obs=1) «zzbogus»; run;",
            "proc print data=a split='a' «zzbogus»; run;",
            // A `/` after a reported name does not silence it, and what follows the `/` is not checked.
            "proc print data=a «zzbogus» / zztwo; run;",
            "proc sort data=a out=zzbogus; by x; run;",
            "proc print data=a(zzbogus=1); run;",
            "proc print data=a(where=(zzbogus=1)) label; run;",
            "proc print data=a split='zzbogus'; run;",
            "proc print data=a 'zzbogus'n; run;",
            "proc print data=a 'zzbogus'; run;",
            "proc print data=a \"zzbogus\"; run;",
            "proc print data=a 12; run;",
            "proc report data=a nowd / zzbogus; run;",
            "proc print data=a / zzbogus=1; run;",
            "proc report data=a style(report)={zzbogus=1}; run;",
            "proc print data=a; by zzbogus; run;",
            "proc freq data=a; tables x / zzbogus=1; run;",
            "data a; zzbogus=1; run;",
        ],
    );
}

#[test]
fn options_aliases_and_prefixes_of_three_letters_are_known_without_letter_case() {
    verify(
        "known",
        None,
        &[
            "proc print data=a «no»; run;",
            "proc print data=a «no»=1; run;",
            "proc logistic data=a «de»; model y=x; run;",
            // A name that is longer than an option is not a prefix of it.
            "proc print data=a «noobsx»; run;",
            "proc print data=a noo; run;",
            "proc logistic data=a des; model y=x; run;",
            "proc means data=a maxd=2; run;",
            "proc report data=a nowin; run;",
            "proc sort data=a nodupk; by x; run;",
            "proc print data=a noobs=1; run;",
            "proc print data=a split; run;",
            "proc report data=a split nowindows; run;",
            "proc report data=a nowd; run;",
            "proc sort data=a nodup; by x; run;",
            "Proc Print Data=a NoObs; run;",
            "PROC REPORT DATA=A NOWD HEADLINE; RUN;",
            "proc format casfmtlib=\"f\" sessref=casauto; run;",
            "proc format casfmtlib=\"f\" sessref=casauto «zzbogus»=1; run;",
        ],
    );
}

#[test]
fn a_bare_name_after_macro_code_in_the_statement_is_not_reported() {
    verify(
        "macro-code",
        None,
        &[
            "proc print data=a «zzbogus» &opts; run;",
            "proc print data=a &opts «zzbogus»=1; run;",
            "proc print data=a %opts(x=1) «zzbogus»=1; run;",
            "proc print data=a zz&x=1 «zzbogus»=2; run;",
            "proc print data=&ds noobs «zzbogus»; run;",
            "proc print data=&ds «zzbogus»; run;",
            "proc print data=%ds «zzbogus»; run;",
            "proc print data=%ds() «zzbogus»; run;",
            "proc sort data=a out=&lib..b «zzbogus»; by x; run;",
            "proc print data=a width=&w «zzbogus»; run;",
            // A quoted string is not macro code, whatever it holds.
            "proc print data=a 'foo%'=1 «zzbogus»; run;",
            "proc print data=a \"foo&x\"=1 «zzbogus»; run;",
            // A macro variable or a macro call that ends a value is not, also in a range or a list.
            "proc lifetest data=a timelist=0 to &last «zzbogus»; time t*c(0); run;",
            "proc lifetest data=a timelist=0 to 20 by &step «zzbogus»; time t*c(0); run;",
            "proc lifetest data=a timelist=1,&last «zzbogus»; time t*c(0); run;",
            "proc lifetest data=a timelist=0 , +%eval(10) «zzbogus»; time t*c(0); run;",
            "proc lifetest data=a timelist=0 , -&x «zzbogus»; time t*c(0); run;",
            "proc lifetest data=a timelist=0 to 9 , -&x «zzbogus»; time t*c(0); run;",
            "proc lifetest data=a timelist=0 to %eval(&n) «zzbogus»; time t*c(0); run;",
            "proc lifetest data=a timelist=0 to 20 &opts zzbogus; time t*c(0); run;",
            "proc print data=a noobs &opts zzbogus; run;",
            "proc print data=a &opts; run; proc print data=a «zzbogus»; run;",
            "proc print data=a &opts noobs zzone zztwo; run;",
            "proc print data=a %opts(x=1) zzbogus; run;",
            "proc print data=a %opts zzbogus; run;",
            "proc print data=a &a=b zzbogus; run;",
            "proc print data=a zz&x=1 zzbogus; run;",
            "%macro m; proc print data=a %if &x %then %do; noobs %end; zzbogus; run; %mend m;",
            "%macro m; proc print data=a %if &x %then noobs; zzbogus; run; %mend m;",
            "%macro m; proc print data=a %do i=1 %to 2; noobs %end; zzbogus; run; %mend m;",
        ],
    );
}

#[test]
fn a_name_that_holds_a_macro_trigger_is_not_reported() {
    verify(
        "triggers",
        None,
        &[
            "proc print data=a «zzbogus»=%sysfunc(today()); run;",
            "proc print data=a «zzbogus» zz&x=1; run;",
            "proc print data=a zz&x=1; run;",
            "proc print data=a &x.zz=1; run;",
            "proc print data=a zzbogus%sysfunc(x)=1; run;",
            "proc print data=a zz&x; run;",
            "proc print data=a &x.zz; run;",
            "proc print data=a zzbogus%sysfunc(x); run;",
        ],
    );
}

#[test]
fn a_name_directly_after_a_value_a_number_or_a_string_is_the_rest_of_a_value() {
    verify(
        "split-values",
        None,
        &[
            "proc sort data=a sortsize=25 «G»; by x; run;",
            "proc freq data=a noprint/* c */«zzbogus»; run;",
            "proc print data=a «zzbogus»/* c */; run;",
            "proc print data=a split='*' «zzbogus»; run;",
            "proc print data=a split='*'/* c */«zzbogus»; run;",
            "proc print data=a split='*'\n«zzbogus»; run;",
            "proc means data=a maxdec=2 «zzbogus»; run;",
            "proc means data=a maxdec=2/* c */«zzbogus»; run;",
            "proc sort data=a sortsize=25G nodupkey; by x; run;",
            "proc sort data=a sortsize=25M; by x; run;",
            "proc print data=a split='*'zzbogus; run;",
            "proc means data=a maxdec=2zzbogus; run;",
            // A number or a string that is not the value of an option splits in the same way.
            "proc print data=a 12zzbogus; run;",
            "proc print data=a 12 «zzbogus»; run;",
            "proc print data=a 'q'zzbogus; run;",
            "proc print data=a 'q' «zzbogus»; run;",
            "proc print data=a «zzbogus»; run;",
        ],
    );
}

#[test]
fn ds2_and_casl_files_are_not_checked() {
    let names = ["a.sas", "a.ds2", "a.casl"];
    let root = tree("dialects", &names.map(|name| (name.to_string(), format!("{FIRST}\n"))));
    let (_, stdout, stderr) = run(&root, &["check", "--format", "json", "a.sas", "a.ds2", "a.casl"], "", None);
    let report: Value = serde_json::from_str(&stdout).unwrap_or_else(|error| panic!("{error}: {stdout}{stderr}"));
    let counts: Vec<usize> = report["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|file| of_rule(file["findings"].as_array().unwrap(), "SAS034").len())
        .collect();
    assert_eq!(counts, [1, 0, 0], "{stdout}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn to_and_by_are_silent_only_before_a_number_or_a_macro_variable() {
    verify(
        "to-by",
        None,
        &[
            "proc print data=a «to» x; run;",
            "proc print data=a «to»; run;",
            "proc print data=a «by»; run;",
            "proc print data=a «by»=1; run;",
            "proc sort data=a «by» x; run;",
            "proc lifetest data=a timelist=0 to 20 by 2 notable; time t*c(0); run;",
            "proc reg data=a ridge=0 to 0.1 by 0.01 outest=b; model y=x; run;",
            "proc reg data=a ridge=1 to -1 by -1; model y=x; run;",
            "proc lifetest data=a timelist=-5 to +5 by &s; time t*c(0); run;",
            "proc lifetest data=a timelist=&s to &e by &step; time t*c(0); run;",
            "proc lifetest data=a timelist=0 to %eval(&n) by 1; time t*c(0); run;",
            "proc lifetest data=a timelist=0 to -&x by %step(1); time t*c(0); run;",
            "proc lifetest data=a timelist=0 to &n.00; time t*c(0); run;",
        ],
    );
    // The lost semicolon of `proc sort data=a; by x;` also leaves the step without BY.
    let found = check("lost-semicolon", None, &["proc sort data=a by x;"]);
    let mut rules: Vec<&str> = found[0].iter().map(|finding| finding["rule"].as_str().unwrap()).collect();
    rules.sort_unstable();
    assert_eq!(rules, ["SAS010", "SAS034"], "{found:?}");
}

#[test]
fn a_bare_name_next_to_an_operator_other_than_a_slash_is_not_reported() {
    verify(
        "operators",
        None,
        &[
            "proc print data=a «zzbogus»/; run;",
            "proc print data=a «zzbogus» noobs; run;",
            "proc print data=a zzbogus*zzother; run;",
            "proc print data=a zzbogus * zzother; run;",
            "proc print data=a noobs , zzbogus; run;",
            "proc print data=a zzbogus:; run;",
            "proc print data=a zzbogus, noobs; run;",
            "proc print data=a noobs, zzbogus; run;",
            "proc print data=a *zzbogus; run;",
            "proc print data=a :zzbogus; run;",
            "proc print data=a zzbogus-zzother; run;",
        ],
    );
}

#[test]
fn a_bare_name_that_can_belong_to_a_reported_name_is_not_reported() {
    verify(
        "after-reported",
        None,
        &[
            "proc print data=a «zzone»=a b c; run;",
            "proc print data=a «zzone» zztwo; run;",
            "proc print data=a «zzone» zztwo zzthree; run;",
            "proc print data=a «zzone» «zztwo»=1 zzthree; run;",
            "proc print data=a «zzone» noobs «zztwo»; run;",
            "proc print data=a «zzone» noobs=1 «zztwo»; run;",
            "proc print data=a «zzone» data=b «zztwo»; run;",
            "proc print data=a «zzone» «zztwo»=1; run;",
            "proc print data=a «zzone»; run; proc print data=a «zztwo»; run;",
        ],
    );
}

#[test]
fn a_statement_with_a_syntax_error_or_a_missing_token_is_not_reported() {
    let silent = [
        "proc print data=a zzbogus=(; run;",
        "proc print data=a zzbogus ) ; run;",
        "proc print data=a zzbogus=1 ); run;",
        "proc print data=a zzbogus",
        "proc print data=a zzbogus='abc; run;",
        "proc print data=a zzbogus(; run;",
    ];
    for (findings, program) in check("syntax", None, &silent).iter().zip(silent) {
        let syntax = findings.iter().any(|finding| finding["rule"] == "SAS001" || finding["rule"] == "SAS002");
        assert!(syntax, "{program} has no syntax error: {findings:?}");
        assert_eq!(of_rule(findings, "SAS034"), Vec::<Value>::new(), "{program}");
    }
    // The same statements without the error are reported, also after a step that has one.
    let marked = [
        "proc print data=a «zzbogus»=(1); run;",
        "proc print data=a «zzbogus»; run;",
        "data b; x=(; run;\nproc print data=a «zzbogus»; run;",
    ];
    let (programs, marks): (Vec<String>, Vec<Vec<Mark>>) =
        marked.iter().map(|program| unmark(program, Units::Utf16)).unzip();
    for ((findings, program), marks) in check("no-syntax", None, &programs).iter().zip(&programs).zip(&marks) {
        let expected: Vec<Value> = marks.iter().map(Mark::finding).collect();
        assert_eq!(of_rule(findings, "SAS034"), expected, "{program}");
    }
}

#[test]
fn the_words_of_a_macro_comment_are_not_checked() {
    verify(
        "macro-comment",
        None,
        &[
            "proc print data=a %* show the first rows; noobs; run;",
            "%macro m; proc print data=a %* show the first rows; noobs; run; %mend m;",
            "proc sort data=a %* keep one row; nodupkey; by x; run;",
            "proc print data=a %* first rows only; run;",
            "proc print data=a %*noobs is wanted here; run;",
            "proc print data=a %* show the\n  first rows; noobs; run;",
            // The names before the comment are checked.
            "proc print data=a «zzbogus» %* note; run;",
            "proc print data=a «zzbogus»=1 %* note; run;",
        ],
    );
}

#[test]
fn statements_in_macro_definitions_are_checked() {
    verify(
        "macros",
        None,
        &[
            "%macro m; proc print data=a «zzbogus»; run; %mend m;",
            "%macro m(p); proc print data=a «zzbogus»=&p; run; %mend m;",
            "%macro m(ds);\n  proc print data=&ds «zzbogus»;\n  run;\n%mend m;",
            "%macro m; %if 1 %then %do; proc print data=a «zzbogus»; run; %end; %mend m;",
            "%macro m(opts); proc print data=a &opts zzbogus; run; %mend m;",
        ],
    );
}

#[test]
fn the_reviewed_procedures_are_checked_and_no_other() {
    let mut marked = Vec::new();
    for procedure in REVIEWED {
        marked.push(format!("proc {procedure} «zzbogus»=1; run;"));
        marked.push(format!("proc {procedure} «zzbogus»; run;"));
    }
    for procedure in
        ["arima", "bart", "copy", "download", "ds2", "export", "fcmp", "gammod", "iml", "import", "options", "sql"]
    {
        marked.push(format!("proc {procedure} zzbogus=1; run;"));
    }
    marked.push("proc ttest data=a zzbogus=1; run;".to_string());
    marked.push("proc sql _method; quit;".to_string());
    verify("procedures", None, &marked.iter().map(String::as_str).collect::<Vec<_>>());
}

#[test]
fn ranges_count_the_code_units_of_the_session() {
    let marked = [
        "proc print data=a split='é😀' «zzbogus»=1; run;",
        "/* é😀 */ proc print data=a «zzbogus»; run;",
        "title 'é😀';\n/* é😀 */ proc print data=a «zzbogus»; run;",
        "proc print data=a /* é😀 */ «zzbogus»\n  /* é */ «zztwo»=1; run;",
    ];
    // The range of the example of the specification, from the zero-based character 30 to 37 in UTF-16 and from 33 to
    // 40 in UTF-8.
    for (units, start, end) in [(Units::Utf16, 30, 37), (Units::Utf8, 33, 40)] {
        let (_, marks) = unmark(marked[0], units);
        assert_eq!((marks[0].start, marks[0].end), (start, end));
    }
    verify("ranges", None, &marked);

    let root = tree("ranges-mcp", &[]);
    let mut mcp = Mcp::start(&root, None);
    for program in marked {
        let (text, marks) = unmark(program, Units::Utf16);
        let expected: Vec<Value> = marks.iter().map(Mark::finding).collect();
        assert_eq!(mcp.findings(&text, "SAS034"), expected, "{text}");
    }
    drop(mcp);
    fs::remove_dir_all(root).unwrap();

    for (encoding, units) in [("utf-16", Units::Utf16), ("utf-8", Units::Utf8)] {
        for program in marked {
            let (text, marks) = unmark(program, units);
            let mut lsp = Lsp::start(encoding, json!({}));
            lsp.open(&text);
            let ranges: Vec<Value> =
                lsp.published("SAS034").iter().map(|diagnostic| diagnostic["range"].clone()).collect();
            assert_eq!(ranges, marks.iter().map(Mark::range).collect::<Vec<_>>(), "{encoding}: {text}");
            lsp.finish();
        }
    }
}

#[test]
fn procedures_of_the_option_table_give_no_sas013() {
    let found = check(
        "sas013",
        None,
        &[
            "proc download data=a out=b; run;",
            "PROC BART data=a; run;",
            "proc gammod data=a; run;",
            "proc notaproc x=1; run;",
        ],
    );
    let counts: Vec<(usize, usize)> =
        found.iter().map(|file| (of_rule(file, "SAS013").len(), of_rule(file, "SAS034").len())).collect();
    assert_eq!(counts, [(0, 0), (0, 0), (0, 0), (1, 0)], "{found:?}");

    let table = options_table();
    let procedures: Vec<String> =
        table["procedures"].as_object().unwrap().keys().map(|name| format!("proc {name}; run;")).collect();
    for (findings, program) in check("sas013-table", None, &procedures).iter().zip(&procedures) {
        assert_eq!(of_rule(findings, "SAS013"), Vec::<Value>::new(), "{program}");
    }

    // A procedure that only the option table has gets no hover text.
    let mut lsp = Lsp::start("utf-16", json!({}));
    lsp.open("proc download data=a; run;\n");
    assert_eq!(lsp.published("SAS013"), Vec::<Value>::new());
    let hover = lsp.request("textDocument/hover", json!({ "textDocument": { "uri": URI }, "position": at(0, 7) }));
    assert_eq!(hover.result.unwrap_or_default(), Value::Null);
    lsp.finish();
}

fn at(line: u32, character: u32) -> Value {
    json!({ "line": line, "character": character })
}

#[test]
fn every_option_of_the_table_is_known() {
    let table = options_table();
    let programs: Vec<String> = REVIEWED
        .iter()
        .map(|procedure| {
            let options = table["procedures"][procedure]["options"].as_array().unwrap();
            // A PROC SORT without BY has a SAS010 error, and errors are kept before warnings in a long report.
            let by = if *procedure == "sort" { "by x; " } else { "" };
            let statements: String = options
                .iter()
                .map(|option| option.as_str().unwrap())
                .map(|name| format!("proc {procedure} {name}=a; {by}run;\nproc {procedure} {name}; {by}run;\n"))
                .collect();
            format!("proc {procedure} zzbogus=1; run;\n{statements}")
        })
        .collect();
    for (findings, procedure) in check("table", None, &programs).iter().zip(REVIEWED) {
        let found: Vec<Value> =
            of_rule(findings, "SAS034").iter().map(|finding| json!([finding["line"], finding["message"]])).collect();
        let message = format!("PROC {} has no option zzbogus", procedure.to_ascii_uppercase());
        assert_eq!(found, [json!([1, message])], "{procedure}");
    }
}
