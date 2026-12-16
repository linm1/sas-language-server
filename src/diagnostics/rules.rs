//! The checks of the SAS tree, SAS004, SAS005 and SAS010 to SAS027 of `docs/validation/CONTRACT.md`.
//!
//! One walk of the tree reports what the program alone shows and collects what needs the workspace: the macro
//! variables of single-quoted strings and the macro calls. `questions` names what the workspace has to answer, so
//! that a caller can leave out the files that answer nothing.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use lsp_types::Range;
use serde_json::json;
use tree_sitter::Node;

use super::{Finding, defined_outside_programs};
use crate::analysis::{FileSymbols, SymbolKind};
use crate::builtins;
use crate::document::Document;
use crate::language::Dialect;
use crate::roots::Roots;
use crate::settings::Settings;
use crate::workspace::Workspace;

/// The names whose definitions, in other files, can change the findings of a document.
#[derive(Debug, Default)]
pub struct Questions {
    /// Lower-case names of macro variables.
    pub variables: HashSet<String>,
    /// Lower-case names of macros.
    pub macros: HashSet<String>,
}

impl Questions {
    pub fn is_empty(&self) -> bool {
        self.variables.is_empty() && self.macros.is_empty()
    }

    pub fn extend(&mut self, other: Questions) {
        self.variables.extend(other.variables);
        self.macros.extend(other.macros);
    }
}

/// Returns the names that the workspace has to know about to check a document. Without `include_info` the names that
/// only information findings need are left out.
pub fn questions(settings: &Settings, document: &Document, include_info: bool) -> Questions {
    let mut questions = Questions::default();
    if document.dialect != Dialect::Sas && !include_info {
        return questions;
    }
    let symbols = &document.symbols;
    let workspace = Workspace { settings: settings.clone(), ..Workspace::default() };
    if include_info && settings.diagnostics.undefined_macro_variables && !symbols.dynamic_macro_variables {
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
        let asked_for_existence = include_info && !is_sas_macro(&call.name) && !defines_macro(symbols, &call.name);
        // SAS027 needs every definition of the macro, so a definition in the document does not answer it.
        let asked_for_parameters = !call.keywords.is_empty() && !is_macro_keyword(&call.name);
        if asked_for_existence || asked_for_parameters {
            questions.macros.insert(call.name.clone());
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

fn defines_macro(file: &FileSymbols, name: &str) -> bool {
    file.macros.iter().any(|signature| signature.name == name)
}

/// Returns true for the functions and statements of the macro language, such as `%sysfunc` and `%put`.
fn is_macro_keyword(name: &str) -> bool {
    let name = format!("%{name}");
    builtins::macro_function(&name).is_some() || builtins::keyword(builtins::MACRO_STATEMENTS, &name).is_some()
}

/// Returns true for the macros that SAS supplies.
fn is_sas_macro(name: &str) -> bool {
    is_macro_keyword(name) || builtins::AUTOCALL_MACROS.contains(&name)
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
    for call in scan.calls {
        macro_call(workspace, document, &call, found);
    }
}

/// Appends SAS026 and SAS027 of a macro call.
fn macro_call(workspace: &Workspace, document: &Document, call: &Call, found: &mut Vec<Finding>) {
    let mut definitions =
        files(workspace, document).flat_map(|file| file.macros.iter()).filter(|signature| signature.name == call.name);
    let Some(definition) = definitions.next() else {
        if !is_sas_macro(&call.name) {
            found.push(Finding::new(
                "SAS026",
                call.range,
                format!("No file of the workspace or the autocall folders defines the macro {}", call.display),
                "Check the name, or add the folder of the macro to the autocall setting.",
            ));
        }
        return;
    };
    // Equal definitions count as one, such as those of a file that is reachable under two spellings.
    if definitions.any(|other| other != definition) || definition.parmbuff || is_macro_keyword(&call.name) {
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
        "data_step" => data_step(document, node, &mut scan.found),
        "proc_step" => proc_sort(document, node, &mut scan.found),
        "proc_statement" => procedure_name(workspace, document, node, &mut scan.found),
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

/// Returns true when a step holds code that can generate statements which the step does not show.
fn generates_statements(document: &Document, step: Node) -> bool {
    let mut stack = vec![step];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "macro_call_statement" | "macro_if_statement" | "macro_do_statement" | "include_statement" => return true,
            "generic_statement" if document.node_text(node).starts_with(['&', '%']) => return true,
            _ => {}
        }
        let mut cursor = node.walk();
        stack.extend(node.children(&mut cursor));
    }
    false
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

/// SAS005, SAS020, SAS021 and SAS022.
fn data_step(document: &Document, step: Node, found: &mut Vec<Finding>) {
    let nodes = descendants(step);
    let generates = generates_statements(document, step) || nodes.iter().any(|node| node.kind() == "macro_definition");
    if !generates {
        labels(document, &nodes, found);
    }
    symput_references(document, &nodes, found);
    if generates || step.has_error() {
        return;
    }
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
    if !sorted && !generates_statements(document, step) {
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
            {
                return None;
            }
            let bases = workspace.roots.directories().iter().map(|root| root.as_path());
            let candidates = bases.chain(own.as_deref().and_then(Path::parent)).map(|base| base.join(path)).collect();
            Some((file, inner, candidates))
        })
        .collect()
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
