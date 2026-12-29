//! SAS040 to SAS044 of `docs/study/SPEC.md`, which compare a program with the specification workbooks.
//!
//! A rule reports nothing where the program text does not decide the answer.

use std::collections::HashSet;

use super::Specs;
use super::program::{self, DataStep, Keep, Program, Table, Value};
use super::workbook::{Dataset, SasType, Variable};
use crate::diagnostics::Finding;
use crate::document::Document;
use crate::workspace::Workspace;

/// The librefs whose data sets are not those of the study.
const NOT_STUDY_LIBREFS: [&str; 3] = ["sashelp", "sasuser", "work"];

/// The largest number of missing variables that SAS043 names.
const NAMED_MISSING: usize = 20;

/// A dataset that the program writes, as one output of a DATA step.
struct Target<'a> {
    dataset: &'a Dataset,
    keep: Option<&'a Keep>,
    rename: &'a [(String, String)],
}

struct Check<'a> {
    specs: &'a Specs,
    document: &'a Document,
    found: Vec<Finding>,
    /// The rule, position and message of each finding, so that one name gets one finding.
    seen: HashSet<(&'static str, usize, String)>,
}

/// Appends the findings of SAS040 to SAS044 of a SAS document. `target` names the only dataset that the program
/// writes, in place of the datasets that the text names.
pub fn check(workspace: &Workspace, document: &Document, target: Option<&str>, found: &mut Vec<Finding>) {
    let settings = &workspace.settings;
    if !settings.diagnostics.spec || settings.spec_workbooks.is_empty() {
        return;
    }
    let specs = Specs::of_settings(settings, &workspace.roots);
    if specs.books.is_empty() {
        return;
    }
    found.append(&mut findings(&specs, document, target));
}

/// Returns the findings of a document against workbooks that are already read.
fn findings(specs: &Specs, document: &Document, target: Option<&str>) -> Vec<Finding> {
    let program = program::read(&document.text);
    let mut check = Check { specs, document, found: Vec::new(), seen: HashSet::new() };
    check.references(&program);
    check.constants(&program, target);
    check.data_steps(&program, target);
    check.found
}

/// Applies the renames to a name in turn.
fn renamed<'a>(name: &'a str, renames: [&'a [(String, String)]; 2]) -> &'a str {
    renames
        .into_iter()
        .fold(name, |name, renames| renames.iter().find(|(old, _)| old == name).map_or(name, |(_, new)| new.as_str()))
}

impl<'a> Check<'a> {
    fn report(&mut self, rule: &'static str, bytes: (usize, usize), message: String, hint: &str) {
        if self.seen.insert((rule, bytes.0, message.clone())) {
            let range = self.document.range(bytes.0..bytes.1);
            self.found.push(Finding::new(rule, range, message, hint));
        }
    }

    /// Returns the dataset of a table that the program reads, when the table is one of the study.
    fn spec_reference(&self, table: &Table) -> Option<&'a Dataset> {
        if NOT_STUDY_LIBREFS.contains(&table.libref.as_str()) {
            return None;
        }
        let (dataset, book) = self.specs.dataset(&table.member)?;
        let allowed =
            book.librefs.is_empty() || book.librefs.iter().any(|libref| libref.eq_ignore_ascii_case(&table.libref));
        allowed.then_some(dataset)
    }

    /// Reports SAS040 for a name that a dataset of the study does not have.
    fn reference_name(&mut self, dataset: &Dataset, name: &program::Name) {
        if dataset.variable(&name.text).is_none() {
            let message = absent(dataset, &name.text);
            self.report("SAS040", (name.start, name.end), message, "Use a variable of the specification.");
        }
    }

    fn references(&mut self, program: &Program) {
        for read in &program.reads {
            if let Some(dataset) = self.spec_reference(&read.table) {
                for name in &read.options.variables {
                    self.reference_name(dataset, name);
                }
            }
        }
        for column in &program.columns {
            if let Some(dataset) = self.spec_reference(&column.table) {
                self.reference_name(dataset, &column.name);
            }
        }
    }

    /// Returns the datasets of the study that the program writes.
    fn written(&self, program: &Program, target: Option<&str>) -> Vec<&'a Dataset> {
        let specs = self.specs;
        if let Some(target) = target {
            return specs.dataset(target).map(|(dataset, _)| dataset).into_iter().collect();
        }
        let outputs = program.steps.iter().flat_map(|step| step.outputs.iter().map(|output| &output.table));
        outputs.chain(&program.writes).filter_map(|table| Some(specs.dataset(&table.member)?.0)).collect()
    }

    /// Reports SAS041.
    fn constants(&mut self, program: &Program, target: Option<&str>) {
        let mut datasets = self.written(program, target);
        datasets.extend(program.reads.iter().filter_map(|read| self.spec_reference(&read.table)));
        let mut names = HashSet::new();
        datasets.retain(|dataset| names.insert(dataset.name.as_str()));
        for constant in &program.constants {
            let mut listed = false;
            let mut named = false;
            let mut sources = Vec::new();
            for dataset in &datasets {
                let Some(variable) = dataset.variable(&constant.variable) else { continue };
                named |= quotes(variable, &constant.value);
                if variable.codelists.is_empty() {
                    continue;
                }
                sources.push(dataset.name.as_str());
                listed |=
                    variable.codelists.iter().any(|list| list.codes.iter().any(|code| code.code == constant.value));
            }
            if !listed && !named && !sources.is_empty() {
                let variable = constant.variable.to_uppercase();
                let message =
                    format!("\"{}\" is not in the codelist of {variable} in {}", constant.value, sources.join(", "));
                let hint = "Use a code of the codelist, with the same letter case.";
                self.report("SAS041", (constant.start, constant.end), message, hint);
            }
        }
    }

    /// Returns true when an output is a `WORK` data set whose member the program also reads through a spec reference.
    fn input_copy(&self, program: &Program, output: &Table) -> bool {
        output.libref == "work"
            && program
                .reads
                .iter()
                .any(|read| read.table.member == output.member && self.spec_reference(&read.table).is_some())
    }

    /// Returns the outputs of each DATA step that are targets. With a `target`, these are the outputs of that name, or
    /// else the output of the last DATA step that writes a data set.
    fn targets<'p>(&self, program: &'p Program, target: Option<&str>) -> Vec<(&'p DataStep, Vec<Target<'p>>)>
    where
        'a: 'p,
    {
        let specs = self.specs;
        let of = |step: &'p DataStep, dataset: Option<&'a Dataset>| -> Vec<Target<'p>> {
            step.outputs
                .iter()
                .filter_map(|output| {
                    let dataset = match dataset {
                        Some(dataset) => dataset,
                        None if self.input_copy(program, &output.table) => return None,
                        None => specs.dataset(&output.table.member)?.0,
                    };
                    let keep = output.options.keep.as_ref();
                    Some(Target { dataset, keep, rename: &output.options.rename })
                })
                .collect()
        };
        let Some(target) = target else {
            return program.steps.iter().map(|step| (step, of(step, None))).collect();
        };
        let Some((dataset, _)) = specs.dataset(target) else { return Vec::new() };
        let named =
            |step: &&DataStep| step.outputs.iter().any(|output| output.table.member.eq_ignore_ascii_case(target));
        let steps: Vec<&DataStep> = program.steps.iter().filter(named).collect();
        if steps.is_empty() {
            // The program writes the dataset under another name. Its last DATA step that writes a data set, also
            // one whose name only macro code gives, stands for the dataset.
            let Some(step) = program.steps.iter().rev().find(|step| step.writes) else { return Vec::new() };
            let keep = step.outputs.first().and_then(|output| output.options.keep.as_ref());
            let rename = step.outputs.first().map_or(&[][..], |output| &output.options.rename[..]);
            return vec![(step, vec![Target { dataset, keep, rename }])];
        }
        steps
            .into_iter()
            .map(|step| {
                let mut targets = of(step, Some(dataset));
                let mut outputs = step.outputs.iter();
                targets
                    .retain(|_| outputs.next().is_some_and(|output| output.table.member.eq_ignore_ascii_case(target)));
                (step, targets)
            })
            .collect()
    }

    fn data_steps(&mut self, program: &Program, target: Option<&str>) {
        for (step, targets) in self.targets(program, target) {
            if targets.is_empty() {
                continue;
            }
            self.keep_names(step, &targets);
            for target in &targets {
                self.missing_names(step, target);
            }
            self.attributes(step, &targets);
        }
    }

    /// Reports SAS042.
    fn keep_names(&mut self, step: &DataStep, targets: &[Target]) {
        const HINT: &str = "Keep only variables of the specification.";
        for name in step.keeps.iter().flat_map(|keep| &keep.names) {
            let has =
                |target: &Target| target.dataset.variable(renamed(&name.text, [&step.rename, target.rename])).is_some();
            if !targets.iter().any(has) {
                let message = absent(targets[0].dataset, &name.text);
                self.report("SAS042", (name.start, name.end), message, HINT);
            }
        }
        for target in targets {
            for name in target.keep.iter().flat_map(|keep| &keep.names) {
                if target.dataset.variable(renamed(&name.text, [target.rename, &[]])).is_none() {
                    let message = absent(target.dataset, &name.text);
                    self.report("SAS042", (name.start, name.end), message, HINT);
                }
            }
        }
    }

    /// Reports SAS043 when the step has one KEEP list for the target and no macro code that can write another one.
    fn missing_names(&mut self, step: &DataStep, target: &Target) {
        if step.generated {
            return;
        }
        let (keep, renames): (&Keep, [&[(String, String)]; 2]) = match (step.keeps.as_slice(), target.keep) {
            ([keep], None) => (keep, [&step.rename, target.rename]),
            ([], Some(keep)) => (keep, [target.rename, &[]]),
            _ => return,
        };
        if keep.open {
            return;
        }
        let kept: HashSet<String> = keep.names.iter().map(|name| renamed(&name.text, renames).to_uppercase()).collect();
        let missing: Vec<&str> =
            target.dataset.used().map(|variable| variable.name.as_str()).filter(|name| !kept.contains(*name)).collect();
        if missing.is_empty() {
            return;
        }
        let mut listed = missing[..missing.len().min(NAMED_MISSING)].join(", ");
        if missing.len() > NAMED_MISSING {
            listed.push_str(&format!(" and {} more", missing.len() - NAMED_MISSING));
        }
        let message = format!("KEEP leaves out variables of {}: {listed}", target.dataset.name);
        self.report("SAS043", (keep.start, keep.end), message, "Add the variables to the KEEP list.");
    }

    /// Reports SAS044 for a value that differs from the specification of every target that has the variable.
    fn attributes(&mut self, step: &DataStep, targets: &[Target]) {
        for attribute in &step.attributes {
            let mut messages = Vec::new();
            let mut matches = false;
            for target in targets {
                let name = renamed(&attribute.variable, [&step.rename, target.rename]);
                let Some(variable) = target.dataset.variable(name) else { continue };
                match difference(variable, &attribute.value) {
                    Some(expected) => messages.push(format!(
                        "The {} of {} in {} is {expected}",
                        kind(&attribute.value),
                        variable.name,
                        target.dataset.name
                    )),
                    None => matches = true,
                }
            }
            if let Some(message) = messages.into_iter().next().filter(|_| !matches) {
                let bytes = (attribute.start, attribute.end);
                self.report("SAS044", bytes, message, "Use the value of the specification.");
            }
        }
    }
}

/// Returns true when the derivation or mapping text of a variable holds a value in double or single quotation marks.
fn quotes(variable: &Variable, value: &str) -> bool {
    let quoted = [format!("\"{value}\""), format!("'{value}'")];
    let mut texts = [&variable.derivation, &variable.mapping].into_iter().flatten();
    texts.any(|text| quoted.iter().any(|quoted| text.contains(quoted.as_str())))
}

fn absent(dataset: &Dataset, name: &str) -> String {
    let variable = name.to_uppercase();
    match dataset.any_variable(name) {
        Some(_) => format!("{} marks the variable {variable} as not used", dataset.name),
        None => format!("{} has no variable {variable}", dataset.name),
    }
}

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Label(_) => "label",
        Value::Length { .. } => "length",
        Value::Format(_) => "format",
    }
}

/// Returns what the specification says when a value differs from it.
fn difference(variable: &Variable, value: &Value) -> Option<String> {
    match value {
        Value::Label(label) => {
            let expected = variable.label.as_deref()?.trim_end();
            (label.trim_end() != expected).then(|| format!("\"{expected}\""))
        }
        Value::Length { character, length } => {
            let wrong_type = variable.sas_type.is_some_and(|sas_type| (sas_type == SasType::Char) != *character);
            let wrong_length = variable.length.is_some_and(|expected| expected != *length);
            (wrong_type || wrong_length).then(|| {
                let dollar = match variable.sas_type {
                    Some(SasType::Char) => "$",
                    Some(SasType::Num) => "",
                    None if *character => "$",
                    None => "",
                };
                match variable.length {
                    Some(expected) => format!("{dollar}{expected}"),
                    None if dollar.is_empty() => "numeric".to_string(),
                    None => "character".to_string(),
                }
            })
        }
        Value::Format(format) => {
            let expected = variable.format.as_deref()?;
            (!format.trim_end_matches('.').eq_ignore_ascii_case(expected)).then(|| format!("{expected}."))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use lsp_types::Url;
    use rust_xlsxwriter::Workbook as Writer;

    use super::super::{Book, workbook};
    use super::*;
    use crate::language::Dialect;
    use crate::text::Encoding;

    const HEADERS: [&str; 6] = [
        "Dataset Name",
        "Variable Name",
        "Display Format",
        "Codelist",
        "Source / Derivation / Comment",
        "Comments / Mapping instructions",
    ];

    /// Returns a workbook of the `Variable Metadata` rows, with the codelist `DT` that holds `DERIVED`.
    fn specs(rows: &[[&str; 6]], librefs: &[&str]) -> Specs {
        let mut writer = Writer::new();
        let variables = writer.add_worksheet().set_name("Variable Metadata").unwrap();
        for (row, cells) in (0u32..).zip(std::iter::once(&HEADERS).chain(rows)) {
            for (column, value) in (0u16..).zip(cells) {
                variables.write_string(row, column, *value).unwrap();
            }
        }
        let codes = writer.add_worksheet().set_name("Codelist").unwrap();
        for (row, cells) in (0u32..).zip([["Codelist Name", "Code"], ["DT", "DERIVED"]]) {
            for (column, value) in (0u16..).zip(cells) {
                codes.write_string(row, column, value).unwrap();
            }
        }
        let workbook = Arc::new(workbook::read(&writer.save_to_buffer().unwrap()).unwrap());
        let librefs = librefs.iter().map(|libref| libref.to_string()).collect();
        Specs { books: vec![Book { workbook, librefs }], not_checked: Vec::new() }
    }

    fn rules(specs: &Specs, text: &str, target: Option<&str>) -> Vec<&'static str> {
        let uri = Url::parse("file:///program.sas").unwrap();
        let document = Document::new(uri, Dialect::Sas, 0, text.to_string(), Encoding::Utf16);
        findings(specs, &document, target).iter().map(|finding| finding.rule).collect()
    }

    #[test]
    fn a_work_copy_of_an_input_is_not_a_target() {
        let specs = specs(&[["ADXX", "TRTSDT", "DATE9.", "", "", ""]], &[]);
        for text in [
            "data adxx; set analysis.adxx; format trtsdt e8601da.; keep other; run;",
            "data work.adxx; merge analysis.adxx; format trtsdt e8601da.; run;",
            "proc sql; create table x as select * from analysis.adxx; quit; data adxx; format trtsdt e8601da.; run;",
        ] {
            assert_eq!(rules(&specs, text, None), [""; 0], "{text}");
        }
    }

    #[test]
    fn a_work_data_set_that_is_no_copy_stays_a_target() {
        let open = specs(&[["ADXX", "TRTSDT", "DATE9.", "", "", ""]], &[]);
        let limited = specs(&[["ADXX", "TRTSDT", "DATE9.", "", "", ""]], &["adam"]);
        let copy = "data adxx; set analysis.adxx; format trtsdt e8601da.; run;";
        assert_eq!(rules(&open, copy, Some("adxx")), ["SAS044"]);
        assert_eq!(rules(&limited, copy, None), ["SAS044"]);
        for text in [
            "data adxx; set work.adxx; format trtsdt e8601da.; run;",
            "data adxx adam.adxx; set analysis.adxx; format trtsdt e8601da.; run;",
        ] {
            assert_eq!(rules(&open, text, None), ["SAS044"], "{text}");
        }
    }

    #[test]
    fn accepts_the_constants_that_the_derivation_or_mapping_text_quotes() {
        let specs = specs(
            &[
                ["ADXX", "DTYPE", "", "DT", "\"ORIGINAL\" if the subject's value; UNQUOTED else", ""],
                ["ADXX", "DTYPE", "", "DT", "", "'SUM' of the parts"],
                // A dataset without a codelist for the variable still names values.
                ["ADYY", "DTYPE", "", "", "\"DOMAIN\"", ""],
            ],
            &[],
        );
        let text = "data adxx; set adam.adyy; dtype = 'ORIGINAL'; dtype = \"SUM\"; dtype = 'DOMAIN';\n\
                    dtype = 'DERIVED'; run;";
        assert_eq!(rules(&specs, text, None), [""; 0]);
        for value in ["UNQUOTED", "original", "ORIG", "value"] {
            let text = format!("data adxx; set adam.adyy; dtype = '{value}'; run;");
            assert_eq!(rules(&specs, &text, None), ["SAS041"], "{value}");
        }
    }
}
