//! SAS040 to SAS044 of `docs/study/SPEC.md`, which compare a program with the specification workbooks.
//!
//! A rule reports nothing where the program text does not decide the answer.

use std::collections::HashSet;

use super::Specs;
use super::program::{self, DataStep, Keep, Program, Table, Value};
use super::workbook::{Dataset, SasType, Variable, written_format};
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
    rename_unknown: bool,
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
        for constant in program.constants.iter().filter(|constant| !constant.unchecked) {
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
                    let rename_unknown = output.options.rename_unknown;
                    Some(Target { dataset, keep, rename: &output.options.rename, rename_unknown })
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
            // A data set of that name that `out=` or CREATE TABLE writes is the dataset, so no DATA step stands for it.
            if program.writes.iter().any(|table| table.member.eq_ignore_ascii_case(target)) {
                return Vec::new();
            }
            // The program writes the dataset under another name. Its last DATA step that writes a data set, also
            // one whose name only macro code gives, stands for the dataset.
            let Some(step) = program.steps.iter().rev().find(|step| step.writes) else { return Vec::new() };
            let keep = step.outputs.first().and_then(|output| output.options.keep.as_ref());
            let rename = step.outputs.first().map_or(&[][..], |output| &output.options.rename[..]);
            // A RENAME= of a data set that only macro code names can be that of the output that stands for it.
            let rename_unknown =
                step.unnamed_rename_unknown || step.outputs.first().is_some_and(|output| output.options.rename_unknown);
            return vec![(step, vec![Target { dataset, keep, rename, rename_unknown }])];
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
        for (step, mut targets) in self.targets(program, target) {
            // SAS042 to SAS044 need the names that an output writes.
            targets.retain(|target| !step.rename_unknown && !target.rename_unknown);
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
            let mut given = targets.iter().map(|target| (target, renamed(&name.text, [&step.rename, target.rename])));
            if let Some((target, new)) = given.find(|(target, new)| target.dataset.variable(new).is_none()) {
                let message = absent(target.dataset, new);
                self.report("SAS042", (name.start, name.end), message, HINT);
            }
        }
        for target in targets {
            for name in target.keep.iter().flat_map(|keep| &keep.names) {
                // The names of the option are those that the RENAME statement has given.
                let new = renamed(&name.text, [target.rename, &[]]);
                if target.dataset.variable(new).is_none() {
                    let message = absent(target.dataset, new);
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

    /// Reports SAS044 once for a value that differs from the specification of a target that has the variable.
    fn attributes(&mut self, step: &DataStep, targets: &[Target]) {
        for attribute in &step.attributes {
            let message = targets.iter().find_map(|target| {
                let name = renamed(&attribute.variable, [&step.rename, target.rename]);
                let variable = target.dataset.variable(name)?;
                let expected = difference(variable, &attribute.value)?;
                let kind = kind(&attribute.value);
                Some(format!("The {kind} of {} in {} is {expected}", variable.name, target.dataset.name))
            });
            if let Some(message) = message {
                let bytes = (attribute.start, attribute.end);
                self.report("SAS044", bytes, message, "Use the value of the specification.");
            }
        }
    }
}

/// Returns true when the derivation or mapping text of a variable holds a value in double or single quotation marks.
fn quotes(variable: &Variable, value: &str) -> bool {
    let mut texts = [&variable.derivation, &variable.mapping].into_iter().flatten();
    texts.any(|text| quoted_texts(text).any(|quoted| quoted == value))
}

/// Returns the quoted texts, read from left to right, each from an opening mark to the next mark of the same kind. A
/// `'` after a letter or digit is an apostrophe and opens no text.
fn quoted_texts(text: &str) -> impl Iterator<Item = &str> {
    let mut at = 0;
    std::iter::from_fn(move || {
        while let Some(found) = text[at..].find(['"', '\'']) {
            let open = at + found;
            let mark = &text[open..=open];
            at = open + 1;
            let apostrophe = mark == "'" && text[..open].ends_with(char::is_alphanumeric);
            if !apostrophe && let Some(length) = text[at..].find(mark) {
                let inner = &text[at..at + length];
                at += length + 1;
                return Some(inner);
            }
        }
        None
    })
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
            (!format.trim_end_matches('.').eq_ignore_ascii_case(expected)).then(|| written_format(expected))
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

    const TYPED_HEADERS: [&str; 5] = ["Dataset Name", "Variable Name", "Variable Type", "Length", "Display Format"];

    fn specs(rows: &[[&str; 6]], librefs: &[&str]) -> Specs {
        book(HEADERS, rows, librefs)
    }

    fn typed(rows: &[[&str; 5]]) -> Specs {
        book(TYPED_HEADERS, rows, &[])
    }

    /// Returns a workbook of the `Variable Metadata` rows, with the codelist `DT` that holds `DERIVED`.
    fn book<const N: usize>(headers: [&str; N], rows: &[[&str; N]], librefs: &[&str]) -> Specs {
        let mut writer = Writer::new();
        let variables = writer.add_worksheet().set_name("Variable Metadata").unwrap();
        for (row, cells) in (0u32..).zip(std::iter::once(&headers).chain(rows)) {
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

    fn document(text: &str) -> Document {
        let uri = Url::parse("file:///program.sas").unwrap();
        Document::new(uri, Dialect::Sas, 0, text.to_string(), Encoding::Utf16)
    }

    fn rules(specs: &Specs, text: &str, target: Option<&str>) -> Vec<&'static str> {
        findings(specs, &document(text), target).iter().map(|finding| finding.rule).collect()
    }

    fn messages(specs: &Specs, text: &str) -> Vec<String> {
        findings(specs, &document(text), None).into_iter().map(|finding| finding.message).collect()
    }

    #[test]
    fn no_data_step_stands_for_a_dataset_that_out_or_create_table_writes() {
        let specs = specs(&[["ADXX", "STUDYID", "", "", "", ""]], &[]);
        for text in [
            "data scratch; flag='A'; keep flag; run; proc sql; create table adxx as select flag from scratch; quit;",
            "data scratch; keep flag; run; proc sort data=scratch out=adxx; by flag; run;",
            "data scratch; keep flag; run; proc sort data=scratch out=lib.ADXX; by flag; run;",
        ] {
            assert_eq!(rules(&specs, text, Some("adxx")), [""; 0], "{text}");
        }
        let renamed = "data scratch; keep flag; run; proc sort data=scratch out=other; by flag; run;";
        assert_eq!(rules(&specs, renamed, Some("adxx")), ["SAS042", "SAS043"]);
    }

    #[test]
    fn an_out_inside_data_set_options_makes_no_target() {
        let specs = specs(&[["ADXX", "XFLAG", "", "DT", "", ""]], &[]);
        let text = "proc sort data=clin.dm(rename=(out=adxx)) out=work.sorted; run;\n\
                    data a; set work.sorted; xflag = 'BAD'; run;";
        assert_eq!(rules(&specs, text, None), [""; 0]);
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
    fn checks_no_object_attribute_of_a_data_step() {
        let specs = specs(
            &[["DM", "ID", "", "", "", ""], ["DM", "RESULT", "", "", "", ""], ["DM", "NUM_ITEMS", "", "DT", "", ""]],
            &[],
        );
        for options in ["drop=num_items rename=(result=num_items id='subject id'n)", "drop=num_items"] {
            let text = format!(
                "options validvarname=any; data work.want; set clin.dm({options}); if _n_ = 1 then do; \
                 declare hash h(); h.defineKey('num_items'); h.defineDone(); end; \
                 if h.num_items = '0' then output; run;"
            );
            assert_eq!(rules(&specs, &text, None), [""; 0], "{text}");
        }
        for text in [
            "data work.want; set clin.dm; if num_items = '0'; run;",
            "proc sql; select * from clin.dm as a where a.num_items='0'; quit;",
        ] {
            assert_eq!(rules(&specs, text, None), ["SAS041"], "{text}");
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

    #[test]
    fn checks_each_output_of_a_step_that_is_a_target() {
        let specs = typed(&[
            ["ADXX", "FLAG", "text", "1", ""],
            ["ADXX", "ID", "integer", "8", ""],
            ["ADYY", "FLAG", "text", "5", ""],
        ]);
        let text = "data adxx adyy; length flag $1; flag='Y'; id=1; keep flag id; run;";
        assert_eq!(messages(&specs, text), ["ADYY has no variable ID", "The length of FLAG in ADYY is $5"]);
        // A name that no output has and a value that no output takes get one finding each.
        let text = "data adxx adyy; length flag $2; keep flag id other; run;";
        assert_eq!(rules(&specs, text, None), ["SAS042", "SAS042", "SAS044"]);
    }

    #[test]
    fn writes_a_display_format_with_a_period_only_when_it_has_none() {
        let specs = typed(&[
            ["ADXX", "AVAL", "float", "8", "8.2"],
            ["ADXX", "ADT", "integer", "8", "date9."],
            ["ADXX", "N", "integer", "8", "8."],
        ]);
        let text = "data adxx; format aval 8.3 adt date7. n z8.; keep aval adt n; run;";
        assert_eq!(
            messages(&specs, text),
            [
                "The format of AVAL in ADXX is 8.2",
                "The format of ADT in ADXX is DATE9.",
                "The format of N in ADXX is 8."
            ]
        );
        let code = crate::study::tools::scaffold(&specs, "adxx", None).unwrap();
        let code = code["code"].as_str().unwrap();
        for format in ["format=8.2\n", "format=DATE9.\n", "format=8.\n"] {
            assert!(code.contains(format), "{code}");
        }
        assert_eq!(rules(&specs, code, None), [""; 0], "{code}");
    }

    #[test]
    fn pairs_the_quotation_marks_of_a_derivation_from_left_to_right() {
        let specs = specs(
            &[
                ["ADXX", "DTYPE", "", "DT", "Use 'Y'/'N' or \"A\",\"B\"", ""],
                ["ADXX", "DTYPE", "", "DT", "", "The subject's value is 'C', else \"it's\" and 5' 'D'"],
            ],
            &[],
        );
        for value in ["Y", "N", "A", "B", "C", "it''s", "D"] {
            let text = format!("data adxx; dtype = '{value}'; run;");
            assert_eq!(rules(&specs, &text, None), [""; 0], "{value}");
        }
        for value in ["/", ",", "or", "else"] {
            let text = format!("data adxx; dtype = '{value}'; run;");
            assert_eq!(rules(&specs, &text, None), ["SAS041"], "{value}");
        }
    }

    #[test]
    fn skips_a_where_option_or_clause_that_holds_macro_code() {
        let specs = specs(&[["ADXX", "DTYPE", "", "DT", "", ""]], &[]);
        for text in [
            "data a; set adam.adxx(where=(dtype='BAD' and &predicate.)); run;",
            "data a; set adam.adxx(where=(typo='Y' and %predicate)); run;",
            "data a; set adam.adxx(where=(typo='Y' & dtype='BAD' & &p)); run;",
            "proc sort data=adam.adxx(where=(dtype='BAD' and &predicate.)) out=b; run;",
            "proc sql; select * from adam.adxx a where a.typo='Y' and &predicate.; quit;",
            "proc sql; select * from adam.adxx a where a.dtype='BAD' and &predicate. order by 1; quit;",
            "proc sql; select * from adam.adxx a where (a.dtype='BAD' and &p) group by 1; quit;",
            "proc sql; select * from adam.adxx(where=(dtype='BAD' and &p)); quit;",
            "proc sql; select * from adam.adxx a where a.dtype in (select t.typo from adam.adxx t) and &p; quit;",
        ] {
            assert_eq!(rules(&specs, text, None), [""; 0], "{text}");
        }
        for (text, expected) in [
            ("data a; set adam.adxx(where=(dtype='BAD' & dtype='DERIVED')); run;", vec!["SAS041"]),
            ("data a; set adam.adxx(where=(typo='Y' & dtype='DERIVED')); run;", vec!["SAS040"]),
            ("proc sql; select a.typo from adam.adxx a where a.dtype='BAD' and &p; quit;", vec!["SAS040"]),
            ("proc sql; select * from adam.adxx a where a.dtype='BAD' & a.dtype='DERIVED'; quit;", vec!["SAS041"]),
            ("proc sql; select * from adam.adxx a where a.x='&y' and a.dtype='DERIVED'; quit;", vec!["SAS040"]),
            (
                "proc sql; select * from adam.adxx a where &p union select * from adam.adxx b where b.typo=1; quit;",
                vec!["SAS040"],
            ),
        ] {
            assert_eq!(rules(&specs, text, None), expected, "{text}");
        }
    }

    #[test]
    fn a_table_that_sql_creates_or_inserts_into_is_no_column() {
        let specs = specs(&[["ADXX", "STUDYID", "", "", "", ""]], &[]);
        for text in [
            "proc sql; create table dm.adxx as select studyid from clin.adxx dm; quit;",
            "proc sql; create view dm.v as select dm.studyid from clin.adxx as dm; quit;",
            "proc sql; insert into dm.other select studyid from clin.adxx dm; quit;",
            "proc sql; create table dm.adxx%suffix as select studyid from clin.adxx dm; quit;",
        ] {
            assert_eq!(rules(&specs, text, None), [""; 0], "{text}");
        }
    }

    #[test]
    fn a_name_that_macro_code_is_attached_to_names_no_data_set() {
        let specs = specs(&[["ADXX", "STUDYID", "", "", "", ""]], &[]);
        for text in [
            "data adxx%suffix; keep other; run;",
            "data %prefix()adxx; keep other; run;",
            "data adxx&suffix; keep other; run;",
            "data a; set clin.adxx%suffix(keep=other); run;",
            "data a; set %lib(clin)adxx(keep=other); run;",
            "proc sort data=clin.adxx%suffix(keep=other) out=adxx%suffix; run;",
            "proc sql; select a.other from clin.adxx%suffix a; quit;",
            "proc sql; create table adxx%suffix as select * from x; quit; data b; run;",
        ] {
            assert_eq!(rules(&specs, text, None), [""; 0], "{text}");
        }
        for (text, expected) in [
            ("data a; set clin.adxx %suffix; run;", 0),
            ("data a; set clin.adxx %suffix; set clin.adxx(keep=other); run;", 1),
            ("data a; set clin.adxx%suffix clin.adxx(keep=other); run;", 1),
            ("proc sql; select b.other from clin.adxx%suffix a, clin.adxx b; quit;", 1),
            ("%let s = xx; data a; set clin.ad&s(keep=other); run;", 1),
        ] {
            assert_eq!(rules(&specs, text, None).len(), expected, "{text}");
        }
        assert_eq!(rules(&specs, "data adxx %suffix; keep other; run;", None), ["SAS042", "SAS043"]);
    }

    #[test]
    fn names_a_kept_variable_as_rename_names_it() {
        let specs = specs(&[["ADXX", "STUDYID", "", "", "", ""]], &[]);
        let text = "data adxx; rename studyid=other; keep studyid; run;";
        assert_eq!(
            messages(&specs, text),
            ["ADXX has no variable OTHER", "KEEP leaves out variables of ADXX: STUDYID"]
        );
        // The names of a KEEP= option are those that the RENAME statement has given.
        let text = "data adxx(keep=studyid); rename tmp=studyid; run;";
        assert_eq!(rules(&specs, text, None), [""; 0]);
    }

    #[test]
    fn skips_a_statement_or_clause_that_holds_macro_code() {
        let specs = specs(&[["ADXX", "DTYPE", "", "DT", "", ""]], &[]);
        let read = "data a; set adam.adxx;";
        for part in [
            "where dtype='BAD' and &p.",
            "where dtype='BAD' and %p",
            "if dtype='BAD' and &p then x=1",
            "if x then y=1; else if dtype='BAD' and %p then x=1",
            "select; when (dtype='BAD' and &p) x=1; otherwise; end",
            "do while (dtype='BAD' and &p); end",
            "do until (dtype='BAD' and %p); end",
            "flag = dtype='BAD' and &p",
        ] {
            let text = format!("{read} {part}; run;");
            assert_eq!(rules(&specs, &text, None), [""; 0], "{text}");
        }
        let procedure = "proc print data=adam.adxx; where dtype='BAD' and &p; run;";
        assert_eq!(rules(&specs, procedure, None), [""; 0]);
        for clause in [
            "join adam.adxx b on a.dtype='BAD' and &p",
            "left join adam.adxx b on a.typo=b.dtype and %p",
            "where a.x=1 and &p group by a.dtype having a.dtype='BAD' and &p",
            "group by a.dtype having a.typo='BAD' and &p order by 1",
        ] {
            let text = format!("proc sql; select a.dtype from adam.adxx a {clause}; quit;");
            assert_eq!(rules(&specs, &text, None), [""; 0], "{text}");
        }
    }

    #[test]
    fn checks_the_statements_and_clauses_beside_those_that_hold_macro_code() {
        let specs = specs(&[["ADXX", "DTYPE", "", "DT", "", ""]], &[]);
        let read = "data a; set adam.adxx;";
        for part in [
            "where dtype='BAD' & x=1",
            "if dtype='BAD' & x=1 then y=1",
            "if &p then dtype='BAD'",
            "select; when (dtype='BAD') y=&value; otherwise; end",
        ] {
            let text = format!("{read} {part}; run;");
            assert_eq!(rules(&specs, &text, None), ["SAS041"], "{text}");
        }
        let procedure = "proc print data=adam.adxx; where dtype='BAD'; run;";
        assert_eq!(rules(&specs, procedure, None), ["SAS041"]);
        for clause in [
            "join adam.adxx b on a.dtype='BAD' join &lib..c on 1=1",
            "join adam.adxx b on a.dtype='BAD' where &p",
            "join adam.adxx b on a.x=&p where a.dtype='BAD'",
            "join adam.adxx b on a.dtype='BAD', &lib..c",
            "where a.dtype='BAD' group by a.dtype having &p",
            "group by a.dtype having a.dtype='BAD' order by &p",
        ] {
            let text = format!("proc sql; select a.dtype from adam.adxx a {clause}; quit;");
            assert_eq!(rules(&specs, &text, None), ["SAS041"], "{text}");
        }
    }

    #[test]
    fn leaves_an_output_alone_when_rename_hides_its_names() {
        let specs = typed(&[["ADXX", "STUDYID", "text", "8", ""], ["ADXX", "PARAMCD", "text", "8", ""]]);
        for text in [
            "data adxx; rename &old=studyid; keep tmp_id paramcd; run;",
            "data adxx(keep=tmp_id paramcd rename=(&old=studyid)); run;",
            "data adxx; length studyid $2; rename studyid=&new; run;",
            "data adxx; rename a1-a2=b1-b2; keep a1 a2; run;",
            "data adxx(rename=(a1--a2=b1--b2)); keep a1; run;",
            "data adxx(rename=(%renames)); keep a1; length studyid $2; run;",
            "data adxx; rename a:=b:; keep a1; run;",
        ] {
            assert_eq!(rules(&specs, text, None), [""; 0], "{text}");
        }
        for text in [
            "data &out(rename=(&old=studyid)); length studyid $2; run;",
            "data %out(rename=(&old=studyid)); length studyid $2; run;",
            "data &out(rename=&renames); length studyid $2; run;",
            "data &out(rename=%renames()); length studyid $2; run;",
            // The first output with a name stands for the target.
            "data &out(rename=(&old=studyid)) work.rest; length studyid $2; run;",
            "data %out(rename=(&old=studyid)) work.rest; length studyid $2; run;",
        ] {
            assert_eq!(rules(&specs, text, Some("adxx")), [""; 0], "{text}");
        }
        for (data, target) in [
            ("data &out work.rest", Some("adxx")),
            ("data &out(rename=(a=b)) work.rest", Some("adxx")),
            ("data &out(rename=(&old=studyid)) adxx", Some("adxx")),
            ("data &out(rename=(&old=studyid)) adxx", None),
        ] {
            let text = format!("{data}; length studyid $2; run;");
            assert_eq!(rules(&specs, &text, target), ["SAS044"], "{text}");
        }
        // The other output of the step keeps its names.
        let specs = typed(&[["ADXX", "ID", "integer", "8", ""], ["ADYY", "ID", "integer", "8", ""]]);
        let text = "data adxx(rename=(&old=id)) adyy; keep id other; run;";
        assert_eq!(messages(&specs, text), ["ADYY has no variable OTHER"]);
        // A RENAME= of an input leaves the names of the output known.
        let text = "data adxx; set work.x(rename=(&old=id)); keep id other; run;";
        assert_eq!(messages(&specs, text), ["ADXX has no variable OTHER"]);
    }

    #[test]
    fn skips_a_name_of_a_data_step_that_a_macro_call_is_attached_to() {
        let headers = ["Dataset Name", "Variable Name", "Variable Label", "Codelist"];
        let rows = [["ADXX", "STUDYID", "Study", ""], ["ADXX", "DTYPE", "Type", "DT"]];
        let specs = book(headers, &rows, &[]);
        for part in [
            "%prefix()dtype='BAD'",
            "%if 1 %then %prefix()dtype='BAD'",
            "label %prefix()studyid='Temp'",
            "label studyid%sfx='Temp'",
            "keep %prefix()other",
            "attrib %prefix()studyid label='Temp'",
            "rename %prefix()studyid=other; keep tmp_id",
        ] {
            let text = format!("data adxx; {part}; run;");
            assert_eq!(rules(&specs, &text, None), [""; 0], "{text}");
        }
        for (part, expected) in [
            ("%prep(x) dtype='BAD'", "SAS041"),
            ("%prefix()flag = dtype='BAD'", "SAS041"),
            ("%prefix()label studyid='Temp'", "SAS044"),
        ] {
            let text = format!("data adxx; {part}; run;");
            assert_eq!(rules(&specs, &text, None), [expected], "{text}");
        }
        // A LABEL statement that holds macro code is skipped as a whole.
        let text = "data adxx; label %prefix()studyid='Temp' dtype='Bad'; run;";
        assert_eq!(rules(&specs, text, None), [""; 0]);
    }

    #[test]
    fn skips_the_condition_of_an_action_that_macro_code_writes() {
        let specs = specs(&[["ADXX", "DTYPE", "", "DT", "", ""]], &[]);
        for part in [
            "if dtype='BAD' then &action",
            "if dtype='BAD' then %action()",
            "if dtype='BAD' then %action",
            "if dtype='BAD' then output &ds",
            "if x then y=1; else if dtype='BAD' then &action",
            "if dtype='BAD' then y&n=1",
            "if dtype='BAD' then y=&value",
            "if dtype='BAD' then y{&i}=1",
        ] {
            let text = format!("data a; set adam.adxx; {part}; run;");
            assert_eq!(rules(&specs, &text, None), [""; 0], "{text}");
        }
        for part in ["if dtype='BAD' then z=1 & x", "if dtype='BAD' then output"] {
            let text = format!("data a; set adam.adxx; {part}; run;");
            assert_eq!(rules(&specs, &text, None), ["SAS041"], "{text}");
        }
    }

    #[test]
    fn checks_the_comparison_of_a_where_also_statement() {
        let specs = specs(&[["ADXX", "DTYPE", "", "DT", "", ""]], &[]);
        for text in [
            "data a; set adam.adxx; where also dtype='BAD'; run;",
            "proc print data=adam.adxx; where also dtype='BAD'; run;",
        ] {
            assert_eq!(rules(&specs, text, None), ["SAS041"], "{text}");
        }
    }

    #[test]
    fn checks_a_comparison_right_before_a_set_operator() {
        let specs = specs(&[["ADXX", "DTYPE", "", "DT", "", ""]], &[]);
        for operator in ["intersect", "union", "except", "outer union"] {
            for condition in ["a.dtype='BAD'", "a.dtype in ('BAD')"] {
                let text = format!(
                    "proc sql; select * from adam.adxx a where {condition} {operator} select * from adam.adxx; quit;"
                );
                assert_eq!(rules(&specs, &text, None), ["SAS041"], "{text}");
            }
        }
    }

    #[test]
    fn checks_a_comparison_that_is_a_select_item() {
        let specs = specs(&[["ADXX", "DTYPE", "", "DT", "", ""], ["ADXX", "ID", "", "", "", ""]], &[]);
        for select in ["select", "select distinct", "select unique", "select a.id,"] {
            let text = format!("proc sql; {select} a.dtype='BAD' as x from adam.adxx a; quit;");
            assert_eq!(rules(&specs, &text, None), ["SAS041"], "{text}");
        }
    }

    #[test]
    fn checks_the_where_option_of_an_input_under_the_names_before_rename() {
        let specs = specs(&[["ADXX", "FLAG", "", "DT", "", ""]], &[]);
        let program = |rename: &str, value: &str| {
            format!("data a; set adam.adxx(rename=({rename}) where=(newflag='{value}')); run;")
        };
        assert_eq!(rules(&specs, &program("flag=newflag", "DERIVED"), None), [""; 0]);
        assert_eq!(rules(&specs, &program("&old=newflag", "BAD"), None), [""; 0]);
        let text = program("flag=newflag", "BAD");
        let found = findings(&specs, &document(&text), None);
        assert_eq!(found.iter().map(|finding| finding.rule).collect::<Vec<_>>(), ["SAS041"]);
        assert_eq!(found[0].range.start.character as usize, text.find("'BAD'").unwrap());
        assert!(found[0].message.ends_with("FLAG in ADXX"), "{}", found[0].message);
    }
}
