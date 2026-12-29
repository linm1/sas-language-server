//! Specification tests for macro catalogues, rule SAS033, `macroCatalogs`, `macro_lookup`, agent workflow guidance
//! and `scripts/build_macro_catalog.py`. Written from `docs/study/SPEC.md` and `docs/validation/CONTRACT.md` alone.

#[path = "study_catalog/harness.rs"]
mod harness;

use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use harness::{Lsp, Mcp, check_json, check_places, finding, finding_tuples, place, run_check, tree};
use serde_json::{Value, json};

/// A synthetic macro catalogue covering required, optional, positional, default, values and `creates` fields.
fn standard_catalog() -> String {
    json!({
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
                "creates": [
                    { "name": "_sortvar_" }
                ]
            },
            {
                "name": "mxPos",
                "description": "Copy a data set using positional parameters.",
                "parameters": [
                    { "name": "dsIn", "positional": true, "required": true, "description": "Source data set." },
                    { "name": "dsOut", "positional": true, "required": true, "description": "Target data set." },
                    { "name": "mode", "required": true, "default": "FULL", "values": ["FAST", "FULL"] }
                ]
            },
            {
                "name": "mxMapAttr",
                "description": "Map dataset attributes for study XYZ-101.",
                "parameters": [
                    { "name": "dataIn", "required": true, "description": "Input data set." },
                    { "name": "codeOutPrefix", "default": "std_" },
                    { "name": "optPrefix", "default": "" }
                ],
                "creates": [
                    { "name": "_attr_done_" },
                    { "prefix_parameter": "codeOutPrefix" },
                    { "prefix_parameter": "optPrefix" }
                ]
            },
            {
                "name": "mxPosCreate",
                "description": "Create macro variables using a positional prefix parameter.",
                "parameters": [
                    { "name": "pfx", "positional": true, "required": true }
                ],
                "creates": [
                    { "prefix_parameter": "pfx" }
                ]
            },
            {
                "name": "mxTwoReq",
                "description": "Macro with two required keyword parameters.",
                "parameters": [
                    { "name": "src", "required": true },
                    { "name": "dst", "required": true }
                ]
            },
            {
                "name": "mxNeverCalled",
                "description": "Macro that is never invoked in the workspace.",
                "parameters": [
                    { "name": "dataIn" }
                ],
                "creates": [
                    { "name": "_never_defined_" }
                ]
            }
        ]
    })
    .to_string()
}

// Settings and catalogue validation from sections 4 and 5.

#[test]
fn unreadable_or_unusable_catalog_warns_and_never_exits_2() {
    // SPEC-QUESTION: Section 4 states that a catalogue that cannot be read writes a warning to stderr and never makes
    // `check` exit 2, while section 5 states that schema != 1, non-JSON or a macro without `name` makes the file
    // unusable with an error naming the file. This test expects unusable catalogues to follow the same non-fatal
    // contract (warning on stderr naming the file, whole file ignored, exit code never 2).
    let cases = [
        ("missing_catalog.json", None),
        ("broken.json", Some("{not valid json")),
        ("schema_two.json", Some(r#"{"schema": 2, "macros": [{"name": "mxValid"}]}"#)),
        ("no_schema.json", Some(r#"{"macros": [{"name": "mxValid"}]}"#)),
        ("missing_name.json", Some(r#"{"schema": 1, "macros": [{"name": "mxValid"}, {"description": "nameless"}]}"#)),
        ("empty_name.json", Some(r#"{"schema": 1, "macros": [{"name": ""}]}"#)),
    ];
    for (filename, content) in cases {
        let base = tree(
            &format!("unusable-{filename}"),
            &[("root/clean.sas", "data work.a; x = 1; run;\n"), ("root/calls.sas", "%mxValid\n")],
        );
        let root = base.join("root");
        if let Some(body) = content {
            fs::write(root.join(filename), body).unwrap();
        }
        let settings = json!({ "macroCatalogs": [filename] }).to_string();

        let (code, stdout, stderr) = run_check(&root, &["check", "clean.sas"], Some(&settings));
        assert_eq!(code, 0, "{filename}: clean file must exit 0, stderr:\n{stderr}");
        assert!(stdout.is_empty(), "{filename}: {stdout}");
        assert!(stderr.contains(filename), "{filename}: stderr must name the unusable file, got:\n{stderr}");

        let (code, report, stderr) = check_json(&root, &["calls.sas"], Some(&settings));
        assert_eq!(code, 1, "{filename}: unusable catalog must not register macros or exit 2, stderr:\n{stderr}");
        assert_eq!(check_places(&report, 0), [place("SAS026", 1, 1)], "{filename}: {report}");
        assert!(stderr.contains(filename), "{filename}: stderr must name the unusable file, got:\n{stderr}");
        fs::remove_dir_all(base).unwrap();
    }
}

#[test]
fn macro_catalogs_accepts_relative_paths_and_paths_outside_workspace_roots() {
    let cat_one = json!({
        "schema": 1,
        "macros": [{ "name": "mxLocalCat", "parameters": [{ "name": "ds", "required": true }] }]
    })
    .to_string();
    let cat_two = json!({
        "schema": 1,
        "macros": [{ "name": "mxOuterCat", "parameters": [{ "name": "ds", "required": true }] }]
    })
    .to_string();
    let program = "%mxLocalCat(ds=work.a)\n%mxOuterCat(ds=work.b)\n%mxOuterCat()\n";
    let base = tree(
        "catalog-paths",
        &[("root/meta/local.json", &cat_one), ("external/outer.json", &cat_two), ("root/main.sas", program)],
    );
    let root = base.join("root");
    let outer = base.join("external/outer.json");
    let settings = json!({ "macroCatalogs": ["meta/local.json", outer] }).to_string();

    let (code, report, stderr) = check_json(&root, &["main.sas"], Some(&settings));
    assert_eq!(code, 1, "stderr:\n{stderr}");
    assert!(stderr.is_empty(), "valid catalogs should not warn:\n{stderr}");
    assert_eq!(check_places(&report, 0), [place("SAS033", 3, 1)], "{report}");

    let mut mcp = Mcp::start(&[&root], Some(&settings));
    let result = mcp.ok("validate_sas", json!({ "file": "main.sas" }));
    assert_eq!(finding_tuples(&result["findings"]), [finding("SAS033", "warning", 3, 1)], "{result}");
    let stderr = mcp.finish();
    assert!(stderr.is_empty(), "valid catalogs should not warn in MCP:\n{stderr}");
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn unusable_catalog_warns_once_per_file_change_in_mcp() {
    let base = tree("warn-once", &[("root/bad.json", "{broken"), ("root/good.sas", "data work.a; x = 1; run;\n")]);
    let root = base.join("root");
    let settings = json!({ "macroCatalogs": ["bad.json"] }).to_string();
    let mut mcp = Mcp::start(&[&root], Some(&settings));

    assert_eq!(mcp.ok("validate_sas", json!({ "file": "good.sas" }))["valid"], true);
    assert_eq!(mcp.ok("validate_sas", json!({ "file": "good.sas" }))["valid"], true);
    // Change both file content and size so the server detects a file change.
    fs::write(root.join("bad.json"), r#"{"schema": 99, "macros": []}"#).unwrap();
    assert_eq!(mcp.ok("validate_sas", json!({ "file": "good.sas" }))["valid"], true);
    assert_eq!(mcp.ok("validate_sas", json!({ "file": "good.sas" }))["valid"], true);

    let stderr = mcp.finish();
    let mentions = stderr.lines().filter(|line| line.contains("bad.json")).count();
    assert_eq!(mentions, 2, "expected one warning before the change and one after, stderr:\n{stderr}");
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn first_description_wins_across_catalogs_and_within_one_catalog() {
    let first = json!({
        "schema": 1,
        "macros": [
            {
                "name": "mxTrimLen",
                "description": "First catalog description.",
                "parameters": [{ "name": "dataIn", "required": true }]
            },
            {
                "name": "mxDup",
                "description": "First entry in file.",
                "parameters": [{ "name": "paramA", "required": true }]
            },
            {
                "name": "MXDUP",
                "description": "Second entry in file.",
                "parameters": [{ "name": "paramB", "required": true }]
            }
        ]
    })
    .to_string();
    let second = json!({
        "schema": 1,
        "macros": [
            {
                "name": "MXTRIMLEN",
                "description": "Second catalog description.",
                "parameters": [{ "name": "otherParam", "required": true }]
            }
        ]
    })
    .to_string();
    let program = "\
%mxTrimLen(dataIn=work.a)
%mxTrimLen(otherParam=work.a)
%mxDup(paramA=1)
%mxDup(paramB=1)
";
    let base =
        tree("first-wins", &[("root/first.json", &first), ("root/second.json", &second), ("root/main.sas", program)]);
    let root = base.join("root");
    let settings = json!({ "macroCatalogs": ["first.json", "second.json"] }).to_string();

    let (code, report, _) = check_json(&root, &["main.sas"], Some(&settings));
    assert_eq!(code, 1, "{report}");
    let mut found = check_places(&report, 0);
    found.sort();
    let mut expected =
        vec![place("SAS033", 2, 1), place("SAS027", 2, 12), place("SAS033", 4, 1), place("SAS027", 4, 8)];
    expected.sort();
    assert_eq!(found, expected, "{report}");

    let mut mcp = Mcp::start(&[&root], Some(&settings));
    let trim = mcp.ok("macro_lookup", json!({ "name": "MXTRIMLEN" }));
    assert_eq!(trim["description"], "First catalog description.");
    assert_eq!(trim["parameters"][0]["name"], "dataIn");
    let dup = mcp.ok("macro_lookup", json!({ "name": "mxdup" }));
    assert_eq!(dup["description"], "First entry in file.");
    assert_eq!(dup["parameters"][0]["name"], "paramA");
    mcp.finish();
    fs::remove_dir_all(base).unwrap();
}

// Rule SAS033 from sections 3 and 5.

#[test]
fn sas033_reports_missing_required_parameters_with_utf16_columns() {
    // SPEC-QUESTION: Section 3's opening sentence says the rules run when `specWorkbooks` names at least one usable
    // workbook, whereas section 4 limits `diagnostics.spec` to SAS040-SAS044 and section 5 states SAS033 runs for
    // catalogue macros. This test runs SAS033 with `macroCatalogs` alone and with `diagnostics.spec: false`.
    // SPEC-QUESTION: Section 3 says SAS033 is reported "at the macro name of the call". Matching SAS026 in
    // `tests/check_cli.rs`, these expectations use the `%` column (column 11 after `/* é😀 */ `, column 1 at line
    // start) rather than the character after `%`.
    // SPEC-QUESTION: Line 8 tests `%mxTrimLen(dataIn=)` with an empty value. This test expects SAS033 because
    // section 3 says "gives no value for a parameter that the catalogue marks required".
    let program = "\
/* é😀 */ %mxTrimLen(excludeVars=USUBJID)
%MXTRIMLEN()
%mxTrimLen;
%mxTrimLen(work.a)
%let myvars = USUBJID;
%mxTrimLen(excludeVars=&myvars)
%mxPos(work.a, mode=FAST)
%mxPos(, work.b, mode=FAST)
%mxTrimLen(dataIn=)
";
    let base = tree("sas033-reported", &[("root/catalog.json", &standard_catalog()), ("root/main.sas", program)]);
    let root = base.join("root");

    for settings in [
        json!({ "macroCatalogs": ["catalog.json"] }).to_string(),
        json!({ "macroCatalogs": ["catalog.json"], "diagnostics": { "spec": false } }).to_string(),
    ] {
        let (code, report, stderr) = check_json(&root, &["main.sas"], Some(&settings));
        assert_eq!(code, 1, "settings={settings}, stderr:\n{stderr}");
        assert_eq!(
            finding_tuples(&report["files"][0]["findings"]),
            vec![
                finding("SAS033", "warning", 1, 11),
                finding("SAS033", "warning", 2, 1),
                finding("SAS033", "warning", 3, 1),
                finding("SAS033", "warning", 4, 1),
                finding("SAS033", "warning", 6, 1),
                finding("SAS033", "warning", 7, 1),
                finding("SAS033", "warning", 8, 1),
                finding("SAS033", "warning", 9, 1),
            ],
            "settings={settings}, report={report}"
        );
    }
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn sas033_reports_each_missing_required_parameter_and_skips_non_sas_files() {
    // SPEC-QUESTION: When a single call omits two required parameters (`src` and `dst`), section 3 states "Each rule
    // reports one finding for each name or constant at its position" and "gives no value for a parameter". This test
    // expects two SAS033 findings on line 1, one per missing required parameter.
    let base = tree(
        "sas033-multi-and-ds2",
        &[
            ("root/catalog.json", &standard_catalog()),
            ("root/main.sas", "%mxTwoReq()\n"),
            ("root/model.ds2", "proc ds2; data _null_; method run(); end; enddata; run;\n"),
        ],
    );
    let root = base.join("root");
    let settings = json!({ "macroCatalogs": ["catalog.json"] }).to_string();

    let (code, report, _) = check_json(&root, &["main.sas", "model.ds2"], Some(&settings));
    assert_eq!(code, 1, "{report}");
    let findings = report["files"][0]["findings"].as_array().unwrap();
    assert_eq!(
        finding_tuples(&report["files"][0]["findings"]),
        vec![finding("SAS033", "warning", 1, 1), finding("SAS033", "warning", 1, 1)],
        "{report}"
    );
    let messages: Vec<String> = findings.iter().map(|f| f["message"].as_str().unwrap().to_ascii_uppercase()).collect();
    assert!(messages.iter().any(|m| m.contains("SRC")), "{messages:?}");
    assert!(messages.iter().any(|m| m.contains("DST")), "{messages:?}");
    assert_eq!(check_places(&report, 1), [], "SAS033 must not run on non-SAS files: {report}");
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn sas033_silent_cases_from_specification() {
    let program = "\
%let all_args = dataIn=work.adxx;
%let extra_args = dataIn=work.adxx;
%macro mxBuildArgs(x);
  %put &x;
%mend mxBuildArgs;
%mxTrimLen(dataIn=work.adxx)
%mxTrimLen(DATAIN=work.adxx)
%mxtrimlen(datain=work.adxx)
%mxPos(work.a, work.b, mode=FAST)
%mxPos(DSIN=work.a, dsout=work.b, MODE=FULL)
%mxPos(work.a, dsOut=work.b, mode=FAST)
%mxTrimLen(&all_args)
%mxTrimLen(&all_args.)
%mxTrimLen(%mxBuildArgs(work.adxx))
%mxTrimLen(excludeVars=USUBJID, &extra_args)
/* %mxTrimLen() */
data _null_;
  x = '%mxTrimLen()';
run;
";
    let base = tree("sas033-silent", &[("root/catalog.json", &standard_catalog()), ("root/main.sas", program)]);
    let root = base.join("root");
    let settings = json!({ "macroCatalogs": ["catalog.json"] }).to_string();

    let (code, report, stderr) = check_json(&root, &["main.sas"], Some(&settings));
    assert_eq!(code, 0, "expected no findings, got {report}, stderr:\n{stderr}");
    assert_eq!(check_places(&report, 0), [], "{report}");
    fs::remove_dir_all(base).unwrap();
}

// Catalogue effects on SAS026, SAS027 and SAS006 from section 5.

#[test]
fn catalog_macros_affect_sas026_and_sas027_and_defer_to_workspace_and_autocall_definitions() {
    // SPEC-QUESTION: Section 5 explicitly states that a workspace or autocall definition overrides the catalogue for
    // SAS027, and section 6.3 states workspace/autocall comes first with `required: false`. This test also expects
    // workspace/autocall definitions to override SAS033 (lines 5 and 7 omit `catOnly` which was required only in the
    // catalogue).
    let catalog = json!({
        "schema": 1,
        "macros": [
            {
                "name": "mxTrimLen",
                "parameters": [
                    { "name": "dataIn", "required": true },
                    { "name": "excludeVars", "default": "" }
                ]
            },
            {
                "name": "mxPos",
                "parameters": [
                    { "name": "dsIn", "positional": true, "required": true },
                    { "name": "mode", "default": "FULL" }
                ]
            },
            {
                "name": "mxWsOverride",
                "parameters": [
                    { "name": "catOnly", "required": true }
                ]
            },
            {
                "name": "mxAutoOverride",
                "parameters": [
                    { "name": "catOnly", "required": true }
                ]
            }
        ]
    })
    .to_string();
    let workspace_macro = "%macro mxWsOverride(wsParam=);\n  %put &wsParam;\n%mend mxWsOverride;\n";
    let autocall_macro = "%macro mxAutoOverride(autoParam=);\n  %put &autoParam;\n%mend mxAutoOverride;\n";
    let program = "\
%mxTrimLen(dataIn=work.a, EXCLUDEVARS=USUBJID)
%MXPOS(dsin=work.a, MODE=FAST)
/* é😀 */ %mxTrimLen(dataIn=work.a, bogus=1)
%mxUnknown(a=1)
%mxWsOverride(wsParam=1)
%mxWsOverride(catOnly=1)
%mxAutoOverride(autoParam=1)
%mxAutoOverride(catOnly=1)
";
    let base = tree(
        "sas026-sas027",
        &[
            ("root/catalog.json", &catalog),
            ("root/macros.sas", workspace_macro),
            ("autocall/mxAutoOverride.sas", autocall_macro),
            ("root/main.sas", program),
        ],
    );
    let root = base.join("root");
    let settings = json!({
        "macroCatalogs": ["catalog.json"],
        "autocall": [base.join("autocall")]
    })
    .to_string();

    let (code, report, _) = check_json(&root, &["main.sas"], Some(&settings));
    assert_eq!(code, 1, "{report}");
    assert_eq!(
        finding_tuples(&report["files"][0]["findings"]),
        vec![
            finding("SAS027", "warning", 3, 37),
            finding("SAS026", "warning", 4, 1),
            finding("SAS027", "warning", 6, 15),
            finding("SAS027", "warning", 8, 17),
        ],
        "{report}"
    );
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn catalog_creates_defines_macro_variables_for_sas006_across_workspace_files() {
    let caller = "\
%mxTrimLen(dataIn=work.adsl)
%mxMapAttr(dataIn=work.adae, codeOutPrefix=ae_)
%mxMapAttr(dataIn=work.advs, CODEOUTPREFIX=vs_)
%mxMapAttr(dataIn=work.adlb)
%mxPosCreate(lb_)
";
    let consumer = "\
%put &_sortvar_ &_SORTVAR_ &_attr_done_;
%put &ae_n &AE_LABEL &ae_;
%put &vs_count;
%put &std_fmt;
%put &lb_unit;
%put &_never_defined_;
/* é😀 */ %put &unmatched_var;
";
    let base = tree(
        "sas006-creates",
        &[("root/catalog.json", &standard_catalog()), ("root/caller.sas", caller), ("root/consumer.sas", consumer)],
    );
    let root = base.join("root");
    let settings = json!({ "macroCatalogs": ["catalog.json"] }).to_string();

    let expected = vec![finding("SAS006", "warning", 6, 7), finding("SAS006", "warning", 7, 17)];

    let (code, report, _) = check_json(&root, &["consumer.sas"], Some(&settings));
    assert_eq!(code, 1, "{report}");
    assert_eq!(finding_tuples(&report["files"][0]["findings"]), expected, "{report}");

    let mut mcp = Mcp::start(&[&root], Some(&settings));
    let result = mcp.ok("validate_sas", json!({ "file": "consumer.sas" }));
    assert_eq!(finding_tuples(&result["findings"]), expected, "{result}");
    mcp.finish();
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn catalog_prefix_parameter_with_ampersand_percent_or_empty_defines_nothing() {
    let caller = "\
%let dyn = dyn_;
%macro mkpfx;
  %put pre_;
%mend mkpfx;
%mxMapAttr(dataIn=work.a, codeOutPrefix=&dyn)
%mxMapAttr(dataIn=work.a, codeOutPrefix=ae_&dyn)
%mxMapAttr(dataIn=work.a, codeOutPrefix=%mkpfx)
%mxMapAttr(dataIn=work.a, codeOutPrefix=)
%mxMapAttr(dataIn=work.a, optPrefix=)
";
    let consumer = "\
%put &dyn_x;
%put &ae_dyn;
%put &pre_x;
%put &totally_unknown;
";
    let base = tree(
        "sas006-prefix-guard",
        &[("root/catalog.json", &standard_catalog()), ("root/caller.sas", caller), ("root/consumer.sas", consumer)],
    );
    let root = base.join("root");
    let settings = json!({ "macroCatalogs": ["catalog.json"] }).to_string();

    let (code, report, _) = check_json(&root, &["caller.sas", "consumer.sas"], Some(&settings));
    assert_eq!(code, 1, "{report}");
    // Confirm the catalogue loaded cleanly so caller.sas has no SAS026, SAS027 or SAS033 findings.
    assert_eq!(finding_tuples(&report["files"][0]["findings"]), vec![], "{report}");
    assert_eq!(
        finding_tuples(&report["files"][1]["findings"]),
        vec![
            finding("SAS006", "warning", 1, 7),
            finding("SAS006", "warning", 2, 7),
            finding("SAS006", "warning", 3, 7),
            finding("SAS006", "warning", 4, 7),
        ],
        "{report}"
    );
    fs::remove_dir_all(base).unwrap();
}

// Hover, signature help and completion of catalogue macros from section 5.

#[test]
fn lsp_hover_signature_help_and_completion_for_catalog_macros() {
    // SPEC-QUESTION: Section 5 specifies hover signature form `%name(param=default, ...)`. For a keyword parameter
    // without a default (`dataIn`), this test checks that the hover shows `dataIn=` (SAS keyword parameter syntax).
    let program = "\
/* é😀 */ %mxTrimLen(dataIn=work.a, excludeVars=USUBJID)
%mxPos(work.a, work.b, mode=FAST)
%mx
";
    let base = tree("lsp-catalog", &[("root/catalog.json", &standard_catalog()), ("root/main.sas", program)]);
    let root = base.join("root");
    let main_path = root.join("main.sas");

    let mut lsp = Lsp::start(&root, json!({ "sasLanguageServer": { "macroCatalogs": ["catalog.json"] } }));
    let (main_uri, diagnostics) = lsp.open_sas(&main_path, 1, program);
    let call_codes: Vec<&str> = diagnostics
        .iter()
        .filter(|d| d["range"]["start"]["line"].as_u64().is_some_and(|line| line < 2))
        .filter_map(|d| d["code"].as_str())
        .filter(|code| matches!(*code, "SAS026" | "SAS027" | "SAS033"))
        .collect();
    assert!(call_codes.is_empty(), "valid catalog calls should have no SAS026/027/033: {diagnostics:?}");

    let at = |line: u32, character: u32| json!({ "textDocument": { "uri": main_uri }, "position": { "line": line, "character": character } });

    // Hover on `%mxTrimLen` after the non-ASCII comment (UTF-16 char 13 is inside `mxTrimLen`).
    let hover = lsp.result("textDocument/hover", at(0, 13));
    let hover_text = hover["contents"]["value"].as_str().expect("catalog hover must return markdown text");
    assert!(hover_text.contains("%mxTrimLen("), "{hover_text}");
    assert!(hover_text.contains("dataIn="), "{hover_text}");
    assert!(hover_text.contains("excludeVars="), "{hover_text}");
    assert!(hover_text.contains("selectType=ABORT"), "{hover_text}");
    assert!(hover_text.contains("Trim the length of character variables."), "{hover_text}");

    // Signature help inside the second argument of `%mxTrimLen`.
    let sig_trim = lsp.result("textDocument/signatureHelp", at(0, 38));
    let sig_label = sig_trim["signatures"][0]["label"].as_str().expect("signature label");
    assert!(sig_label.contains("%mxTrimLen("), "{sig_trim}");
    assert_eq!(sig_trim["signatures"][0]["parameters"].as_array().map(Vec::len), Some(3), "{sig_trim}");
    assert_eq!(sig_trim["activeParameter"], 1, "{sig_trim}");

    // Signature help inside the first positional argument of `%mxPos`.
    let sig_pos = lsp.result("textDocument/signatureHelp", at(1, 9));
    let pos_label = sig_pos["signatures"][0]["label"].as_str().expect("signature label");
    assert!(pos_label.contains("%mxPos("), "{sig_pos}");
    assert!(pos_label.contains("dsIn"), "{sig_pos}");
    assert_eq!(sig_pos["signatures"][0]["parameters"].as_array().map(Vec::len), Some(3), "{sig_pos}");
    assert_eq!(sig_pos["activeParameter"], 0, "{sig_pos}");

    // Completion after `%mx` offers catalogue macros.
    let completion = lsp.result("textDocument/completion", at(2, 3));
    let items = completion.as_array().or_else(|| completion["items"].as_array()).expect("completion items");
    let labels: Vec<&str> = items.iter().filter_map(|item| item["label"].as_str()).collect();
    assert!(labels.contains(&"%mxTrimLen"), "{labels:?}");
    assert!(labels.contains(&"%mxMapAttr"), "{labels:?}");
    assert!(labels.contains(&"%mxPos"), "{labels:?}");

    // Clearing `macroCatalogs` via configuration removes catalogue macros from hover and completion.
    lsp.notify(
        "workspace/didChangeConfiguration",
        json!({ "settings": { "sasLanguageServer": { "macroCatalogs": [] } } }),
    );
    let updated = lsp.diagnostics(&main_uri);
    assert!(updated.iter().any(|d| d["code"] == "SAS026"), "clearing macroCatalogs should trigger SAS026: {updated:?}");
    assert_eq!(lsp.result("textDocument/hover", at(0, 13)), Value::Null);

    lsp.shutdown();
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn mcp_sas_hover_signature_help_and_completion_for_catalog_macros() {
    let program = "\
/* é😀 */ %mxTrimLen(dataIn=work.a, excludeVars=USUBJID)
%mx
";
    let base = tree("mcp-catalog-features", &[("root/catalog.json", &standard_catalog()), ("root/main.sas", program)]);
    let root = base.join("root");
    let settings = json!({ "macroCatalogs": ["catalog.json"] }).to_string();
    let mut mcp = Mcp::start(&[&root], Some(&settings));

    // Legacy `sas_*` tools use 0-based line and UTF-16 character positions.
    let hover = mcp.ok("sas_hover", json!({ "file": "main.sas", "line": 0, "character": 13 }));
    let hover_text = hover["contents"]["value"].as_str().expect("sas_hover text");
    assert!(hover_text.contains("%mxTrimLen("), "{hover_text}");
    assert!(hover_text.contains("Trim the length of character variables."), "{hover_text}");

    let signature = mcp.ok("sas_signature_help", json!({ "file": "main.sas", "line": 0, "character": 38 }));
    assert!(signature["signatures"][0]["label"].as_str().unwrap().contains("%mxTrimLen("), "{signature}");
    assert_eq!(signature["signatures"][0]["parameters"].as_array().map(Vec::len), Some(3), "{signature}");

    let completion = mcp.ok("sas_completion", json!({ "file": "main.sas", "line": 1, "character": 3 }));
    let items = completion.as_array().or_else(|| completion["items"].as_array()).expect("completion items");
    let labels: Vec<&str> = items.iter().filter_map(|item| item["label"].as_str()).collect();
    assert!(labels.contains(&"%mxTrimLen"), "{labels:?}");
    assert!(labels.contains(&"%mxMapAttr"), "{labels:?}");

    // Agent tool `explain_at` uses 1-based line and UTF-16 column positions.
    let explained = mcp.ok("explain_at", json!({ "file": "main.sas", "line": 1, "column": 14 }));
    assert!(explained["text"].as_str().unwrap().contains("Trim the length of character variables."), "{explained}");

    mcp.finish();
    fs::remove_dir_all(base).unwrap();
}

// The `macro_lookup` agent tool from section 6.3.

#[test]
fn macro_lookup_returns_catalog_macro_with_exact_schema_and_defaults() {
    let catalog = json!({
        "schema": 1,
        "macros": [
            {
                "name": "mxTrimLen",
                "description": "Trim the length of character variables.",
                "parameters": [
                    { "name": "dataIn", "required": true, "description": "Input data set." },
                    { "name": "excludeVars", "default": "" },
                    { "name": "selectType", "default": "ABORT", "values": ["E", "ERROR", "ABORT"] }
                ]
            },
            {
                "name": "mxMinimal",
                "parameters": [
                    { "name": "item" }
                ]
            }
        ]
    })
    .to_string();
    let base = tree("lookup-catalog", &[("root/catalog.json", &catalog)]);
    let root = base.join("root");
    let settings = json!({ "macroCatalogs": ["catalog.json"] }).to_string();
    let mut mcp = Mcp::start(&[&root], Some(&settings));

    let found = mcp.ok("macro_lookup", json!({ "name": "mxtrimlen" }));
    assert_eq!(
        found,
        json!({
            "name": "mxTrimLen",
            "source": "catalog",
            "file": null,
            "line": null,
            "description": "Trim the length of character variables.",
            "parameters": [
                {
                    "name": "dataIn",
                    "required": true,
                    "positional": false,
                    "default": null,
                    "values": null,
                    "description": "Input data set."
                },
                {
                    "name": "excludeVars",
                    "required": false,
                    "positional": false,
                    "default": "",
                    "values": null,
                    "description": null
                },
                {
                    "name": "selectType",
                    "required": false,
                    "positional": false,
                    "default": "ABORT",
                    "values": ["E", "ERROR", "ABORT"],
                    "description": null
                }
            ]
        })
    );

    let minimal = mcp.ok("macro_lookup", json!({ "name": "MXMINIMAL" }));
    assert_eq!(
        minimal,
        json!({
            "name": "mxMinimal",
            "source": "catalog",
            "file": null,
            "line": null,
            "description": null,
            "parameters": [
                {
                    "name": "item",
                    "required": false,
                    "positional": false,
                    "default": null,
                    "values": null,
                    "description": null
                }
            ]
        })
    );

    mcp.finish();
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn macro_lookup_prefers_workspace_and_autocall_over_catalog() {
    // SPEC-QUESTION: For an autocall macro whose file is outside the workspace roots, CONTRACT.md says an outside
    // autocall file gives names and signatures and nothing else. This test expects `source: "workspace"` and `file`
    // and `line` to be null for an outside-root autocall file so outside paths are not exposed.
    let catalog = json!({
        "schema": 1,
        "macros": [
            {
                "name": "mxShared",
                "description": "Catalog description that workspace must override.",
                "parameters": [{ "name": "catOnly", "required": true }]
            },
            {
                "name": "mxAuto",
                "description": "Catalog description that autocall must override.",
                "parameters": [{ "name": "catOnly", "required": true }]
            }
        ]
    })
    .to_string();
    let ws_macro = "\
/* File banner comment. */

/* Computes summary counts for XYZ-101. */
%macro mxShared(ds, out=work.out, flag=);
  proc print data=&ds; run;
%mend mxShared;
";
    let auto_macro = "/* Autocall helper. */\n%macro mxAuto(src, limit=10);\n  %put &src &limit;\n%mend mxAuto;\n";
    let base = tree(
        "lookup-precedence",
        &[("root/catalog.json", &catalog), ("root/macros/shared.sas", ws_macro), ("autocall/mxAuto.sas", auto_macro)],
    );
    let root = base.join("root");
    let settings = json!({
        "macroCatalogs": ["catalog.json"],
        "autocall": [base.join("autocall")]
    })
    .to_string();
    let mut mcp = Mcp::start(&[&root], Some(&settings));

    let ws = mcp.ok("macro_lookup", json!({ "name": "MXSHARED" }));
    assert_eq!(ws["name"], "mxShared");
    assert_eq!(ws["source"], "workspace");
    assert_eq!(ws["file"], "macros/shared.sas");
    assert_eq!(ws["line"], 4);
    assert!(ws["description"].as_str().unwrap().contains("Computes summary counts for XYZ-101."), "{ws}");
    assert_eq!(
        ws["parameters"],
        json!([
            { "name": "ds", "required": false, "positional": true, "default": null, "values": null, "description": null },
            { "name": "out", "required": false, "positional": false, "default": "work.out", "values": null, "description": null },
            { "name": "flag", "required": false, "positional": false, "default": "", "values": null, "description": null }
        ])
    );

    let auto = mcp.ok("macro_lookup", json!({ "name": "mxAuto" }));
    assert_eq!(auto["name"], "mxAuto");
    assert_eq!(auto["source"], "workspace");
    assert_eq!(auto["file"], Value::Null, "outside-root autocall path must not be leaked: {auto}");
    assert_eq!(auto["line"], Value::Null, "outside-root autocall line must not be leaked: {auto}");
    assert_eq!(
        auto["parameters"],
        json!([
            { "name": "src", "required": false, "positional": true, "default": null, "values": null, "description": null },
            { "name": "limit", "required": false, "positional": false, "default": "10", "values": null, "description": null }
        ])
    );

    mcp.finish();
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn macro_lookup_unknown_name_returns_error_with_at_most_ten_suggestions() {
    let mut macros = vec![
        json!({ "name": "mxaAlpha", "parameters": [] }),
        json!({ "name": "MXABeta", "parameters": [] }),
        json!({ "name": "mxbOther", "parameters": [] }),
    ];
    for index in 1..=12 {
        macros.push(json!({ "name": format!("mxz{index:02}"), "parameters": [] }));
    }
    let catalog = json!({ "schema": 1, "macros": macros }).to_string();
    let workspace = "%macro mxaGamma; %mend mxaGamma;\n";
    let base = tree("lookup-unknown", &[("root/catalog.json", &catalog), ("root/macros.sas", workspace)]);
    let root = base.join("root");
    let settings = json!({ "macroCatalogs": ["catalog.json"] }).to_string();
    let mut mcp = Mcp::start(&[&root], Some(&settings));

    let msg = mcp.error("macro_lookup", json!({ "name": "mxaMissing" }));
    assert!(msg.starts_with("Unknown macro: mxaMissing."), "{msg}");
    for expected in ["mxaAlpha", "MXABeta", "mxaGamma"] {
        assert!(msg.contains(expected), "missing suggestion {expected} in: {msg}");
    }
    assert!(!msg.contains("mxbOther"), "unrelated macro listed in: {msg}");
    assert!(!msg.contains("mxz01"), "unrelated macro listed in: {msg}");

    let many = mcp.error("macro_lookup", json!({ "name": "MXZ99" }));
    assert!(many.starts_with("Unknown macro: MXZ99."), "{many}");
    let listed = (1..=12).filter(|index| many.contains(&format!("mxz{index:02}"))).count();
    assert!(listed > 0 && listed <= 10, "expected between 1 and 10 suggestions, got {listed} in: {many}");

    let none = mcp.error("macro_lookup", json!({ "name": "zzzNone" }));
    assert!(none.starts_with("Unknown macro: zzzNone."), "{none}");
    assert!(!none.contains("mxaAlpha") && !none.contains("mxz01"), "{none}");

    for invalid in [json!({}), json!({ "name": 42 })] {
        assert!(mcp.error("macro_lookup", invalid.clone()).starts_with("Invalid arguments: "), "{invalid}");
    }

    mcp.finish();
    fs::remove_dir_all(base).unwrap();
}

// Tool list, initialize instructions and tool descriptions from sections 6 and 6.5.

#[test]
fn initialize_instructions_and_tool_descriptions_state_when_to_call_the_study_tools() {
    let base = tree("instructions-6-5", &[("root/a.sas", "data work.a; run;\n")]);
    let root = base.join("root");
    let mut mcp = Mcp::start(&[&root], None);

    let init = mcp.result(
        "initialize",
        json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } }),
    );
    let instructions = init["instructions"].as_str().expect("initialize instructions is a string");
    let expected_mentioned = ["spec_lookup", "scaffold_dataset", "macro_lookup", "validate_sas", "diagnose"];
    for name in expected_mentioned {
        assert!(instructions.contains(name), "initialize instructions must mention {name}:\n{instructions}");
    }

    let list = mcp.result("tools/list", json!({}));
    let tools = list["tools"].as_array().expect("tools array");
    assert_eq!(tools.len(), 11, "section 6 specifies 11 tools in tools/list: {tools:?}");
    let tool_by_name =
        |name: &str| tools.iter().find(|tool| tool["name"] == name).unwrap_or_else(|| panic!("missing tool {name}"));

    for tool in tools {
        assert_eq!(tool["annotations"]["readOnlyHint"], true, "{tool}");
    }

    let lookup_schema = &tool_by_name("macro_lookup")["inputSchema"];
    assert_eq!(lookup_schema["required"], json!(["name"]), "{lookup_schema}");
    assert_eq!(lookup_schema["properties"]["name"]["type"], "string", "{lookup_schema}");
    for name in ["validate_sas", "diagnose"] {
        let schema = &tool_by_name(name)["inputSchema"];
        assert_eq!(schema["properties"]["dataset"]["type"], "string", "{name}: {schema}");
    }

    let description_of =
        |name: &str| tool_by_name(name)["description"].as_str().expect("tool description").to_ascii_lowercase();

    let spec_desc = description_of("spec_lookup");
    assert!(
        spec_desc.contains("before") || spec_desc.contains("start") || spec_desc.contains("session"),
        "spec_lookup description must state when to call it: {spec_desc}"
    );
    let scaffold_desc = description_of("scaffold_dataset");
    assert!(
        scaffold_desc.contains("before") || scaffold_desc.contains("start") || scaffold_desc.contains("spec_lookup"),
        "scaffold_dataset description must state when to call it: {scaffold_desc}"
    );
    let macro_desc = description_of("macro_lookup");
    assert!(
        macro_desc.contains("before"),
        "macro_lookup description must state to call it before calling a macro: {macro_desc}"
    );
    let validate_desc = description_of("validate_sas");
    assert!(
        validate_desc.contains("after") && validate_desc.contains("edit"),
        "validate_sas description must state to call it after editing: {validate_desc}"
    );
    let diagnose_desc = description_of("diagnose");
    assert!(
        diagnose_desc.contains("before") || diagnose_desc.contains("done") || diagnose_desc.contains("finish"),
        "diagnose description must state to call it before reporting work done: {diagnose_desc}"
    );

    mcp.finish();
    fs::remove_dir_all(base).unwrap();
}

// The `scripts/build_macro_catalog.py` generator from section 5.

/// Returns a Python 3 executable name if one is installed on PATH.
fn find_python3() -> Option<&'static str> {
    for candidate in ["python3", "python"] {
        let Ok(output) = Command::new(candidate)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
        else {
            continue;
        };
        if !output.status.success() {
            continue;
        }
        let version = format!("{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        if version.contains("Python 3.") {
            return Some(candidate);
        }
    }
    None
}

#[test]
fn build_macro_catalog_script_converts_markdown_folder_to_catalog_json() {
    let Some(python) = find_python3() else {
        eprintln!("skipping build_macro_catalog_script_converts_markdown_folder_to_catalog_json: Python 3 not found");
        return;
    };
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/build_macro_catalog.py");
    assert!(script.is_file(), "expected script at {}", script.display());

    // SPEC-QUESTION: Section 5 does not specify the CLI arguments of `scripts/build_macro_catalog.py`. This test
    // invokes `python scripts/build_macro_catalog.py <markdown_dir> <output.json>` (alternatives: single argument
    // writing to stdout, or `-o <output.json>`).
    // SPEC-QUESTION: Section 5 does not state where macro-level `description` comes from in the Markdown file or how
    // pipe separators are escaped inside Markdown table cells. This test places the macro description as the first
    // paragraph under the `# macroName` heading and escapes `\|` inside table cells.
    let mx_map_attr = "\
# mxMapAttr

Map dataset attributes from metadata.

## Parameters

| Parameter | Description | Acceptable Values | Default Value |
| --- | --- | --- | --- |
| dataIn | Input data set. | Any valid SAS dataset name | REQUIRED |
| keepMode | Keep mode for variables. | ALL, SPEC_ONLY | SPEC_ONLY |
| level | Check level. | 1, 2, 3 | 1 |
";
    let mx_trim_len = "\
# mxTrimLen

Trim the length of character variables.

## Parameters

| Parameter | Description | Acceptable Values | Default Value |
| --- | --- | --- | --- |
| dataIn | Input data set. | Any valid SAS dataset name | REQUIRED |
| excludeVars | Variables to skip. | Space-separated variable names | |
| selectType | Action on mismatch. | E \\| ERROR \\| ABORT | ABORT |
| mixedCase | Not all upper case. | YES, no | YES |
";
    let base = tree(
        "build-catalog-script",
        &[
            ("docs/mxMapAttr.md", mx_map_attr),
            ("docs/mxTrimLen.md", mx_trim_len),
            ("root/main.sas", "%mxTrimLen(dataIn=work.a)\n%mxTrimLen()\n%mxMapAttr(dataIn=work.a, bogus=1)\n"),
        ],
    );
    let md_dir = base.join("docs");
    let out_json = base.join("root/generated_catalog.json");

    let output = Command::new(python)
        .arg(&script)
        .arg(&md_dir)
        .arg(&out_json)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "build_macro_catalog.py failed (exit {:?})\nstdout:\n{}\nstderr:\n{}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let generated: Value = serde_json::from_str(&fs::read_to_string(&out_json).unwrap()).unwrap();
    assert_eq!(generated["schema"], 1, "{generated}");

    let mut macros = generated["macros"].as_array().expect("macros array").clone();
    macros.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    assert_eq!(
        Value::Array(macros),
        json!([
            {
                "name": "mxMapAttr",
                "description": "Map dataset attributes from metadata.",
                "parameters": [
                    {
                        "name": "dataIn",
                        "required": true,
                        "description": "Input data set."
                    },
                    {
                        "name": "keepMode",
                        "default": "SPEC_ONLY",
                        "values": ["ALL", "SPEC_ONLY"],
                        "description": "Keep mode for variables."
                    },
                    {
                        "name": "level",
                        "default": "1",
                        "description": "Check level."
                    }
                ]
            },
            {
                "name": "mxTrimLen",
                "description": "Trim the length of character variables.",
                "parameters": [
                    {
                        "name": "dataIn",
                        "required": true,
                        "description": "Input data set."
                    },
                    {
                        "name": "excludeVars",
                        "default": "",
                        "description": "Variables to skip."
                    },
                    {
                        "name": "selectType",
                        "default": "ABORT",
                        "values": ["E", "ERROR", "ABORT"],
                        "description": "Action on mismatch."
                    },
                    {
                        "name": "mixedCase",
                        "default": "YES",
                        "description": "Not all upper case."
                    }
                ]
            }
        ])
    );

    // Confirm the generated catalogue works end-to-end with `sas-language-server check`.
    let root = base.join("root");
    let settings = json!({ "macroCatalogs": ["generated_catalog.json"] }).to_string();
    let (code, report, stderr) = check_json(&root, &["main.sas"], Some(&settings));
    assert_eq!(code, 1, "stderr:\n{stderr}");
    assert!(stderr.is_empty(), "generated catalog must load without warnings:\n{stderr}");
    assert_eq!(
        finding_tuples(&report["files"][0]["findings"]),
        vec![finding("SAS033", "warning", 2, 1), finding("SAS027", "warning", 3, 27)],
        "{report}"
    );

    fs::remove_dir_all(base).unwrap();
}
