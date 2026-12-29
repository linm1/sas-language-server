//! The study tools of the agent surface through a session, with a synthetic workbook and catalogue.

use std::fs;
use std::path::{Path, PathBuf};

use rust_xlsxwriter::{Workbook, Worksheet};
use serde_json::{Value, json};

use super::session::Session;
use super::tools;
use crate::settings::Settings;

fn fill(sheet: &mut Worksheet, rows: &[&[&str]]) {
    for (row, cells) in (0u32..).zip(rows) {
        for (column, value) in (0u16..).zip(cells.iter()) {
            if !value.is_empty() {
                sheet.write_string(row, column, *value).unwrap();
            }
        }
    }
}

/// A label that does not fit in a line of a scaffold with the name and length of its variable.
const LONG_LABEL: &str = "A synthetic label that is long enough to move to the next line of the text";

fn workbook(path: &Path) {
    let mut book = Workbook::new();
    let datasets = book.add_worksheet().set_name("Dataset Metadata").unwrap();
    fill(datasets, &[&["Dataset Name", "Dataset Label"], &["adx", "Synthetic"]]);
    let variables = book.add_worksheet().set_name("Variable Metadata").unwrap();
    fill(
        variables,
        &[
            &["Dataset Name", "Variable Name", "Variable Label", "Variable Type", "Length", "Display Format"],
            &["adx", "longvariablenameofsynthetic", LONG_LABEL, "text", "200", "$char200."],
            &["adx", "b", "Two\nlines", "float", "8", ""],
        ],
    );
    book.save(path).unwrap();
}

/// A workspace root with a workbook, a catalogue and a macro, below a new folder of `target`.
fn root(name: &str) -> PathBuf {
    let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
    let root = base.join(format!("study-session-{}-{name}", std::process::id()));
    fs::create_dir_all(&root).unwrap();
    workbook(&root.join("spec.xlsx"));
    let catalog = json!({ "schema": 1, "macros": [
        { "name": "mxMake", "description": "Make.", "parameters": [{ "name": "in", "required": true }],
          "creates": [{ "name": "mxdone" }] },
        { "name": "mxBare" }
    ]});
    fs::write(root.join("catalog.json"), catalog.to_string()).unwrap();
    fs::write(root.join("own.sas"), "/* Mine. */\n%macro mine(ds, out=a) / des='x';\n%mend;\n%macro none;\n%mend;\n")
        .unwrap();
    root
}

fn session(root: &Path, settings: Value) -> Session {
    Session::new(vec![root.to_path_buf()], Settings::from_value(Some(&settings)), false)
}

fn study(root: &Path) -> Session {
    session(root, json!({ "specWorkbooks": ["spec.xlsx"], "macroCatalogs": ["catalog.json", "absent.json"] }))
}

fn call(session: &mut Session, tool: &str, arguments: Value) -> Result<Value, String> {
    session.call(tools::find(tool).unwrap(), arguments.as_object().unwrap())
}

fn rules(result: &Value) -> Vec<&str> {
    result["findings"].as_array().unwrap().iter().filter_map(|finding| finding["rule"].as_str()).collect()
}

#[test]
fn looks_up_datasets_and_variables() {
    let root = root("lookup");
    let mut session = study(&root);
    let listed = call(&mut session, "spec_lookup", json!({})).unwrap();
    assert_eq!(listed["datasets"][0]["variables"], 2);
    assert!(listed["not_checked"][0].as_str().unwrap().starts_with("absent.json: "), "{listed}");
    let found = call(&mut session, "spec_lookup", json!({ "dataset": "adx", "variables": ["B", "c"] })).unwrap();
    assert_eq!(found["variables"][0]["label"], "Two lines");
    assert_eq!(found["variables"][1], json!({ "name": "C", "missing": true }));
    let unknown = call(&mut session, "spec_lookup", json!({ "dataset": "no" })).unwrap_err();
    assert_eq!(unknown, "Unknown dataset: NO. Datasets: ADX");
    for spec in [json!("spec.xlsx"), json!(["spec.xlsx"])] {
        let found = call(&mut session, "spec_lookup", json!({ "spec": spec, "dataset": "adx" })).unwrap();
        assert_eq!(found["dataset"], "ADX");
    }
    let outside = call(&mut session, "spec_lookup", json!({ "spec": ["../spec.xlsx"] })).unwrap_err();
    assert!(outside.starts_with("Path is outside the workspace roots"), "{outside}");
    let mut bare = self::session(&root, json!({}));
    let none = call(&mut bare, "spec_lookup", json!({})).unwrap_err();
    assert!(none.starts_with("No specification workbook"), "{none}");
    for (tool, arguments) in
        [("spec_lookup", json!({ "spec": [] })), ("scaffold_dataset", json!({ "spec": [], "dataset": "adx" }))]
    {
        let empty = call(&mut session, tool, arguments).unwrap_err();
        assert_eq!(empty, "No specification workbook: set specWorkbooks or pass spec.", "{tool}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn scaffolds_a_data_step_that_validates_cleanly() {
    let root = root("scaffold");
    let mut session = study(&root);
    let code = call(&mut session, "scaffold_dataset", json!({ "dataset": "adx" })).unwrap()["code"].clone();
    let code = code.as_str().unwrap();
    assert!(code.lines().all(|line| line.chars().count() <= 100), "{code}");
    assert!(code.contains("\n            label=\"A synthetic label"), "{code}");
    let checked = call(&mut session, "validate_sas", json!({ "code": code })).unwrap();
    assert!(rules(&checked).is_empty(), "{code}\n{checked}");
    for output in ["a.b.c", "1a"] {
        let error = call(&mut session, "scaffold_dataset", json!({ "dataset": "adx", "output": output })).unwrap_err();
        assert!(error.starts_with("Invalid arguments: `output`"), "{error}");
    }
    assert!(call(&mut session, "scaffold_dataset", json!({ "dataset": "no" })).is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn checks_again_when_the_dataset_or_a_workbook_changes() {
    let root = root("validate");
    let mut session = study(&root);
    fs::write(root.join("p.sas"), "data scratch;\nkeep b c;\nrun;\n").unwrap();
    let file = json!({ "file": "p.sas" });
    let named = json!({ "file": "p.sas", "dataset": "adx" });
    assert!(rules(&call(&mut session, "validate_sas", file.clone()).unwrap()).is_empty());
    for _ in 0..2 {
        let checked = call(&mut session, "validate_sas", named.clone()).unwrap();
        assert_eq!(rules(&checked), ["SAS043", "SAS042"]);
    }
    let all = call(&mut session, "diagnose", json!({ "dataset": "adx" })).unwrap();
    assert_eq!(all["files"][0]["warnings"], 2, "{all}");
    let one = call(&mut session, "diagnose", named.clone()).unwrap();
    assert_eq!(rules(&one), ["SAS043", "SAS042"]);
    for tool in ["validate_sas", "diagnose"] {
        let unknown = call(&mut session, tool, json!({ "file": "p.sas", "dataset": "no" })).unwrap_err();
        assert!(unknown.starts_with("Unknown dataset: NO."), "{unknown}");
    }
    fs::write(root.join("spec.xlsx"), "not a workbook").unwrap();
    assert!(rules(&call(&mut session, "validate_sas", named).unwrap()).is_empty());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn looks_up_macros_and_describes_the_macros_of_catalogues() {
    let root = root("macros");
    let mut session = study(&root);
    let mine = call(&mut session, "macro_lookup", json!({ "name": "%mine" })).unwrap();
    assert_eq!((mine["source"].as_str(), mine["line"].as_u64()), (Some("workspace"), Some(2)));
    assert_eq!(mine["parameters"][1]["default"], "a");
    let none = call(&mut session, "macro_lookup", json!({ "name": "none" })).unwrap();
    assert_eq!(none["parameters"], json!([]));
    let make = call(&mut session, "macro_lookup", json!({ "name": "MXMAKE" })).unwrap();
    assert_eq!(make["source"], "catalog");
    let unknown = call(&mut session, "macro_lookup", json!({ "name": "mxMak" })).unwrap_err();
    assert_eq!(unknown, "Unknown macro: mxMak. Known macros with the same start: mxMake");
    let code = "%mxMake()\n%mxBare\n%put &mxdone &other;\n";
    let checked = call(&mut session, "validate_sas", json!({ "code": code })).unwrap();
    assert_eq!(rules(&checked), ["SAS033", "SAS006"], "{checked}");
    fs::remove_dir_all(root).unwrap();
}

/// Writes a workbook with a codelist, a method, variables without a type or a long length, and a dataset whose only
/// variable is not used.
fn detailed_workbook(path: &Path) {
    let mut book = Workbook::new();
    let sheet = book.add_worksheet().set_name("Variable Metadata").unwrap();
    let mut rows: Vec<Vec<String>> = vec![
        [
            "Dataset Name",
            "Variable Name",
            "Variable Type",
            "Length",
            "Codelist",
            "Source / Derivation / Comment",
            "Key / Unused Variable",
        ]
        .map(String::from)
        .to_vec(),
    ];
    let mut add = |cells: [&str; 7]| rows.push(cells.map(String::from).to_vec());
    add(["adq", "a", "text", "1", "YN", "See Method One", ""]);
    add(["adq", "nolen", "float", "10", "", "", ""]);
    add(["adq", "untyped", "", "8", "", "", ""]);
    for name in ["firstlongvariablename", "secondlongvariablename", "thirdlongvariablename", "fourthlongvariable"] {
        add(["adq", name, "text", "1", "", "", ""]);
    }
    add(["adn", "gone", "text", "1", "", "", "NOT USED"]);
    for (row, cells) in (0u32..).zip(&rows) {
        for (column, value) in (0u16..).zip(cells) {
            if !value.is_empty() {
                sheet.write_string(row, column, value).unwrap();
            }
        }
    }
    let codes = book.add_worksheet().set_name("Codelist").unwrap();
    fill(codes, &[&["Codelist Name", "Code", "Decode"], &["YN", "Y", "Yes"]]);
    let methods = book.add_worksheet().set_name("Methods and Comments").unwrap();
    fill(methods, &[&["OID", "Method Name", "Description"], &["MT.1", "Method One", "Do it."]]);
    book.save(path).unwrap();
}

#[test]
fn describes_codelists_and_methods_and_checks_the_steps_of_a_dataset() {
    let root = root("detailed");
    detailed_workbook(&root.join("detailed.xlsx"));
    let mut session = session(&root, json!({ "specWorkbooks": ["detailed.xlsx"] }));

    let found = call(&mut session, "spec_lookup", json!({ "dataset": "adq", "variables": ["a"] })).unwrap();
    assert_eq!(found["codelists"]["YN"][0]["decode"], "Yes");
    assert_eq!(found["methods"][0]["oid"], "MT.1");

    let code = call(&mut session, "scaffold_dataset", json!({ "dataset": "adq" })).unwrap()["code"].clone();
    let code = code.as_str().unwrap();
    assert!(code.lines().all(|line| line.chars().count() <= 100), "{code}");
    assert!(code.contains("        NOLEN\n") && code.contains("        UNTYPED\n"), "{code}");
    let empty = call(&mut session, "scaffold_dataset", json!({ "dataset": "adn" })).unwrap()["code"].clone();
    assert_eq!(empty, "data adn;\n    /* derivations */\nrun;\n");

    let mut check = |code: &str, dataset: Option<&str>| {
        let mut arguments = json!({ "code": code });
        if let Some(dataset) = dataset {
            arguments["dataset"] = json!(dataset);
        }
        call(&mut session, "validate_sas", arguments).unwrap()
    };
    let two_keeps = check("data adq;\nkeep a;\nkeep nolen;\nrun;\n", None);
    assert!(rules(&two_keeps).is_empty(), "{two_keeps}");
    for (code, expected) in [("length untyped $3;", " is $8"), ("length untyped 3;", " is 8")] {
        let checked = check(&format!("data adq;\n{code}\nrun;\n"), None);
        assert_eq!(rules(&checked), ["SAS044"], "{checked}");
        assert!(checked["findings"][0]["message"].as_str().unwrap().ends_with(expected), "{checked}");
    }
    let one_output = check("data adq scratch;\nkeep a zz;\nrun;\n", Some("adq"));
    assert_eq!(rules(&one_output), ["SAS043", "SAS042"], "{one_output}");

    let wrong = call(&mut session, "spec_lookup", json!({ "variables": 5 })).unwrap_err();
    assert_eq!(wrong, "Invalid arguments: `variables` must be an array of strings.");
    let wrong = call(&mut session, "spec_lookup", json!({ "spec": 5 })).unwrap_err();
    assert_eq!(wrong, "Invalid arguments: `spec` must be a string or an array of strings.");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn checks_a_scaffold_whose_labels_hold_a_percent_or_ampersand_without_a_trigger() {
    let root = root("labels");
    let mut book = Workbook::new();
    let variables = book.add_worksheet().set_name("Variable Metadata").unwrap();
    fill(
        variables,
        &[
            &["Dataset Name", "Variable Name", "Variable Label", "Variable Type", "Length"],
            &["adx", "pchg", "Change (%)", "float", "8"],
            &["adx", "term", "Signs & Symptoms", "text", "20"],
        ],
    );
    book.save(root.join("labels.xlsx")).unwrap();
    let mut session = session(&root, json!({ "specWorkbooks": ["labels.xlsx"] }));
    let code = call(&mut session, "scaffold_dataset", json!({ "dataset": "adx" })).unwrap()["code"].clone();
    let code = code.as_str().unwrap();
    let checked = call(&mut session, "validate_sas", json!({ "code": code })).unwrap();
    assert!(rules(&checked).is_empty(), "{code}\n{checked}");
    for label in ["Change (%)", "Signs & Symptoms"] {
        let changed = code.replace(label, "Other");
        let checked = call(&mut session, "validate_sas", json!({ "code": changed })).unwrap();
        assert_eq!(rules(&checked), ["SAS044"], "{changed}");
    }
    fs::remove_dir_all(root).unwrap();
}
