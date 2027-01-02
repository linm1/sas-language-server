//! The checks of the SAS tree, SAS004, SAS005, SAS010 to SAS030 of `docs/validation/CONTRACT.md`.
//!
//! One walk of the tree reports what the program alone shows. It also collects what needs the workspace, which is the
//! macro variables of single-quoted strings, the macro calls and the data sets whose variables a check needs.
//! `questions` names what the workspace has to answer, so that a caller can leave out the files that answer nothing.

use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use lsp_types::Range;
use serde_json::json;
use tree_sitter::Node;

use super::{Finding, defined_outside_programs, options};
use crate::analysis::tables::dataset_key;
use crate::analysis::{FileSymbols, MacroSignature, SymbolKind, has_word};
use crate::builtins::{self, is_macro_keyword, is_sas_macro};
use crate::document::Document;
use crate::language::Dialect;
use crate::procedures;
use crate::roots::Roots;
use crate::settings::Settings;
use crate::study::{Catalogs, catalog};
use crate::workspace::Workspace;

/// The names whose definitions, in other files, can change the findings of a document.
#[derive(Clone, Debug, Default)]
pub struct Questions {
    /// Lower-case names of macro variables.
    pub variables: HashSet<String>,
    /// Lower-case names of macros.
    pub macros: HashSet<String>,
    /// Lower-case two-level names of data sets.
    pub tables: HashSet<String>,
    /// Lower-case names of macros whose calls can define macro variables.
    pub calls: HashSet<String>,
}

impl Questions {
    pub fn is_empty(&self) -> bool {
        self.variables.is_empty() && self.macros.is_empty() && self.tables.is_empty() && self.calls.is_empty()
    }

    pub fn extend(&mut self, other: Questions) {
        self.variables.extend(other.variables);
        self.macros.extend(other.macros);
        self.tables.extend(other.tables);
        self.calls.extend(other.calls);
    }
}

/// Returns the names that the workspace has to know about to check a document.
pub fn questions(settings: &Settings, document: &Document) -> Questions {
    let mut questions = Questions::default();
    let symbols = &document.symbols;
    let workspace = Workspace { settings: settings.clone(), ..Workspace::default() };
    if settings.diagnostics.undefined_macro_variables && !symbols.dynamic_macro_variables {
        for occurrence in &symbols.occurrences {
            let name = occurrence.name.as_str();
            if occurrence.kind == SymbolKind::MacroVariable
                && !occurrence.definition
                && !symbols.defined_variables.contains(name)
                && !defined_outside_programs(&workspace, name)
            {
                questions.variables.insert(name.to_string());
            }
        }
        // Calls in other files of the macros of the document can define the variables.
        if !questions.variables.is_empty() {
            let creators = symbols.macros.iter().filter(|signature| !signature.creates.is_empty());
            questions.calls.extend(creators.map(|signature| signature.name.clone()));
        }
    }
    if document.dialect != Dialect::Sas {
        return questions;
    }
    let scan = scan(&workspace, document);
    for reference in &scan.quoted {
        if !symbols.defined_variables.contains(&reference.name) && !needs_no_definition(&workspace, &reference.name) {
            questions.variables.insert(reference.name.clone());
        }
    }
    for call in &scan.calls {
        let asked_for_existence = !is_sas_macro(&call.name) && !defines_macro(symbols, &call.name);
        // SAS027 needs every definition of the macro, so a definition in the document does not answer it.
        let asked_for_parameters = !call.keywords.is_empty() && !is_macro_keyword(&call.name);
        if asked_for_existence || asked_for_parameters {
            questions.macros.insert(call.name.clone());
        }
    }
    // SAS021 and SAS022 need every definition of the macros that a step calls, also when the document defines them.
    questions.macros.extend(scan.by_macros);
    // The data sets of the document that SAS029 reads lead to the data sets that they read in turn.
    let mut waiting = scan.read_tables;
    while let Some(name) = waiting.pop() {
        if questions.tables.insert(name.clone()) {
            let tables = symbols.tables.iter().filter(|table| table.name == name);
            waiting.extend(tables.flat_map(|table| table.sources.iter().map(|source| source.name.clone())));
        }
    }
    questions
}

/// Returns true for a macro variable that exists although no program defines it.
fn needs_no_definition(workspace: &Workspace, name: &str) -> bool {
    builtins::keyword(builtins::AUTOMATIC_MACRO_VARIABLES, name).is_some()
        || workspace.settings.macro_variables.iter().any(|known| known.eq_ignore_ascii_case(name))
}

/// Returns the symbols of the files of the workspace other than the file of the document.
pub(super) fn files<'a>(workspace: &'a Workspace, document: &'a Document) -> impl Iterator<Item = &'a FileSymbols> {
    std::iter::once(&document.symbols)
        .chain(workspace.files().filter(|(uri, _)| **uri != document.uri).map(|(_, file)| file))
}

/// Returns the lower-case names of the macro variables that the macro calls of the workspace create through the
/// parameters of the macros, and the lower-case prefixes of the names that they create. A call of a macro of a
/// catalogue creates the variables that the catalogue lists for it.
///
/// The value of a parameter, or its default value when the call does not give it, defines the variable that it names
/// when it is one SAS name. It defines every name that starts with its leading SAS name when the macro adds text to the
/// value or when the name is followed by `&` or `%`. A value that starts with `&` or `%` defines nothing.
pub(super) fn created_variables(workspace: &Workspace, document: &Document) -> (HashSet<String>, Vec<String>) {
    let catalogs = Catalogs::of_settings(&workspace.settings, &workspace.roots);
    let calls = files(workspace, document).flat_map(|file| file.calls.iter());
    let (mut exact, mut prefixes) = catalog::created(&catalogs, calls);
    let creators: Vec<&MacroSignature> = files(workspace, document)
        .flat_map(|file| file.macros.iter())
        .filter(|signature| !signature.creates.is_empty())
        .collect();
    if creators.is_empty() {
        return (exact, prefixes);
    }
    let is_name = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    for call in files(workspace, document).flat_map(|file| file.calls.iter()) {
        for signature in creators.iter().filter(|signature| signature.name == call.name) {
            for created in &signature.creates {
                let position = signature.parameters.iter().position(|parameter| *parameter == created.parameter);
                let value = call
                    .keywords
                    .iter()
                    .find(|(keyword, _)| *keyword == created.parameter)
                    .map(|(_, value)| value)
                    .or_else(|| position.and_then(|position| call.positional.get(position)))
                    .or(created.default.as_ref());
                let Some(value) = value.map(|value| value.to_ascii_lowercase()) else { continue };
                let (name, rest) = value.split_at(value.bytes().take_while(|byte| is_name(*byte)).count());
                if !name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
                    continue;
                }
                if created.exact && rest.is_empty() {
                    exact.insert(name.to_string());
                } else if !created.exact || rest.starts_with(['&', '%']) {
                    prefixes.push(name.to_string());
                }
            }
        }
    }
    (exact, prefixes)
}

fn defines_macro(file: &FileSymbols, name: &str) -> bool {
    file.macros.iter().any(|signature| signature.name == name)
}

/// Returns true when the text up to the end of a `%END` holds at least as many `%DO` as `%END`, comments left out. The
/// tree can lose a `%DO` to a construct that it does not end, such as PROC CAS, and then has a `%END` of its own.
// shortcut: strings count too, so a `%do` in a string hides one orphan `%end`. Count tokens of the tree when the
// grammar keeps every `%DO`.
fn has_open_do(document: &Document, end: Node, comments: &[std::ops::Range<usize>]) -> bool {
    let text = document.text[..end.start_byte() + "%end".len()].to_ascii_lowercase();
    let count = |keyword: &str| {
        let follows = |at: usize| !text[at + keyword.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '_');
        let commented = |at: usize| {
            comments.get(comments.partition_point(|comment| comment.end <= at)).is_some_and(|found| found.start <= at)
        };
        text.match_indices(keyword).filter(|(at, _)| follows(*at) && !commented(*at)).count()
    };
    count("%do") >= count("%end")
}

/// Appends the findings of the checks of a SAS document.
pub(super) fn check(workspace: &Workspace, document: &Document, found: &mut Vec<Finding>) {
    let scan = scan(workspace, document);
    found.extend(scan.found);
    for reference in scan.quoted {
        let name = reference.name.as_str();
        let known = needs_no_definition(workspace, name)
            || files(workspace, document).any(|file| file.defined_variables.contains(name));
        if known {
            found.push(Finding::new(
                "SAS025",
                reference.range,
                format!("{} is inside single quotes, so SAS does not resolve it", reference.display),
                "Use double quotes around the string.",
            ));
        }
    }
    let catalogs = Catalogs::of_settings(&workspace.settings, &workspace.roots);
    for call in scan.calls {
        macro_call(workspace, document, &catalogs, &call, found);
    }
}

/// Appends SAS026 and SAS027 of a macro call.
fn macro_call(workspace: &Workspace, document: &Document, catalogs: &Catalogs, call: &Call, found: &mut Vec<Finding>) {
    let mut definitions =
        files(workspace, document).flat_map(|file| file.macros.iter()).filter(|signature| signature.name == call.name);
    let Some(definition) = definitions.next() else {
        if !is_sas_macro(&call.name) {
            undefined_call(document, catalogs, call, found);
        }
        return;
    };
    // Definitions that are equal by name, parameters and PARMBUFF count as one, such as those of a file that is reachable
    // under two spellings.
    let different = |other: &&crate::analysis::MacroSignature| {
        (&other.name, &other.parameters, other.parmbuff)
            != (&definition.name, &definition.parameters, definition.parmbuff)
    };
    if definitions.any(|other| different(&other)) || definition.parmbuff || is_macro_keyword(&call.name) {
        return;
    }
    for (name, display, range) in &call.keywords {
        if !definition.parameters.contains(name) {
            let parameters = definition.parameters.join(", ");
            found.push(Finding::new(
                "SAS027",
                *range,
                format!("{} has no parameter {display}", call.display),
                format!("Use one of the parameters of the macro: {parameters}."),
            ));
        }
    }
}

/// Appends the findings of a call of a macro that no file of the workspace defines, which are those of its catalogue
/// entry or else SAS026.
fn undefined_call(document: &Document, catalogs: &Catalogs, call: &Call, found: &mut Vec<Finding>) {
    if let Some(entry) = catalogs.find(&call.name) {
        let call = catalog::Call {
            display: &call.display,
            range: call.range,
            name_end: call.name_end,
            keywords: &call.keywords,
        };
        catalog::check_call(&document.text, &call, entry, found);
    } else {
        found.push(Finding::new(
            "SAS026",
            call.range,
            format!("No file of the workspace or the autocall folders defines the macro {}", call.display),
            "Check the name, or add the folder of the macro to the autocall setting.",
        ));
    }
}

/// A `&name` inside a single-quoted string.
struct Quoted {
    name: String,
    display: String,
    range: Range,
}

/// A macro call with its lower-case name and its keyword arguments.
struct Call {
    name: String,
    display: String,
    range: Range,
    /// The byte after the name.
    name_end: usize,
    keywords: Vec<(String, String, Range)>,
}

/// An ODS statement that opens or closes a destination.
struct Ods {
    start: usize,
    range: Range,
    destination: String,
    opens: bool,
    closes: bool,
    /// The `id=` of the destination.
    id: Option<String>,
}

#[derive(Default)]
struct Scan {
    found: Vec<Finding>,
    quoted: Vec<Quoted>,
    calls: Vec<Call>,
    ods: Vec<Ods>,
    /// The start and lower-case name of each macro call that is a statement, and `%include` with an empty name.
    generators: Vec<(usize, String)>,
    /// The macros of the document whose body closes an ODS destination.
    closing_macros: HashSet<String>,
    /// The lower-case names of the macros whose definitions decide whether SAS021 and SAS022 check a step.
    by_macros: Vec<String>,
    /// The lower-case two-level names of the data sets whose variables decide SAS029.
    read_tables: Vec<String>,
    /// The bytes of the comments so far, in the order of the text.
    comments: Vec<std::ops::Range<usize>>,
}

/// What surrounds a node.
#[derive(Clone, Copy, Default)]
struct Context {
    in_macro: bool,
    in_if: bool,
    in_error: bool,
    /// Inside an argument that takes a macro reference unresolved on purpose.
    quiet: bool,
}

fn scan(workspace: &Workspace, document: &Document) -> Scan {
    let mut scan = Scan::default();
    let mut stack = vec![(document.tree.root_node(), Context::default())];
    while let Some((node, context)) = stack.pop() {
        let inner = visit(workspace, document, node, context, &mut scan);
        let mut cursor = node.walk();
        let children: Vec<Node> = node.children(&mut cursor).collect();
        stack.extend(children.into_iter().rev().map(|child| (child, inner)));
    }
    open_destinations(document, &mut scan);
    scan
}

/// Checks one node and returns the context of its children.
fn visit(workspace: &Workspace, document: &Document, node: Node, context: Context, scan: &mut Scan) -> Context {
    let mut inner = context;
    match node.kind() {
        "ERROR" => inner.in_error = true,
        "macro_definition" => {
            inner.in_macro = true;
            mend_name(document, node, &mut scan.found);
        }
        "data_step" => data_step(workspace, document, node, scan),
        "if_statement" => identical_branches(document, node, &mut scan.found),
        "proc_step" => proc_sort(document, node, &mut scan.found),
        "proc_statement" => {
            procedure_name(workspace, document, node, &mut scan.found);
            if !context.in_error {
                options::unknown_options(workspace, document, node, &mut scan.found);
            }
        }
        "macro_if_statement" | "macro_else_clause" | "macro_do_statement" => {
            if !context.in_macro && !context.in_error {
                open_code(document, node, context.in_if, &mut scan.found);
            }
            inner.in_if |= node.kind() != "macro_do_statement";
        }
        "comment" => scan.comments.push(node.start_byte()..node.end_byte()),
        "macro_end_statement" if !context.in_error && !has_open_do(document, node, &scan.comments) => {
            scan.found.push(Finding::new(
                "SAS011",
                document.node_range(node),
                "%END without an open %DO",
                "Remove this %END or add the %DO that it closes.",
            ));
        }
        "ods_statement" => ods_statement(document, node, scan),
        "include_statement" => {
            scan.generators.push((node.start_byte(), String::new()));
            include(workspace, document, node, &mut scan.found);
        }
        "string" => {
            if !context.quiet {
                quoted_references(document, node, &mut scan.quoted);
            }
        }
        "call_expression" | "call_statement" => {
            let field = if node.kind() == "call_statement" { "routine" } else { "function" };
            let name = node.child_by_field_name(field).map(|name| lower(document, name)).unwrap_or_default();
            inner.quiet |= name.starts_with("prx")
                || matches!(name.as_str(), "symget" | "symgetn" | "symput" | "symputx" | "symputn" | "resolve")
                || name == "execute" && node.kind() == "call_statement";
        }
        "macro_call_statement" => {
            let name = node.named_child(0).and_then(|call| call.child_by_field_name("name"));
            if let Some(name) = name {
                let name = lower(document, name).trim_start_matches('%').to_string();
                if !is_sas_macro(&name) {
                    scan.generators.push((node.start_byte(), name));
                }
            }
        }
        // The macro processor treats quotation marks as text, so it resolves `&name` in single quotes in the
        // arguments of a macro call and in %LET, %PUT and other macro statements.
        "macro_let_statement" | "macro_put_statement" | "macro_statement" => inner.quiet = true,
        "macro_call" => {
            inner.quiet = true;
            if let Some(name) = node.child_by_field_name("name")
                && !context.in_error
            {
                record_call(document, node, name, scan);
            }
        }
        _ => {}
    }
    inner
}

fn lower(document: &Document, node: Node) -> String {
    document.node_text(node).to_ascii_lowercase()
}

fn record_call(document: &Document, node: Node, name: Node, scan: &mut Scan) {
    let display = document.node_text(name);
    let bare = display.trim_start_matches('%');
    if bare.is_empty() || !bare.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return;
    }
    let mut keywords = Vec::new();
    if let Some(arguments) = node.child_by_field_name("arguments") {
        let mut cursor = arguments.walk();
        for argument in arguments.named_children(&mut cursor) {
            if argument.kind() == "macro_argument"
                && let Some(keyword) = argument.child_by_field_name("name")
            {
                let text = document.node_text(keyword);
                keywords.push((text.to_ascii_lowercase(), text.to_string(), document.node_range(keyword)));
            }
        }
    }
    scan.calls.push(Call {
        name: bare.to_ascii_lowercase(),
        display: display.to_string(),
        range: document.node_range(name),
        name_end: name.end_byte(),
        keywords,
    });
}

/// SAS004.
fn mend_name(document: &Document, node: Node, found: &mut Vec<Finding>) {
    if let (Some(name), Some(end)) = (node.child_by_field_name("name"), node.child_by_field_name("end_name"))
        && !document.node_text(name).eq_ignore_ascii_case(document.node_text(end))
    {
        let (name, end_name) = (document.node_text(name), document.node_text(end));
        let mut finding = Finding::new(
            "SAS004",
            document.node_range(end),
            format!("%MEND names {end_name} but the macro is {name}"),
            format!("Write `%mend {name};`."),
        );
        finding.data = Some(json!({ "replace": name }));
        found.push(finding);
    }
}

/// Returns the nodes of a step that can generate statements which the step does not show.
fn generators<'tree>(document: &Document, step: Node<'tree>) -> Vec<Node<'tree>> {
    let mut found = Vec::new();
    let mut stack = vec![step];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "macro_call_statement" | "macro_if_statement" | "macro_do_statement" | "include_statement" => {
                found.push(node)
            }
            "generic_statement" if document.node_text(node).starts_with(['&', '%']) => found.push(node),
            _ => {}
        }
        let mut cursor = node.walk();
        stack.extend(node.children(&mut cursor));
    }
    found
}

/// Returns the nodes of a step in the order of the text.
fn descendants(step: Node<'_>) -> Vec<Node<'_>> {
    let mut nodes = Vec::new();
    let mut stack = vec![step];
    while let Some(node) = stack.pop() {
        nodes.push(node);
        let mut cursor = node.walk();
        let children: Vec<Node> = node.children(&mut cursor).collect();
        stack.extend(children.into_iter().rev());
    }
    nodes
}

/// SAS005, SAS020, SAS021, SAS022 and SAS029.
fn data_step(workspace: &Workspace, document: &Document, step: Node, scan: &mut Scan) {
    let nodes = descendants(step);
    let generators = generators(document, step);
    let defines_macro = nodes.iter().any(|node| node.kind() == "macro_definition");
    let generates = !generators.is_empty() || defines_macro;
    if !generates {
        labels(document, &nodes, &mut scan.found);
    }
    symput_references(document, &nodes, &mut scan.found);
    if step.has_error() {
        return;
    }
    if !generates {
        truncation(workspace, document, &nodes, scan);
    }
    let checks_by = nodes.iter().any(|node| matches!(node.kind(), "merge_statement" | "member_expression"));
    if generates {
        // Calls of macros whose definitions and arguments cannot write a BY statement leave SAS021 and SAS022 on.
        let calls: Option<Vec<String>> = generators.iter().map(|node| call_without_by(document, *node)).collect();
        let Some(calls) = calls.filter(|_| checks_by && !defines_macro) else { return };
        let checked = calls.iter().all(|name| definitions_without_by(workspace, document, name));
        scan.by_macros.extend(calls);
        if !checked {
            return;
        }
    }
    let found = &mut scan.found;
    let by_statements: Vec<&Node> = nodes.iter().filter(|node| node.kind() == "by_statement").collect();
    first_and_last(document, &nodes, &by_statements, found);
    if by_statements.is_empty() {
        for merge in nodes.iter().filter(|node| node.kind() == "merge_statement") {
            if merged_data_sets(document, *merge) >= 2 {
                let start = merge.start_byte();
                found.push(Finding::new(
                    "SAS022",
                    document.range(start..start + "merge".len()),
                    "MERGE of several data sets without a BY statement joins the observations by position",
                    "Add a BY statement. SAS does not report this unless the MERGENOBY system option is WARN or ERROR, \
                     so remove this finding only when a one-to-one merge is intended.",
                ));
            }
        }
    }
}

/// Returns the lower-case name of the macro of a macro call statement whose arguments hold no `&`, `%` or word `by`,
/// or nothing for another statement.
fn call_without_by(document: &Document, statement: Node) -> Option<String> {
    let call = statement
        .named_child(0)
        .filter(|call| statement.kind() == "macro_call_statement" && call.kind() == "macro_call")?;
    let name = lower(document, call.child_by_field_name("name")?);
    let arguments = call.child_by_field_name("arguments").map_or("", |arguments| document.node_text(arguments));
    let quiet = !arguments.contains(['&', '%']) && !has_word(arguments, "by");
    quiet.then(|| name.trim_start_matches('%').to_string())
}

/// Returns true when the workspace defines a macro and no definition of it can write a BY statement.
fn definitions_without_by(workspace: &Workspace, document: &Document, name: &str) -> bool {
    let mut definitions =
        files(workspace, document).flat_map(|file| file.macros.iter()).filter(|signature| signature.name == name);
    let mut defined = false;
    definitions.all(|signature| {
        defined = true;
        !signature.can_write_by
    }) && defined
}

/// The statements that give a variable its length or type before its first assignment can.
const DECLARATIONS: [&str; 7] = [
    "length_statement",
    "attrib_statement",
    "format_statement",
    "informat_statement",
    "array_statement",
    "retain_statement",
    "input_statement",
];

/// SAS029.
fn truncation(workspace: &Workspace, document: &Document, nodes: &[Node], scan: &mut Scan) {
    let mut declared = HashSet::new();
    let mut first: HashMap<String, Node> = HashMap::new();
    for node in nodes {
        let length_option = node.kind().ends_with("option") && lower(document, *node).starts_with("length");
        if DECLARATIONS.contains(&node.kind()) || length_option {
            let names = descendants(*node).into_iter().filter(|name| name.kind() == "identifier");
            declared.extend(names.map(|name| lower(document, name)));
        }
        // The name of a data set is not a variable.
        if node.kind() == "identifier" && node.parent().is_none_or(|parent| parent.kind() != "dataset_name") {
            first.entry(lower(document, *node)).or_insert(*node);
        }
    }
    let assignments: Vec<(String, Node, Node)> = nodes
        .iter()
        .filter(|node| node.kind() == "assignment_statement")
        .filter_map(|node| {
            let left = node.child_by_field_name("left").filter(|left| left.kind() == "identifier")?;
            Some((lower(document, left), left, node.child_by_field_name("right")?))
        })
        .collect();
    for (name, left, value) in &assignments {
        if first.get(name) != Some(left) || declared.contains(name) {
            continue;
        }
        let Some(length) = constant(document, *value).map(|text| text.len()) else { continue };
        let longer: Vec<(Node, String)> = assignments
            .iter()
            .filter(|(other, later, _)| other == name && later.start_byte() > left.start_byte())
            .filter_map(|(_, _, later)| Some((*later, constant(document, *later)?)))
            .filter(|(_, text)| text.len() > length)
            .collect();
        if longer.is_empty() {
            continue;
        }
        let reads: Option<Vec<String>> = nodes
            .iter()
            .filter(|node| {
                matches!(node.kind(), "set_statement" | "merge_statement" | "update_statement" | "modify_statement")
                    && node.start_byte() < left.start_byte()
            })
            .flat_map(|statement| {
                let mut cursor = statement.walk();
                statement.children_by_field_name("dataset", &mut cursor).collect::<Vec<_>>()
            })
            .map(|dataset| dataset_key(document, dataset))
            .collect();
        let Some(reads) = reads else { continue };
        scan.read_tables.extend(reads.iter().cloned());
        let read_elsewhere = reads
            .iter()
            .any(|table| known_columns(workspace, document, table, 0).is_none_or(|columns| columns.contains(name)));
        if read_elsewhere {
            continue;
        }
        let display = document.node_text(*left);
        for (later, text) in longer {
            scan.found.push(Finding::new(
                "SAS029",
                document.node_range(later),
                format!(
                    "The length of `{display}` is {length} from its first assignment, so \"{text}\" is truncated to \"{}\"",
                    &text[..length]
                ),
                format!("Add a LENGTH statement for {display} before its first use, with the length of the longest value."),
            ));
        }
    }
}

/// Returns the value of a quoted character constant without suffix whose characters are ASCII, or nothing for another
/// expression. A double-quoted constant with `&` or `%` gets its value from the macro processor and gives nothing.
fn constant(document: &Document, node: Node) -> Option<String> {
    let text = document.node_text(node);
    let quote = text.chars().next().filter(|quote| matches!(quote, '\'' | '"'))?;
    let inner = text.strip_prefix(quote)?.strip_suffix(quote).filter(|_| node.kind() == "string" && text.len() >= 2)?;
    if quote == '"' && inner.contains(['&', '%']) || !inner.is_ascii() {
        return None;
    }
    Some(inner.replace(&format!("{quote}{quote}"), &quote.to_string()))
}

/// Returns the lower-case names of the variables that a data set can have, or nothing when it or a data set that it
/// is made from is neither a known SASHELP data set nor created in the workspace by a complete step or query. Every
/// name that occurs in such a step or query counts as a variable.
fn known_columns(workspace: &Workspace, document: &Document, name: &str, depth: usize) -> Option<HashSet<String>> {
    if let Some(columns) = builtins::sashelp_columns(name) {
        return Some(columns.iter().map(|column| column.to_ascii_lowercase()).collect());
    }
    // A data set that is made from itself has no known first version.
    if depth > 32 {
        return None;
    }
    let mut tables = files(workspace, document).flat_map(|file| file.tables.iter()).filter(|table| table.name == name);
    let mut columns = HashSet::new();
    let mut created = false;
    tables.try_for_each(|table| {
        created = true;
        if !table.complete {
            return None;
        }
        columns.extend(table.names.iter().cloned());
        for source in &table.sources {
            columns.extend(known_columns(workspace, document, &source.name, depth + 1)?);
        }
        Some(())
    })?;
    created.then_some(columns)
}

/// SAS028.
fn identical_branches(document: &Document, statement: Node, found: &mut Vec<Finding>) {
    let (Some(then), Some(alternative)) =
        (statement.child_by_field_name("consequence"), statement.child_by_field_name("alternative"))
    else {
        return;
    };
    let Some(otherwise) = alternative.child_by_field_name("body") else { return };
    if otherwise.kind() == "if_statement" || statement.has_error() {
        return;
    }
    let same = action_tokens(document, then).is_some_and(|tokens| action_tokens(document, otherwise) == Some(tokens));
    if same && let Some(word) = alternative.child(0) {
        found.push(Finding::new(
            "SAS028",
            document.node_range(word),
            "The THEN and ELSE actions of this IF statement are the same",
            "Correct the action that is wrong, or keep one action without the IF statement.",
        ));
    }
}

/// Returns the tokens of the action of an IF statement without comments, with letters outside quoted strings in lower
/// case. An empty action gives nothing, and so does one with a macro node or with `&` or `%` before a letter or `_`
/// outside single-quoted strings.
fn action_tokens(document: &Document, action: Node) -> Option<Vec<String>> {
    let mut tokens = Vec::new();
    let mut stack = vec![action];
    while let Some(node) = stack.pop() {
        match node.kind() {
            kind if kind.starts_with("macro_") => return None,
            "comment" => {}
            "string" => tokens.push(document.node_text(node).to_string()),
            _ if node.child_count() == 0 => tokens.push(lower(document, node)),
            _ => {
                let mut cursor = node.walk();
                let children: Vec<Node> = node.children(&mut cursor).collect();
                stack.extend(children.into_iter().rev());
            }
        }
    }
    let empty = tokens.iter().all(|token| matches!(token.as_str(), "do" | "end" | ";"));
    // The macro processor resolves `&name` and `%name` outside single-quoted strings.
    let macro_text = |token: &String| {
        !token.starts_with('\'')
            && token
                .as_bytes()
                .windows(2)
                .any(|pair| matches!(pair[0], b'&' | b'%') && (pair[1].is_ascii_alphabetic() || pair[1] == b'_'))
    };
    (!empty && !tokens.iter().any(macro_text)).then_some(tokens)
}

/// Returns the number of data sets that a MERGE statement reads, counting a data set list as two.
fn merged_data_sets(document: &Document, merge: Node) -> usize {
    let mut cursor = merge.walk();
    merge
        .children_by_field_name("dataset", &mut cursor)
        .map(|dataset| {
            let list = dataset.child_by_field_name("name").is_some_and(|name| {
                name.child_by_field_name("end").is_some() || document.node_text(name).ends_with(':')
            });
            if list { 2 } else { 1 }
        })
        .sum()
}

/// SAS005.
fn labels(document: &Document, nodes: &[Node], found: &mut Vec<Finding>) {
    let labels: HashSet<String> = nodes
        .iter()
        .filter(|node| node.kind() == "labeled_statement")
        .filter_map(|node| node.child_by_field_name("label"))
        .map(|label| lower(document, label))
        .collect();
    for jump in nodes.iter().filter(|node| matches!(node.kind(), "goto_statement" | "link_statement")) {
        let Some(jump) = jump.child_by_field_name("label") else { continue };
        if !labels.contains(&lower(document, jump)) {
            let name = document.node_text(jump);
            found.push(Finding::new(
                "SAS005",
                document.node_range(jump),
                format!("The label {name} is not defined in this DATA step"),
                format!("Add a `{name}:` statement to the DATA step or correct the label."),
            ));
        }
    }
}

/// Returns the name of a reference such as `&x` or `&x.`, or nothing for another kind of reference.
fn simple_reference(text: &str) -> Option<&str> {
    let name = text.strip_prefix('&')?;
    let name = name.strip_suffix('.').unwrap_or(name);
    let valid = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    valid.then_some(name)
}

/// SAS020.
fn symput_references(document: &Document, nodes: &[Node], found: &mut Vec<Finding>) {
    let created: HashSet<String> = nodes
        .iter()
        .filter(|node| node.kind() == "call_statement")
        .filter(|node| {
            node.child_by_field_name("routine")
                .is_some_and(|routine| matches!(lower(document, routine).as_str(), "symput" | "symputx"))
        })
        .filter_map(|node| node.child_by_field_name("arguments")?.named_child(0))
        .filter(|first| first.kind() == "string")
        .filter_map(|first| {
            let text = document.node_text(first);
            Some(text.get(1..text.len().checked_sub(1)?)?.trim().to_ascii_lowercase())
        })
        .collect();
    if created.is_empty() {
        return;
    }
    // A name that the file gives a value before the step can be read on purpose for its earlier value. A %LOCAL or
    // %GLOBAL statement gives no value.
    let declares = |detail: &Option<String>| {
        detail.as_deref().is_some_and(|detail| {
            let start = detail.get(..7).unwrap_or(detail).to_ascii_lowercase();
            start.starts_with("%local") || start.starts_with("%global")
        })
    };
    let Some(step) = nodes.first().map(|step| document.node_range(*step)) else { return };
    let defined_before = |name: &str| {
        document.symbols.occurrences.iter().any(|occurrence| {
            occurrence.kind == SymbolKind::MacroVariable
                && occurrence.definition
                && occurrence.name == name
                && occurrence.range.start < step.start
                // A local of another macro, such as its parameter, does not exist at the step.
                && occurrence.scope.is_none_or(|scope| scope.start <= step.start && step.end <= scope.end)
                && !declares(&occurrence.detail)
        })
    };
    for reference in nodes.iter().filter(|node| node.kind() == "macro_variable") {
        let text = document.node_text(*reference);
        if simple_reference(text)
            .map(str::to_ascii_lowercase)
            .is_some_and(|name| created.contains(&name) && !defined_before(&name))
        {
            found.push(Finding::new(
                "SAS020",
                document.node_range(*reference),
                format!("{text} resolves when the step compiles, before CALL SYMPUT creates the macro variable"),
                "Read the value with symget() in this step, or use the reference after the step's RUN statement.",
            ));
        }
    }
}

/// SAS021.
fn first_and_last(document: &Document, nodes: &[Node], by_statements: &[&Node], found: &mut Vec<Finding>) {
    let mut variables = HashSet::new();
    for statement in by_statements {
        let mut cursor = statement.walk();
        for by in statement.named_children(&mut cursor).filter(|child| child.kind() == "by_variable") {
            let Some(name) = by.child_by_field_name("name") else { continue };
            match name.kind() {
                "identifier" => variables.insert(lower(document, name)),
                "name_literal" => variables.insert(literal(document, name)),
                // A list or a macro reference can name any variable.
                _ => return,
            };
        }
    }
    let is_object = |name: &str| name.eq_ignore_ascii_case("first") || name.eq_ignore_ascii_case("last");
    let declares_object = nodes.iter().any(|node| {
        node.kind() == "declare_statement"
            && node.child_by_field_name("name").is_some_and(|name| is_object(document.node_text(name)))
    });
    if declares_object {
        return;
    }
    for node in nodes.iter().filter(|node| node.kind() == "member_expression") {
        let (Some(object), Some(member)) = (node.child_by_field_name("object"), node.child_by_field_name("member"))
        else {
            continue;
        };
        let method = node.parent().is_some_and(|parent| {
            parent.kind() == "call_expression" && parent.child_by_field_name("function") == Some(*node)
        });
        if method || !is_object(document.node_text(object)) || member.kind() != "identifier" {
            continue;
        }
        let variable = document.node_text(member);
        if variables.contains(&variable.to_ascii_lowercase()) {
            continue;
        }
        let (message, hint) = if by_statements.is_empty() {
            (
                format!("{} is used but the step has no BY statement", document.node_text(*node)),
                format!("Add `by {variable};` after the SET, MERGE or UPDATE statement and sort the data by it."),
            )
        } else {
            (
                format!(
                    "{variable} is not a variable of the BY statement, so {} is not set",
                    document.node_text(*node)
                ),
                format!("Add {variable} to the BY statement or use a BY variable."),
            )
        };
        found.push(Finding::new("SAS021", document.node_range(*node), message, hint));
    }
}

/// Returns the lower-case text of a name literal such as `'my var'n`.
fn literal(document: &Document, node: Node) -> String {
    let text = node.child_by_field_name("value").map(|value| document.node_text(value)).unwrap_or("");
    text.get(1..text.len().saturating_sub(1)).unwrap_or("").to_ascii_lowercase()
}

/// SAS010.
fn proc_sort(document: &Document, step: Node, found: &mut Vec<Finding>) {
    let mut cursor = step.walk();
    let Some(statement) = step.named_children(&mut cursor).find(|child| child.kind() == "proc_statement") else {
        return;
    };
    let Some(name) = statement.child_by_field_name("name") else { return };
    if !document.node_text(name).eq_ignore_ascii_case("sort") || step.has_error() {
        return;
    }
    let sorted = descendants(step).iter().any(|node| {
        node.kind() == "by_statement"
            || node.kind() == "generic_statement"
                && node.child_by_field_name("name").is_some_and(|name| lower(document, name) == "key")
    });
    if !sorted && generators(document, step).is_empty() {
        found.push(Finding::new(
            "SAS010",
            document.node_range(name),
            "PROC SORT has no BY or KEY statement",
            "Add a BY statement with the sort variables, such as `by usubjid;`.",
        ));
    }
}

/// SAS013.
fn procedure_name(workspace: &Workspace, document: &Document, statement: Node, found: &mut Vec<Finding>) {
    let Some(node) = statement.child_by_field_name("name") else { return };
    let name = document.node_text(node);
    if node.kind() != "identifier"
        || builtins::is_procedure(name)
        || procedures::find(name).is_some()
        || workspace.settings.procedures.iter().any(|known| known.eq_ignore_ascii_case(name))
    {
        return;
    }
    found.push(Finding::new(
        "SAS013",
        document.node_range(node),
        format!("SAS has no procedure named {name}"),
        "Correct the procedure name, or add it to the procedures setting when another SAS product has it.",
    ));
}

/// SAS012 of one macro statement in open code.
fn open_code(document: &Document, node: Node, in_if: bool, found: &mut Vec<Finding>) {
    let mut report = |at: Node, message: &str| {
        let start = at.start_byte();
        let word = document.text[start..].split(|c: char| !(c == '%' || c.is_ascii_alphabetic())).next();
        found.push(Finding::new(
            "SAS012",
            document.range(start..start + word.map_or(0, str::len)),
            message,
            "Put the code in a %macro definition, or write it as `%if ... %then %do; ... %end;`.",
        ));
    };
    let is_block = |branch: Node| matches!(branch.kind(), "macro_do_statement" | "macro_if_statement");
    const BRANCH: &str = "In open code the action of %THEN and %ELSE has to be a %DO block";
    match node.kind() {
        "macro_if_statement" => {
            if in_if {
                report(node, "%IF statements cannot be nested in open code");
            }
            if let Some(then) = node.child_by_field_name("consequence")
                && !is_block(then)
            {
                report(then, BRANCH);
            }
            // The alternative is a %ELSE clause, which is checked on its own, or the branch of a %IF inside a list.
            if let Some(other) = node.child_by_field_name("alternative")
                && other.kind() != "macro_else_clause"
                && !is_block(other)
            {
                report(other, BRANCH);
            }
        }
        "macro_else_clause" => {
            if let Some(body) = node.child_by_field_name("body")
                && !is_block(body)
            {
                report(body, BRANCH);
            }
        }
        _ => {
            let iterative =
                node.child_by_field_name("variable").is_some() || node.child_by_field_name("condition").is_some();
            let action =
                node.parent().is_some_and(|parent| matches!(parent.kind(), "macro_if_statement" | "macro_else_clause"));
            if iterative {
                report(node, "Iterative %DO, %DO %WHILE and %DO %UNTIL are not valid in open code");
            } else if !action {
                report(node, "In open code a %DO block has to be the action of %THEN or %ELSE");
            }
        }
    }
}

/// The ODS destinations whose output is a file that has to be closed.
const DESTINATIONS: [&str; 6] = ["rtf", "pdf", "excel", "html", "powerpoint", "word"];

/// Records what an ODS statement opens or closes.
fn ods_statement(document: &Document, node: Node, scan: &mut Scan) {
    let mut cursor = node.walk();
    let mut arguments = node.named_children(&mut cursor).filter(|child| child.kind() != "comment");
    let Some(first) = arguments.next() else { return };
    let mut destination = lower(document, first);
    let (mut opens, mut closes) = (false, false);
    let mut id = None;
    for argument in arguments {
        match argument.kind() {
            "group" => {
                let mut options = argument.walk();
                let found = argument
                    .named_children(&mut options)
                    .find(|option| option.child_by_field_name("name").is_some_and(|name| lower(document, name) == "id"))
                    .and_then(|option| option.child_by_field_name("value"))
                    .map(|value| lower(document, value));
                // A later group of options without ID= keeps the ID of an earlier one.
                id = found.or(id);
            }
            "identifier" => closes |= document.node_text(argument).eq_ignore_ascii_case("close"),
            "option" => {
                opens |= argument
                    .child_by_field_name("name")
                    .is_some_and(|name| matches!(lower(document, name).as_str(), "file" | "body"));
            }
            _ => {}
        }
    }
    if closes {
        // A destination that a macro reference names can be any destination.
        if destination.contains(['&', '%']) {
            destination = "_all_".to_string();
        }
        let mut parent = node.parent();
        while let Some(above) = parent {
            if above.kind() == "macro_definition"
                && let Some(name) = above.child_by_field_name("name")
            {
                scan.closing_macros.insert(lower(document, name));
            }
            parent = above.parent();
        }
    }
    let watched = DESTINATIONS.contains(&destination.as_str()) || destination.starts_with("tagsets.");
    opens &= watched && !closes;
    if opens || closes {
        let start = node.start_byte();
        let range = document.range(start..start + "ods".len());
        scan.ods.push(Ods { start, range, destination, opens, closes, id });
    }
}

/// SAS023.
fn open_destinations(document: &Document, scan: &mut Scan) {
    for open in scan.ods.iter().filter(|statement| statement.opens) {
        let closed = scan.ods.iter().any(|other| {
            other.closes
                && other.start > open.start
                && (other.destination == "_all_"
                    || other.destination == open.destination
                        && (other.id == open.id || other.id.as_ref().is_some_and(|id| id.contains(['&', '%']))))
        });
        // An %INCLUDE, or a macro that the document does not show to leave the destination open, can close it.
        let generated = scan.generators.iter().any(|(start, name)| {
            *start > open.start && (scan.closing_macros.contains(name) || !defines_macro(&document.symbols, name))
        });
        if !closed && !generated {
            let destination = &open.destination;
            let id = open.id.as_ref().map(|id| format!(" (id={id})")).unwrap_or_default();
            scan.found.push(Finding::new(
                "SAS023",
                open.range,
                format!("The ODS {} destination is not closed", destination.to_ascii_uppercase()),
                format!("Add `ods {destination}{id} close;` after the output."),
            ));
        }
    }
}

/// The characters that look like SAS syntax or cannot be seen, with their Unicode names and true for those that are
/// also reported inside quoted strings.
const LOOKALIKES: [(char, &str, bool); 22] = [
    ('\u{2018}', "LEFT SINGLE QUOTATION MARK", false),
    ('\u{2019}', "RIGHT SINGLE QUOTATION MARK", false),
    ('\u{201C}', "LEFT DOUBLE QUOTATION MARK", false),
    ('\u{201D}', "RIGHT DOUBLE QUOTATION MARK", false),
    ('\u{2013}', "EN DASH", false),
    ('\u{2014}', "EM DASH", false),
    ('\u{2212}', "MINUS SIGN", false),
    ('\u{00A0}', "NO-BREAK SPACE", false),
    ('\u{200B}', "ZERO WIDTH SPACE", true),
    ('\u{200C}', "ZERO WIDTH NON-JOINER", true),
    ('\u{200D}', "ZERO WIDTH JOINER", true),
    ('\u{2060}', "WORD JOINER", true),
    ('\u{FEFF}', "ZERO WIDTH NO-BREAK SPACE", true),
    ('\u{202A}', "LEFT-TO-RIGHT EMBEDDING", true),
    ('\u{202B}', "RIGHT-TO-LEFT EMBEDDING", true),
    ('\u{202C}', "POP DIRECTIONAL FORMATTING", true),
    ('\u{202D}', "LEFT-TO-RIGHT OVERRIDE", true),
    ('\u{202E}', "RIGHT-TO-LEFT OVERRIDE", true),
    ('\u{2066}', "LEFT-TO-RIGHT ISOLATE", true),
    ('\u{2067}', "RIGHT-TO-LEFT ISOLATE", true),
    ('\u{2068}', "FIRST STRONG ISOLATE", true),
    ('\u{2069}', "POP DIRECTIONAL ISOLATE", true),
];

/// SAS030, from the position of each character outside ASCII and whether it is inside a quoted string.
pub(super) fn lookalike_characters(document: &Document, characters: &[(usize, bool)], found: &mut Vec<Finding>) {
    for &(at, in_string) in characters {
        let Some(character) = document.text[at..].chars().next() else { continue };
        let Some((_, name, in_strings)) = LOOKALIKES.iter().find(|(lookalike, _, _)| *lookalike == character) else {
            continue;
        };
        // A byte order mark at the start of the file is not text.
        if at == 0 && character == '\u{FEFF}' || in_string && !in_strings {
            continue;
        }
        let name = format!("U+{:04X} {name}", character as u32);
        let (message, hint) = if in_string {
            (
                format!("{name} is invisible in this string"),
                "Remove the character, or write it with a hex constant when it is intended.",
            )
        } else {
            (
                format!("{name} is not SAS syntax"),
                "Replace it with the ASCII character it looks like, such as \" ' - or a space.",
            )
        };
        found.push(Finding::new("SAS030", document.range(at..at + character.len_utf8()), message, hint));
    }
}

/// Returns each file that a `%INCLUDE` statement names with a relative path, and the places where it is looked for.
fn included<'a>(
    workspace: &Workspace,
    document: &'a Document,
    statement: Node<'a>,
) -> Vec<(Node<'a>, &'a str, Vec<PathBuf>)> {
    // Without roots no place is inside one, and nothing is asked of the file system.
    if workspace.roots.directories().is_empty() {
        return Vec::new();
    }
    let own = document.uri.to_file_path().ok();
    let mut cursor = statement.walk();
    let files = statement.children_by_field_name("file", &mut cursor).filter(|file| file.kind() == "string");
    files
        .filter_map(|file| {
            let text = document.node_text(file);
            let inner = text.get(1..text.len().saturating_sub(1))?;
            let path = Path::new(inner);
            if inner.is_empty()
                || inner.contains(['&', '%'])
                || path.has_root()
                || matches!(path.components().next(), Some(Component::Prefix(_)))
                || is_windows_absolute(inner)
            {
                return None;
            }
            let bases = workspace.roots.directories().iter().map(|root| root.as_path());
            let candidates = bases.chain(own.as_deref().and_then(Path::parent)).map(|base| base.join(path)).collect();
            Some((file, inner, candidates))
        })
        .collect()
}

/// Returns true for a path that starts with a drive letter and a colon or with a backslash. Such a path is absolute on
/// Windows, and the server treats it as absolute on every system, because a program can be edited on one system and
/// run on another.
fn is_windows_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.first() == Some(&b'\\') || bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Returns true when an included file is missing, which means that it can be looked for inside the roots and is in
/// none of those places.
pub fn missing(roots: &Roots, candidates: &[PathBuf]) -> bool {
    // The roots are checked first, so that nothing outside them is asked whether it exists. Both searches stop at the
    // first match, because the check of a path that does not exist costs the most.
    !candidates.iter().any(|candidate| roots.real(candidate).is_some_and(|real| real.exists()))
        && candidates.iter().any(|candidate| roots.contains(candidate))
}

/// Returns what the SAS024 findings of a document depend on outside its text and the index: the places of each
/// included file and whether it is missing.
pub fn includes(workspace: &Workspace, document: &Document) -> Vec<(Vec<PathBuf>, bool)> {
    let mut found = Vec::new();
    if document.dialect != Dialect::Sas
        || !document.text.as_bytes().windows(4).any(|window| window.eq_ignore_ascii_case(b"%inc"))
    {
        return found;
    }
    let mut stack = vec![document.tree.root_node()];
    while let Some(node) = stack.pop() {
        if node.kind() == "include_statement" {
            for (_, _, candidates) in included(workspace, document, node) {
                let missing = missing(&workspace.roots, &candidates);
                found.push((candidates, missing));
            }
        }
        let mut cursor = node.walk();
        stack.extend(node.children(&mut cursor));
    }
    found
}

/// SAS024.
fn include(workspace: &Workspace, document: &Document, statement: Node, found: &mut Vec<Finding>) {
    for (file, inner, candidates) in included(workspace, document, statement) {
        if missing(&workspace.roots, &candidates) {
            found.push(Finding::new(
                "SAS024",
                document.node_range(file),
                format!("The included file {inner} does not exist"),
                "Correct the path, which is relative to the workspace root or to the folder of this file.",
            ));
        }
    }
}

/// The words that a SAS statement or step starts with.
const STATEMENT_STARTS: [&str; 19] = [
    "data", "proc", "run", "quit", "set", "merge", "filename", "libname", "%let", "%put", "%include", "%macro", "call",
    "put", "if", "ods", "options", "title", "footnote",
];

/// Returns true for the text of a single-quoted string that looks like SAS code that a PUT or CALL EXECUTE writes,
/// whose references resolve when the written code runs: a double-quoted part with a `&`, or statements.
fn is_generated_code(text: &str) -> bool {
    let parts: Vec<&str> = text.split('"').collect();
    let quoted_reference =
        parts.iter().enumerate().any(|(index, part)| index % 2 == 1 && index + 1 < parts.len() && part.contains('&'));
    let is_word = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '_' | '%');
    let first: String = text.trim_start().chars().take_while(is_word).collect();
    quoted_reference || text.contains(';') && STATEMENT_STARTS.contains(&first.to_ascii_lowercase().as_str())
}

/// Records each `&name` of a single-quoted string.
fn quoted_references(document: &Document, node: Node, found: &mut Vec<Quoted>) {
    let text = document.node_text(node);
    if !text.starts_with('\'') || is_generated_code(&text[1..]) {
        return;
    }
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] != b'&' {
            index += 1;
            continue;
        }
        let start = index;
        while bytes.get(index) == Some(&b'&') {
            index += 1;
        }
        let name_start = index;
        while bytes.get(index).is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_') {
            index += 1;
        }
        let name = &text[name_start..index];
        if name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') {
            let range = node.start_byte() + start..node.start_byte() + index;
            found.push(Quoted {
                name: name.to_ascii_lowercase(),
                display: text[start..index].to_string(),
                range: document.range(range),
            });
        }
    }
}
