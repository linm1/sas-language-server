//! SAS032, a selection that depends on the order of the rows of a PROC SQL table.

use std::collections::{HashMap, HashSet};

use super::lex::Token;
use super::sql::plain;
use super::{Item, Kind, Statement, Step, closing, data_set, finding, sources, split};
use crate::diagnostics::Finding;
use crate::document::Document;

/// A sort whose last BY variable is a row number of an unordered table.
#[derive(Clone)]
struct Tie {
    keys: Vec<String>,
    ordinal: String,
    /// The row number in the BY statement of the sort.
    start: usize,
    end: usize,
}

#[derive(Clone, Default)]
struct DataSet {
    /// The order of the rows is that of a query without ORDER BY.
    unordered: bool,
    /// The variables that number the rows of an unordered table.
    ordinals: HashSet<String>,
    tie: Option<Tie>,
    /// The BY variables of a PROC SORT with NODUPKEY.
    unique: Vec<String>,
}

/// What is known about the data sets at a point of the program.
#[derive(Default)]
pub(super) struct Lineage {
    sets: HashMap<String, DataSet>,
    outer: Vec<HashMap<String, DataSet>>,
    reported: HashSet<usize>,
}

impl Lineage {
    pub(super) fn follow(&mut self, document: &Document, item: &Item, found: &mut Vec<Finding>) {
        match item {
            Item::Barrier => self.sets.clear(),
            Item::MacroStart => self.outer.push(std::mem::take(&mut self.sets)),
            Item::MacroEnd => self.sets = self.outer.pop().unwrap_or_default(),
            Item::Step(step) => match step.kind {
                Kind::Sql => self.sql(step),
                Kind::Sort => self.sort(step),
                Kind::Data => self.data(document, step, found),
                Kind::Proc => self.other(step),
            },
        }
    }

    fn sql(&mut self, step: &Step) {
        for statement in &step.statements[1..] {
            let tokens = &statement.tokens;
            if statement.word(0) == "create" {
                let Some(name) = data_set(statement.word(2)) else { continue };
                let mut depth = 0i32;
                let ordered = tokens.windows(2).any(|pair| {
                    match pair[0].text.as_str() {
                        "(" => depth += 1,
                        ")" => depth -= 1,
                        _ => {}
                    }
                    depth == 0 && pair[0].text == "order" && pair[1].text == "by"
                });
                let unique = unique_columns(tokens);
                self.sets.insert(name, DataSet { unordered: !ordered, unique, ..DataSet::default() });
            } else if matches!(statement.word(0), "insert" | "delete" | "update" | "alter" | "drop") {
                self.sets.clear();
            }
        }
    }

    fn sort(&mut self, step: &Step) {
        let header = &step.statements[0].tokens;
        let option = |name: &str| {
            let at = header.windows(2).position(|pair| pair[0].text == name && pair[1].text == "=")?;
            header.get(at + 2).and_then(|token| data_set(&token.text))
        };
        let Some(input) = option("data") else {
            self.sets.clear();
            return;
        };
        let output = option("out").unwrap_or_else(|| input.clone());
        let by = step.statements.iter().find(|statement| statement.word(0) == "by");
        let keys: Vec<&Token> =
            by.map_or_else(Vec::new, |by| by.tokens[1..].iter().filter(|t| t.text != "descending").collect());
        let names: Vec<String> = keys.iter().map(|key| key.text.clone()).collect();
        let source = self.sets.get(&input).cloned().unwrap_or_default();
        let nodupkey = header.iter().any(|token| token.text == "nodupkey");
        let mut sorted = DataSet { ordinals: source.ordinals.clone(), ..DataSet::default() };
        if let (Some(last), [rest @ .., ordinal]) = (keys.last(), names.as_slice()) {
            let unique = !source.unique.is_empty() && source.unique.iter().all(|key| rest.contains(key));
            if source.ordinals.contains(ordinal) && !rest.is_empty() && !nodupkey && !unique {
                let (keys, ordinal) = (rest.to_vec(), ordinal.clone());
                sorted.tie = Some(Tie { keys, ordinal, start: last.start, end: last.end });
            }
        }
        if nodupkey {
            sorted.unique = names;
        }
        self.sets.insert(output, sorted);
    }

    /// Forgets the data sets that another procedure can write.
    fn other(&mut self, step: &Step) {
        if matches!(step.statements[0].word(1), "datasets" | "import" | "append") {
            self.sets.clear();
            return;
        }
        for Statement { tokens } in &step.statements {
            for window in tokens.windows(3) {
                if matches!(window[0].text.as_str(), "out" | "base")
                    && window[1].text == "="
                    && let Some(name) = data_set(&window[2].text)
                {
                    self.sets.remove(&name);
                }
            }
        }
    }

    fn data(&mut self, document: &Document, step: &Step, found: &mut Vec<Finding>) {
        let statements = &step.statements[1..];
        let reads: Vec<&Statement> =
            statements.iter().filter(|s| matches!(s.word(0), "set" | "merge" | "update" | "modify")).collect();
        let source = match reads.as_slice() {
            [read] if read.word(0) == "set" => match sources(&read.tokens).as_slice() {
                [name] => data_set(name).and_then(|name| self.sets.get(&name)).cloned(),
                _ => None,
            },
            _ => None,
        };
        let mut result = source.unwrap_or_default();
        if let Some(tie) = &result.tie
            && !self.reported.contains(&tie.start)
            && selects(step, tie)
        {
            self.reported.insert(tie.start);
            let token = Token { text: tie.ordinal.clone(), start: tie.start, end: tie.end };
            found.push(finding(
                document,
                &token,
                "SAS032",
                format!("The record that is kept depends on {}, the row number of an unordered table", tie.ordinal),
                "Add ORDER BY to the query, or sort by variables that identify each row before numbering.",
            ));
        }
        let interleaved = statements.iter().any(|statement| statement.word(0) == "by");
        for Statement { tokens } in statements {
            for (index, pair) in tokens.windows(2).enumerate() {
                let begins = index == 0 || matches!(tokens[index - 1].text.as_str(), "then" | "else");
                if pair[0].text == "missing" && pair[1].text == "(" {
                    for token in &tokens[index + 2..] {
                        result.ordinals.remove(&token.text);
                    }
                }
                if pair[1].text == "+" && begins {
                    result.ordinals.remove(&pair[0].text);
                }
                if pair[1].text != "=" || !begins {
                    continue;
                }
                let numbers = tokens.len() == index + 3 && tokens[index + 2].text == "_n_";
                if numbers && result.unordered && !interleaved && index == 0 {
                    result.ordinals.insert(pair[0].text.clone());
                } else {
                    result.ordinals.remove(&pair[0].text);
                }
            }
        }
        // A step with BY writes other rows, so what was unique need not stay so.
        if interleaved {
            result.unique.clear();
        }
        for name in output_names(&step.statements[0].tokens) {
            self.sets.insert(name, result.clone());
        }
    }
}

/// Returns the columns whose values together identify a row of a query, from GROUP BY or SELECT DISTINCT. A list
/// that cannot be read gives the name `*`, which no sort has, so that nothing is reported.
fn unique_columns(tokens: &[Token]) -> Vec<String> {
    let column = |part: &[Token]| match part {
        [token] => token.text.rsplit('.').next().filter(|name| !name.is_empty()).map(str::to_string),
        [.., keyword, name] if keyword.text == "as" => Some(name.text.clone()),
        _ => None,
    };
    let group = tokens.windows(2).position(|pair| pair[0].text == "group" && pair[1].text == "by");
    let list = if let Some(group) = group {
        let rest = &tokens[group + 2..];
        let end = rest.iter().position(|token| matches!(token.text.as_str(), "having" | "order"));
        &rest[..end.unwrap_or(rest.len())]
    } else if let Some(distinct) =
        tokens.windows(2).position(|pair| pair[0].text == "select" && pair[1].text == "distinct")
    {
        let rest = &tokens[distinct + 2..];
        &rest[..rest.iter().position(|token| token.text == "from").unwrap_or(rest.len())]
    } else {
        return Vec::new();
    };
    let names: Vec<String> =
        split(list, &[","]).into_iter().map(|part| column(part).unwrap_or_else(|| "*".to_string())).collect();
    if group.is_some() && remerges(tokens, &names) {
        return Vec::new();
    }
    names
}

/// Returns true when the SELECT list of a grouped query has a column that is not grouped, so that SAS merges the
/// groups back onto the rows. An expression is not judged.
fn remerges(tokens: &[Token], group: &[String]) -> bool {
    let Some(select) = tokens.iter().position(|token| token.text == "select") else { return false };
    let list = split(&tokens[select + 1..], &["from"])[0];
    let grouped = |token: &Token| token.text.rsplit('.').next().is_some_and(|name| group.iter().any(|g| g == name));
    split(list, &[","]).into_iter().any(|item| {
        let (source, alias) = match item {
            [source] => (source, source),
            [source, alias] => (source, alias),
            [source, keyword, alias, ..] if keyword.text == "as" => (source, alias),
            _ => return false,
        };
        let column = source.text.starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '*');
        column && !grouped(source) && !grouped(alias)
    })
}

/// Returns the names of the data sets of a DATA statement.
pub(super) fn output_names(tokens: &[Token]) -> Vec<String> {
    let mut found = Vec::new();
    let mut at = 1;
    while at < tokens.len() && tokens[at].text != "/" {
        if tokens[at].text == "(" {
            at = closing(tokens, at);
        } else {
            found.extend(data_set(&tokens[at].text));
        }
        at += 1;
    }
    found
}

/// Returns the variables of the KEEP= option of each data set of a DATA statement, or nothing for one without it.
fn kept(tokens: &[Token]) -> Vec<Option<Vec<&str>>> {
    let mut found: Vec<Option<Vec<&str>>> = Vec::new();
    let mut at = 1;
    while at < tokens.len() && tokens[at].text != "/" {
        if tokens[at].text != "(" {
            found.push(None);
            at += 1;
            continue;
        }
        let close = closing(tokens, at);
        let options = &tokens[at + 1..close];
        if let Some(keep) = options.windows(2).position(|pair| pair[0].text == "keep" && pair[1].text == "=")
            && let Some(last) = found.last_mut()
        {
            let names = &options[keep + 2..];
            let end = (1..names.len()).find(|i| names[*i].text == "=").map_or(names.len(), |i| i - 1);
            *last = Some(names[..end].iter().map(|token| token.text.as_str()).collect());
        }
        at = close + 1;
    }
    found
}

/// Returns true when a condition keeps the groups of one record only, which does not depend on their order.
fn singletons(condition: &[Token]) -> bool {
    let has = |words: &[&str]| condition.iter().any(|token| words.contains(&token.text.as_str()));
    let word = |at: usize| condition.get(at).map_or("", |token| token.text.as_str());
    // A name is required to be true when it is a term of the condition, alone or equal to 1.
    let positive = |name: &str| {
        (0..condition.len()).filter(|at| word(*at) == name).any(|at| {
            let previous = if at == 0 { "" } else { word(at - 1) };
            let begins = matches!(previous, "if" | "and" | "&" | "(")
                || matches!(previous, "=" | "eq") && at > 1 && word(at - 2) == "1";
            let ends = matches!(word(at + 1), "" | "and" | "&" | ")")
                || matches!(word(at + 1), "=" | "eq") && word(at + 2) == "1";
            begins && ends
        })
    };
    let both = condition
        .iter()
        .filter_map(|token| token.text.strip_prefix("first."))
        .any(|name| positive(&format!("first.{name}")) && positive(&format!("last.{name}")));
    has(&["and", "&"]) && !has(&["or", "|"]) && both
}

/// Returns the variables that a step computes. A copy of a variable of the record is not computed.
fn computed<'a>(statements: &'a [Statement], keys: &[String]) -> HashSet<&'a str> {
    let assignments = || {
        statements.iter().flat_map(|Statement { tokens }| {
            tokens.windows(2).enumerate().filter_map(move |(index, pair)| {
                let begins = index == 0 || matches!(tokens[index - 1].text.as_str(), "then" | "else");
                let assigns = begins && matches!(pair[1].text.as_str(), "=" | "+");
                assigns.then(|| (pair[0].text.as_str(), pair[1].text.as_str(), &tokens[index + 2..]))
            })
        })
    };
    // A value that is retained or assigned more than once can summarize the group.
    let retained: HashSet<&str> = statements
        .iter()
        .filter(|statement| statement.word(0) == "retain")
        .flat_map(|statement| statement.tokens[1..].iter().map(|token| token.text.as_str()))
        .collect();
    let mut computed: HashSet<&str> = HashSet::new();
    for (name, operator, value) in assignments() {
        let summary = retained.contains(name) || assignments().filter(|(other, _, _)| *other == name).count() > 1;
        let copied = plain(value).filter(|source| {
            !computed.contains(source)
                && !source.starts_with("first.")
                && !source.starts_with("last.")
                && !keys.iter().any(|key| key == source)
        });
        if operator == "+" || summary || copied.is_none() {
            computed.insert(name);
        }
    }
    computed
}

/// Returns true when a step keeps one record of a BY group and the record shows more than the keys of the group.
fn selects(step: &Step, tie: &Tie) -> bool {
    let statements = &step.statements[1..];
    let Some(by) = statements.iter().find(|statement| statement.word(0) == "by") else { return false };
    let by: Vec<&str> = by.tokens[1..].iter().map(|t| t.text.as_str()).filter(|t| *t != "descending").collect();
    // BY can repeat the whole sort key, the row number included.
    let complete: Vec<&str> = tie.keys.iter().chain([&tie.ordinal]).map(String::as_str).collect();
    if by.len() > complete.len() || by != complete[..by.len()] {
        return false;
    }
    let boundary = |token: &Token| {
        let text = token.text.as_str();
        text.strip_prefix("first.")
            .or_else(|| text.strip_prefix("last."))
            .is_some_and(|name| by.contains(&name) && name != tie.ordinal)
    };
    let keeps = statements.iter().enumerate().any(|(at, statement)| {
        let tokens = &statement.tokens;
        let first = usize::from(statement.word(0) == "else");
        if statement.word(first) != "if" {
            return false;
        }
        let then = tokens.iter().position(|token| token.text == "then");
        let condition = &tokens[..then.unwrap_or(tokens.len())];
        if !condition.iter().any(boundary) || singletons(condition) {
            return false;
        }
        let Some(then) = then else { return true };
        match tokens.get(then + 1).map(|token| token.text.as_str()) {
            Some("output" | "delete") => true,
            Some("do") => {
                let mut depth = 1;
                statements[at + 1..]
                    .iter()
                    .take_while(|inner| {
                        if inner.tokens.iter().any(|token| token.text == "do") {
                            depth += 1;
                        } else if inner.word(0) == "end" {
                            depth -= 1;
                        }
                        depth > 0
                    })
                    .any(|inner| inner.tokens.iter().any(|t| matches!(t.text.as_str(), "output" | "delete")))
            }
            _ => false,
        }
    });
    if !keeps {
        return false;
    }
    // The values that the step computes do not come from the one record.
    let computed = computed(statements, &tie.keys);
    let all: Vec<&str> = statements
        .iter()
        .filter(|statement| statement.word(0) == "keep")
        .flat_map(|statement| statement.tokens[1..].iter().map(|token| token.text.as_str()))
        .collect();
    let shows = |names: &[&str]| {
        names
            .iter()
            .any(|name| !computed.contains(name) && *name != tie.ordinal && !tie.keys.iter().any(|key| key == name))
    };
    kept(&step.statements[0].tokens).iter().any(|keep| match keep {
        Some(names) => shows(names),
        None => all.is_empty() || shows(&all),
    })
}
