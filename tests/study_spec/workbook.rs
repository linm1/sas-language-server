use std::path::Path;

use rust_xlsxwriter::{Workbook, Worksheet};

const VARIABLE_HEADERS: [&str; 13] = [
    " Variable Name ",
    " DATASET  NAME ",
    "Variable Position",
    "Key / Unused Variable \n(1/NOT USED/EXTRA)",
    "Sort Variables",
    "Parameter Identifier",
    "Variable Label",
    "Variable Type",
    "Length",
    "Display Format",
    "Codelist",
    "Source / Derivation / Comment\n(presented in define.xml)",
    "Comments / Mapping instructions",
];

fn sheet<'a>(book: &'a mut Workbook, name: &str, headers: &[&str]) -> &'a mut Worksheet {
    let sheet = book.add_worksheet().set_name(name).unwrap();
    row(sheet, 0, headers);
    sheet
}

fn row(sheet: &mut Worksheet, index: u32, cells: &[&str]) {
    for (column, value) in (0u16..).zip(cells) {
        if !value.is_empty() {
            sheet.write_string(index, column, *value).unwrap();
        }
    }
}

#[rustfmt::skip]
pub(super) fn study(path: &Path) {
    let mut book = Workbook::new();
    let datasets = sheet(&mut book, "Dataset Metadata", &["Dataset Label", "Dataset Name", "Dataset Structure", "Class of Dataset"]);
    row(datasets, 1, &["Synthetic subjects", "dm", "One row per subject", "SPECIAL PURPOSE"]);
    row(datasets, 2, &["Synthetic markers", "adxx", "One row per marker", "BDS"]);

    let variables = sheet(&mut book, "Variable Metadata", &VARIABLE_HEADERS);
    row(variables, 1, &["aval", "adxx", "", "", "", "*ALL*", "Marker \"value\"", "float"]);
    row(variables, 2, &["paramcd", "adxx", "", "", "", "*ALL*", "Parameter Code", "text"]);
    row(variables, 3, &["studyid", "adxx", "", "", "", "*ALL*", "Study Identifier", " TEXT ", "", "", "", "Read XYZ-101 via mt.study.", "  "]);
    row(variables, 4, &["adtc", "adxx", "", "", "", "*ALL*", "ISO Date", "date"]);
    row(variables, 5, &["extra", "adxx", "", "not used", "", "*ALL*", "Excluded", "text"]);
    row(variables, 6, &["flag", "adxx", "", "NOT USED", "", "~WHERE PARAMCD ~EQ MARKA", "Marker Flag", "text", "~ASDATA", "", "Flags_B", "First marker", "Run pick marker"]);
    row(variables, 7, &["FLAG", "ADXX", "", "", "", "~WHERE PARAMCD ~EQ MARKB", "Other Label", "integer", "", "", "Flags_A", "Second marker", "Run pick marker"]);
    row(variables, 8, &["term", "adxx", "", "", "", "*ALL*", "Dictionary Term", "text", "~ASDATA", "", "~EXTERNAL:MedDRA"]);
    row(variables, 9, &["adt", "adxx", "", "", "", "*ALL*", "Analysis Date", "integer", "", "date9."]);
    row(variables, 10, &["plain", "adxx", "", "", "", "*ALL*", "Plain Variable", " "]);
    row(variables, 11, &["fallback", "adxx", "", "", "", "*ALL*", "Fallback", "custom", "", "", "Empty"]);
    row(variables, 12, &["studyid", "dm", "", "", "", "*ALL*", "Study Identifier", "text", "", "", "", "Use 'OTHER' as the study identifier."]);
    row(variables, 13, &["paramcd", "dm", "", "", "", "*ALL*", "Source Parameter", "text", "", "", "SourceCodes", "Derive \"DERIVED\" from synthetic source data.", "Map UNQUOTED to 'MAPPED'."]);
    row(variables, 14, &["qstestcd", "qs", "", "", "", "*ALL*", "Test Code", "text"]);
    row(variables, 15, &["", "VOID", "", "", "", "*ALL*", "Missing variable"]);
    row(variables, 16, &["ORPHAN", " ", "", "", "", "*ALL*", "Missing dataset"]);
    for (index, position, length) in [(1, 4, 8), (2, 3, 8), (4, 2, 10), (9, 7, 8)] {
        variables.write_number(index, 2, position).unwrap();
        variables.write_number(index, 8, length).unwrap();
    }
    variables.write_formula(3, 2, "=99").unwrap().set_formula_result(3, 2, "1");
    variables.write_number(3, 8, 7).unwrap();
    variables.write_number(2, 4, 3).unwrap();
    variables.write_number(3, 4, 2).unwrap();
    variables.write_number(9, 4, 1).unwrap();
    for (index, position) in [(5, 5), (6, 5), (7, 88), (8, 6), (10, 8), (11, 8)] {
        variables.write_number(index, 2, position).unwrap();
    }

    let codes = sheet(&mut book, "Codelist", &["Codelist Name", "Code", "Decode"]);
    for (index, cells) in (1..).zip([
        ["ADXX.PARAMCD", "MARKA  ", "Marker A  "],
        ["SourceCodes", "SOURCE", "Source marker"],
        ["DM.PARAMCD", "SHADOWED", "Shadowed domain code"],
        ["PARAMCD", "SHADOWED", "Shadowed fallback code"],
        ["flags_a", "A", "Flag A"],
        ["FLAGS_B", "B", "Flag B"],
        ["~EXTERNAL:MedDRA", " ", ""],
        ["Fallback", "", "Whole number code"],
        ["ADXX.EXTRA", "E", "Excluded code"],
    ]) {
        row(codes, index, &cells);
    }
    codes.write_number(8, 1, 1.0).unwrap();
    let methods = sheet(&mut book, "Methods and Comments", &["Method Name", "OID", "Description"]);
    row(methods, 1, &["Study derivation", "MT.STUDY", "Derive the synthetic study identifier."]);
    row(methods, 2, &["Pick Marker", "MT.FLAG", "Pick a synthetic marker."]);
    row(methods, 3, &["Never referenced", "MT.OTHER", "Unused method."]);
    let ignored = sheet(&mut book, "Ignored", &["Dataset Name", "Variable Name"]);
    row(ignored, 1, &["IGNORED", "IGNORED"]);
    book.save(path).unwrap();
}

pub(super) fn second(path: &Path, label: &str) {
    let mut book = Workbook::new();
    let datasets = sheet(&mut book, "Dataset Metadata", &["Dataset Name", "Dataset Label"]);
    row(datasets, 1, &["adxx", "Later duplicate"]);
    row(datasets, 2, &["adsl", label]);
    let variables = sheet(
        &mut book,
        "Variable Metadata",
        &["Dataset Name", "Variable Name", "Source / Derivation / Comment (presented in define.xml)"],
    );
    row(variables, 1, &["ADXX", "REPLACEMENT"]);
    row(variables, 2, &["ADSL", "USUBJID", "Use the synthetic subject identifier."]);
    book.save(path).unwrap();
}

pub(super) fn unusable(path: &Path, name: &str, columns: &[&str]) {
    let mut book = Workbook::new();
    sheet(&mut book, name, columns);
    book.save(path).unwrap();
}

pub(super) fn wide(path: &Path) {
    let mut book = Workbook::new();
    let variables = sheet(&mut book, "Variable Metadata", &VARIABLE_HEADERS);
    for (index, suffix) in (1..).zip((0..=22).rev()) {
        let name = format!("VAR{suffix:02}");
        row(variables, index, &[&name, "wide", "", "", "", "*ALL*", "", "integer"]);
        variables.write_number(index, 2, index).unwrap();
        variables.write_number(index, 8, 8).unwrap();
    }
    variables.write_number(1, 8, 9).unwrap();
    variables.write_string(1, 6, "First variable").unwrap();
    book.save(path).unwrap();
}
