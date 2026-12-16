//! The definitions and references of the named entities of a SAS file.

mod program;
pub mod tables;

use std::collections::{HashMap, HashSet};

use lsp_types::Range;
use tree_sitter::Node;

use crate::document::Document;
use crate::language::Dialect;

/// The kind of a named entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SymbolKind {
    Macro,
    MacroVariable,
    Dataset,
    Library,
    Fileref,
    Format,
    Function,
    Label,
    Array,
    /// A method of a DS2 program or package.
    Method,
    /// A DS2 package.
    Package,
    /// A DS2 thread.
    Thread,
    /// A variable of a DS2 or CASL program.
    Variable,
    /// A function of a CASL program.
    CaslFunction,
}

impl SymbolKind {
    /// Returns the word that describes the kind in hover text.
    pub fn describe(self) -> &'static str {
        match self {
            SymbolKind::Macro => "macro",
            SymbolKind::MacroVariable => "macro variable",
            SymbolKind::Dataset => "data set",
            SymbolKind::Library => "library",
            SymbolKind::Fileref => "fileref",
            SymbolKind::Format => "format",
            SymbolKind::Function => "function",
            SymbolKind::Label => "statement label",
            SymbolKind::Array => "array",
            SymbolKind::Method => "method",
            SymbolKind::Package => "package",
            SymbolKind::Thread => "thread",
            SymbolKind::Variable => "variable",
            SymbolKind::CaslFunction => "CASL function",
        }
    }
}

/// A definition or reference of a named entity.
#[derive(Clone, Debug, PartialEq)]
pub struct Occurrence {
    pub kind: SymbolKind,
    /// The name in lower case, with the library `work` for a one-level data set name.
    pub name: String,
    /// The name as written.
    pub display: String,
    /// The range of the name.
    pub range: Range,
    /// The range of the whole definition, or the range of the name for a reference.
    pub full_range: Range,
    pub definition: bool,
    /// The range of the macro definition or step outside which the entity is not visible, or none for a global entity.
    pub scope: Option<Range>,
    /// A one-line description such as the signature of a macro or the value of a %LET statement.
    pub detail: Option<String>,
    /// The comment directly before a definition.
    pub documentation: Option<String>,
}

/// The occurrences and data set shapes of a file.
#[derive(Clone, Debug, Default)]
pub struct FileSymbols {
    pub occurrences: Vec<Occurrence>,
    /// The data sets that the file creates, with the variables that each one has.
    pub tables: Vec<tables::Table>,
    /// True when the file defines macro variables whose names are computed, such as `call symputx(cats('v', i), x)`.
    pub dynamic_macro_variables: bool,
    /// The lower-case names of the macro variables inside numbered ranges such as `:v1 - :v9`, without the two ends.
    pub implied_macro_variables: Vec<String>,
    /// The lower-case names of the macro variables that the file defines, implied names included.
    pub defined_variables: HashSet<String>,
    /// The parameters of each macro definition of the file.
    pub macros: Vec<MacroSignature>,
    /// The macro calls of the file with their arguments.
    pub calls: Vec<MacroCall>,
    /// The indexes in `occurrences` of each kind and name.
    names: HashMap<(SymbolKind, String), Vec<usize>>,
}

impl FileSymbols {
    /// Creates the symbols of a file and indexes the occurrences by kind and name.
    pub fn new(occurrences: Vec<Occurrence>, tables: Vec<tables::Table>, dynamic_macro_variables: bool) -> FileSymbols {
        let mut names: HashMap<(SymbolKind, String), Vec<usize>> = HashMap::new();
        for (index, occurrence) in occurrences.iter().enumerate() {
            names.entry((occurrence.kind, occurrence.name.clone())).or_default().push(index);
        }
        let defined_variables = occurrences
            .iter()
            .filter(|occurrence| occurrence.definition && occurrence.kind == SymbolKind::MacroVariable)
            .map(|occurrence| occurrence.name.clone())
            .collect();
        FileSymbols {
            occurrences,
            tables,
            dynamic_macro_variables,
            implied_macro_variables: Vec::new(),
            defined_variables,
            macros: Vec::new(),
            calls: Vec::new(),
            names,
        }
    }

    /// Returns the symbols that only name the macro definitions of the file with their signatures.
    pub fn macros_only(self) -> FileSymbols {
        let definitions = self
            .occurrences
            .into_iter()
            .filter(|occurrence| occurrence.definition && occurrence.kind == SymbolKind::Macro)
            .map(|occurrence| Occurrence { documentation: None, ..occurrence })
            .collect();
        let mut symbols = FileSymbols::new(definitions, Vec::new(), false);
        symbols.macros = self.macros;
        symbols
    }

    /// Returns the definitions of the file.
    pub fn definitions(&self) -> impl Iterator<Item = &Occurrence> {
        self.occurrences.iter().filter(|occurrence| occurrence.definition)
    }

    /// Returns the occurrences of a kind and a lower-case name.
    pub fn named(&self, kind: SymbolKind, name: &str) -> impl Iterator<Item = &Occurrence> {
        self.names
            .get(&(kind, name.to_string()))
            .into_iter()
            .flat_map(|indexes| indexes.iter().map(|index| &self.occurrences[*index]))
    }
}

/// The name and parameters of a macro definition, in lower case.
#[derive(Clone, Debug, PartialEq)]
pub struct MacroSignature {
    pub name: String,
    pub parameters: Vec<String>,
    /// True when the definition has the option `/ PARMBUFF`, with which it accepts any argument.
    pub parmbuff: bool,
    /// True when the body, outside comments and quoted strings, holds the word `by`, a `%INCLUDE` or a call of a macro
    /// that SAS does not supply, so that a call can write a BY statement.
    pub can_write_by: bool,
    /// The parameters whose values name macro variables that the macro creates.
    pub creates: Vec<Created>,
}

/// A parameter of a macro definition whose value names the macro variables that the macro creates.
#[derive(Clone, Debug, PartialEq)]
pub struct Created {
    /// The lower-case name of the parameter.
    pub parameter: String,
    /// True when the macro creates the variable that the value names. False when it creates variables whose names start
    /// with the value, as with `%let &p.n = 1;`.
    pub exact: bool,
    /// The default value of the parameter as written.
    pub default: Option<String>,
}

/// A macro call with its lower-case name and its arguments as written.
#[derive(Clone, Debug, PartialEq)]
pub struct MacroCall {
    pub name: String,
    pub positional: Vec<String>,
    /// The lower-case keyword and the value of each keyword argument.
    pub keywords: Vec<(String, String)>,
}

/// The names that are local to an enclosing macro definition.
struct MacroScope {
    range: Range,
    locals: HashSet<String>,
}

/// Walks a SAS tree and records the occurrences.
struct Extractor<'document> {
    document: &'document Document,
    occurrences: Vec<Occurrence>,
    macros: Vec<MacroScope>,
    steps: Vec<Range>,
    dynamic_macro_variables: bool,
    implied: Vec<String>,
    signatures: Vec<MacroSignature>,
    calls: Vec<MacroCall>,
}

/// Extracts the occurrences and data set shapes of a document and of the DS2 and CASL programs in it.
pub fn extract(document: &Document) -> FileSymbols {
    if document.dialect != Dialect::Sas {
        let mut occurrences = Vec::new();
        program::extract(document, document.dialect, &document.tree, &document.text, 0, &mut occurrences);
        return FileSymbols::new(occurrences, Vec::new(), false);
    }
    let mut extractor = Extractor {
        document,
        occurrences: Vec::new(),
        macros: Vec::new(),
        steps: Vec::new(),
        dynamic_macro_variables: false,
        implied: Vec::new(),
        signatures: Vec::new(),
        calls: Vec::new(),
    };
    extractor.visit(document.tree.root_node());
    let mut occurrences = extractor.occurrences;
    for embedded in &document.embedded {
        program::extract(document, embedded.dialect, &embedded.tree, &embedded.text, embedded.offset, &mut occurrences);
    }
    let mut symbols = FileSymbols::new(occurrences, tables::extract(document), extractor.dynamic_macro_variables);
    symbols.defined_variables.extend(extractor.implied.iter().cloned());
    symbols.implied_macro_variables = extractor.implied;
    symbols.macros = extractor.signatures;
    symbols.calls = extractor.calls;
    symbols
}

/// The node kinds whose range is the scope of statement labels and arrays.
const STEP_KINDS: [&str; 5] = ["data_step", "proc_step", "proc_iml", "function_definition", "module_definition"];

/// The data set names that refer to no data set.
const SPECIAL_DATASETS: [&str; 3] = ["_null_", "_data_", "_last_"];

/// The PROC options whose data set value is created by the procedure.
const OUTPUT_OPTIONS: [&str; 8] = ["out", "outest", "outstat", "dupout", "outp", "outs", "outcov", "outmodel"];

impl Extractor<'_> {
    fn visit(&mut self, node: Node) {
        let step = STEP_KINDS.contains(&node.kind());
        if step {
            self.steps.push(self.document.node_range(node));
        }
        let first_in_step = self.occurrences.len();
        let entered_macro = self.enter(node);
        let mut cursor = node.walk();
        for child in node.children(&mut cursor) {
            if child.kind() == "ds2_code" || child.kind() == "casl_code" {
                continue;
            }
            self.visit(child);
        }
        if entered_macro {
            self.macros.pop();
        }
        if step {
            let scope = self.steps.pop();
            self.resolve_arrays(first_in_step, scope);
        }
    }

    /// Records the occurrences of one node and returns true when the node opens a macro scope.
    fn enter(&mut self, node: Node) -> bool {
        match node.kind() {
            "macro_definition" => {
                self.macro_definition(node);
                return true;
            }
            "macro_let_statement" => {
                if identifier_field(node, "name").is_none() {
                    self.dynamic_macro_variables = true;
                }
                if let Some(name) = identifier_field(node, "name") {
                    let value = node.child_by_field_name("value").map(|value| self.document.node_text(value).trim());
                    let detail = format!("%let {} = {}", self.document.node_text(name), value.unwrap_or(""));
                    self.macro_variable_definition(name, node, Some(shorten(&detail)));
                }
            }
            "macro_scope_statement" => {
                let mut cursor = node.walk();
                let names: Vec<Node> = node.children_by_field_name("name", &mut cursor).collect();
                if names.iter().any(|name| name.kind() != "identifier") {
                    self.dynamic_macro_variables = true;
                }
                for name in names.into_iter().filter(|name| name.kind() == "identifier") {
                    self.macro_variable_definition(name, node, Some(shorten(self.document.node_text(node))));
                }
            }
            "macro_do_statement" => {
                if let Some(name) = identifier_field(node, "variable") {
                    self.macro_variable_definition(name, name, None);
                }
            }
            "macro_call" => {
                if let Some(name) = node.child_by_field_name("name") {
                    let text = self.document.node_text(name);
                    let bare = text.trim_start_matches('%');
                    let start = name.start_byte() + (text.len() - bare.len());
                    self.push(SymbolKind::Macro, bare, start..name.end_byte(), None, false, None);
                    self.call_arguments(node, bare);
                }
            }
            "macro_variable" => self.macro_variable_reference(node),
            "dataset" => self.dataset(node),
            "libname_statement" => self.named_definition(node, "libref", SymbolKind::Library),
            "filename_statement" => self.named_definition(node, "fileref", SymbolKind::Fileref),
            "value_statement" => {
                if let Some(name) = node.child_by_field_name("name") {
                    let detail = shorten(self.document.node_text(node).lines().next().unwrap_or(""));
                    self.push_definition(SymbolKind::Format, name, node, Some(detail), None);
                }
            }
            "format" => {
                let text = self.document.node_text(node);
                let name = format_name(text);
                if !name.is_empty() {
                    let start = node.start_byte();
                    self.push(SymbolKind::Format, &name, start..start + name.len(), None, false, None);
                }
            }
            "function_definition" | "module_definition" => {
                if let Some(name) = identifier_field(node, "name") {
                    let header = self.document.node_text(node).split(';').next().unwrap_or("").trim().to_string();
                    let documentation = self.leading_comment(node);
                    self.push_definition(SymbolKind::Function, name, node, Some(shorten(&header)), documentation);
                }
            }
            "call_expression" => {
                if let Some(function) = identifier_field(node, "function") {
                    self.push_node(SymbolKind::Function, function, false, None);
                    let function = self.document.node_text(function).to_ascii_lowercase();
                    if matches!(function.as_str(), "symget" | "symgetn" | "symexist" | "symglobl" | "symlocal") {
                        self.symbol_table_name(node, false);
                    }
                    if is_array_function(&function)
                        && let Some(array) = node
                            .child_by_field_name("arguments")
                            .and_then(|arguments| arguments.named_child(0))
                            .filter(|argument| argument.kind() == "identifier")
                        && let Some(scope) = self.steps.last().copied()
                    {
                        self.push_node(SymbolKind::Array, array, false, Some(scope));
                    }
                }
            }
            "call_statement" => {
                if let Some(routine) = identifier_field(node, "routine") {
                    self.push_node(SymbolKind::Function, routine, false, None);
                    let routine = self.document.node_text(routine).to_ascii_lowercase();
                    match routine.as_str() {
                        "symput" | "symputx" => self.symbol_table_name(node, true),
                        "symdel" => self.symbol_table_name(node, false),
                        _ => {}
                    }
                }
            }
            "into_target" => {
                let statement = shorten(self.statement_text(node));
                let first = identifier_field(node, "name");
                let last = identifier_field(node, "end");
                for name in [first, last].into_iter().flatten() {
                    self.macro_variable_definition(name, node, Some(statement.clone()));
                }
                if let (Some(first), Some(last)) = (first, last) {
                    self.numbered_range(first, last);
                }
                if first.is_none() {
                    self.dynamic_macro_variables = true;
                }
            }
            "labeled_statement" => {
                if let Some(label) = identifier_field(node, "label") {
                    let scope = self.steps.last().copied();
                    self.push_definition(SymbolKind::Label, label, label, None, None);
                    if let Some(last) = self.occurrences.last_mut() {
                        last.scope = scope;
                    }
                }
            }
            "goto_statement" | "link_statement" => {
                if let Some(label) = identifier_field(node, "label") {
                    let scope = self.steps.last().copied();
                    self.push_node(SymbolKind::Label, label, false, scope);
                }
            }
            "array_statement" => {
                if let Some(name) = identifier_field(node, "name") {
                    let scope = self.steps.last().copied();
                    let detail = shorten(self.document.node_text(node));
                    self.push_definition(SymbolKind::Array, name, node, Some(detail), None);
                    if let Some(last) = self.occurrences.last_mut() {
                        last.scope = scope;
                    }
                }
            }
            "subscript_expression" => {
                if let Some(array) = identifier_field(node, "array") {
                    let scope = self.steps.last().copied();
                    self.push_node(SymbolKind::Array, array, false, scope);
                }
            }
            "do_statement" => {
                if let Some(array) = identifier_field(node, "array") {
                    let scope = self.steps.last().copied();
                    self.push_node(SymbolKind::Array, array, false, scope);
                }
            }
            _ => {}
        }
        false
    }

    fn macro_definition(&mut self, node: Node) {
        let range = self.document.node_range(node);
        let mut locals = HashSet::new();
        let mut parameters = Vec::new();
        if let Some(list) = node.child_by_field_name("parameters") {
            let mut cursor = list.walk();
            for parameter in list.named_children(&mut cursor).filter(|child| child.kind() == "macro_parameter") {
                parameters.push(parameter);
                if let Some(name) = parameter.child_by_field_name("name") {
                    locals.insert(self.document.node_text(name).to_ascii_lowercase());
                }
            }
        }
        collect_locals(node, self.document, &mut locals);
        if let Some(name) = identifier_field(node, "name") {
            let mut cursor = node.walk();
            let parmbuff = node
                .children_by_field_name("option", &mut cursor)
                .any(|option| self.document.node_text(option).eq_ignore_ascii_case("parmbuff"));
            let body = self.document.text[body_range(node)].to_ascii_lowercase();
            let creates = parameters
                .iter()
                .filter_map(|parameter| {
                    let name = self.document.node_text(parameter.child_by_field_name("name")?).to_ascii_lowercase();
                    let exact = creates(&body, &name)?;
                    let default = parameter.child_by_field_name("default");
                    let default = default.map(|value| self.document.node_text(value).trim().to_string());
                    Some(Created { parameter: name, exact, default })
                })
                .collect();
            self.signatures.push(MacroSignature {
                name: self.document.node_text(name).to_ascii_lowercase(),
                parameters: parameters
                    .iter()
                    .filter_map(|parameter| parameter.child_by_field_name("name"))
                    .map(|name| self.document.node_text(name).to_ascii_lowercase())
                    .collect(),
                parmbuff,
                can_write_by: can_write_by(&self.document.text[body_range(node)]),
                creates,
            });
            let signature = match node.child_by_field_name("parameters") {
                Some(list) => format!("%{}{}", self.document.node_text(name), collapse(self.document.node_text(list))),
                None => format!("%{}", self.document.node_text(name)),
            };
            let documentation = self.leading_comment(node);
            self.push_definition(SymbolKind::Macro, name, node, Some(signature), documentation);
        }
        if let Some(end) = identifier_field(node, "end_name") {
            self.push_node(SymbolKind::Macro, end, false, None);
        }
        self.macros.push(MacroScope { range, locals });
        for parameter in parameters {
            if let Some(name) = parameter.child_by_field_name("name") {
                let detail = format!("parameter {}", collapse(self.document.node_text(parameter)));
                self.macro_variable_definition(name, parameter, Some(detail));
            }
        }
    }

    /// Records the arguments of a macro call.
    fn call_arguments(&mut self, call: Node, name: &str) {
        let mut positional = Vec::new();
        let mut keywords = Vec::new();
        if let Some(arguments) = call.child_by_field_name("arguments") {
            let mut cursor = arguments.walk();
            for argument in arguments.named_children(&mut cursor).filter(|child| child.kind() == "macro_argument") {
                let value = argument.child_by_field_name("value");
                let value = value.map_or("", |value| self.document.node_text(value).trim()).to_string();
                match argument.child_by_field_name("name") {
                    Some(keyword) => keywords.push((self.document.node_text(keyword).to_ascii_lowercase(), value)),
                    None => positional.push(value),
                }
            }
        }
        self.calls.push(MacroCall { name: name.to_ascii_lowercase(), positional, keywords });
    }

    /// Records the macro variable that the first argument of a call names when the argument is a quoted name, as in
    /// `call symputx('total', n)` or `symget("total")`. A first argument that computes the name marks the file as
    /// having dynamic macro variables when the call defines one.
    fn symbol_table_name(&mut self, call: Node, definition: bool) {
        let first = call.child_by_field_name("arguments").and_then(|arguments| arguments.named_child(0));
        let Some(first) = first else { return };
        let text = self.document.node_text(first);
        let quoted = first.kind() == "string" && text.len() >= 2 && matches!(text.as_bytes()[0], b'\'' | b'"');
        let inner = if quoted { text[1..text.len() - 1].trim() } else { "" };
        let valid = inner.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && inner.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            if definition {
                self.dynamic_macro_variables = true;
            }
            return;
        }
        let leading = text[1..].len() - text[1..].trim_start().len();
        let start = first.start_byte() + 1 + leading;
        let scope = self.macro_scope(&inner.to_ascii_lowercase());
        let detail = definition.then(|| shorten(self.statement_text(call)));
        let inner = inner.to_string();
        self.push(SymbolKind::MacroVariable, &inner, start..start + inner.len(), detail, definition, scope);
    }

    /// Records the names between the two ends of a numbered range such as `:v1 - :v9` as implied macro variables.
    fn numbered_range(&mut self, first: Node, last: Node) {
        let split = |text: &str| {
            let digits = text.len() - text.trim_end_matches(|c: char| c.is_ascii_digit()).len();
            let (prefix, number) = text.split_at(text.len() - digits);
            number.parse::<u32>().ok().map(|number| (prefix.to_ascii_lowercase(), number))
        };
        let (Some((prefix, from)), Some((last_prefix, to))) =
            (split(self.document.node_text(first)), split(self.document.node_text(last)))
        else {
            return;
        };
        if prefix != last_prefix || to <= from || to - from <= 1 || to - from > 10_000 {
            return;
        }
        self.implied.extend((from + 1..to).map(|number| format!("{prefix}{number}")));
    }

    /// Returns the range of the innermost macro definition in which a macro variable name is local.
    fn macro_scope(&self, name: &str) -> Option<Range> {
        self.macros.iter().rev().find(|scope| scope.locals.contains(name)).map(|scope| scope.range)
    }

    fn macro_variable_definition(&mut self, name: Node, whole: Node, detail: Option<String>) {
        let scope = self.macro_scope(&self.document.node_text(name).to_ascii_lowercase());
        self.push_definition(SymbolKind::MacroVariable, name, whole, detail, None);
        if let Some(last) = self.occurrences.last_mut() {
            last.scope = scope;
        }
    }

    fn macro_variable_reference(&mut self, node: Node) {
        let text = self.document.node_text(node);
        let Some(rest) = text.strip_prefix('&') else { return };
        let name: String =
            rest.chars().take_while(|character| character.is_ascii_alphanumeric() || *character == '_').collect();
        let tail = &rest[name.len()..];
        if name.is_empty() || !(tail.is_empty() || tail == ".") || name.starts_with(|c: char| c.is_ascii_digit()) {
            return;
        }
        let start = node.start_byte() + 1;
        let scope = self.macro_scope(&name.to_ascii_lowercase());
        self.push(SymbolKind::MacroVariable, &name, start..start + name.len(), None, false, scope);
    }

    fn dataset(&mut self, node: Node) {
        let Some(name) = node.child_by_field_name("name") else { return };
        let member = name.child_by_field_name("member");
        let library = name.child_by_field_name("library");
        let Some(member) = member.filter(|member| member.kind() == "identifier") else { return };
        if library.is_some_and(|library| library.kind() != "identifier") {
            return;
        }
        let member_text = self.document.node_text(member).to_ascii_lowercase();
        if SPECIAL_DATASETS.contains(&member_text.as_str()) {
            return;
        }
        let library_text = library.map(|library| self.document.node_text(library).to_ascii_lowercase());
        if let Some(library) = library {
            self.push_node(SymbolKind::Library, library, false, None);
        }
        let key = format!("{}.{member_text}", library_text.as_deref().unwrap_or("work"));
        let definition = self.creates_dataset(node);
        let range = self.document.node_range(name);
        let full_range = if definition {
            node.parent().map(|parent| self.document.node_range(parent)).unwrap_or(range)
        } else {
            range
        };
        self.occurrences.push(Occurrence {
            kind: SymbolKind::Dataset,
            name: key,
            display: self.document.node_text(name).to_string(),
            range,
            full_range,
            definition,
            scope: None,
            detail: definition.then(|| shorten(self.statement_text(node))),
            documentation: None,
        });
    }

    /// Returns true when the statement around a data set reference creates the data set.
    fn creates_dataset(&self, node: Node) -> bool {
        let Some(parent) = node.parent() else { return false };
        match parent.kind() {
            "data_statement" => true,
            "create_table_statement" | "create_view_statement" => parent.child_by_field_name("name") == Some(node),
            "option" => parent.child_by_field_name("name").is_some_and(|name| {
                OUTPUT_OPTIONS.contains(&self.document.node_text(name).to_ascii_lowercase().as_str())
            }),
            _ => false,
        }
    }

    /// Returns the text of the statement that contains a node.
    fn statement_text(&self, node: Node) -> &str {
        let mut current = node;
        while let Some(parent) = current.parent() {
            if parent.kind().ends_with("_statement") {
                return self.document.node_text(parent);
            }
            current = parent;
        }
        self.document.node_text(node)
    }

    fn named_definition(&mut self, node: Node, field: &str, kind: SymbolKind) {
        if let Some(name) = identifier_field(node, field) {
            let detail = shorten(self.document.node_text(node));
            self.push_definition(kind, name, node, Some(detail), None);
        }
    }

    /// Turns the function references of a step whose name is an array of the step into array references.
    fn resolve_arrays(&mut self, first: usize, scope: Option<Range>) {
        let arrays: HashSet<String> = self.occurrences[first..]
            .iter()
            .filter(|occurrence| occurrence.kind == SymbolKind::Array && occurrence.definition)
            .map(|occurrence| occurrence.name.clone())
            .collect();
        if arrays.is_empty() {
            return;
        }
        for occurrence in &mut self.occurrences[first..] {
            if occurrence.kind == SymbolKind::Function && !occurrence.definition && arrays.contains(&occurrence.name) {
                occurrence.kind = SymbolKind::Array;
                occurrence.scope = scope;
            }
        }
    }

    /// Returns the text of the comment that ends on the line before a definition.
    fn leading_comment(&self, node: Node) -> Option<String> {
        let previous = node.prev_sibling()?;
        if previous.kind() != "comment" || previous.end_position().row + 1 < node.start_position().row {
            return None;
        }
        let text = self.document.node_text(previous);
        let text = text.trim_start_matches("%*").trim_start_matches("/*").trim_end_matches("*/").trim_end_matches(';');
        let text = text.strip_prefix('*').unwrap_or(text);
        let lines: Vec<&str> = text.lines().map(|line| line.trim().trim_start_matches('*').trim()).collect();
        let joined = lines.join("\n").trim().to_string();
        (!joined.is_empty()).then_some(joined)
    }

    fn push_definition(
        &mut self,
        kind: SymbolKind,
        name: Node,
        whole: Node,
        detail: Option<String>,
        documentation: Option<String>,
    ) {
        let text = self.document.node_text(name);
        self.occurrences.push(Occurrence {
            kind,
            name: text.to_ascii_lowercase(),
            display: text.to_string(),
            range: self.document.node_range(name),
            full_range: self.document.node_range(whole),
            definition: true,
            scope: None,
            detail,
            documentation,
        });
    }

    fn push_node(&mut self, kind: SymbolKind, node: Node, definition: bool, scope: Option<Range>) {
        let text = self.document.node_text(node).to_string();
        self.push(kind, &text, node.byte_range(), None, definition, scope);
    }

    fn push(
        &mut self,
        kind: SymbolKind,
        name: &str,
        bytes: std::ops::Range<usize>,
        detail: Option<String>,
        definition: bool,
        scope: Option<Range>,
    ) {
        let range = self.document.range(bytes);
        self.occurrences.push(Occurrence {
            kind,
            name: name.to_ascii_lowercase(),
            display: name.to_string(),
            range,
            full_range: range,
            definition,
            scope,
            detail,
            documentation: None,
        });
    }
}

/// Returns the identifier in a field of a node, or nothing when the field has another kind of node.
fn identifier_field<'tree>(node: Node<'tree>, field: &str) -> Option<Node<'tree>> {
    node.child_by_field_name(field).filter(|child| child.kind() == "identifier")
}

/// Adds the names of the %LOCAL statements of a macro body, without entering nested macro definitions.
fn collect_locals(node: Node, document: &Document, locals: &mut HashSet<String>) {
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if child.kind() == "macro_definition" {
            continue;
        }
        if child.kind() == "macro_scope_statement"
            && child
                .child_by_field_name("scope")
                .is_some_and(|scope| document.node_text(scope).eq_ignore_ascii_case("%local"))
        {
            let mut names = child.walk();
            for name in child.children_by_field_name("name", &mut names) {
                locals.insert(document.node_text(name).to_ascii_lowercase());
            }
        }
        collect_locals(child, document, locals);
    }
}

/// Returns the bytes of the body of a macro definition, between the `;` of the %MACRO statement and `%MEND`.
fn body_range(definition: Node) -> std::ops::Range<usize> {
    let mut cursor = definition.walk();
    let children: Vec<Node> = definition.children(&mut cursor).collect();
    let start = children.iter().find(|child| child.kind() == ";").map_or(definition.start_byte(), Node::end_byte);
    let end = children
        .iter()
        .rev()
        .find(|child| child.kind().eq_ignore_ascii_case("%mend"))
        .map_or(definition.end_byte(), Node::start_byte);
    start..end.max(start)
}

/// Returns whether the lower-case body of a macro creates macro variables named by a parameter, with true for a target
/// that is `&p` alone and false for a target that adds text to it. A target is the name of `%LET` or `%GLOBAL`, a name
/// after `INTO :`, or a double-quoted string in the first argument of CALL SYMPUT, SYMPUTX or SYMPUTN. Such a string is
/// `&p` alone only when its closing quotation mark ends the argument. A parameter that a `%LOCAL` statement names as
/// `&p` alone creates nothing.
// shortcut: statements are split at every `;`, also in comments and strings. Walk the tree when the grammar parses
// PROC SQL and DATA steps inside macro bodies.
fn creates(body: &str, parameter: &str) -> Option<bool> {
    let is_name = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let starts_with_word =
        |text: &str, word: &str| text.strip_prefix(word).is_some_and(|rest| !rest.bytes().next().is_some_and(is_name));
    let reference = format!("&{parameter}");
    let mut found: Option<bool> = None;
    for (at, _) in body.match_indices(&reference) {
        let after = body.as_bytes().get(at + reference.len()).copied();
        if after.is_some_and(is_name) {
            continue;
        }
        let alone = after.is_none_or(|byte| byte.is_ascii_whitespace() || matches!(byte, b'=' | b';' | b'"'));
        let statement = body[body[..at].rfind(';').map_or(0, |end| end + 1)..at].trim_start();
        let before = statement.trim_end();
        let exact = if starts_with_word(statement, "%local") {
            if after.is_none_or(|byte| byte.is_ascii_whitespace() || byte == b';') {
                return None;
            }
            continue;
        } else if starts_with_word(statement, "%global")
            || before.ends_with("%let")
            || before.ends_with(':') && has_word(statement, "into")
        {
            alone
        } else if before.ends_with('"') {
            let Some(first) = symput_first_argument(statement) else { continue };
            // The closing quotation mark has to end the argument.
            let closes = after == Some(b'"') && body[at + reference.len() + 1..].trim_start().starts_with([',', ')']);
            closes && first
        } else {
            continue;
        };
        found = Some(found.unwrap_or(true) && exact);
    }
    found
}

/// Returns whether the end of a statement lies in the first argument of CALL SYMPUT, SYMPUTX or SYMPUTN, with true when
/// that argument is only the opening quotation mark so far.
fn symput_first_argument(statement: &str) -> Option<bool> {
    let at = statement.rfind("symput")?;
    let rest = statement[at + "symput".len()..].trim_start_matches(['x', 'n']).trim_start();
    let argument = rest.strip_prefix('(')?;
    let mut depth = 0;
    for byte in argument.bytes() {
        match byte {
            b'(' => depth += 1,
            b')' if depth == 0 => return None,
            b')' => depth -= 1,
            b',' if depth == 0 => return None,
            _ => {}
        }
    }
    Some(depth == 0 && argument.trim() == "\"")
}

/// Returns true when a text holds a word, a run of letters, digits and underscores, equal to a lower-case word
/// without letter case.
pub fn has_word(text: &str, word: &str) -> bool {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).any(|part| part.eq_ignore_ascii_case(word))
}

/// Returns true when the body of a macro can write a BY statement. That is so when the body holds the word `by` outside
/// comments and quoted strings, a `%INCLUDE`, a call of a macro that SAS does not supply outside comments and
/// single-quoted strings, or a statement that starts with `&` and is not an assignment such as `&name = ...;`. A body
/// with a quotation mark after `%` can write one too, because the macro processor reads such a mark as text only in
/// some places, so the strings of the body are not known.
fn can_write_by(body: &str) -> bool {
    if body.contains("%'") || body.contains("%\"") {
        return true;
    }
    let bytes = body.as_bytes();
    let find = |from: usize, what: &str| body[from..].find(what).map_or(body.len(), |index| from + index);
    let is_name = |byte: u8| byte.is_ascii_alphanumeric() || byte == b'_';
    let word_at = |at: usize| &body[at..at + bytes[at..].iter().take_while(|byte| is_name(**byte)).count()];
    // A call is `%` and a name that is not a macro function or statement of SAS.
    let calls = |at: usize| {
        let word = word_at(at + 1).to_ascii_lowercase();
        !word.is_empty() && (word == "inc" || word == "include" || !crate::builtins::is_sas_macro(&word))
    };
    let mut statement_start = true;
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        let next = bytes.get(at + 1).copied();
        if byte.is_ascii_whitespace() {
            at += 1;
        } else if byte == b'/' && next == Some(b'*') {
            at = (find(at + 2, "*/") + 2).min(body.len());
        } else if byte == b'%' && next == Some(b'*') || statement_start && byte == b'*' {
            at = (find(at, ";") + 1).min(body.len());
        } else if byte == b'\'' || byte == b'"' {
            at += 1;
            while at < bytes.len() {
                if bytes[at] == byte && bytes.get(at + 1) == Some(&byte) {
                    at += 2;
                } else if bytes[at] == byte {
                    at += 1;
                    break;
                } else if byte == b'"' && bytes[at] == b'%' && calls(at) {
                    return true;
                } else {
                    at += 1;
                }
            }
            statement_start = false;
        } else if statement_start && byte == b'&' {
            let name = at + bytes[at..].iter().take_while(|byte| **byte == b'&').count();
            let after = name + word_at(name).len();
            if !body[after..].trim_start().starts_with('=') {
                return true;
            }
            at = after;
            statement_start = false;
        } else if byte == b'%' && next.is_some_and(is_name) {
            if calls(at) {
                return true;
            }
            let word = word_at(at + 1);
            if word.eq_ignore_ascii_case("by") {
                return true;
            }
            at += 1 + word.len();
            // The action of `%THEN` and `%ELSE` is a statement of its own.
            statement_start = word.eq_ignore_ascii_case("then") || word.eq_ignore_ascii_case("else");
        } else if is_name(byte) {
            let word = word_at(at);
            if word.eq_ignore_ascii_case("by") {
                return true;
            }
            at += word.len();
            statement_start = false;
        } else {
            statement_start = byte == b';';
            at += body[at..].chars().next().map_or(1, char::len_utf8);
        }
    }
    false
}

/// Returns the format name of a format token, such as `$sex` for `$sex.` and `best` for `best12.`.
pub fn format_name(text: &str) -> String {
    let name = text.split('.').next().unwrap_or("");
    let name = name.trim_end_matches(|character: char| character.is_ascii_digit());
    if name.is_empty() || name == "$" || name.contains('&') { String::new() } else { name.to_string() }
}

/// Returns a text on one line with runs of white space replaced by one space.
pub fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Returns a text on one line, cut to 120 characters.
pub fn shorten(text: &str) -> String {
    let text = collapse(text);
    if text.chars().count() > 120 { format!("{}…", text.chars().take(119).collect::<String>()) } else { text }
}

/// Returns true for the functions whose first argument is an array name, DIM, HBOUND and LBOUND with or without a
/// dimension number.
fn is_array_function(name: &str) -> bool {
    ["dim", "hbound", "lbound"].iter().any(|prefix| {
        name.strip_prefix(prefix).is_some_and(|rest| rest.chars().all(|character| character.is_ascii_digit()))
    })
}

#[cfg(test)]
mod tests {
    use super::{SymbolKind, format_name};
    use crate::document::Document;
    use crate::language::Dialect;
    use crate::text::Encoding;
    use lsp_types::Url;

    fn document(text: &str) -> Document {
        Document::new(Url::parse("file:///a.sas").unwrap(), Dialect::Sas, 1, text.to_string(), Encoding::Utf16)
    }

    #[test]
    fn extracts_macros_and_scoped_macro_variables() {
        let document = document(
            "/* Prints a data set. */\n%macro show(ds, n=5);\n  %local i;\n  proc print data=&ds(obs=&n); run;\n%mend show;\n%let ds = sashelp.class;\n%show(&ds)\n",
        );
        let occurrences = &document.symbols.occurrences;
        let show = occurrences.iter().find(|o| o.kind == SymbolKind::Macro && o.definition).unwrap();
        assert_eq!(show.detail.as_deref(), Some("%show(ds, n=5)"));
        assert_eq!(show.documentation.as_deref(), Some("Prints a data set."));
        let calls = occurrences.iter().filter(|o| o.kind == SymbolKind::Macro && !o.definition).count();
        assert_eq!(calls, 2);
        let scoped: Vec<_> = occurrences.iter().filter(|o| o.name == "ds" && o.scope.is_some()).collect();
        assert_eq!(scoped.len(), 2);
        let global: Vec<_> = occurrences.iter().filter(|o| o.name == "ds" && o.scope.is_none()).collect();
        assert_eq!(global.len(), 2);
    }

    #[test]
    fn extracts_datasets_formats_arrays_and_labels() {
        let document = document(
            "proc format; value $sex 'F'='Female'; run;\ndata out.b; set a; array v{3} x1-x3; v(1) = 1; format s $sex.; goto done; done: run;\nproc sort data=out.b out=c; by x; run;\n",
        );
        let occurrences = &document.symbols.occurrences;
        let find = |kind, name: &str, definition| {
            occurrences.iter().filter(|o| o.kind == kind && o.name == name && o.definition == definition).count()
        };
        assert_eq!(find(SymbolKind::Dataset, "out.b", true), 1);
        assert_eq!(find(SymbolKind::Dataset, "out.b", false), 1);
        assert_eq!(find(SymbolKind::Dataset, "work.a", false), 1);
        assert_eq!(find(SymbolKind::Dataset, "work.c", true), 1);
        assert_eq!(find(SymbolKind::Format, "$sex", true), 1);
        assert_eq!(find(SymbolKind::Format, "$sex", false), 1);
        assert_eq!(find(SymbolKind::Array, "v", true), 1);
        assert_eq!(find(SymbolKind::Array, "v", false), 1);
        assert_eq!(find(SymbolKind::Label, "done", true), 1);
        assert_eq!(find(SymbolKind::Label, "done", false), 1);
    }

    #[test]
    fn records_array_names_in_dim_hbound_and_lbound() {
        let text =
            "data a;\n  array v{3} x1-x3;\n  do i = 1 to dim(v);\n    v{i} = hbound2(v) + lbound(w);\n  end;\nrun;\n";
        let document = document(text);
        let arrays = document.symbols.occurrences.iter().filter(|occurrence| occurrence.kind == SymbolKind::Array);
        let names: Vec<(&str, u32)> =
            arrays.map(|occurrence| (occurrence.name.as_str(), occurrence.range.start.line)).collect();
        assert_eq!(names, [("v", 1), ("v", 2), ("v", 3), ("v", 3), ("w", 3)]);
    }

    #[test]
    fn extracts_macro_variables_of_symput_symget_and_into() {
        let document = document(
            "data _null_; call symputx('total', n); x = symget(\"total\"); run;\nproc sql noprint; select a into :first - :third from t; quit;\n%put &total &first &second;\n",
        );
        let symbols = &document.symbols;
        let count = |name: &str, definition: bool| {
            symbols.named(SymbolKind::MacroVariable, name).filter(|o| o.definition == definition).count()
        };
        assert_eq!(count("total", true), 1);
        assert_eq!(count("total", false), 2);
        assert_eq!(count("first", true), 1);
        assert_eq!(count("third", true), 1);
        let total = symbols.named(SymbolKind::MacroVariable, "total").find(|o| o.definition).unwrap();
        assert_eq!((total.range.start.character, total.range.end.character), (27, 32));
        assert!(symbols.implied_macro_variables.is_empty());
        assert!(!symbols.dynamic_macro_variables);
        let numbered = super::extract(&self::document("proc sql; select a into :v1 - :v4 from t; quit;\n"));
        assert_eq!(numbered.implied_macro_variables, ["v2", "v3"]);
    }

    #[test]
    fn strips_widths_from_format_names() {
        assert_eq!(format_name("best12."), "best");
        assert_eq!(format_name("$char10."), "$char");
        assert_eq!(format_name("8.2"), "");
        assert_eq!(format_name("$sex."), "$sex");
    }
}
