//! The reader of a specification workbook, as section 1 of `docs/study/SPEC.md` describes it.

use std::collections::HashMap;
use std::io::Cursor;

use calamine::{Data, Reader, Xlsx, open_workbook_from_rs};

/// The sheet that a usable workbook has.
const VARIABLES: &str = "Variable Metadata";

#[derive(Debug, Default)]
pub struct Workbook {
    /// The datasets in the order of `Dataset Metadata`, followed by those that only `Variable Metadata` names.
    pub datasets: Vec<Dataset>,
    pub methods: Vec<Method>,
    by_name: HashMap<String, usize>,
}

impl Workbook {
    /// Returns a dataset, whose name is compared without letter case.
    pub fn dataset(&self, name: &str) -> Option<&Dataset> {
        Some(&self.datasets[*self.by_name.get(&name.to_uppercase())?])
    }
}

#[derive(Debug, Default)]
pub struct Dataset {
    /// The name in upper case.
    pub name: String,
    pub label: Option<String>,
    pub structure: Option<String>,
    pub class: Option<String>,
    /// True when `Dataset Metadata` names the dataset.
    pub listed: bool,
    /// The variables in the order of `Variable Position` and then of their rows, unused ones included.
    pub variables: Vec<Variable>,
    by_name: HashMap<String, usize>,
}

impl Dataset {
    /// Returns a variable that the dataset has, whose name is compared without letter case. An unused variable counts
    /// as absent.
    pub fn variable(&self, name: &str) -> Option<&Variable> {
        self.any_variable(name).filter(|variable| !variable.unused)
    }

    /// Returns a variable of the metadata, unused ones included.
    pub fn any_variable(&self, name: &str) -> Option<&Variable> {
        Some(&self.variables[*self.by_name.get(&name.to_uppercase())?])
    }

    /// Returns the variables that the dataset has.
    pub fn used(&self) -> impl Iterator<Item = &Variable> {
        self.variables.iter().filter(|variable| !variable.unused)
    }
}

/// The SAS type of a variable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SasType {
    Num,
    Char,
}

/// Returns a display format as SAS writes it, with a `.` added when it holds none.
pub fn written_format(format: &str) -> String {
    if format.contains('.') { format.to_string() } else { format!("{format}.") }
}

#[derive(Debug, Default)]
pub struct Variable {
    /// The name in upper case.
    pub name: String,
    pub unused: bool,
    pub label: Option<String>,
    pub sas_type: Option<SasType>,
    pub length: Option<u32>,
    /// The display format in upper case without its trailing `.`.
    pub format: Option<String>,
    pub position: Option<f64>,
    /// The number of `Sort Variables`.
    pub sort: Option<f64>,
    pub derivation: Option<String>,
    pub mapping: Option<String>,
    /// The `Parameter Identifier` of every row.
    pub parameters: Vec<String>,
    /// The codelists of the variable, each with its codes.
    pub codelists: Vec<Codelist>,
}

#[derive(Clone, Debug)]
pub struct Codelist {
    pub name: String,
    pub codes: Vec<Code>,
}

#[derive(Clone, Debug)]
pub struct Code {
    /// The code without white space at its end.
    pub code: String,
    pub decode: Option<String>,
}

#[derive(Debug)]
pub struct Method {
    pub oid: Option<String>,
    pub name: Option<String>,
    pub description: Option<String>,
}

/// A row of `Variable Metadata`.
struct Row {
    dataset: String,
    name: String,
    unused: bool,
    codelist: Option<String>,
    values: Variable,
    parameter: Option<String>,
}

/// A sheet with the column of each header.
struct Sheet {
    range: calamine::Range<Data>,
    columns: HashMap<String, usize>,
}

/// Returns the text of a cell, or none for a cell without a value. A whole number has no decimal point.
fn text(cell: &Data) -> Option<String> {
    let text = match cell {
        Data::String(text) => text.clone(),
        Data::Int(number) => number.to_string(),
        Data::Float(number) => number.to_string(),
        Data::DateTime(date) => date.as_f64().to_string(),
        Data::DateTimeIso(text) | Data::DurationIso(text) => text.clone(),
        Data::Bool(value) => value.to_string().to_uppercase(),
        _ => return None,
    };
    (!text.trim().is_empty()).then_some(text)
}

/// Returns a text with a space in place of each line break, as a SAS label is written.
fn one_line(text: &str) -> String {
    text.lines().collect::<Vec<_>>().join(" ")
}

/// Returns a header as it is compared, which is its first line in lower case with single spaces.
fn normalize(header: &str) -> String {
    let first = header.lines().next().unwrap_or_default();
    first.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

impl Sheet {
    /// Returns the rows below the header, each as a lookup of the text of a column.
    fn rows<'a>(&'a self) -> impl Iterator<Item = impl Fn(&str) -> Option<String> + 'a> {
        self.range
            .rows()
            .skip(1)
            .map(move |row| move |column: &str| self.column(column).and_then(|index| row.get(index)).and_then(text))
    }

    /// Returns the index of the column with a header, or of a header that goes on with a text in parentheses.
    fn column(&self, name: &str) -> Option<usize> {
        self.columns.get(name).copied().or_else(|| {
            let longer = |header: &str| header.strip_prefix(name).is_some_and(|rest| rest.starts_with(" ("));
            self.columns.iter().filter(|(header, _)| longer(header)).map(|(_, index)| *index).min()
        })
    }
}

fn sheet(book: &mut Xlsx<Cursor<&[u8]>>, name: &str) -> Result<Option<Sheet>, String> {
    let found = book.sheet_names().into_iter().find(|sheet| sheet.trim().eq_ignore_ascii_case(name));
    let Some(found) = found else { return Ok(None) };
    let range = book.worksheet_range(&found).map_err(|error| format!("sheet {name}: {error}"))?;
    let mut columns = HashMap::new();
    for (index, cell) in range.rows().next().unwrap_or_default().iter().enumerate() {
        if let Some(header) = text(cell) {
            columns.entry(normalize(&header)).or_insert(index);
        }
    }
    Ok(Some(Sheet { range, columns }))
}

/// Reads a workbook from the bytes of its file.
pub fn read(bytes: &[u8]) -> Result<Workbook, String> {
    let mut book: Xlsx<_> = open_workbook_from_rs(Cursor::new(bytes))
        .map_err(|error: calamine::XlsxError| format!("it is not a readable .xlsx workbook: {error}"))?;
    let variables = sheet(&mut book, VARIABLES)?.ok_or_else(|| format!("it has no sheet {VARIABLES}"))?;
    for column in ["Dataset Name", "Variable Name"] {
        if variables.column(&normalize(column)).is_none() {
            return Err(format!("its sheet {VARIABLES} has no column {column}"));
        }
    }
    let codelists = codelists(sheet(&mut book, "Codelist")?);
    let mut workbook = Workbook::default();
    if let Some(datasets) = sheet(&mut book, "Dataset Metadata")? {
        for cell in datasets.rows() {
            let Some(name) = cell("dataset name") else { continue };
            let name = name.trim().to_uppercase();
            if workbook.by_name.contains_key(&name) {
                continue;
            }
            workbook.by_name.insert(name.clone(), workbook.datasets.len());
            workbook.datasets.push(Dataset {
                name,
                label: cell("dataset label"),
                structure: cell("dataset structure"),
                class: cell("class of dataset"),
                listed: true,
                ..Dataset::default()
            });
        }
    }
    add_variables(&mut workbook, rows(&variables), &codelists);
    if let Some(methods) = sheet(&mut book, "Methods and Comments")? {
        workbook.methods = methods
            .rows()
            .map(|cell| Method { oid: cell("oid"), name: cell("method name"), description: cell("description") })
            .filter(|method| method.oid.is_some() || method.name.is_some())
            .collect();
    }
    Ok(workbook)
}

/// Returns the codelists that have at least one code, by their upper-case names.
fn codelists(sheet: Option<Sheet>) -> HashMap<String, Codelist> {
    let mut codelists: HashMap<String, Codelist> = HashMap::new();
    for cell in sheet.iter().flat_map(Sheet::rows) {
        let (Some(name), Some(code)) = (cell("codelist name"), cell("code")) else { continue };
        let name = name.trim().to_string();
        let list = codelists.entry(name.to_uppercase()).or_insert_with(|| Codelist { name, codes: Vec::new() });
        list.codes.push(Code {
            code: code.trim_end().to_string(),
            decode: cell("decode").map(|decode| decode.trim_end().to_string()),
        });
    }
    codelists
}

fn rows(sheet: &Sheet) -> Vec<Row> {
    sheet
        .rows()
        .filter_map(|cell| {
            let dataset = cell("dataset name")?.trim().to_uppercase();
            let name = cell("variable name")?.trim().to_uppercase();
            let number = |column: &str| cell(column).and_then(|value| value.trim().parse::<f64>().ok());
            let sas_type = cell("variable type").map(|value| match value.trim().to_lowercase().as_str() {
                "integer" | "float" => SasType::Num,
                _ => SasType::Char,
            });
            let length = number("length")
                .filter(|length| length.fract() == 0.0 && *length >= 1.0 && *length <= f64::from(u32::MAX));
            let format = cell("display format")
                .map(|value| value.trim().trim_end_matches('.').to_uppercase())
                .filter(|value| !value.is_empty());
            let values = Variable {
                label: cell("variable label").map(|label| one_line(&label)),
                sas_type,
                length: length.map(|length| length as u32),
                format,
                position: number("variable position"),
                sort: number("sort variables"),
                derivation: cell("source / derivation / comment"),
                mapping: cell("comments / mapping instructions"),
                ..Variable::default()
            };
            Some(Row {
                dataset,
                name,
                unused: cell("key / unused variable").is_some_and(|key| key.trim().eq_ignore_ascii_case("not used")),
                codelist: cell("codelist"),
                values,
                parameter: cell("parameter identifier"),
            })
        })
        .collect()
}

/// A variable with the `Codelist` cells and the derivation texts of its rows.
struct Merged {
    variable: Variable,
    cells: Vec<String>,
    derivations: Vec<String>,
    mappings: Vec<String>,
}

fn push_new(list: &mut Vec<String>, value: Option<String>) {
    if let Some(value) = value
        && !list.contains(&value)
    {
        list.push(value);
    }
}

/// Adds the variables of the rows to their datasets. The first row of a variable describes it.
fn add_variables(workbook: &mut Workbook, rows: Vec<Row>, codelists: &HashMap<String, Codelist>) {
    let mut merged: Vec<(usize, Merged)> = Vec::new();
    let mut found: HashMap<(usize, String), usize> = HashMap::new();
    for row in rows {
        let dataset = *workbook.by_name.entry(row.dataset.clone()).or_insert_with(|| {
            workbook.datasets.push(Dataset { name: row.dataset.clone(), ..Dataset::default() });
            workbook.datasets.len() - 1
        });
        let index = *found.entry((dataset, row.name.clone())).or_insert_with(|| {
            let variable = Variable { name: row.name.clone(), unused: true, ..Variable::default() };
            let variable = Variable {
                label: row.values.label.clone(),
                sas_type: row.values.sas_type,
                length: row.values.length,
                format: row.values.format.clone(),
                position: row.values.position,
                sort: row.values.sort,
                ..variable
            };
            let empty = Merged { variable, cells: Vec::new(), derivations: Vec::new(), mappings: Vec::new() };
            merged.push((dataset, empty));
            merged.len() - 1
        });
        let entry = &mut merged[index].1;
        entry.variable.unused &= row.unused;
        entry.variable.parameters.extend(row.parameter);
        push_new(&mut entry.cells, row.codelist.map(|name| name.trim().to_uppercase()));
        push_new(&mut entry.derivations, row.values.derivation);
        push_new(&mut entry.mappings, row.values.mapping);
    }
    for (dataset, entry) in merged {
        let dataset = &mut workbook.datasets[dataset];
        let mut variable = entry.variable;
        variable.derivation = (!entry.derivations.is_empty()).then(|| entry.derivations.join("\n"));
        variable.mapping = (!entry.mappings.is_empty()).then(|| entry.mappings.join("\n"));
        variable.codelists = entry.cells.iter().filter_map(|name| codelists.get(name).cloned()).collect();
        if variable.codelists.is_empty() {
            let qualified = format!("{}.{}", dataset.name, variable.name);
            let named = codelists.get(&qualified).or_else(|| codelists.get(&variable.name));
            variable.codelists = named.cloned().into_iter().collect();
        }
        dataset.variables.push(variable);
    }
    for dataset in &mut workbook.datasets {
        // The sort is stable, so variables of one position and variables without a position keep the order of the rows.
        dataset
            .variables
            .sort_by(|a, b| a.position.unwrap_or(f64::INFINITY).total_cmp(&b.position.unwrap_or(f64::INFINITY)));
        let names = dataset.variables.iter().enumerate().map(|(index, variable)| (variable.name.clone(), index));
        dataset.by_name = names.collect();
    }
}

#[cfg(test)]
mod tests {
    use rust_xlsxwriter::{Workbook as Writer, Worksheet};

    use super::*;

    fn fill(sheet: &mut Worksheet, rows: &[&[&str]]) {
        for (row, cells) in (0u32..).zip(rows) {
            for (column, value) in (0u16..).zip(cells.iter()) {
                sheet.write_string(row, column, *value).unwrap();
            }
        }
    }

    fn bytes(sheets: &[(&str, &[&[&str]])]) -> Vec<u8> {
        let mut book = Writer::new();
        for (name, rows) in sheets {
            fill(book.add_worksheet().set_name(*name).unwrap(), rows);
        }
        book.save_to_buffer().unwrap()
    }

    #[test]
    fn rejects_bytes_that_are_not_a_workbook() {
        assert!(read(b"not a workbook").unwrap_err().contains("not a readable .xlsx workbook"));
    }

    #[test]
    fn reads_variables_without_the_other_sheets() {
        let book =
            read(&bytes(&[("variable metadata", &[&["Dataset Name", "Variable Name"], &["adx", "a"], &["ADX", "A"]])]))
                .unwrap();
        let dataset = book.dataset("Adx").unwrap();
        assert!(!dataset.listed && book.methods.is_empty());
        assert_eq!(dataset.used().count(), 1);
        assert!(dataset.variable("a").unwrap().codelists.is_empty());
    }

    #[test]
    fn keeps_the_first_dataset_row_and_reads_numbers_and_flags() {
        let mut writer = Writer::new();
        let datasets = writer.add_worksheet().set_name("Dataset Metadata").unwrap();
        fill(datasets, &[&["Dataset Name", "Dataset Label"], &["adx", "one"], &["ADX", "two"], &["", "none"]]);
        let variables = writer.add_worksheet().set_name(VARIABLES).unwrap();
        fill(variables, &[&["Dataset Name", "Variable Name", "Length"], &["adx", "a"], &["adx", "b"]]);
        variables.write_number(1, 2, 2.5).unwrap();
        variables.write_boolean(2, 2, true).unwrap();
        let book = read(&writer.save_to_buffer().unwrap()).unwrap();
        let dataset = book.dataset("ADX").unwrap();
        assert_eq!(dataset.label.as_deref(), Some("one"));
        assert_eq!(dataset.variable("A").unwrap().length, None);
        assert_eq!(dataset.variable("B").unwrap().length, None);
        assert_eq!(text(&Data::Bool(true)).as_deref(), Some("TRUE"));
        assert_eq!(text(&Data::Int(4)).as_deref(), Some("4"));
        assert_eq!(text(&Data::Float(4.0)).as_deref(), Some("4"));
        assert_eq!(text(&Data::Empty), None);
    }
}
