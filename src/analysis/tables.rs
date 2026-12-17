//! The variables of the data sets that DATA steps, PROC SQL CREATE TABLE statements and PROC SORT create.

use std::collections::HashSet;

use lsp_types::Range;
use tree_sitter::Node;

use crate::document::Document;

/// The KEEP, DROP and RENAME lists that apply to the variables of a data set.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    /// The lower-case names to keep, or nothing to keep every variable.
    pub keep: Option<HashSet<String>>,
    /// The lower-case names to drop.
    pub drop: HashSet<String>,
    /// The lower-case old name and the new name as written.
    pub rename: Vec<(String, String)>,
}

impl Filter {
    fn is_empty(&self) -> bool {
        self.keep.is_none() && self.drop.is_empty() && self.rename.is_empty()
    }

    /// Applies the lists to variable names.
    pub fn apply(&self, columns: Vec<String>) -> Vec<String> {
        columns
            .into_iter()
            .filter(|column| {
                let lower = column.to_ascii_lowercase();
                self.keep.as_ref().is_none_or(|keep| keep.contains(&lower)) && !self.drop.contains(&lower)
            })
            .map(|column| {
                let lower = column.to_ascii_lowercase();
                self.rename.iter().find(|(old, _)| *old == lower).map(|(_, new)| new.clone()).unwrap_or(column)
            })
            .collect()
    }
}

/// A data set that a step reads, with the data set options of the reference.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// The lower-case two-level name.
    pub name: String,
    pub filter: Filter,
}

/// A data set that a file creates.
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    /// The lower-case two-level name.
    pub name: String,
    /// The range of the data set name in the step that creates it.
    pub range: Range,
    /// The variables that the step itself creates, as written.
    pub columns: Vec<String>,
    /// The data sets whose variables the data set receives.
    pub sources: Vec<Source>,
    /// The lists that apply to the variables, in order.
    pub filters: Vec<Filter>,
    /// The lower-case names that occur anywhere in the step or query that creates the data set.
    pub names: HashSet<String>,
    /// True when the step or query generates no statements and reads only data sets with plain names, so that its
    /// variables are among `names` and the variables of `sources`.
    pub complete: bool,
}

/// Returns the data sets that a SAS document creates.
pub fn extract(document: &Document) -> Vec<Table> {
    let mut tables = Vec::new();
    let mut stack = vec![document.tree.root_node()];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "data_step" => data_step(document, node, &mut tables),
            "create_table_statement" => create_table(document, node, &mut tables),
            "proc_step" => proc_sort(document, node, &mut tables),
            _ => {}
        }
        let mut cursor = node.walk();
        stack.extend(node.named_children(&mut cursor));
    }
    tables.sort_by_key(|table| table.range.start);
    tables
}

/// Returns the lower-case two-level name of a `dataset` node, or nothing for a name with macro references or a
/// special name such as `_null_`.
pub fn dataset_key(document: &Document, dataset: Node) -> Option<String> {
    let name = dataset.child_by_field_name("name")?;
    let member = name.child_by_field_name("member").filter(|member| member.kind() == "identifier")?;
    let library = match name.child_by_field_name("library") {
        Some(library) if library.kind() == "identifier" => document.node_text(library).to_ascii_lowercase(),
        Some(_) => return None,
        None => "work".to_string(),
    };
    let member = document.node_text(member).to_ascii_lowercase();
    if matches!(member.as_str(), "_null_" | "_data_" | "_last_") {
        return None;
    }
    Some(format!("{library}.{member}"))
}

/// Returns the KEEP=, DROP= and RENAME= options of a `dataset` node.
fn dataset_filter(document: &Document, dataset: Node) -> Filter {
    let mut filter = Filter::default();
    let Some(options) = dataset.child_by_field_name("options") else { return filter };
    let mut cursor = options.walk();
    for option in options.named_children(&mut cursor).filter(|option| option.kind() == "dataset_option") {
        let name = option.child_by_field_name("name").map(|name| document.node_text(name).to_ascii_lowercase());
        let mut values = option.walk();
        let values: Vec<Node> = option.children_by_field_name("value", &mut values).collect();
        match name.as_deref() {
            Some("keep") => {
                let names = values.iter().flat_map(|value| names(document, *value)).collect::<Vec<_>>();
                filter
                    .keep
                    .get_or_insert_with(HashSet::new)
                    .extend(names.into_iter().map(|name| name.to_ascii_lowercase()));
            }
            Some("drop") => filter
                .drop
                .extend(values.iter().flat_map(|value| names(document, *value)).map(|name| name.to_ascii_lowercase())),
            Some("rename") => {
                let mut stack: Vec<Node> = vec![option];
                while let Some(current) = stack.pop() {
                    if current.kind() == "rename_pair" {
                        filter.rename.extend(rename_pair(document, current));
                    }
                    let mut cursor = current.walk();
                    stack.extend(current.named_children(&mut cursor));
                }
            }
            _ => {}
        }
    }
    filter
}

fn rename_pair(document: &Document, pair: Node) -> Option<(String, String)> {
    let old = pair.child_by_field_name("old").filter(|old| old.kind() == "identifier")?;
    let new = pair.child_by_field_name("new").filter(|new| new.kind() == "identifier")?;
    Some((document.node_text(old).to_ascii_lowercase(), document.node_text(new).to_string()))
}

/// Returns the variable names of a variable list or identifier, with ranges such as `x1-x3` expanded.
fn names(document: &Document, node: Node) -> Vec<String> {
    match node.kind() {
        "identifier" => vec![document.node_text(node).to_string()],
        "variable_range" => {
            let start = node.child_by_field_name("start").map(|start| document.node_text(start));
            let end = node.child_by_field_name("end").map(|end| document.node_text(end));
            match (start, end) {
                (Some(start), Some(end)) => numbered(start, end),
                _ => Vec::new(),
            }
        }
        "variable_list" => {
            let mut cursor = node.walk();
            node.named_children(&mut cursor).flat_map(|child| names(document, child)).collect()
        }
        _ => Vec::new(),
    }
}

/// Returns the names of a numbered range such as `x1` to `x3`, or the two ends when they do not form one.
fn numbered(start: &str, end: &str) -> Vec<String> {
    let split = |text: &str| {
        let digits = text.len() - text.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        let (prefix, number) = text.split_at(text.len() - digits);
        number.parse::<u32>().ok().map(|number| (prefix.to_string(), number))
    };
    match (split(start), split(end)) {
        (Some((prefix, from)), Some((end_prefix, to)))
            if prefix.eq_ignore_ascii_case(&end_prefix) && from <= to && to - from < 1000 =>
        {
            (from..=to).map(|number| format!("{prefix}{number}")).collect()
        }
        _ => vec![start.to_string(), end.to_string()],
    }
}

/// Records the output data sets of a DATA step with the variables that the step creates and reads.
fn data_step(document: &Document, step: Node, tables: &mut Vec<Table>) {
    let Some(statement) = step.named_child(0).filter(|child| child.kind() == "data_statement") else { return };
    let mut columns = Vec::new();
    let mut sources = Vec::new();
    let mut filter = Filter::default();
    let (occurring, mut complete) = occurring_names(document, step);
    let mut stack = vec![step];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "assignment_statement" | "sum_statement" => {
                if let Some(left) = node.child_by_field_name("left").filter(|left| left.kind() == "identifier") {
                    columns.push(document.node_text(left).to_string());
                }
            }
            "input_statement" | "retain_statement" => {
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor) {
                    columns.extend(names(document, child));
                }
            }
            "length_specification" => {
                if let Some(variables) = node.child_by_field_name("variables") {
                    columns.extend(names(document, variables));
                }
            }
            "array_statement" => {
                if let Some(elements) = node.child_by_field_name("elements") {
                    columns.extend(names(document, elements));
                }
            }
            "do_statement" => {
                if let Some(variable) = node.child_by_field_name("variable").filter(|v| v.kind() == "identifier") {
                    columns.push(document.node_text(variable).to_string());
                }
            }
            "set_statement" | "merge_statement" | "update_statement" | "modify_statement" => {
                let mut cursor = node.walk();
                for dataset in node.children_by_field_name("dataset", &mut cursor) {
                    match dataset_key(document, dataset) {
                        Some(name) => sources.push(Source { name, filter: dataset_filter(document, dataset) }),
                        None => complete = false,
                    }
                }
            }
            "keep_statement" => {
                if let Some(variables) = node.child_by_field_name("variables") {
                    let keep = filter.keep.get_or_insert_with(HashSet::new);
                    keep.extend(names(document, variables).into_iter().map(|name| name.to_ascii_lowercase()));
                }
            }
            "drop_statement" => {
                if let Some(variables) = node.child_by_field_name("variables") {
                    filter.drop.extend(names(document, variables).into_iter().map(|name| name.to_ascii_lowercase()));
                }
            }
            "rename_statement" => {
                let mut cursor = node.walk();
                for pair in node.named_children(&mut cursor).filter(|pair| pair.kind() == "rename_pair") {
                    filter.rename.extend(rename_pair(document, pair));
                }
            }
            "data_statement" if node != statement => continue,
            _ => {}
        }
        let mut cursor = node.walk();
        let children: Vec<Node> = node.named_children(&mut cursor).collect();
        stack.extend(children.into_iter().rev());
    }
    let mut cursor = statement.walk();
    for dataset in statement.children_by_field_name("dataset", &mut cursor) {
        let Some(name) = dataset_key(document, dataset) else { continue };
        let mut filters = Vec::new();
        if !filter.is_empty() {
            filters.push(filter.clone());
        }
        let options = dataset_filter(document, dataset);
        if !options.is_empty() {
            filters.push(options);
        }
        let range = document.node_range(dataset.child_by_field_name("name").unwrap_or(dataset));
        tables.push(Table {
            name,
            range,
            columns: unique(columns.clone()),
            sources: sources.clone(),
            filters,
            names: occurring.clone(),
            complete,
        });
    }
}

/// Records the table of a CREATE TABLE ... AS SELECT statement with the columns of its select list.
fn create_table(document: &Document, statement: Node, tables: &mut Vec<Table>) {
    let Some(target) = statement.child_by_field_name("name") else { return };
    let Some(name) = dataset_key(document, target) else { return };
    let Some(query) = statement.child_by_field_name("query") else { return };
    let mut specification = None;
    let mut stack = vec![query];
    while let Some(node) = stack.pop() {
        if node.kind() == "query_specification" {
            specification = Some(node);
            break;
        }
        let mut cursor = node.walk();
        stack.extend(node.named_children(&mut cursor));
    }
    let Some(specification) = specification else { return };
    let mut from = Vec::new();
    let (names, mut complete) = occurring_names(document, statement);
    let mut stack = vec![specification];
    while let Some(node) = stack.pop() {
        if node.kind() == "table_primary" {
            let table = node.child_by_field_name("table").filter(|table| table.kind() == "dataset");
            // A subquery or a name with a macro reference reads variables that the index does not know.
            let Some(key) = table.and_then(|dataset| dataset_key(document, dataset)) else {
                complete = false;
                continue;
            };
            let member = key.split_once('.').map(|(_, member)| member.to_string()).unwrap_or_default();
            let alias = node.child_by_field_name("alias").map(|alias| document.node_text(alias).to_ascii_lowercase());
            from.push((key, alias.unwrap_or(member)));
        }
        if node.kind() == "query_expression" && node != query {
            continue;
        }
        let mut cursor = node.walk();
        stack.extend(node.named_children(&mut cursor));
    }
    let mut columns = Vec::new();
    let mut sources = Vec::new();
    let mut cursor = specification.walk();
    for item in specification.children_by_field_name("column", &mut cursor) {
        if let Some(alias) = item.child_by_field_name("alias") {
            columns.push(document.node_text(alias).to_string());
            continue;
        }
        let Some(value) = item.child_by_field_name("value") else { continue };
        match value.kind() {
            "identifier" => columns.push(document.node_text(value).to_string()),
            "column_reference" => {
                if let Some(column) = value.child_by_field_name("column") {
                    columns.push(document.node_text(column).to_string());
                }
            }
            "all_columns" => {
                let table =
                    value.child_by_field_name("table").map(|table| document.node_text(table).to_ascii_lowercase());
                for (key, alias) in &from {
                    if table.as_ref().is_none_or(|table| table == alias) {
                        sources.push(Source { name: key.clone(), filter: Filter::default() });
                    }
                }
            }
            _ => {}
        }
    }
    let range = document.node_range(target.child_by_field_name("name").unwrap_or(target));
    tables.push(Table { name, range, columns: unique(columns), sources, filters: Vec::new(), names, complete });
}

/// Records the output data set of a PROC SORT step with OUT=, which has the variables of the DATA= data set.
fn proc_sort(document: &Document, step: Node, tables: &mut Vec<Table>) {
    let mut cursor = step.walk();
    let Some(statement) = step.named_children(&mut cursor).find(|child| child.kind() == "proc_statement") else {
        return;
    };
    let is_sort =
        statement.child_by_field_name("name").is_some_and(|name| document.node_text(name).eq_ignore_ascii_case("sort"));
    if !is_sort {
        return;
    }
    let mut input = None;
    let mut output = None;
    let mut cursor = statement.walk();
    for option in statement.named_children(&mut cursor).filter(|option| option.kind() == "option") {
        let text = document.node_text(option);
        let name = text.split('=').next().unwrap_or("").trim().to_ascii_lowercase();
        let Some(dataset) = option.child_by_field_name("value").filter(|value| value.kind() == "dataset") else {
            continue;
        };
        match name.as_str() {
            "data" => input = dataset_key(document, dataset).map(|key| (key, dataset_filter(document, dataset))),
            "out" => {
                output = dataset_key(document, dataset).map(|key| (key, dataset, dataset_filter(document, dataset)))
            }
            _ => {}
        }
    }
    if let (Some((source, source_filter)), Some((name, dataset, filter))) = (input, output) {
        let range = document.node_range(dataset.child_by_field_name("name").unwrap_or(dataset));
        let filters = if filter.is_empty() { Vec::new() } else { vec![filter] };
        let (names, complete) = occurring_names(document, step);
        tables.push(Table {
            name,
            range,
            columns: Vec::new(),
            sources: vec![Source { name: source, filter: source_filter }],
            filters,
            names,
            complete,
        });
    }
}

/// Returns the lower-case names of the identifiers of a step or query, and false when it holds a macro call statement,
/// `%IF`, `%DO`, `%INCLUDE` or a statement that starts with `&` or `%`, which can generate statements.
fn occurring_names(document: &Document, node: Node) -> (HashSet<String>, bool) {
    let mut names = HashSet::new();
    let mut complete = true;
    let mut stack = vec![node];
    while let Some(node) = stack.pop() {
        match node.kind() {
            "identifier" => {
                names.insert(document.node_text(node).to_ascii_lowercase());
            }
            "macro_call_statement" | "macro_if_statement" | "macro_do_statement" | "include_statement" => {
                complete = false
            }
            kind if kind.ends_with("_statement") && document.node_text(node).starts_with(['&', '%']) => {
                complete = false
            }
            _ => {}
        }
        let mut cursor = node.walk();
        stack.extend(node.children(&mut cursor));
    }
    (names, complete)
}

/// Removes repeated names, ignoring letter case and keeping the first spelling.
pub fn unique(columns: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    columns.into_iter().filter(|column| seen.insert(column.to_ascii_lowercase())).collect()
}

#[cfg(test)]
mod tests {
    use crate::document::Document;
    use crate::language::Dialect;
    use crate::text::Encoding;
    use lsp_types::Url;

    fn tables(text: &str) -> Vec<super::Table> {
        Document::new(Url::parse("file:///a.sas").unwrap(), Dialect::Sas, 1, text.to_string(), Encoding::Utf16)
            .symbols
            .tables
    }

    #[test]
    fn records_data_step_variables_and_filters() {
        let found = tables(
            "data out(rename=(a=b)); set src(keep=x y); length s $8; array v{3} v1-v3; a = 1; n + 1; drop y; run;\n",
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "work.out");
        assert_eq!(found[0].columns, ["s", "v1", "v2", "v3", "a", "n"].map(String::from).to_vec());
        assert_eq!(found[0].sources[0].name, "work.src");
        assert_eq!(found[0].sources[0].filter.keep.as_ref().map(|keep| keep.len()), Some(2));
        assert_eq!(found[0].filters.len(), 2);
    }

    #[test]
    fn records_sql_and_sort_outputs() {
        let found = tables(
            "proc sql; create table c as select t.*, u.b as bb, id from lib.x as t, y u; quit;\nproc sort data=c out=d; by id; run;\n",
        );
        assert_eq!(found[0].name, "work.c");
        assert_eq!(found[0].columns, ["bb", "id"].map(String::from).to_vec());
        assert_eq!(found[0].sources.len(), 1);
        assert_eq!(found[0].sources[0].name, "lib.x");
        assert_eq!(found[1].name, "work.d");
        assert_eq!(found[1].sources[0].name, "work.c");
    }
}
