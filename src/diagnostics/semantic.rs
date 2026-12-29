//! SAS031 and SAS032, the checks of risky constructs that need more than one statement.
//!
//! The text is read as statements, which are grouped into DATA and PROC steps. A step that macro code can change is
//! not read, and nothing that is known about data sets survives it, so that a rule is silent when it cannot decide.

pub(crate) mod lex;
mod sql;
mod ties;

use super::Finding;
use crate::document::Document;
use lex::Token;

/// A statement without its semicolon.
struct Statement {
    tokens: Vec<Token>,
}

impl Statement {
    /// Returns the word at a position, or an empty text.
    fn word(&self, at: usize) -> &str {
        self.tokens.get(at).map_or("", |token| token.text.as_str())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Data,
    Sql,
    Sort,
    /// Another procedure.
    Proc,
}

struct Step {
    kind: Kind,
    statements: Vec<Statement>,
}

/// A step of the program, or a point of it that the steps do not show.
enum Item {
    Step(Step),
    /// Macro code or included code that can change any data set.
    Barrier,
    MacroStart,
    MacroEnd,
}

/// The macro statements that neither write SAS code nor change data sets.
const HARMLESS: [&str; 4] = ["%put", "%let", "%local", "%global"];

#[derive(Default)]
struct Reader {
    items: Vec<Item>,
    step: Option<Step>,
    /// Whether macro code can change the open step.
    opaque: bool,
    /// For each open %DO block, whether it runs only under a condition.
    blocks: Vec<bool>,
}

impl Reader {
    fn end_step(&mut self) {
        if let Some(step) = self.step.take() {
            self.items.push(if self.opaque { Item::Barrier } else { Item::Step(step) });
        }
        self.opaque = false;
    }

    fn barrier(&mut self) {
        if self.step.is_some() {
            self.opaque = true;
        } else {
            self.items.push(Item::Barrier);
        }
    }

    fn macro_statement(&mut self, statement: &Statement) {
        let first = statement.word(0);
        if first == "%macro" || first == "%mend" {
            self.end_step();
            self.blocks.clear();
            self.items.push(if first == "%macro" { Item::MacroStart } else { Item::MacroEnd });
            return;
        }
        if HARMLESS.contains(&first) {
            return;
        }
        let has = |word: &str| statement.tokens.iter().any(|token| token.text == word);
        if has("%do") {
            let conditional = matches!(first, "%if" | "%else") || has("%to") || has("%while") || has("%until");
            self.blocks.push(conditional);
        } else if first == "%end" {
            self.blocks.pop();
        }
        self.barrier();
    }

    fn statement(&mut self, statement: Statement) {
        let first = statement.word(0);
        if first.starts_with(['%', '&']) {
            self.macro_statement(&statement);
            return;
        }
        if self.blocks.contains(&true) {
            self.barrier();
            return;
        }
        let in_language = self.step.as_ref().is_some_and(|step| {
            step.kind == Kind::Proc && matches!(step.statements[0].word(1), "ds2" | "cas" | "fedsql" | "iml" | "groovy")
        });
        let starts = matches!(first, "data" | "proc") && statement.word(1) != "=";
        if first == "quit" || first == "run" && !in_language && self.step.as_ref().is_some_and(|s| s.kind != Kind::Sql)
        {
            self.end_step();
        } else if starts && !in_language {
            self.end_step();
            let kind = match (first, statement.word(1)) {
                ("data", _) => Kind::Data,
                (_, "sql") => Kind::Sql,
                (_, "sort") => Kind::Sort,
                _ => Kind::Proc,
            };
            self.step = Some(Step { kind, statements: vec![statement] });
        } else if let Some(step) = &mut self.step {
            step.statements.push(statement);
        }
    }
}

fn read(text: &str) -> Vec<Item> {
    let mut reader = Reader::default();
    for tokens in lex::statements(text) {
        reader.statement(Statement { tokens });
    }
    reader.end_step();
    reader.items
}

/// Returns the data sets of a SET statement.
fn sources(tokens: &[Token]) -> Vec<&str> {
    let (mut found, mut depth, mut at) = (Vec::new(), 0i32, 1);
    while at < tokens.len() {
        match tokens[at].text.as_str() {
            "(" => depth += 1,
            ")" => depth -= 1,
            _ if depth > 0 => {}
            _ if tokens.get(at + 1).is_some_and(|next| next.text == "=") => break,
            name => found.push(name),
        }
        at += 1;
    }
    found
}

/// Returns the name of a data set without the WORK library, or nothing when a macro reference names it.
fn data_set(name: &str) -> Option<String> {
    let name = name.strip_prefix("work.").unwrap_or(name);
    (!name.contains(['&', '%'])).then(|| name.to_string())
}

/// Returns the index of the parenthesis that closes the one at `open`, or the number of tokens.
fn closing(tokens: &[Token], open: usize) -> usize {
    let mut depth = 0;
    for (index, token) in tokens.iter().enumerate().skip(open) {
        match token.text.as_str() {
            "(" => depth += 1,
            ")" => {
                depth -= 1;
                if depth == 0 {
                    return index;
                }
            }
            _ => {}
        }
    }
    tokens.len()
}

/// Splits tokens at the words of a list that are outside parentheses.
fn split<'a>(tokens: &'a [Token], at: &[&str]) -> Vec<&'a [Token]> {
    let (mut parts, mut start, mut depth) = (Vec::new(), 0, 0i32);
    for (index, token) in tokens.iter().enumerate() {
        match token.text.as_str() {
            "(" => depth += 1,
            ")" => depth -= 1,
            word if depth == 0 && at.contains(&word) => {
                parts.push(&tokens[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    parts.push(&tokens[start..]);
    parts
}

/// Returns the name of a function and its arguments when the tokens are one call.
fn call(tokens: &[Token]) -> Option<(&str, Vec<&[Token]>)> {
    let whole = tokens.len() >= 3 && tokens[1].text == "(" && closing(tokens, 1) == tokens.len() - 1;
    whole.then(|| (tokens[0].text.as_str(), split(&tokens[2..tokens.len() - 1], &[","])))
}

/// Returns the finding of a rule at a token.
fn finding(document: &Document, token: &Token, rule: &'static str, message: String, hint: &str) -> Finding {
    Finding::new(rule, document.range(token.start..token.end), message, hint)
}

/// Appends the findings of SAS031 and SAS032.
pub(super) fn check(document: &Document, found: &mut Vec<Finding>) {
    let items = read(&document.text);
    let mut converted = sql::Converted::default();
    let mut lineage = ties::Lineage::default();
    for item in &items {
        if let Item::Step(step) = item {
            if step.kind == Kind::Sql {
                sql::check(document, step, &mut converted, found);
            }
            converted.follow(step);
        }
        lineage.follow(document, item, found);
    }
}
