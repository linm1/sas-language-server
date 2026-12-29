use std::fs::{self, File};
use std::time::Duration;

use serde_json::{Value, json};

use super::{ExpectedFinding, Workspace, assert_findings, study_settings, workbook};

fn names(result: &Value, list: &str) -> Vec<String> {
    result[list].as_array().unwrap().iter().map(|entry| entry["name"].as_str().unwrap().to_owned()).collect()
}

#[test]
fn tools_list_contains_the_eleven_agent_tools() {
    let ws = Workspace::new("tools-list");
    let mut mcp = ws.mcp(json!({}));
    let listing = mcp.request("tools/list", json!({}));
    let mut tools = names(&listing, "tools");
    tools.sort();
    assert_eq!(
        tools,
        [
            "check_spec",
            "diagnose",
            "explain_at",
            "find_symbol",
            "macro_lookup",
            "outline",
            "references",
            "rename_edits",
            "scaffold_dataset",
            "spec_lookup",
            "validate_sas",
        ]
    );
}

#[test]
fn lookup_reads_workbook_metadata_in_position_order_including_saved_formulas() {
    let ws = Workspace::with_workbook("lookup-metadata");
    let mut mcp = ws.mcp(study_settings());
    let result = mcp.ok("spec_lookup", json!({"dataset": "aDxX"}));
    assert_eq!(result["dataset"], "ADXX");
    assert_eq!(result["label"], "Synthetic markers");
    assert_eq!(result["structure"], "One row per marker");
    assert_eq!(result["class"], "BDS");
    assert_eq!(result["keys"], json!(["ADT", "STUDYID", "PARAMCD"]));
    assert_eq!(result["not_checked"], json!([]));
    assert_eq!(
        names(&result, "variables"),
        ["STUDYID", "ADTC", "PARAMCD", "AVAL", "FLAG", "TERM", "ADT", "PLAIN", "FALLBACK",]
    );
    assert_eq!(
        result["variables"][0],
        json!({
            "name": "STUDYID", "label": "Study Identifier", "type": "char", "length": 7, "format": null,
            "codelist": null, "derivation": "Read XYZ-101 via mt.study.", "mapping": null, "parameters": ["*ALL*"]
        })
    );
    let vars = &result["variables"];
    assert_eq!(vars[1]["type"], "char");
    assert_eq!(vars[1]["length"], 10);
    assert_eq!(vars[3]["type"], "num");
    assert_eq!(vars[3]["length"], 8);
    let flag = &vars[4];
    assert_eq!(flag["label"], "Marker Flag");
    assert_eq!(flag["type"], "char");
    for key in ["length", "format"] {
        assert_eq!(flag.get(key), Some(&Value::Null), "{flag}");
    }
    assert_eq!(flag["parameters"], json!(["~WHERE PARAMCD ~EQ MARKA", "~WHERE PARAMCD ~EQ MARKB"]));
    assert_eq!(flag["derivation"], "First marker\nSecond marker");
    assert_eq!(flag["mapping"], "Run pick marker");
    assert!(flag["codelist"].as_str().unwrap().eq_ignore_ascii_case("Flags_B, Flags_A"), "{flag}");
    for key in ["length", "codelist"] {
        assert_eq!(vars[5].get(key), Some(&Value::Null), "{}", vars[5]);
    }
    assert_eq!(vars[6]["type"], "num");
    assert_eq!(vars[6]["format"], "DATE9");
    assert_eq!(vars[7].get("type"), Some(&Value::Null));
    assert_eq!(vars[8]["type"], "char");
    assert!(vars[8]["codelist"].as_str().unwrap().eq_ignore_ascii_case("Fallback"), "{}", vars[8]);
    let codelists: serde_json::Map<_, _> = result["codelists"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, entries)| (name.to_ascii_uppercase(), entries.clone()))
        .collect();
    assert_eq!(
        Value::Object(codelists),
        json!({
            "ADXX.PARAMCD": [{"code": "MARKA", "decode": "Marker A"}],
            "FLAGS_A": [{"code": "A", "decode": "Flag A"}],
            "FLAGS_B": [{"code": "B", "decode": "Flag B"}],
            "FALLBACK": [{"code": "1", "decode": "Whole number code"}]
        })
    );
    let mut methods = result["methods"].as_array().unwrap().clone();
    methods.sort_by_key(|method| method["oid"].as_str().unwrap().to_owned());
    assert_eq!(
        methods,
        [
            json!({"oid": "MT.FLAG", "name": "Pick Marker", "description": "Pick a synthetic marker."}),
            json!({"oid": "MT.STUDY", "name": "Study derivation", "description": "Derive the synthetic study identifier."}),
        ]
    );
}

#[test]
fn lookup_filters_metadata_and_codelists_in_requested_order() {
    let ws = Workspace::with_workbook("lookup-filter");
    let mut mcp = ws.mcp(study_settings());
    let result = mcp.ok(
        "spec_lookup",
        json!({
            "dataset": "adxx", "variables": ["paramcd", "absent", "EXTRA", "studyid"]
        }),
    );
    assert_eq!(
        result["variables"],
        json!([
            {"name": "PARAMCD", "label": "Parameter Code", "type": "char", "length": 8, "format": null,
             "codelist": "ADXX.PARAMCD", "derivation": null, "mapping": null, "parameters": ["*ALL*"]},
            {"name": "ABSENT", "missing": true},
            {"name": "EXTRA", "missing": true},
            {"name": "STUDYID", "label": "Study Identifier", "type": "char", "length": 7, "format": null,
             "codelist": null, "derivation": "Read XYZ-101 via mt.study.", "mapping": null, "parameters": ["*ALL*"]}
        ])
    );
    assert_eq!(result["codelists"], json!({"ADXX.PARAMCD": [{"code": "MARKA", "decode": "Marker A"}]}));
    assert_eq!(
        result["methods"],
        json!([
            {"oid": "MT.STUDY", "name": "Study derivation", "description": "Derive the synthetic study identifier."}
        ])
    );
    let source = mcp.ok("spec_lookup", json!({"dataset": "dm", "variables": ["paramcd"]}));
    assert_eq!(source["variables"][0]["codelist"], "SourceCodes");
    assert_eq!(source["codelists"], json!({"SourceCodes": [{"code": "SOURCE", "decode": "Source marker"}]}));
}

#[test]
fn lookup_merges_workbooks_and_resolves_paths_with_the_right_scope() {
    let ws = Workspace::with_workbook("lookup-paths");
    workbook::second(&ws.base.join("outside.xlsx"), "Other synthetic subjects");
    workbook::second(&ws.root.join("other.xlsx"), "Other synthetic subjects");
    // Settings paths can be outside the root. The command's current directory is not the root.
    let settings = json!({"specWorkbooks": ["study.xlsx", {"path": "../outside.xlsx", "librefs": ["analysis"]}]});
    ws.write(
        "merged.sas",
        "data scratch;\nset analysis.adsl(keep=bad) clin.adsl(keep=ignored) clin.adxx(keep=replacement);\nrun;\n",
    );
    let (_, report, _) = ws.check(settings.clone(), &["merged.sas"]);
    assert_findings(
        &report["files"][0],
        &[("SAS040", 2, 24, &["ADSL", "BAD"]), ("SAS040", 2, 68, &["ADXX", "REPLACEMENT"])],
    );
    let mut mcp = ws.mcp(settings);
    let result = mcp.ok("spec_lookup", json!({}));
    assert_eq!(names(&result, "datasets"), ["DM", "ADXX", "ADSL", "QS"]);
    assert_eq!(
        result["datasets"][0],
        json!({
            "name": "DM", "label": "Synthetic subjects", "structure": "One row per subject",
            "class": "SPECIAL PURPOSE", "variables": 2
        })
    );
    assert_eq!(
        result["datasets"][1],
        json!({
            "name": "ADXX", "label": "Synthetic markers", "structure": "One row per marker", "class": "BDS", "variables": 9
        })
    );
    assert_eq!(result["datasets"][2]["variables"], 1);
    assert_eq!(result["datasets"][3]["variables"], 1);
    assert_eq!(result["not_checked"], json!([]));
    assert_eq!(
        mcp.error("spec_lookup", json!({"dataset": "missing"})),
        "Unknown dataset: MISSING. Datasets: DM, ADXX, ADSL, QS"
    );
    let override_result = mcp.ok("spec_lookup", json!({"spec": "other.xlsx"}));
    assert_eq!(names(&override_result, "datasets"), ["ADXX", "ADSL"]);
    assert_eq!(override_result["datasets"][0]["label"], "Later duplicate");
    let reversed = mcp.ok("spec_lookup", json!({"spec": ["other.xlsx", "study.xlsx"], "dataset": "adxx"}));
    assert_eq!(names(&reversed, "variables"), ["REPLACEMENT"]);
    let merged = mcp.ok("spec_lookup", json!({"dataset": "adsl"}));
    assert_eq!(merged["variables"][0]["derivation"], "Use the synthetic subject identifier.");
    assert_eq!(merged["not_checked"], json!([]));
    assert_eq!(
        mcp.error("spec_lookup", json!({"spec": "../outside.xlsx"})),
        "Path is outside the workspace roots: ../outside.xlsx"
    );
    drop(mcp);
    let mut unconfigured = ws.mcp(json!({}));
    assert_eq!(
        unconfigured.error("spec_lookup", json!({})),
        "No specification workbook: set specWorkbooks or pass spec."
    );
}

#[test]
fn lookup_refreshes_a_workbook_when_its_size_changes() {
    let ws = Workspace::new("lookup-reload");
    let path = ws.root.join("current.xlsx");
    workbook::second(&path, "Initial labels");
    let mut mcp = ws.mcp(json!({"specWorkbooks": ["current.xlsx"]}));
    let original = mcp.ok("spec_lookup", json!({"dataset": "adsl"}));
    assert_eq!(original["label"], "Initial labels");
    let original = fs::metadata(&path).unwrap();
    workbook::second(&path, "Revised synthetic subject metadata for analysis XYZ-101");
    File::options().write(true).open(&path).unwrap().set_modified(original.modified().unwrap()).unwrap();
    let revised = fs::metadata(&path).unwrap();
    assert_eq!(revised.modified().unwrap(), original.modified().unwrap());
    assert_ne!(revised.len(), original.len());
    let revised = mcp.ok("spec_lookup", json!({"dataset": "adsl"}));
    assert_eq!(revised["label"], "Revised synthetic subject metadata for analysis XYZ-101");
}

#[test]
fn unusable_workbooks_warn_once_per_change_without_failing_check() {
    let ws = Workspace::with_workbook("unusable");
    let missing_sheet = ws.root.join("missing-sheet.xlsx");
    workbook::unusable(&missing_sheet, "Codelist", &["Codelist Name"]);
    workbook::unusable(&ws.root.join("missing-dataset.xlsx"), "Variable Metadata", &["Variable Name"]);
    workbook::unusable(&ws.root.join("missing-variable.xlsx"), "Variable Metadata", &["Dataset Name"]);
    ws.write("corrupt.xlsx", "Plain text in place of a workbook.\n");
    let invalid_files =
        ["missing-sheet.xlsx", "missing-dataset.xlsx", "missing-variable.xlsx", "missing.xlsx", "corrupt.xlsx"];
    ws.write("program.sas", "data scratch; set clin.dm(keep=absent); run;\n");
    let invalid = json!({"specWorkbooks": invalid_files});
    let (exit, report, stderr) = ws.check(invalid, &["program.sas"]);
    assert_eq!(exit, 0, "{report}");
    assert_findings(&report["files"][0], &[]);
    for file in invalid_files {
        assert_eq!(stderr.lines().filter(|line| line.contains(file)).count(), 1, "{file}: {stderr}");
    }
    for (file, reason) in [
        ("missing-sheet.xlsx", "Variable Metadata"),
        ("missing-dataset.xlsx", "Dataset Name"),
        ("missing-variable.xlsx", "Variable Name"),
    ] {
        assert!(stderr.lines().any(|line| line.contains(file) && line.contains(reason)), "{stderr}");
    }

    let configured_files: Vec<_> = invalid_files.into_iter().chain(["study.xlsx"]).collect();
    let settings = json!({"specWorkbooks": configured_files});
    let (exit, report, _) = ws.check(settings.clone(), &["program.sas"]);
    assert_eq!(exit, 1, "{report}");
    assert_findings(&report["files"][0], &[("SAS040", 1, 32, &["DM", "ABSENT"])]);
    let mut mcp = ws.mcp(settings);
    for _ in 0..2 {
        let result = mcp.ok("spec_lookup", json!({}));
        assert_eq!(names(&result, "datasets"), ["DM", "ADXX", "QS"]);
        let skipped = result["not_checked"].as_array().unwrap();
        assert_eq!(skipped.len(), invalid_files.len(), "{result}");
        for name in invalid_files {
            assert!(skipped.iter().any(|entry| entry.to_string().contains(name)), "{result}");
        }
    }
    let size = fs::metadata(&missing_sheet).unwrap().len();
    workbook::unusable(&missing_sheet, "Ignored synthetic metadata", &["XYZ-101 has no variable metadata sheet"]);
    assert_ne!(fs::metadata(&missing_sheet).unwrap().len(), size);
    ws.write("missing.xlsx", "Now present as plain text.\n");
    ws.write("corrupt.xlsx", "Revised plain text, still in place of an Excel workbook.\n");
    for _ in 0..2 {
        let result = mcp.ok("spec_lookup", json!({}));
        assert_eq!(result["not_checked"].as_array().unwrap().len(), invalid_files.len(), "{result}");
    }
    let unchanged_size = fs::metadata(&missing_sheet).unwrap();
    let later = unchanged_size.modified().unwrap() + Duration::from_secs(2);
    File::options().write(true).open(&missing_sheet).unwrap().set_modified(later).unwrap();
    assert_eq!(fs::metadata(&missing_sheet).unwrap().len(), unchanged_size.len());
    assert_eq!(mcp.ok("spec_lookup", json!({}))["not_checked"].as_array().unwrap().len(), invalid_files.len());
    drop(mcp);
    let log = fs::read_to_string(ws.base.join("mcp.stderr")).unwrap();
    for (file, count) in [
        ("missing-sheet.xlsx", 3),
        ("missing-dataset.xlsx", 1),
        ("missing-variable.xlsx", 1),
        ("missing.xlsx", 2),
        ("corrupt.xlsx", 2),
    ] {
        assert_eq!(log.lines().filter(|line| line.contains(file)).count(), count, "{log}");
    }
}

#[test]
fn diagnostics_spec_switch_disables_rules_and_rules_apply_only_to_sas() {
    let ws = Workspace::with_workbook("diagnostics-setting");
    for file in ["program.sas", "program.ds2", "program.casl"] {
        ws.write(file, "data adxx;\nkeep fake;\nrun;\n");
    }
    let files = ["program.sas", "program.ds2", "program.casl"];
    let (_, report, _) = ws.check(study_settings(), &files);
    let expected: &[ExpectedFinding<'_>] =
        &[("SAS043", 2, 1, &["ADXX", "STUDYID"]), ("SAS042", 2, 6, &["ADXX", "FAKE"])];
    assert_findings(&report["files"][0], expected);
    assert_findings(&report["files"][1], &[]);
    assert_findings(&report["files"][2], &[]);
    let disabled = json!({"specWorkbooks": ["study.xlsx"], "diagnostics": {"spec": false}});
    for settings in [json!({}), json!({"specWorkbooks": []}), disabled.clone()] {
        let (_, report, _) = ws.check(settings, &["program.sas"]);
        assert_findings(&report["files"][0], &[]);
    }
    let mut mcp = ws.mcp(disabled);
    assert_findings(&mcp.ok("validate_sas", json!({"file": "program.sas"})), &[]);
    assert_eq!(mcp.ok("spec_lookup", json!({"dataset": "adxx"}))["dataset"], "ADXX");
}

#[test]
fn dataset_argument_replaces_inferred_targets_in_validate_and_diagnose() {
    let ws = Workspace::with_workbook("dataset-argument");
    let code = "data work.dm;\nkeep studyid paramcd extra;\nrun;\n";
    let scratch = "data scratch;\nkeep studyid paramcd extra;\nrun;\n";
    ws.write("program.sas", code);
    ws.write("scratch.sas", scratch);
    let mut mcp = ws.mcp(study_settings());
    let dm: &[ExpectedFinding<'_>] = &[("SAS042", 2, 22, &["DM", "EXTRA"])];
    let adxx: &[ExpectedFinding<'_>] =
        &[("SAS043", 2, 1, &["ADXX", "ADTC", "FLAG"]), ("SAS042", 2, 22, &["ADXX", "EXTRA"])];
    assert_findings(&mcp.ok("validate_sas", json!({"code": code})), dm);
    assert_findings(&mcp.ok("validate_sas", json!({"code": scratch})), &[]);
    assert_findings(&mcp.ok("validate_sas", json!({"code": scratch, "dataset": "ADXX"})), adxx);
    for tool in ["validate_sas", "diagnose"] {
        assert_findings(&mcp.ok(tool, json!({"file": "program.sas", "dataset": "adxx"})), adxx);
    }
    let all = mcp.ok("diagnose", json!({"dataset": "adxx"}));
    let files = all["files"].as_array().unwrap();
    assert_eq!(files.len(), 2, "{all}");
    for name in ["program.sas", "scratch.sas"] {
        let file = files.iter().find(|file| file["file"] == name).unwrap();
        assert_findings(file, adxx);
    }
}

fn assert_valid_scaffold(mcp: &mut super::Mcp, code: &str, dataset: &str) {
    let result = mcp.ok("validate_sas", json!({"code": code, "dataset": dataset}));
    assert_eq!(result["valid"], true, "{code}\n{result}");
    assert_eq!(result["summary"]["errors"], 0, "{result}");
    assert_findings(&result, &[]);
}

#[test]
fn scaffold_rejects_missing_workbook_outside_spec_and_unknown_dataset() {
    let ws = Workspace::with_workbook("scaffold-errors");
    workbook::second(&ws.base.join("outside.xlsx"), "Outside synthetic workbook");
    let mut mcp = ws.mcp(json!({}));
    assert_eq!(
        mcp.error("scaffold_dataset", json!({"dataset": "adxx"})),
        "No specification workbook: set specWorkbooks or pass spec."
    );
    assert_eq!(
        mcp.error("scaffold_dataset", json!({"dataset": "adxx", "spec": "../outside.xlsx"})),
        "Path is outside the workspace roots: ../outside.xlsx"
    );
    assert_eq!(
        mcp.error("scaffold_dataset", json!({"dataset": "missing", "spec": "study.xlsx"})),
        "Unknown dataset: MISSING. Datasets: DM, ADXX, QS"
    );
}

#[test]
fn scaffold_emits_ordered_attributes_and_keep_that_validate_cleanly() {
    let ws = Workspace::with_workbook("scaffold");
    let mut mcp = ws.mcp(study_settings());
    let result = mcp.ok("scaffold_dataset", json!({"dataset": "aDxX"}));
    let code = result["code"].as_str().unwrap();
    assert_eq!(code.lines().next(), Some("data adxx;"));
    let mut lines = code.lines().map(str::trim);
    assert!(lines.any(|line| line.eq_ignore_ascii_case("attrib")), "{code}");
    let mut attributes: Vec<_> = lines.by_ref().take_while(|line| *line != ";").map(str::to_owned).collect();
    for attribute in &mut attributes {
        if let Some((prefix, format)) = attribute.split_once(" format=") {
            *attribute = format!("{prefix} format={}", format.to_ascii_uppercase());
        }
    }
    assert_eq!(
        attributes,
        [
            "STUDYID length=$7 label=\"Study Identifier\"",
            "ADTC length=$10 label=\"ISO Date\"",
            "PARAMCD length=$8 label=\"Parameter Code\"",
            "AVAL length=8 label=\"Marker \"\"value\"\"\"",
            "FLAG label=\"Marker Flag\"",
            "TERM label=\"Dictionary Term\"",
            "ADT length=8 label=\"Analysis Date\" format=DATE9.",
            "PLAIN label=\"Plain Variable\"",
            "FALLBACK label=\"Fallback\"",
        ],
        "{code}"
    );
    assert!(
        lines.any(|line| line.trim_end_matches(';').trim_end()
            == "keep STUDYID ADTC PARAMCD AVAL FLAG TERM ADT PLAIN FALLBACK"),
        "{code}"
    );
    let validated = mcp.ok("validate_sas", json!({"code": code}));
    assert_eq!(validated["valid"], true, "{code}\n{validated}");
    assert_eq!(validated["summary"]["errors"], 0, "{validated}");
    assert_findings(&validated, &[]);

    let custom = mcp.ok("scaffold_dataset", json!({"dataset": "ADXX", "output": "out.custom"}));
    let custom_code = custom["code"].as_str().unwrap();
    assert_eq!(custom_code.lines().next(), Some("data out.custom;"));
    assert_valid_scaffold(&mut mcp, custom_code, "ADXX");
}

#[test]
fn scaffold_wraps_keep_lines_and_omits_invalid_numeric_lengths_and_blank_labels() {
    let ws = Workspace::with_workbook("scaffold-wrap");
    workbook::wide(&ws.root.join("wide.xlsx"));
    let mut mcp = ws.mcp(study_settings());
    let result = mcp.ok("scaffold_dataset", json!({"dataset": "wide", "spec": ["wide.xlsx"]}));
    let code = result["code"].as_str().unwrap();
    assert!(code.lines().all(|line| line.chars().count() <= 100), "{code}");
    assert!(code.lines().any(|line| line.trim() == "VAR22 label=\"First variable\""), "{code}");
    assert!(code.lines().any(|line| line.trim() == "VAR21 length=8"), "{code}");
    let keep = code.split_once("keep ").unwrap().1.split_once(';').unwrap().0;
    let list: Vec<_> = keep.lines().collect();
    assert!(list.len() > 1, "{code}");
    assert!(list[1..].iter().all(|line| line.starts_with("        ") && !line.starts_with("         ")), "{code}");
    assert_eq!(
        keep.split_whitespace().collect::<Vec<_>>(),
        [
            "VAR22", "VAR21", "VAR20", "VAR19", "VAR18", "VAR17", "VAR16", "VAR15", "VAR14", "VAR13", "VAR12", "VAR11",
            "VAR10", "VAR09", "VAR08", "VAR07", "VAR06", "VAR05", "VAR04", "VAR03", "VAR02", "VAR01", "VAR00",
        ]
    );
    drop(mcp);
    let mut configured = ws.mcp(json!({"specWorkbooks": ["wide.xlsx"]}));
    assert_valid_scaffold(&mut configured, code, "WIDE");
}
