//! What the rules of section 3 of `docs/study/SPEC.md` need from a SAS program, which is its data set references, the
//! KEEP lists and attributes of its DATA steps, its columns of PROC SQL and the constants that it compares with or
//! assigns to variables.
//!
//! The text is read statement by statement from tokens, so that macro code around a statement does not hide it. A part
//! that holds macro code is left out, except for a data set name whose `%LET` value is known.

mod aliases;
mod attributes;
mod comparisons;
mod macro_code;
mod renames;
mod sql;

use std::collections::HashMap;

use crate::diagnostics::semantic::lex::{self, Token};
use attributes::{attrib_statement, format_statement, label_statement, length_statement};
use comparisons::literal;
use macro_code::{after_name, attached, generates, holds_macro_code, is_call, sas_code};
pub(super) use macro_code::{is_macro_code, starts_with_trigger};
use renames::InputCondition;

/// A variable name with its bytes.
#[derive(Clone, Debug)]
pub struct Name {
    /// The name in lower case.
    pub text: String,
    pub start: usize,
    pub end: usize,
}

/// A data set name, in lower case.
#[derive(Clone, Debug, PartialEq)]
pub struct Table {
    pub libref: String,
    pub member: String,
}

/// The names of a KEEP statement or `KEEP=` option.
#[derive(Clone, Debug)]
pub struct Keep {
    /// The bytes of the KEEP keyword.
    pub start: usize,
    pub end: usize,
    pub names: Vec<Name>,
    /// True when the list holds macro code or a name list, which the names do not show.
    pub open: bool,
}

/// The data set options of a reference that the rules read.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The names of `KEEP=`, `DROP=`, `WHERE=` and the old names of `RENAME=`.
    pub variables: Vec<Name>,
    pub keep: Option<Keep>,
    /// The old and new names of `RENAME=`.
    pub rename: Vec<(String, String)>,
    /// True when `RENAME=` holds macro code, a name list or a name literal, so the text does not show the new names.
    pub rename_unknown: bool,
}

/// A data set that the program reads.
#[derive(Debug)]
pub struct Read {
    pub table: Table,
    pub options: Options,
}

/// A data set that a DATA statement names.
#[derive(Debug)]
pub struct Output {
    pub table: Table,
    pub options: Options,
}

#[derive(Debug)]
pub enum Value {
    Label(String),
    Length { character: bool, length: u32 },
    Format(String),
}

/// A label, length or format that a DATA step gives a variable, with the bytes of the value.
#[derive(Debug)]
pub struct Attribute {
    pub variable: String,
    pub value: Value,
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Default)]
pub struct DataStep {
    pub outputs: Vec<Output>,
    pub keeps: Vec<Keep>,
    pub rename: Vec<(String, String)>,
    /// True when a RENAME statement holds macro code, a name list or a name literal.
    pub rename_unknown: bool,
    /// True when a `RENAME=` of the DATA statement hides its names and is of no output, because only macro code names
    /// its data set.
    pub unnamed_rename_unknown: bool,
    pub attributes: Vec<Attribute>,
    /// True when a macro call, `%IF`, `%DO` or `%INCLUDE` can write statements of the step that the text does not show.
    pub generated: bool,
    /// True when the DATA statement names a data set other than `_NULL_`, also one that only macro code names.
    pub writes: bool,
}

/// An `alias.column` of PROC SQL whose alias or table names a data set.
#[derive(Debug)]
pub struct Column {
    pub table: Table,
    pub name: Name,
}

/// A quoted constant that is compared with or assigned to a variable.
#[derive(Debug)]
pub struct Constant {
    pub variable: String,
    /// The value without its quotation marks and without white space at its end.
    pub value: String,
    pub start: usize,
    pub end: usize,
    /// The alias or table name that the variable is written after, as in `alias.V`.
    pub qualifier: Option<String>,
    /// The byte at which the variable is written.
    pub variable_start: usize,
    /// True when the text does not show which variable of a workbook the name stands for, so no rule checks it.
    pub unchecked: bool,
}

#[derive(Debug, Default)]
pub struct Program {
    pub steps: Vec<DataStep>,
    pub reads: Vec<Read>,
    /// The data sets of `out=` and CREATE TABLE.
    pub writes: Vec<Table>,
    pub columns: Vec<Column>,
    pub constants: Vec<Constant>,
}

/// The step that the current statement belongs to.
enum Mode {
    Open,
    Data,
    Sql,
    Proc,
    /// A procedure whose statements are another language, with true while its `submit` block is open.
    Other {
        name: String,
        submitting: bool,
    },
}

/// The procedures whose statements are not SAS statements.
const OTHER_LANGUAGES: [&str; 8] = ["cas", "ds2", "fedsql", "groovy", "iml", "lua", "python", "sparql"];

/// The procedure options that name a data set that the step reads.
const READ_OPTIONS: [&str; 4] = ["base", "cntlin", "compare", "data"];

/// The procedure options that name a data set that the step writes.
const WRITE_OPTIONS: [&str; 9] =
    ["cntlout", "dupout", "out", "outcov", "outest", "outmodel", "outp", "outs", "outstat"];

/// The words of a `WHERE=` expression that are not variables.
const WHERE_WORDS: [&str; 18] = [
    "also", "and", "between", "contains", "eq", "ge", "gt", "in", "is", "le", "like", "lt", "missing", "ne", "not",
    "null", "or", "same",
];

pub fn identifier(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is(token: Option<&&Token>, text: &str) -> bool {
    token.is_some_and(|token| token.text == text)
}

fn quoted(token: &Token) -> bool {
    token.text.starts_with(['\'', '"'])
}

/// Returns true for a name literal such as `'my var'n`.
fn name_literal(token: &Token) -> bool {
    let body = token.text.strip_suffix(['n', 'N']);
    quoted(token) && body.is_some_and(|body| body.ends_with(['\'', '"']))
}

/// Returns true when names hold a list such as `a-z`, `a--z`, `a:` or `_numeric_`.
fn name_list(tokens: &[&Token]) -> bool {
    tokens
        .iter()
        .any(|token| matches!(token.text.as_str(), "-" | ":" | "_all_" | "_char_" | "_character_" | "_numeric_"))
}

/// Returns true when the names of a RENAME hold macro code, a name list or a name literal.
fn hides_names(tokens: &[&Token]) -> bool {
    holds_macro_code(tokens) || name_list(tokens) || tokens.iter().any(|token| name_literal(token))
}

/// Returns the number of `RENAME=` options of a statement that hide their names. A value without parentheses hides
/// them.
fn hidden_renames(tokens: &[&Token]) -> usize {
    let hidden = |&(index, token): &(usize, &&Token)| {
        let value = index + 2;
        token.text == "rename"
            && is(tokens.get(index + 1), "=")
            && (!is(tokens.get(value), "(") || hides_names(&tokens[value..after_group(tokens, value)]))
    };
    tokens.iter().enumerate().filter(hidden).count()
}

/// Returns true when a `RENAME=` hides its names after the token at `at`, in the parentheses of a data set name or of a
/// macro call that stands for one. A macro call can have the options after its arguments.
fn hides_names_after(tokens: &[&Token], at: usize) -> bool {
    hidden_renames(&tokens[at..after_group(tokens, after_group(tokens, at + 1))]) > 0
}

/// Returns true when a `RENAME=` hides its names after a name at `at` that macro calls are attached to. The options
/// can stand after the arguments of those calls.
fn hides_names_after_attached(tokens: &[&Token], at: usize) -> bool {
    hidden_renames(&tokens[at..after_group(tokens, after_name(tokens, at))]) > 0
}

/// Returns true when a `RENAME=` hides its names in a data set name at `at` that a macro call is, or is attached to,
/// because the options of such a name are not read.
fn hides_names_in_value(tokens: &[&Token], at: usize) -> bool {
    let Some(value) = tokens.get(at) else { return false };
    is_call(&value.text) && hides_names_after(tokens, at)
        || attached(tokens, at) && hides_names_after_attached(tokens, at)
}

/// Returns the index of the parenthesis that closes the one at `open`, or the number of tokens.
fn closing(tokens: &[&Token], open: usize) -> usize {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        match token.text.as_str() {
            "(" => depth += 1,
            ")" => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index;
                }
            }
            _ => {}
        }
    }
    tokens.len()
}

/// Returns the index after the parentheses that start at `from`, or `from` when none start there.
fn after_group(tokens: &[&Token], from: usize) -> usize {
    if is(tokens.get(from), "(") { (closing(tokens, from) + 1).min(tokens.len()) } else { from }
}

fn name(token: &Token) -> Name {
    Name { text: token.text.clone(), start: token.start, end: token.end }
}

/// Returns the `%LET` values that name a data set, for the names that have exactly one `%LET`, outside any macro.
fn lets(statements: &[Vec<Token>]) -> HashMap<String, String> {
    let mut found: HashMap<String, Option<String>> = HashMap::new();
    let mut depth = 0usize;
    for statement in statements {
        for (index, token) in statement.iter().enumerate() {
            match token.text.as_str() {
                "%macro" => depth += 1,
                "%mend" => depth = depth.saturating_sub(1),
                "%let" => {
                    let Some(name) = statement.get(index + 1) else { continue };
                    let value = match &statement[index + 2..] {
                        [equals, value] if equals.text == "=" && depth == 0 => {
                            let parts: Vec<&str> = value.text.split('.').collect();
                            (parts.len() <= 2 && parts.iter().all(|part| identifier(part))).then(|| value.text.clone())
                        }
                        _ => None,
                    };
                    found.entry(name.text.clone()).and_modify(|known| *known = None).or_insert(value);
                }
                _ => {}
            }
        }
    }
    found.into_iter().filter_map(|(name, value)| Some((name, value?))).collect()
}

struct Parser {
    lets: HashMap<String, String>,
    program: Program,
    /// The `WHERE=` options of the inputs.
    conditions: Vec<InputCondition>,
    /// The new names that the `RENAME=` options of the inputs of the current step give.
    new_names: Vec<String>,
    /// True when a `RENAME=` of an input of the current step does not show its new names.
    hides_names: bool,
    /// True while the current step is a DATA step.
    data_step: bool,
    /// The index of the first constant of the current step.
    first_constant: usize,
}

impl Parser {
    /// Returns the data set that a token names, with the known `%LET` values in place of their references.
    fn table(&self, token: &Token) -> Option<Table> {
        let mut text = String::new();
        let mut rest = token.text.as_str();
        while let Some(at) = rest.find('&') {
            text.push_str(&rest[..at]);
            rest = &rest[at + 1..];
            let length = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(rest.len());
            text.push_str(self.lets.get(&rest[..length])?);
            rest = &rest[length..];
            rest = rest.strip_prefix('.').unwrap_or(rest);
        }
        text.push_str(rest);
        let (libref, member) = text.split_once('.').unwrap_or(("work", &text));
        (identifier(libref) && identifier(member))
            .then(|| Table { libref: libref.to_string(), member: member.to_string() })
    }

    /// Returns the data set that the token at `at` names. A name that a macro call is attached to names none.
    fn table_at(&self, tokens: &[&Token], at: usize) -> Option<Table> {
        let token = tokens.get(at)?;
        if attached(tokens, at) { None } else { self.table(token) }
    }

    /// Reads the data set options whose parenthesis is at `open` and returns them with the index after them. `input` is
    /// true for a data set that the program reads.
    fn options(&mut self, tokens: &[&Token], open: usize, compare: bool, input: bool) -> (Options, usize) {
        let mut options = Options::default();
        if !is(tokens.get(open), "(") {
            return (options, open);
        }
        let close = closing(tokens, open);
        let inside = &tokens[open + 1..close];
        let mut starts = Vec::new();
        let mut depth = 0usize;
        for (index, token) in inside.iter().enumerate() {
            match token.text.as_str() {
                "(" => depth += 1,
                ")" => depth = depth.saturating_sub(1),
                word if depth == 0 && identifier(word) && is(inside.get(index + 1), "=") => starts.push(index),
                _ => {}
            }
        }
        let mut condition = None;
        for (place, &start) in starts.iter().enumerate() {
            let value = &inside[start + 2..*starts.get(place + 1).unwrap_or(&inside.len())];
            match inside[start].text.as_str() {
                word @ ("keep" | "drop") => {
                    let open = holds_macro_code(value) || name_list(value);
                    let names: Vec<Name> = value
                        .iter()
                        .filter(|token| !open && identifier(&token.text))
                        .map(|token| name(token))
                        .collect();
                    options.variables.extend(names.iter().cloned());
                    if word == "keep" {
                        let keyword = inside[start];
                        options.keep = Some(Keep { start: keyword.start, end: keyword.end, names, open });
                    }
                }
                "rename" if hides_names(value) => options.rename_unknown = true,
                "rename" => {
                    for (index, token) in value.iter().enumerate() {
                        if identifier(&token.text)
                            && is(value.get(index + 1), "=")
                            && let Some(new) = value.get(index + 2)
                        {
                            options.variables.push(name(token));
                            options.rename.push((token.text.clone(), new.text.clone()));
                        }
                    }
                }
                "where" => {
                    condition = value.first().zip(value.last()).map(|(first, last)| first.start..last.end);
                    if compare {
                        self.condition(value);
                    }
                    if !holds_macro_code(value) {
                        options.variables.extend(where_variables(value));
                    }
                }
                _ => {}
            }
        }
        if input {
            self.new_names.extend(options.rename.iter().map(|(_, new)| new.clone()));
            self.hides_names |= options.rename_unknown;
            self.conditions.extend(condition.map(|clause| InputCondition::new(clause, &options)));
        }
        (options, (close + 1).min(tokens.len()))
    }

    /// Reads the data set names of a statement from `from` up to an option of the statement or a `/`.
    fn data_sets(&mut self, tokens: &[&Token], from: usize, input: bool) -> Vec<(Table, Options)> {
        let mut found = Vec::new();
        let mut at = from;
        while at < tokens.len() && tokens[at].text != "/" && !is(tokens.get(at + 1), "=") {
            let token = tokens[at];
            if is_call(&token.text) {
                // A macro call can name the data set, and the parentheses after it can be its options.
                self.hides_names |= input && hides_names_after(tokens, at);
                at = after_group(tokens, after_group(tokens, at + 1));
                continue;
            }
            let table = self.table_at(tokens, at);
            let (options, next) = self.options(tokens, at + 1, true, input);
            at = next;
            if let Some(table) = table.filter(|table| table.member != "_null_") {
                found.push((table, options));
            }
        }
        found
    }

    fn data_statement(&mut self, tokens: &[&Token]) {
        self.data_step = true;
        let outputs = self.data_sets(tokens, 1, false);
        let outputs: Vec<Output> = outputs.into_iter().map(|(table, options)| Output { table, options }).collect();
        let writes = tokens.get(1).is_some_and(|token| !token.text.eq_ignore_ascii_case("_null_") && token.text != "/");
        // The options of a data set that only macro code names are not kept with an output.
        let owned = outputs.iter().filter(|output| output.options.rename_unknown).count();
        let unnamed_rename_unknown = hidden_renames(tokens) > owned;
        self.program.steps.push(DataStep { outputs, writes, unnamed_rename_unknown, ..DataStep::default() });
    }

    /// Reads a statement of a DATA step.
    fn step_statement(&mut self, tokens: &[&Token]) {
        let Some(first) = tokens.first() else { return };
        if is(tokens.get(1), "=") {
            // An assignment statement.
            match tokens {
                [variable, _, constant] if quoted(constant) => self.constant(variable, constant),
                _ => self.condition(&tokens[2..]),
            }
            return;
        }
        match first.text.as_str() {
            "set" | "merge" | "update" | "modify" => {
                for (table, options) in self.data_sets(tokens, 1, true) {
                    self.program.reads.push(Read { table, options });
                }
            }
            "keep" => {
                let names = &tokens[1..];
                let open = holds_macro_code(names) || name_list(names);
                let names = names.iter().filter(|token| !open && identifier(&token.text)).map(|token| name(token));
                let keep = Keep { start: first.start, end: first.end, names: names.collect(), open };
                if let Some(step) = self.program.steps.last_mut() {
                    step.keeps.push(keep);
                }
            }
            "rename" if hides_names(tokens) => {
                if let Some(step) = self.program.steps.last_mut() {
                    step.rename_unknown = true;
                }
            }
            "rename" => {
                for (index, token) in tokens.iter().enumerate() {
                    if is(tokens.get(index + 1), "=")
                        && let Some(new) = tokens.get(index + 2)
                        && let Some(step) = self.program.steps.last_mut()
                    {
                        step.rename.push((token.text.clone(), new.text.clone()));
                    }
                }
            }
            "label" if !holds_macro_code(tokens) => self.attributes(label_statement(tokens)),
            "length" if !holds_macro_code(tokens) && !name_list(tokens) => self.attributes(length_statement(tokens)),
            "format" if !holds_macro_code(tokens) && !name_list(tokens) => self.attributes(format_statement(tokens)),
            "attrib" if !holds_macro_code(tokens) && !name_list(tokens) => self.attributes(attrib_statement(tokens)),
            "if" => {
                let then = tokens.iter().position(|token| token.text == "then");
                let action = then.map_or(&[][..], |then| &tokens[then + 1..]);
                // The condition of `then delete` selects records to remove.
                if !matches!(action, [only] if only.text == "delete") && !holds_macro_code(action) {
                    self.condition(&tokens[..then.unwrap_or(tokens.len())]);
                }
                if let Some(then) = then {
                    self.step_statement(&tokens[then + 1..]);
                }
            }
            "else" | "otherwise" => self.step_statement(&tokens[1..]),
            "when" => {
                let action = after_group(tokens, 1);
                self.condition(&tokens[1..action]);
                self.step_statement(&tokens[action..]);
            }
            "do" => self.loop_conditions(tokens),
            "where" | "select" => self.condition(&tokens[1..]),
            _ => {}
        }
    }

    /// Reads the conditions of `while (...)` and `until (...)`, wherever they stand in a DO statement.
    fn loop_conditions(&mut self, tokens: &[&Token]) {
        for (index, token) in tokens.iter().enumerate() {
            if matches!(token.text.as_str(), "while" | "until") && is(tokens.get(index + 1), "(") {
                self.condition(&tokens[index + 1..after_group(tokens, index + 1)]);
            }
        }
    }

    fn attributes(&mut self, attributes: Vec<Attribute>) {
        if let Some(step) = self.program.steps.last_mut() {
            step.attributes.extend(attributes);
        }
    }

    /// Reads the data set options of a statement of a procedure.
    fn proc_statement(&mut self, name: &str, tokens: &[&Token]) {
        if matches!(name, "copy" | "datasets") {
            return;
        }
        if is(tokens.first(), "where") {
            self.condition(&tokens[1..]);
            return;
        }
        // The words inside parentheses belong to data set options and name no data set of the procedure.
        let mut depth = 0usize;
        for (index, token) in tokens.iter().enumerate() {
            match token.text.as_str() {
                "(" => depth += 1,
                ")" => depth = depth.saturating_sub(1),
                _ => {}
            }
            if depth > 0 {
                continue;
            }
            let read = READ_OPTIONS.contains(&token.text.as_str());
            if !(read || WRITE_OPTIONS.contains(&token.text.as_str())) || !is(tokens.get(index + 1), "=") {
                continue;
            }
            let table = self.table_at(tokens, index + 2);
            self.hides_names |= read && hides_names_in_value(tokens, index + 2);
            // The names of a RENAME= count also when the text does not show the data set.
            let (options, _) = self.options(tokens, index + 3, table.is_some(), read);
            let Some(table) = table else { continue };
            if read {
                self.program.reads.push(Read { table, options });
            } else {
                self.program.writes.push(table);
            }
        }
    }
}

/// Returns true for a format or informat such as `date9.` or `comma10.2`, which ends with a `.` and its decimals.
fn is_format(text: &str) -> bool {
    text.split_once('.').is_some_and(|(_, decimals)| decimals.bytes().all(|b| b.is_ascii_digit()))
}

/// Returns true for the `L`, `R` or `C` of an alignment that is written after a format, as in `put(x, best12.-L)`.
fn is_alignment(tokens: &[&Token], at: usize) -> bool {
    at >= 2
        && matches!(tokens[at].text.as_str(), "l" | "r" | "c")
        && tokens[at - 1].text == "-"
        && tokens[at - 1].end == tokens[at].start
        && is_format(&tokens[at - 2].text)
        && is(tokens.get(at + 1), ")")
}

/// Returns the variables of a `WHERE=` expression.
fn where_variables(tokens: &[&Token]) -> Vec<Name> {
    tokens
        .iter()
        .enumerate()
        .filter(|&(index, token)| {
            !is(tokens.get(index + 1), "(") && !is_format(&token.text) && !is_alignment(tokens, index)
        })
        .filter_map(|(_, token)| {
            // A part that follows a `.` is not a variable.
            let word = token.text.split('.').next().unwrap_or_default();
            (identifier(word) && !WHERE_WORDS.contains(&word)).then(|| Name {
                text: word.to_string(),
                start: token.start,
                end: token.start + word.len(),
            })
        })
        .collect()
}

/// Reads a SAS program.
pub fn read(text: &str) -> Program {
    let statements = lex::statements(text);
    let mut parser = Parser {
        lets: lets(&statements),
        program: Program::default(),
        conditions: Vec::new(),
        new_names: Vec::new(),
        hides_names: false,
        data_step: false,
        first_constant: 0,
    };
    let mut mode = Mode::Open;
    let mut procedure = String::new();
    for statement in &statements {
        let statement: Vec<&Token> = statement.iter().collect();
        let (tokens, boundary) = sas_code(&statement);
        let starts_step =
            tokens.first().is_some_and(|first| matches!(first.text.as_str(), "data" | "proc" | "quit" | "run"));
        if boundary || starts_step && !is(tokens.get(1), "=") {
            parser.end_step();
        }
        if boundary {
            mode = Mode::Open;
        }
        if matches!(mode, Mode::Data)
            && generates(&statement)
            && let Some(step) = parser.program.steps.last_mut()
        {
            step.generated = true;
        }
        let Some(first) = tokens.first() else { continue };
        let word = first.text.as_str();
        if let Mode::Other { name, submitting } = &mut mode {
            match word {
                "submit" => *submitting = true,
                "endsubmit" | "endinteractive" => *submitting = false,
                _ => {}
            }
            let runs = matches!(name.as_str(), "groovy" | "lua" | "python");
            if *submitting || !(word == "quit" || word == "proc" || runs && word == "run") {
                continue;
            }
        }
        match word {
            "data" if !is(tokens.get(1), "=") => {
                mode = Mode::Data;
                parser.data_statement(tokens);
            }
            "proc" => {
                procedure = tokens.get(1).map(|token| token.text.clone()).unwrap_or_default();
                mode = if procedure == "sql" {
                    Mode::Sql
                } else if OTHER_LANGUAGES.contains(&procedure.as_str()) {
                    Mode::Other { name: procedure.clone(), submitting: false }
                } else {
                    parser.proc_statement(&procedure, tokens);
                    Mode::Proc
                };
            }
            "quit" => mode = Mode::Open,
            "run" if !matches!(mode, Mode::Sql) => mode = Mode::Open,
            _ => match mode {
                // The variable of this assignment is only a part of a name, so only its value is read.
                Mode::Data if is(tokens.get(1), "=") && attached(&statement, statement.len() - tokens.len()) => {
                    parser.condition(&tokens[2..]);
                }
                Mode::Data => parser.step_statement(tokens),
                Mode::Sql => parser.sql_statement(tokens),
                Mode::Proc => parser.proc_statement(&procedure, tokens),
                Mode::Open | Mode::Other { .. } => {}
            },
        }
    }
    parser.end_step();
    for condition in &parser.conditions {
        condition.apply(&mut parser.program);
    }
    parser.program
}

#[cfg(test)]
mod tests {
    use super::*;

    fn members(program: &Program) -> Vec<&str> {
        program.reads.iter().map(|read| read.table.member.as_str()).collect()
    }

    fn constants(text: &str) -> Vec<String> {
        read(text).constants.into_iter().map(|constant| constant.value).collect()
    }

    #[test]
    fn reads_references_through_macro_code_and_labels() {
        let program = read(
            "%macro m; data a; %if 1 %then set lib.b; %else %do; %end; %prep(x) set c;\nhere: set d;\n\
             %lbl: set e; %mend;\n",
        );
        assert_eq!(members(&program), ["b", "c", "d", "e"]);
    }

    #[test]
    fn skips_other_languages_and_pass_through_queries() {
        let program = read(
            "proc ds2; data x; set y; enddata; run; quit;\nproc lua; submit; set z; endsubmit; run;\n\
             proc fedsql; select * from q; proc sql;\n select * from connection to db (select 1 from r);\n\
             execute (drop table t) by db;\n quit;\ndata a; set b; run;\n",
        );
        assert_eq!(members(&program), ["b"]);
    }

    #[test]
    fn reads_procedure_options_and_leaves_out_proc_datasets() {
        let program = read(
            "proc datasets lib=clin data=x; run;\nproc means data=clin.a; output out=work.b; where c = 'd'; run;\n\
             proc compare base=e compare=f; run;\n",
        );
        assert_eq!(members(&program), ["a", "e", "f"]);
        assert_eq!(program.writes[0].member, "b");
        assert_eq!(program.constants[0].value, "d");
    }

    #[test]
    fn reads_procedure_options_only_outside_parentheses() {
        for (text, expected) in [
            ("proc sort data=clin.dm(rename=(out=adxx)) out=work.sorted; run;", &["sorted"][..]),
            ("proc print data=work.src(where=(out=adxx)); run;", &[]),
        ] {
            let written: Vec<String> = read(text).writes.into_iter().map(|table| table.member).collect();
            assert_eq!(written, expected, "{text}");
        }
    }

    #[test]
    fn finds_comparisons_in_conditions_only_with_a_variable_alone() {
        let text = "data a; select; when (x = 'w') y = 1; otherwise if x = 'o' then z = 2; end;\n\
                    do while (x ne 'u'); end; do until (x in ('v' 2)); end; y = x = 'n';\n\
                    if first.x = 'skip' or a || x = 'skip' or x = 'skip' || b or x in (select 'skip') then;\n\
                    if x = 'date'd or x = y or x in y then; y = x + 'skip'; run;\n";
        assert_eq!(constants(text), ["w", "o", "v", "n"]);
    }

    #[test]
    fn reads_no_variable_from_an_object_attribute_of_a_data_step() {
        for statement in [
            "if h.x = 'a';",
            "where h.x in ('a');",
            "h.x = 'a';",
            "if y then h.x = 'a';",
            "do while (h.x = 'a'); end;",
            "select; when (h.x = 'a') y = 1; otherwise; end;",
            "set b(where=(h.x = 'a'));",
            "y&i = (h.x = 'a');",
        ] {
            assert_eq!(constants(&format!("data a; {statement} run;")), [""; 0], "{statement}");
        }
        assert_eq!(constants("data a; set b; proc print data=b; where h.x = 'a'; run;"), ["a"]);
    }

    #[test]
    fn leaves_out_comparisons_that_select_records_to_remove() {
        let text = "data a; if x ^= 'a' or x ~= 'b' or x ¬= 'c' or x ne 'd' or 'e' ne x then y = 1;\n\
                    if x not in ('f') or x ^ in ('g') then y = 1;\n\
                    flag = not (x = 'h') & ^(x in ('i') or (x = 'j')) & ~(x = 'k') & ¬(x = 'l');\n\
                    if x = 'm' then delete; else if (x in ('n') or missing(x)) then delete;\n\
                    select; when (x = 'o') if x = 'p' then delete; end; run;\n\
                    proc sql; select case when ^(index(upcase(a.v), 'U') > 0 or a.v in ('q')) then 'Y' end\n\
                    from lib.t as a; quit;\n";
        assert_eq!(constants(text), ["o"]);
    }

    #[test]
    fn checks_comparisons_beside_the_ones_that_remove_records() {
        let text = "data a; flag = not (x = 'a') & x = 'b'; if x = 'c' then y = 'd'; if x = 'e' then do; end;\n\
                    if (x = 'f') then delete_it = 1; run;\n";
        assert_eq!(constants(text), ["b", "c", "d", "e", "f"]);
    }

    #[test]
    fn binds_sql_aliases_per_query() {
        let program = read(
            "proc sql; select a.x, b.y, s.z, t.v from lib.a, lib.b as b,\n (select t.u from lib.t) s\n\
             where exists (select 1 from lib.c as a where a.w = b.y) union select a.x from lib.d as a, lib.e as a;\n\
             quit;\n",
        );
        let columns: Vec<String> =
            program.columns.iter().map(|column| format!("{}.{}", column.table.member, column.name.text)).collect();
        assert_eq!(columns, ["a.x", "b.y", "t.u", "c.w", "b.y"]);
    }

    #[test]
    fn reads_rename_and_attribute_forms() {
        let program = read(
            "data a(rename=(p=q)); rename r=s; length default=8 x y $ 4; format default=8. x $char4. y;\n\
             attrib x y length=8 label='l' z format=date9. informat=date9. transcode=no;\n\
             length broken $; set 'quoted' %pick(1)(keep=k) lib.real; run;\n",
        );
        assert_eq!(program.steps[0].rename, [("r".to_string(), "s".to_string())]);
        assert_eq!(program.steps[0].outputs[0].options.rename, [("p".to_string(), "q".to_string())]);
        assert_eq!(program.steps[0].attributes.len(), 8);
        assert_eq!(members(&program), ["real"]);
    }

    #[test]
    fn survives_a_list_of_macro_code_inside_parentheses() {
        assert!(constants("data a; if (x in &list) then y = 1; run;").is_empty());
        assert!(constants("data a; set clin.b(where=(x in &codes)); run;").is_empty());
        assert!(constants("data a; if (x in) then y = 1; run;").is_empty());
    }

    #[test]
    fn marks_the_steps_that_macro_code_can_add_statements_to() {
        let text = "data a; %add; run; data b; %if 1 %then %do; keep x; %end; run; data c; %include 'f'; run;\n\
                    data d; %let x = 1; %put &x; x = %sysfunc(today()); run;\n";
        let generated: Vec<bool> = read(text).steps.iter().map(|step| step.generated).collect();
        assert_eq!(generated, [true, true, true, false]);
    }

    #[test]
    fn reads_no_variable_from_a_format_in_a_where_option() {
        for (expression, expected) in [
            ("put(adt, date9.) = '01JAN2020'", &["adt"][..]),
            ("put(aval, best12.) = '1'", &["aval"]),
            ("put(x, $char8.) = 'a'", &["x"]),
            ("input(x, yymmdd10.) > 0", &["x"]),
            ("put(x, comma10.2) = '1' and put(y, date.) = 'a'", &["x", "y"]),
            ("trt01 = 'a' and visit1 = 2", &["trt01", "visit1"]),
            ("put(adt, best12.-L) = '1' and put(x, 8. -R) = 'a'", &["adt", "x"]),
            ("put(adt, $char8.-C) = '1'", &["adt"]),
            ("2. -c > 0 and l = 1", &["c", "l"]),
        ] {
            let program = read(&format!("data a; set clin.dm(where=({expression})); run;"));
            let names: Vec<&str> = program.reads[0].options.variables.iter().map(|name| name.text.as_str()).collect();
            assert_eq!(names, expected, "{expression}");
        }
    }
}
