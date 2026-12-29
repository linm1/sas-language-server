//! Runs `sas-language-server spec` and `sas-language-server scaffold` as child processes. The programs and the expected
//! lines of `tests/spec/cases.json` are those of the reference implementation of the comparison.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

fn data(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/spec").join(name)
}

fn program() -> String {
    fs::read_to_string(data("full.sas")).unwrap().replace("\r\n", "\n")
}

fn cases() -> Vec<Value> {
    serde_json::from_str(&fs::read_to_string(data("cases.json")).unwrap()).unwrap()
}

/// A new temporary directory with the program in `p.sas` and a copy of a fixture in `spec`.
struct Work(PathBuf);

impl Work {
    fn new(name: &str, fixture: &str) -> Work {
        let base = std::env::temp_dir().join(format!("sas-spec-cli-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("spec")).unwrap();
        for entry in fs::read_dir(data(fixture)).unwrap() {
            let entry = entry.unwrap();
            fs::copy(entry.path(), base.join("spec").join(entry.file_name())).unwrap();
        }
        fs::write(base.join("p.sas"), program()).unwrap();
        Work(base)
    }

    fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        fs::write(self.0.join(name), text).unwrap();
    }

    fn run(&self, arguments: &[&str]) -> (i32, String, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_sas-language-server"))
            .args(arguments)
            .env_remove("SAS_LANGUAGE_SERVER_SETTINGS")
            .current_dir(&self.0)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let text = |bytes: Vec<u8>| String::from_utf8(bytes).unwrap();
        (output.status.code().unwrap(), text(output.stdout), text(output.stderr))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Returns the directory of a case, with its program and spec folder.
fn prepare(case: &Value, form: &str) -> Work {
    let name = case["name"].as_str().unwrap().replace(' ', "-");
    let work = Work::new(&format!("{form}-{name}"), "full");
    let mut text = program();
    for pair in case["replace"].as_array().unwrap() {
        let (old, new) = (pair[0].as_str().unwrap(), pair[1].as_str().unwrap());
        assert!(text.contains(old), "{name}: {old}");
        text = text.replacen(old, new, 1);
    }
    work.write("p.sas", text);
    for (file, content) in case["files"].as_object().unwrap() {
        match content.as_str() {
            Some(content) => work.write(&format!("spec/{file}"), content),
            None => fs::remove_file(work.0.join("spec").join(file)).unwrap(),
        }
    }
    work
}

fn expected_lines(case: &Value) -> Vec<&str> {
    case["out"].as_array().unwrap().iter().map(|line| line.as_str().unwrap()).collect()
}

fn check_text(case: &Value) {
    let work = prepare(case, "text");
    let (code, stdout, stderr) = work.run(&["spec", "p.sas", "spec"]);
    assert_eq!(stdout.lines().collect::<Vec<_>>(), expected_lines(case), "{}: {stderr}", case["name"]);
    assert_eq!(i64::from(code), case["exit"].as_i64().unwrap(), "{}", case["name"]);
}

/// The text cases whose exit code is `exit`.
fn check_exit(exit: i64) {
    let selected: Vec<Value> = cases().into_iter().filter(|case| case["exit"] == exit).collect();
    assert!(!selected.is_empty());
    selected.iter().for_each(check_text);
}

#[test]
fn prints_no_difference_and_notes_for_a_matching_program() {
    check_exit(0);
}

#[test]
fn prints_each_kind_of_difference_in_the_order_of_the_reference() {
    check_exit(1);
}

#[test]
fn prints_the_errors_of_unusable_spec_data_and_exits_with_2() {
    check_exit(2);
}

/// The difference of a text line, `DIFF area | spec row R | program line L | message`, with `-` as null.
fn difference(line: &str) -> Value {
    let parts: Vec<&str> = line.splitn(4, " | ").collect();
    let number = |text: &str| match text {
        "-" => Value::Null,
        _ => text.parse::<u64>().map_or_else(|_| Value::from(text), Value::from),
    };
    json!({
        "area": parts[0].strip_prefix("DIFF ").unwrap(),
        "row": number(parts[1].strip_prefix("spec row ").unwrap()),
        "line": number(parts[2].strip_prefix("program line ").unwrap()),
        "message": parts[3],
    })
}

/// The line of a rule difference can be a number or the same number as text.
fn normalised(mut difference: Value) -> Value {
    if let Some(number) = difference["line"].as_str().and_then(|line| line.parse::<u64>().ok()) {
        difference["line"] = number.into();
    }
    difference
}

#[test]
fn reports_the_same_differences_as_json() {
    for case in cases() {
        let work = prepare(&case, "json");
        let (code, stdout, stderr) = work.run(&["spec", "--format", "json", "p.sas", "spec"]);
        assert_eq!(i64::from(code), case["exit"].as_i64().unwrap(), "{}: {stderr}", case["name"]);
        if case["exit"] == 2 {
            continue;
        }
        let report: Value = serde_json::from_str(&stdout).unwrap_or_else(|error| panic!("{error}: {stdout}"));
        let lines = expected_lines(&case);
        let differences: Vec<Value> =
            lines.iter().filter(|line| line.starts_with("DIFF ")).map(|line| difference(line)).collect();
        let not_checked: Vec<&str> = lines
            .iter()
            .filter_map(|line| line.strip_prefix("NOTE "))
            .map(|line| line.split_once(' ').unwrap().0)
            .collect();
        let found: Vec<Value> = report["differences"].as_array().unwrap().iter().cloned().map(normalised).collect();
        assert_eq!(found, differences, "{}", case["name"]);
        assert_eq!(report["not_checked"], json!(not_checked), "{}", case["name"]);
        assert_eq!(report["count"], json!(differences.len()), "{}", case["name"]);
        assert!(report["program"].as_str().unwrap().ends_with("p.sas"), "{stdout}");
        assert!(report["spec"].as_str().unwrap().ends_with("spec"), "{stdout}");
        assert_eq!(report.as_object().unwrap().len(), 5, "{stdout}");
    }
}

#[test]
fn reads_crlf_line_ends_non_ascii_text_and_invalid_utf8() {
    let work = Work::new("crlf", "full");
    let text = program().replace("AVAL num ADT", "AVAL char ADT").replace('\n', "\r\n");
    let mut bytes = b"/* caf\xe9 */\r\n".to_vec();
    bytes.extend_from_slice(text.as_bytes());
    work.write("p.sas", bytes);
    let (code, stdout, stderr) = work.run(&["spec", "--format", "text", "p.sas", "spec"]);
    assert_eq!(
        stdout.lines().collect::<Vec<_>>(),
        ["DIFF VARIABLE | spec row 15 | program line 7 | AVAL type char, spec num", "1 difference(s)"],
        "{stderr}"
    );
    assert_eq!(code, 1);
}

#[test]
fn exits_with_2_for_a_usage_error_or_unreadable_input() {
    let work = Work::new("usage", "full");
    assert_eq!(work.run(&["spec", "p.sas", "spec"]).0, 0);
    for arguments in [
        vec!["spec"],
        vec!["spec", "p.sas"],
        vec!["spec", "p.sas", "spec", "extra"],
        vec!["spec", "--format", "xml", "p.sas", "spec"],
        vec!["spec", "--format"],
        vec!["spec", "--unknown", "p.sas", "spec"],
        vec!["spec", "missing.sas", "spec"],
        vec!["spec", "p.sas", "missing"],
    ] {
        let (code, stdout, stderr) = work.run(&arguments);
        assert_eq!(code, 2, "{arguments:?}");
        assert!(!(stdout.is_empty() && stderr.is_empty()), "{arguments:?}");
        assert!(!stdout.contains("difference(s)"), "{arguments:?}: {stdout}");
    }
}

#[test]
fn exits_with_2_for_bad_json_or_an_unknown_schema() {
    for (name, file, content, word) in [
        ("params", "params.json", "[", ""),
        ("variables", "variables.json", "{not json", ""),
        ("shape", "windows.json", "[{\"row\": 1}]", ""),
        ("schema", "specdata.json", "{\"schema\": 2, \"dataset\": \"ADXX\"}", "schema"),
    ] {
        let work = Work::new(name, "full");
        assert_eq!(work.run(&["spec", "p.sas", "spec"]).0, 0);
        work.write(&format!("spec/{file}"), content);
        for format in ["text", "json"] {
            let (code, stdout, stderr) = work.run(&["spec", "--format", format, "p.sas", "spec"]);
            assert_eq!(code, 2, "{name} {format}: {stdout}{stderr}");
            assert!(!stdout.contains("difference(s)"), "{name}: {stdout}");
            assert!(format!("{stdout}{stderr}").to_lowercase().contains(word), "{name}: {stdout}{stderr}");
        }
        if name != "shape" {
            assert_eq!(work.run(&["scaffold", "spec"]).0, 2, "{name}");
        }
    }
}

/// The names of the variables of a fixture in spec order, with the SAS type of each.
fn variables() -> Vec<(String, &'static str, String)> {
    let text = fs::read_to_string(data("full/variables.json")).unwrap();
    let items: Vec<Value> = serde_json::from_str(&text).unwrap();
    items
        .iter()
        .map(|item| {
            let text = |key: &str| item[key].as_str().unwrap().to_string();
            (text("name"), if item["type"] == "text" { "char" } else { "num" }, text("label"))
        })
        .collect()
}

/// The scaffold inside a DATA step, followed by the block that declares the final variables to `spec`.
fn data_step(scaffold: &str) -> String {
    let list: Vec<String> = variables().iter().map(|(name, kind, _)| format!("{name} {kind}")).collect();
    format!(
        "data adxx;\n{scaffold}\nrun;\ndata spec_var;\ninput NAME $ TYPE $ @@;\ndatalines;\n{}\n;\nrun;\n",
        list.join("\n")
    )
}

#[test]
fn scaffold_prints_attributes_and_keep_list_in_variable_order() {
    let work = Work::new("scaffold-order", "varonly");
    let (code, stdout, stderr) = work.run(&["scaffold", "spec"]);
    assert_eq!((code, stderr.as_str()), (0, ""));
    let lower = stdout.to_lowercase();
    assert!(lower.contains("attrib") && lower.contains("keep") && lower.contains("date9."), "{stdout}");
    let attributes = &stdout[lower.find("attrib").unwrap()..];
    let mut at = 0;
    for (name, _, label) in variables() {
        // A label with an apostrophe can be written in either kind of quotes.
        if !label.contains('\'') {
            assert!(stdout.contains(&label), "{label}: {stdout}");
        }
        at += attributes[at..].find(&name).unwrap_or_else(|| panic!("{name} out of order: {stdout}")) + name.len();
    }
    let kept = &stdout[lower.rfind("keep").unwrap()..];
    let mut at = 0;
    for (name, _, _) in variables() {
        let found = kept[at..].split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|word| word == name);
        assert!(found, "{name} out of order in KEEP: {stdout}");
        at += kept[at..]
            .match_indices(&name)
            .find(|(start, _)| {
                !kept[at + start + name.len()..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            })
            .unwrap()
            .0
            + name.len();
    }
    assert!(!stdout.contains("Marker"), "{stdout}");
}

/// A length is written as given, with `$` for text, and is left out where the specification says `~ASDATA`.
#[test]
fn scaffold_writes_the_given_lengths_only() {
    let work = Work::new("scaffold-length", "varonly");
    let (code, stdout, _) = work.run(&["scaffold", "spec"]);
    assert_eq!(code, 0);
    assert!(!stdout.contains("ASDATA"), "{stdout}");
    let text: String = stdout.to_lowercase().split_whitespace().collect();
    let between = |from: &str, to: &str| {
        let start = text.find(from).unwrap_or_else(|| panic!("{from}: {stdout}"));
        let end = text[start + from.len()..].find(to).unwrap_or_else(|| panic!("{to}: {stdout}"));
        text[start..start + from.len() + end].to_string()
    };
    let subject = between("usubjid", "paramcd");
    assert!(subject.contains("length=$40"), "{stdout}");
    let number = between("paramn", "aval");
    assert!(number.contains("length=8") && !number.contains('$'), "{stdout}");
}

#[test]
fn scaffold_passes_check_and_the_variable_part_of_spec() {
    for fixture in ["varonly", "full"] {
        let work = Work::new(&format!("scaffold-{fixture}"), fixture);
        let (code, scaffold, stderr) = work.run(&["scaffold", "spec"]);
        assert_eq!(code, 0, "{stderr}");
        work.write("scaffold.sas", &scaffold);
        assert_eq!(work.run(&["check", "scaffold.sas"]), (0, String::new(), String::new()), "{scaffold}");
        let program = if scaffold.to_lowercase().contains("spec_var") {
            format!("data adxx;\n{scaffold}\nrun;\n")
        } else {
            data_step(&scaffold)
        };
        work.write("step.sas", &program);
        assert_eq!(work.run(&["check", "step.sas"]), (0, String::new(), String::new()), "{program}");
        let (_, stdout, _) = work.run(&["spec", "step.sas", "spec"]);
        assert!(stdout.contains("difference(s)"), "{stdout}");
        assert!(!stdout.contains("DIFF VARIABLE") && !stdout.contains("DIFF ORDER"), "{stdout}\n{program}");
    }
}

#[test]
fn scaffold_assigns_the_parameters_when_the_folder_has_them() {
    let work = Work::new("scaffold-params", "full");
    let (code, stdout, _) = work.run(&["scaffold", "spec"]);
    assert_eq!(code, 0);
    for text in ["PARAMN", "MARKA", "MARKB", "Marker A (µg/L)", "Marker B"] {
        assert!(stdout.contains(text), "{text}: {stdout}");
    }
}

#[test]
fn scaffold_exits_with_2_for_a_usage_error_or_unusable_folder() {
    let work = Work::new("scaffold-usage", "varonly");
    assert_eq!(work.run(&["scaffold", "spec"]).0, 0);
    for arguments in [vec!["scaffold"], vec!["scaffold", "missing"], vec!["scaffold", "spec", "extra"]] {
        let (code, stdout, stderr) = work.run(&arguments);
        assert_eq!(code, 2, "{arguments:?}");
        assert!(!stdout.to_lowercase().contains("attrib") && (!stdout.is_empty() || !stderr.is_empty()), "{stdout}");
    }
}
