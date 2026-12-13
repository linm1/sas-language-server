//! The definitions and references of the methods, packages, threads, functions, tables and variables of DS2 and
//! CASL programs.

use std::collections::{HashMap, HashSet};

use lsp_types::Range;
use tree_sitter::{Node, Tree};

use super::{Occurrence, SymbolKind, shorten};
use crate::document::Document;
use crate::language::Dialect;

/// A range and the variable names that are declared in it.
struct Scope {
    range: Range,
    names: HashSet<String>,
}

/// Walks a DS2 or CASL tree whose text starts at a byte offset of a document and records the occurrences.
struct ProgramExtractor<'extract> {
    document: &'extract Document,
    text: &'extract str,
    offset: usize,
    dialect: Dialect,
    occurrences: &'extract mut Vec<Occurrence>,
    /// The scopes around the current node. The first one is the whole program text.
    scopes: Vec<Scope>,
    /// The package of each package instance variable of the current DS2 program.
    instances: HashMap<String, String>,
    /// The method names of the current DS2 program.
    methods: HashSet<String>,
    /// The lower-case name of the current DS2 package, inside a package program.
    package: Option<String>,
    /// The range of the current DS2 program.
    program: Option<Range>,
}

/// Appends the occurrences of a DS2 or CASL tree whose text starts at a byte offset of the document.
pub fn extract(
    document: &Document,
    dialect: Dialect,
    tree: &Tree,
    text: &str,
    offset: usize,
    occurrences: &mut Vec<Occurrence>,
) {
    if dialect == Dialect::Sas {
        return;
    }
    let root = tree.root_node();
    let mut extractor = ProgramExtractor {
        document,
        text,
        offset,
        dialect,
        occurrences,
        scopes: Vec::new(),
        instances: HashMap::new(),
        methods: HashSet::new(),
        package: None,
        program: None,
    };
    let range = extractor.range(root);
    extractor.scopes.push(Scope { range, names: HashSet::new() });
    extractor.visit(root);
}

impl ProgramExtractor<'_> {
    fn range(&self, node: Node) -> Range {
        self.document.range(self.offset + node.start_byte()..self.offset + node.end_byte())
    }

    fn node_text(&self, node: Node) -> &str {
        &self.text[node.byte_range()]
    }

    fn visit(&mut self, node: Node) {
        let entered = match self.dialect {
            Dialect::Ds2 => self.enter_ds2(node),
            Dialect::Casl => self.enter_casl(node),
            Dialect::Sas => false,
        };
        let mut cursor = node.walk();
        if cursor.goto_first_child() {
            loop {
                let child = cursor.node();
                let field = cursor.field_name();
                if child.kind() == "identifier" {
                    match self.dialect {
                        Dialect::Ds2 => self.ds2_identifier(node, child, field),
                        Dialect::Casl => self.casl_identifier(node, child, field),
                        Dialect::Sas => {}
                    }
                } else if !child.is_error() {
                    self.visit(child);
                }
                if !cursor.goto_next_sibling() {
                    break;
                }
            }
        }
        if entered {
            self.scopes.pop();
            if matches!(node.kind(), "data_program" | "thread_program" | "package_program") {
                self.instances.clear();
                self.methods.clear();
                self.package = None;
                self.program = None;
            }
        }
    }

    /// Records the definitions of a DS2 node and returns true when the node opens a scope.
    fn enter_ds2(&mut self, node: Node) -> bool {
        match node.kind() {
            "data_program" | "thread_program" | "package_program" => {
                let range = self.range(node);
                self.program = Some(range);
                let mut names = HashSet::new();
                let mut cursor = node.walk();
                for child in node.children_by_field_name("body", &mut cursor) {
                    match child.kind() {
                        "declare_statement" => names.extend(self.declared(child)),
                        "method_definition" => {
                            if let Some(name) = child.child_by_field_name("name") {
                                self.methods.insert(self.node_text(name).to_ascii_lowercase());
                            }
                        }
                        _ => {}
                    }
                }
                self.collect_instances(node);
                if let Some(name) = node.child_by_field_name("name").filter(|name| name.kind() == "identifier") {
                    let detail = Some(shorten(self.node_text(node).split(';').next().unwrap_or("")));
                    match node.kind() {
                        "package_program" => {
                            self.package = Some(self.node_text(name).to_ascii_lowercase());
                            self.push(SymbolKind::Package, name, None, true, None, detail, node);
                        }
                        "thread_program" => self.push(SymbolKind::Thread, name, None, true, None, detail, node),
                        _ => {
                            let member = self.node_text(name).to_ascii_lowercase();
                            if member != "_null_" {
                                self.push(
                                    SymbolKind::Dataset,
                                    name,
                                    Some(format!("work.{member}")),
                                    true,
                                    None,
                                    detail,
                                    node,
                                );
                            }
                        }
                    }
                }
                self.scopes.push(Scope { range, names });
                true
            }
            "method_definition" => {
                let mut names = HashSet::new();
                if let Some(parameters) = node.child_by_field_name("parameters") {
                    let mut cursor = parameters.walk();
                    for parameter in parameters.named_children(&mut cursor) {
                        if let Some(name) = parameter.child_by_field_name("name") {
                            names.insert(self.node_text(name).to_ascii_lowercase());
                        }
                    }
                }
                let mut stack = vec![node];
                while let Some(current) = stack.pop() {
                    if current.kind() == "declare_statement" {
                        names.extend(self.declared(current));
                    }
                    let mut cursor = current.walk();
                    stack.extend(current.named_children(&mut cursor));
                }
                if let Some(name) = node.child_by_field_name("name").filter(|name| name.kind() == "identifier") {
                    let (key, scope) = self.method_key(self.node_text(name));
                    let header = shorten(self.node_text(node).split(';').next().unwrap_or(""));
                    self.push(SymbolKind::Method, name, Some(key), true, scope, Some(header), node);
                }
                let range = self.range(node);
                self.scopes.push(Scope { range, names });
                true
            }
            "qualified_name" => {
                let parent = node.parent().map(|parent| parent.kind());
                if matches!(parent, Some("table_reference" | "output_statement" | "set_statement")) {
                    let mut cursor = node.walk();
                    let parts: Vec<Node> = node.named_children(&mut cursor).collect();
                    if let [library, member] = parts[..]
                        && library.kind() == "identifier"
                        && member.kind() == "identifier"
                    {
                        let key = format!(
                            "{}.{}",
                            self.node_text(library).to_ascii_lowercase(),
                            self.node_text(member).to_ascii_lowercase()
                        );
                        self.push(SymbolKind::Library, library, None, false, None, None, library);
                        self.push(SymbolKind::Dataset, member, Some(key), false, None, None, member);
                    }
                }
                false
            }
            _ => false,
        }
    }

    /// Returns the lower-case names that a DS2 declare statement declares.
    fn declared(&self, statement: Node) -> Vec<String> {
        let mut cursor = statement.walk();
        statement
            .children_by_field_name("name", &mut cursor)
            .map(|name| self.node_text(name).to_ascii_lowercase())
            .collect()
    }

    /// Records the package of each package instance that a DS2 program declares.
    fn collect_instances(&mut self, program: Node) {
        let mut stack = vec![program];
        while let Some(current) = stack.pop() {
            if current.kind() == "declare_statement"
                && let Some(package) = current.child_by_field_name("package")
            {
                let package = self.node_text(package).to_ascii_lowercase();
                for name in self.declared(current) {
                    self.instances.insert(name, package.clone());
                }
            }
            let mut cursor = current.walk();
            stack.extend(current.named_children(&mut cursor));
        }
    }

    /// Returns the key and scope of a method name. A package method is global and its key includes the package name.
    fn method_key(&self, name: &str) -> (String, Option<Range>) {
        let name = name.to_ascii_lowercase();
        match &self.package {
            Some(package) => (format!("{package}.{name}"), None),
            None => (name, self.program),
        }
    }

    /// Returns the range of the innermost scope that declares a name, or the range of the program for an undeclared
    /// name.
    fn variable_scope(&self, name: &str) -> Range {
        self.scopes
            .iter()
            .rev()
            .find(|scope| scope.names.contains(name))
            .or_else(|| self.scopes.get(1))
            .or(self.scopes.first())
            .map(|scope| scope.range)
            .expect("the program scope is always present")
    }

    fn ds2_identifier(&mut self, parent: Node, node: Node, field: Option<&str>) {
        let name = self.node_text(node).to_ascii_lowercase();
        match (parent.kind(), field) {
            ("data_program" | "thread_program" | "package_program" | "method_definition", Some("name")) => {}
            ("declare_statement" | "new_expression", Some("package")) => {
                self.push(SymbolKind::Package, node, None, false, None, None, node)
            }
            ("declare_statement", Some("thread")) => self.push(SymbolKind::Thread, node, None, false, None, None, node),
            ("declare_statement", Some("name")) => {
                let scope = self.scopes.last().map(|scope| scope.range);
                let detail = Some(shorten(self.node_text(parent)));
                self.push(SymbolKind::Variable, node, None, true, scope, detail, parent);
            }
            ("parameter", Some("name")) => {
                let scope = self.scopes.last().map(|scope| scope.range);
                let detail = Some(format!("parameter {}", shorten(self.node_text(parent))));
                self.push(SymbolKind::Variable, node, None, true, scope, detail, parent);
            }
            ("call_expression", Some("function")) => {
                if self.methods.contains(&name) {
                    let (key, scope) = self.method_key(&name);
                    self.push(SymbolKind::Method, node, Some(key), false, scope, None, node);
                }
            }
            ("member_expression", Some("member")) => {
                let object =
                    parent.child_by_field_name("object").map(|object| self.node_text(object).to_ascii_lowercase());
                let called = parent.parent().is_some_and(|call| {
                    call.kind() == "call_expression" && call.child_by_field_name("function") == Some(parent)
                });
                if let Some(package) = object.and_then(|object| self.instances.get(&object)).filter(|_| called) {
                    let key = format!("{package}.{name}");
                    self.push(SymbolKind::Method, node, Some(key), false, None, None, node);
                }
            }
            ("table_reference", Some("name")) | ("output_statement", Some("table")) => {
                self.push(SymbolKind::Dataset, node, Some(format!("work.{name}")), false, None, None, node)
            }
            (
                "option" | "type" | "format" | "having_clause" | "qualified_name" | "goto_statement"
                | "labeled_statement",
                _,
            )
            | ("generic_statement", Some("name")) => {}
            _ => {
                let scope = self.variable_scope(&name);
                self.push(SymbolKind::Variable, node, None, false, Some(scope), None, node);
            }
        }
    }

    /// Records the definitions of a CASL node and returns true when the node opens a scope.
    fn enter_casl(&mut self, node: Node) -> bool {
        if node.kind() != "function_definition" {
            return false;
        }
        let mut names = HashSet::new();
        if let Some(parameters) = node.child_by_field_name("parameters") {
            let mut cursor = parameters.walk();
            for parameter in parameters.children_by_field_name("parameter", &mut cursor) {
                names.insert(self.node_text(parameter).to_ascii_lowercase());
            }
        }
        let mut stack = vec![node];
        while let Some(current) = stack.pop() {
            if current.kind() == "assignment_statement"
                && let Some(left) = current.child_by_field_name("left").filter(|left| left.kind() == "identifier")
            {
                names.insert(self.node_text(left).to_ascii_lowercase());
            }
            let mut cursor = current.walk();
            stack.extend(current.named_children(&mut cursor));
        }
        if let Some(name) = node.child_by_field_name("name").filter(|name| name.kind() == "identifier") {
            let header = shorten(self.node_text(node).split(';').next().unwrap_or(""));
            let documentation = leading_comment(self.text, node);
            self.push(SymbolKind::CaslFunction, name, None, true, None, Some(header), node);
            if let Some(last) = self.occurrences.last_mut() {
                last.documentation = documentation;
            }
        }
        let range = self.range(node);
        self.scopes.push(Scope { range, names });
        true
    }

    fn casl_identifier(&mut self, parent: Node, node: Node, field: Option<&str>) {
        let name = self.node_text(node).to_ascii_lowercase();
        let definition = match (parent.kind(), field) {
            ("function_definition", Some("name")) => return,
            ("call_expression", Some("function")) => {
                self.push(SymbolKind::CaslFunction, node, None, false, None, None, node);
                return;
            }
            ("action_name", _)
            | ("member_expression", Some("member"))
            | ("pair", Some("name"))
            | ("parameter", Some("name"))
            | ("generic_statement", Some("name"))
            | ("saveresult_statement", Some("flag")) => return,
            ("parameter", Some("value")) => {
                let key = parent.child_by_field_name("name").map(|key| self.node_text(key).to_ascii_lowercase());
                let option = parent.parent().is_some_and(|statement| statement.kind() == "action_statement");
                option && matches!(key.as_deref(), Some("result" | "status"))
            }
            ("function_parameters", Some("parameter"))
            | ("source_block", Some("name"))
            | ("assignment_statement", Some("left"))
            | ("do_statement", Some("variable")) => true,
            _ => false,
        };
        let scope = self.variable_scope(&name);
        let detail = definition.then(|| shorten(self.node_text(parent).lines().next().unwrap_or("")));
        self.push(SymbolKind::Variable, node, None, definition, Some(scope), detail, parent);
    }

    /// Appends an occurrence of a name node. The key is the lower-case text of the node unless one is given.
    #[allow(clippy::too_many_arguments)]
    fn push(
        &mut self,
        kind: SymbolKind,
        node: Node,
        key: Option<String>,
        definition: bool,
        scope: Option<Range>,
        detail: Option<String>,
        whole: Node,
    ) {
        let display = self.node_text(node).to_string();
        self.occurrences.push(Occurrence {
            kind,
            name: key.unwrap_or_else(|| display.to_ascii_lowercase()),
            display,
            range: self.range(node),
            full_range: if definition { self.range(whole) } else { self.range(node) },
            definition,
            scope,
            detail,
            documentation: None,
        });
    }
}

/// Returns the text of the comment that ends on the line before a node.
fn leading_comment(text: &str, node: Node) -> Option<String> {
    let previous = node.prev_sibling()?;
    if previous.kind() != "comment" || previous.end_position().row + 1 < node.start_position().row {
        return None;
    }
    let comment = &text[previous.byte_range()];
    let comment = comment.trim_start_matches("/*").trim_end_matches("*/").trim_start_matches('*').trim_end_matches(';');
    let lines: Vec<&str> = comment.lines().map(|line| line.trim().trim_start_matches('*').trim()).collect();
    let joined = lines.join("\n").trim().to_string();
    (!joined.is_empty()).then_some(joined)
}

#[cfg(test)]
mod tests {
    use crate::analysis::SymbolKind;
    use crate::document::Document;
    use crate::language::Dialect;
    use crate::text::Encoding;
    use lsp_types::Url;

    fn count(document: &Document, kind: SymbolKind, name: &str, definition: bool) -> usize {
        document.symbols.named(kind, name).filter(|occurrence| occurrence.definition == definition).count()
    }

    #[test]
    fn extracts_ds2_packages_methods_and_variables() {
        let text = "package pkg;\n  method add(double x) returns double;\n    return x + 1;\n  end;\nendpackage;\ndata out;\n  dcl package pkg p();\n  dcl double z;\n  method init(); z = p.add(1); end;\n  method run(); set src; z = twice(z); end;\n  method twice(double v) returns double; return v * 2; end;\nenddata;\nrun;\n";
        let document =
            Document::new(Url::parse("file:///a.ds2").unwrap(), Dialect::Ds2, 1, text.to_string(), Encoding::Utf16);
        assert_eq!(count(&document, SymbolKind::Package, "pkg", true), 1);
        assert_eq!(count(&document, SymbolKind::Package, "pkg", false), 1);
        assert_eq!(count(&document, SymbolKind::Method, "pkg.add", true), 1);
        assert_eq!(count(&document, SymbolKind::Method, "pkg.add", false), 1);
        assert_eq!(count(&document, SymbolKind::Method, "twice", false), 1);
        assert_eq!(count(&document, SymbolKind::Variable, "z", true), 1);
        assert_eq!(count(&document, SymbolKind::Variable, "z", false), 3);
        assert_eq!(count(&document, SymbolKind::Variable, "x", false), 1);
        assert_eq!(count(&document, SymbolKind::Dataset, "work.out", true), 1);
        assert_eq!(count(&document, SymbolKind::Dataset, "work.src", false), 1);
        let z =
            document.symbols.named(SymbolKind::Variable, "z").map(|occurrence| occurrence.scope).collect::<Vec<_>>();
        assert!(z.windows(2).all(|pair| pair[0] == pair[1]));
    }

    #[test]
    fn extracts_casl_functions_and_variables() {
        let text = "/* Multiplies two numbers. */\nfunction times(a, b);\n  c = a * b;\n  return c;\nend;\nc = times(2, 3);\nprint c;\ntable.tableInfo result=r / caslib='x';\nprint r;\n";
        let document =
            Document::new(Url::parse("file:///a.casl").unwrap(), Dialect::Casl, 1, text.to_string(), Encoding::Utf16);
        assert_eq!(count(&document, SymbolKind::CaslFunction, "times", true), 1);
        assert_eq!(count(&document, SymbolKind::CaslFunction, "times", false), 1);
        let function = document.symbols.named(SymbolKind::CaslFunction, "times").find(|o| o.definition).unwrap();
        assert_eq!(function.documentation.as_deref(), Some("Multiplies two numbers."));
        let scopes: Vec<_> = document.symbols.named(SymbolKind::Variable, "c").map(|o| o.scope).collect();
        assert_eq!(scopes.len(), 4);
        assert_eq!(scopes[0], scopes[1]);
        assert_ne!(scopes[0], scopes[2]);
        assert_eq!(count(&document, SymbolKind::Variable, "r", true), 1);
        assert_eq!(count(&document, SymbolKind::Variable, "r", false), 1);
    }

    #[test]
    fn extracts_programs_inside_proc_ds2() {
        let text =
            "proc ds2;\n  data out;\n    dcl double z;\n    method run(); z = 1; end;\n  enddata;\nrun;\nquit;\n";
        let document =
            Document::new(Url::parse("file:///a.sas").unwrap(), Dialect::Sas, 1, text.to_string(), Encoding::Utf16);
        let z: Vec<_> = document.symbols.named(SymbolKind::Variable, "z").collect();
        assert_eq!(z.len(), 2);
        assert_eq!(z[0].range.start.line, 2);
    }
}
