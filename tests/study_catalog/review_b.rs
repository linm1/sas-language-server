use std::fs;

use serde_json::json;

use super::harness::{Mcp, check_json, check_places, finding, finding_tuples, tree};
use super::standard_catalog;

#[test]
fn sas033_silent_for_comment_between_macro_name_and_paren_with_required_param() {
    let program = "\
%mxTrimLen /* comment */ (dataIn=work.a)
%mxTrimLen /* first */ /* second */ (dataIn=work.a)
";
    let base =
        tree("review-b-comment-valid", &[("root/catalog.json", &standard_catalog()), ("root/valid.sas", program)]);
    let root = base.join("root");
    let settings = json!({ "macroCatalogs": ["catalog.json"] }).to_string();

    let (code, report, stderr) = check_json(&root, &["valid.sas"], Some(&settings));
    assert_eq!(code, 0, "expected no findings for commented call with dataIn, report={report}, stderr:\n{stderr}");
    assert_eq!(check_places(&report, 0), [], "{report}");

    let mut mcp = Mcp::start(&[&root], Some(&settings));
    let clean = mcp.ok("validate_sas", json!({ "file": "valid.sas" }));
    assert_eq!(finding_tuples(&clean["findings"]), vec![], "{clean}");
    mcp.finish();
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn sas033_reported_for_comment_between_macro_name_and_paren_without_required_param() {
    let program = "\
%mxTrimLen /* comment */ (excludeVars=USUBJID)
%mxTrimLen /* comment */ ()
/* é😀 */ %mxTrimLen /* comment */ (excludeVars=USUBJID)
";
    let base =
        tree("review-b-comment-missing", &[("root/catalog.json", &standard_catalog()), ("root/missing.sas", program)]);
    let root = base.join("root");
    let settings = json!({ "macroCatalogs": ["catalog.json"] }).to_string();

    let expected = vec![
        finding("SAS033", "warning", 1, 1),
        finding("SAS033", "warning", 2, 1),
        finding("SAS033", "warning", 3, 11),
    ];
    let (code, report, stderr) = check_json(&root, &["missing.sas"], Some(&settings));
    assert_eq!(code, 1, "expected SAS033 for commented call without dataIn, report={report}, stderr:\n{stderr}");
    assert_eq!(finding_tuples(&report["files"][0]["findings"]), expected, "{report}");
    for item in report["files"][0]["findings"].as_array().unwrap() {
        assert!(item["message"].as_str().unwrap().to_ascii_uppercase().contains("DATAIN"), "{item}");
    }

    let mut mcp = Mcp::start(&[&root], Some(&settings));
    let reported = mcp.ok("validate_sas", json!({ "file": "missing.sas" }));
    assert_eq!(finding_tuples(&reported["findings"]), expected, "{reported}");
    mcp.finish();
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn sas033_checks_required_parameters_after_macro_quoted_apostrophe() {
    let catalog = json!({
        "schema": 1,
        "macros": [{
            "name": "mxTest",
            "parameters": [{"name": "label"}, {"name": "dataIn", "required": true}]
        }]
    });
    let base = tree("review-b-macro-quoted-apostrophe", &[("catalog.json", &catalog.to_string())]);
    let settings = json!({"macroCatalogs": ["catalog.json"]}).to_string();
    let mut mcp = Mcp::start(&[&base], Some(&settings));
    let supplied = mcp.ok("validate_sas", json!({"code": "%mxTest(label=%str(Subject%'s Value), dataIn=work.a)"}));
    let missing = mcp.ok("validate_sas", json!({"code": "%mxTest(label=%str(Subject%'s Value))"}));
    mcp.finish();
    fs::remove_dir_all(base).unwrap();

    assert!(supplied["findings"].as_array().unwrap().iter().all(|f| f["rule"] != "SAS033"), "{supplied}");
    let sas033: Vec<_> = missing["findings"].as_array().unwrap().iter().filter(|f| f["rule"] == "SAS033").collect();
    assert_eq!(sas033.len(), 1, "{missing}");
    assert_eq!(sas033[0]["line"], 1, "{missing}");
    assert_eq!(sas033[0]["column"], 1, "{missing}");
    assert_eq!(sas033[0]["severity"], "warning", "{missing}");
    assert!(sas033[0]["message"].as_str().unwrap().to_ascii_uppercase().contains("DATAIN"), "{missing}");
}

#[test]
fn sas033_is_silent_on_casl_files() {
    let base = tree(
        "review-b-casl-silence",
        &[
            ("root/catalog.json", &standard_catalog()),
            ("root/main.sas", "%mxTrimLen()\n%mxTwoReq()\n"),
            ("root/script.casl", "x = 1;\n%mxTrimLen()\n%mxTwoReq()\n"),
        ],
    );
    let root = base.join("root");
    let settings = json!({ "macroCatalogs": ["catalog.json"] }).to_string();

    let (code, report, _) = check_json(&root, &["main.sas", "script.casl"], Some(&settings));
    assert_eq!(code, 1, "{report}");
    assert_eq!(
        finding_tuples(&report["files"][0]["findings"]),
        vec![
            finding("SAS033", "warning", 1, 1),
            finding("SAS033", "warning", 2, 1),
            finding("SAS033", "warning", 2, 1),
        ],
        "{report}"
    );
    let casl_rules: Vec<&str> =
        report["files"][1]["findings"].as_array().unwrap().iter().filter_map(|f| f["rule"].as_str()).collect();
    assert!(!casl_rules.contains(&"SAS033"), "SAS033 must not run on .casl files: {report}");

    let mut mcp = Mcp::start(&[&root], Some(&settings));
    let casl_result = mcp.ok("validate_sas", json!({ "file": "script.casl" }));
    let mcp_casl_rules: Vec<&str> =
        casl_result["findings"].as_array().unwrap().iter().filter_map(|f| f["rule"].as_str()).collect();
    assert!(!mcp_casl_rules.contains(&"SAS033"), "SAS033 must not run on .casl files via MCP: {casl_result}");
    mcp.finish();
    fs::remove_dir_all(base).unwrap();
}
