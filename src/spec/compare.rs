//! The comparison of a program with the spec data, in the order and with the messages of its reference.

use std::collections::HashMap;

use serde_json::{Value as Json, json};

use super::data::{Spec, alias, items, sas_type};
use super::json::{Value, repr_text};
use super::program::{Normalised, Program, is_space, normalise, words};

/// The statements that every program with a window_lk block has, with their number of occurrences.
const WINDOW_STATEMENTS: [(&str, usize); 3] = [
    ("avisitn = 10000 + 10 * week;", 1),
    ("avisit = catx(\" \", \"Week\", week);", 1),
    ("input grp $ week target adylo adyhi @;", 2),
];

/// The group and week of a row of window_lk.
type Key = (String, String);
/// The target and bounds of a row of window_lk, with its line.
type Row<'a> = ([&'a str; 3], usize);

pub struct Difference {
    pub area: &'static str,
    pub row: Option<Value>,
    /// A line number, or several as a text such as `3,7`.
    pub line: String,
    pub message: String,
}

impl Difference {
    pub fn text(&self) -> String {
        let row = self.row.as_ref().filter(|row| row.truthy()).map_or_else(|| "-".to_string(), Value::to_string);
        let line = if self.line.is_empty() { "-" } else { &self.line };
        format!("DIFF {} | spec row {row} | program line {line} | {}", self.area, self.message)
    }

    pub fn json(&self) -> Json {
        let row = self.row.as_ref().filter(|row| row.truthy()).map_or(Json::Null, Value::to_json);
        let line = match self.line.parse::<u64>() {
            Ok(number) => json!(number),
            Err(_) if self.line.is_empty() => Json::Null,
            Err(_) => json!(self.line),
        };
        json!({ "area": self.area, "row": row, "line": line, "message": self.message })
    }
}

fn difference(area: &'static str, row: Option<&Value>, line: Option<usize>, message: String) -> Difference {
    Difference { area, row: row.cloned(), line: line.map(|line| line.to_string()).unwrap_or_default(), message }
}

/// Returns the differences and the names of the parts that have no file to check them.
pub fn compare(spec: &Spec, program: &Program) -> Result<(Vec<Difference>, Vec<&'static str>), String> {
    let used = normalise(&program.code);
    let mut found = Vec::new();
    variables(spec, program, &used, &mut found)?;
    let skipped = [("windows", &spec.windows), ("params", &spec.params), ("rules", &spec.rules)]
        .into_iter()
        .filter(|(_, file)| file.is_none())
        .map(|(name, _)| name)
        .collect();
    if spec.windows.is_some() {
        windows(spec, program, &used, &mut found)?;
    }
    if spec.params.is_some() {
        params(spec, program, &mut found)?;
    }
    if spec.rules.is_some() {
        rules(spec, &used, &mut found)?;
    }
    Ok((found, skipped))
}

/// The words of a block with their line numbers.
fn tokens(block: &[(usize, String)]) -> Vec<(&str, usize)> {
    block.iter().flat_map(|(number, line)| words(line).map(|word| (word, *number))).collect()
}

struct Wanted<'a> {
    name: String,
    /// The item of variables.json, whose row is read only for a difference.
    item: &'a Value,
    kind: &'static str,
}

fn variables(spec: &Spec, program: &Program, used: &Normalised, result: &mut Vec<Difference>) -> Result<(), String> {
    let Some(block) = program.block("spec_var") else {
        result.push(difference("VARIABLE", None, None, "no spec_var datalines block in program".to_string()));
        return Ok(());
    };
    let tokens = tokens(block);
    if !tokens.len().is_multiple_of(2) {
        let message = "spec_var is not NAME TYPE pairs".to_string();
        result.push(difference("VARIABLE", None, Some(block[0].0), message));
        return Ok(());
    }
    let listed: Vec<(String, String, usize)> =
        tokens.chunks(2).map(|pair| (pair[0].0.to_uppercase(), pair[1].0.to_lowercase(), pair[0].1)).collect();
    let mut wanted: Vec<Wanted> = Vec::new();
    for item in items(&spec.variables)? {
        let kind = sas_type(item.member("type")?).unwrap_or_default();
        wanted.push(Wanted { name: item.member("name")?.text()?.to_string(), item, kind });
    }
    let index_of: HashMap<String, usize> =
        wanted.iter().enumerate().map(|(index, item)| (item.name.to_uppercase(), index)).collect();
    let mut found: Vec<usize> = Vec::new();
    let mut listed_once = vec![false; wanted.len()];
    for (name, kind, number) in &listed {
        match index_of.get(name).copied() {
            None => result.push(difference("VARIABLE", None, Some(*number), format!("{name} is not in the spec"))),
            Some(index) if listed_once[index] => {
                let row = Some(wanted[index].item.member("row")?);
                result.push(difference("VARIABLE", row, Some(*number), format!("{name} listed twice")));
            }
            Some(index) => {
                found.push(index);
                listed_once[index] = true;
                if *kind != wanted[index].kind {
                    let message = format!("{name} type {kind}, spec {}", wanted[index].kind);
                    let row = Some(wanted[index].item.member("row")?);
                    result.push(difference("VARIABLE", row, Some(*number), message));
                }
            }
        }
    }
    order(&wanted, &found, &listed, result)?;
    for (index, item) in wanted.iter().enumerate() {
        let name = &item.name;
        if !listed_once[index] {
            let message = format!("{name} missing from final list");
            result.push(difference("VARIABLE", Some(item.item.member("row")?), Some(block[0].0), message));
        }
        if used.occurrences(name).is_empty() {
            let message = format!("{name} never occurs in program code");
            result.push(difference("VARIABLE", Some(item.item.member("row")?), None, message));
        }
    }
    Ok(())
}

/// Marks the items of `b` in the matching blocks of Python's `SequenceMatcher`, for two lists of the same numbers
/// without repeats. The ranges that are left are on a list of work, so that long lists do not exhaust the stack.
fn matching(a: &[usize], b: &[usize], kept: &mut [bool]) {
    // The position in `b` of each item of `a`, or past its end.
    let at: HashMap<usize, usize> = b.iter().enumerate().map(|(index, item)| (*item, index)).collect();
    let position: Vec<usize> = a.iter().map(|item| at.get(item).copied().unwrap_or(b.len())).collect();
    let mut work = vec![(0, a.len(), 0, b.len())];
    while let Some((a_from, a_to, b_from, b_to)) = work.pop() {
        let (mut best_a, mut best_b, mut size) = (0, 0, 0);
        // The position in `b` and the length of the run that ends at the item before.
        let mut run: Option<(usize, usize)> = None;
        for (i, &j) in position.iter().enumerate().take(a_to).skip(a_from) {
            run = (b_from..b_to).contains(&j).then(|| match run {
                Some((before, length)) if before + 1 == j => (j, length + 1),
                _ => (j, 1),
            });
            if let Some((j, length)) = run
                && length > size
            {
                (best_a, best_b, size) = (i + 1 - length, j + 1 - length, length);
            }
        }
        if size == 0 {
            continue;
        }
        kept[best_b..best_b + size].fill(true);
        work.push((a_from, best_a, b_from, best_b));
        work.push((best_a + size, a_to, best_b + size, b_to));
    }
}

/// The variables that are in both lists but out of the order of the spec.
fn order(
    wanted: &[Wanted],
    found: &[usize],
    listed: &[(String, String, usize)],
    result: &mut Vec<Difference>,
) -> Result<(), String> {
    let mut expected = found.to_vec();
    expected.sort_unstable();
    let mut kept = vec![false; found.len()];
    matching(&expected, found, &mut kept);
    let lines: HashMap<&str, usize> = listed.iter().rev().map(|(name, _, number)| (name.as_str(), *number)).collect();
    for (position, index) in found.iter().enumerate().filter(|(position, _)| !kept[*position]) {
        let item = &wanted[*index];
        let line = lines.get(item.name.as_str()).copied();
        let spec_position = expected.binary_search(index).unwrap_or_default() + 1;
        let message = format!("{} at position {}, spec position {spec_position}", item.name, position + 1);
        result.push(difference("ORDER", Some(item.item.member("row")?), line, message));
    }
    Ok(())
}

/// Sets the value of a key, which keeps its place in the order.
fn insert<K: PartialEq, V>(map: &mut Vec<(K, V)>, key: K, value: V) -> bool {
    match map.iter_mut().find(|(known, _)| *known == key) {
        Some(entry) => {
            entry.1 = value;
            true
        }
        None => {
            map.push((key, value));
            false
        }
    }
}

fn take<K: PartialEq, V>(map: &mut Vec<(K, V)>, key: &K) -> Option<V> {
    let index = map.iter().position(|(known, _)| known == key)?;
    Some(map.remove(index).1)
}

fn windows(spec: &Spec, program: &Program, used: &Normalised, result: &mut Vec<Difference>) -> Result<(), String> {
    let Some(block) = program.block("window_lk") else {
        result.push(difference("WINDOW", None, None, "no window_lk datalines block in program".to_string()));
        return Ok(());
    };
    let tokens = tokens(block);
    if !tokens.len().is_multiple_of(5) {
        let message = "window_lk is not groups of 5 values".to_string();
        result.push(difference("WINDOW", None, Some(block[0].0), message));
        return Ok(());
    }
    let mut listed: Vec<(Key, Row)> = Vec::new();
    for row in tokens.chunks(5) {
        let ((group, number), week) = (row[0], row[1].0);
        let value = ([row[2].0, row[3].0, row[4].0], number);
        if insert(&mut listed, (group.to_string(), week.to_string()), value) {
            result.push(difference("WINDOW", None, Some(number), format!("{group} week {week} listed twice")));
        }
    }
    let aliases = alias(spec, "groups").ok_or("KeyError: 'groups'")?;
    for item in items(&spec.windows)? {
        let alias = aliases.member(&item.member("group")?.to_string())?;
        let group = alias.to_string();
        let week = words(item.member("avisit")?.text()?).last().ok_or("IndexError: avisit is empty")?.to_string();
        let row = item.member("row")?;
        let label = format!("{group} week {week}");
        // A group of the program is text, which an alias of another type does not equal.
        let text = matches!(alias, Value::Text(_));
        let Some((values, number)) = text.then(|| take(&mut listed, &(group, week))).flatten() else {
            result.push(difference("WINDOW", Some(row), Some(block[0].0), format!("{label} missing")));
            continue;
        };
        for (field, value) in ["target", "lo", "hi"].into_iter().zip(values) {
            let expected = item.member(field)?.to_string();
            if value != expected {
                let message = format!("{label} {field} {value}, spec {expected}");
                result.push(difference("WINDOW", Some(row), Some(number), message));
            }
        }
    }
    for ((group, week), (_, number)) in listed {
        let message = format!("{group} week {week} is not in the spec");
        result.push(difference("WINDOW", None, Some(number), message));
    }
    for (statement, count) in WINDOW_STATEMENTS {
        if used.occurrences(statement).len() < count {
            result.push(difference("WINDOW", None, None, format!("statement not found: {statement}")));
        }
    }
    Ok(())
}

fn params(spec: &Spec, program: &Program, result: &mut Vec<Difference>) -> Result<(), String> {
    let Some(block) = program.block("param_lk") else {
        result.push(difference("PARAM", None, None, "no param_lk datalines block in program".to_string()));
        return Ok(());
    };
    let mut listed: Vec<(&str, (&str, &str, usize))> = Vec::new();
    for (number, line) in block {
        let stripped = line.trim_matches(is_space);
        let parts: Vec<&str> = stripped.split('|').collect();
        if parts.len() != 3 {
            let message = format!("not PARAMCD|GRP|PARAM: {}", repr_text(stripped));
            result.push(difference("PARAM", None, Some(*number), message));
        } else if listed.iter().any(|(code, _)| *code == parts[0]) {
            result.push(difference("PARAM", None, Some(*number), format!("{} listed twice", parts[0])));
        } else {
            listed.push((parts[0], (parts[1], parts[2], *number)));
        }
    }
    let groups = alias(spec, "param_group").ok_or("KeyError: 'param_group'")?;
    for item in items(&spec.params)? {
        let code = item.member("paramcd")?.to_string();
        let row = || item.member("row");
        let Some(index) = listed.iter().position(|(known, _)| *known == code) else {
            result.push(difference("PARAM", Some(row()?), Some(block[0].0), format!("{code} missing")));
            continue;
        };
        let (_, (group, param, number)) = listed.remove(index);
        let expected = item.member("param")?;
        if !matches!(expected, Value::Text(text) if text == param) {
            let message = format!("{code} PARAM {}, spec {}", repr_text(param), expected.repr());
            result.push(difference("PARAM", Some(row()?), Some(number), message));
        }
        let expected = groups.member(&code)?;
        if !matches!(expected, Value::Text(text) if text == group) {
            let message = format!("{code} window group {group}, expected {expected}");
            result.push(difference("PARAM", Some(row()?), Some(number), message));
        }
    }
    for (code, (_, _, number)) in listed {
        result.push(difference("PARAM", None, Some(number), format!("{code} is not in the spec")));
    }
    Ok(())
}

fn rules(spec: &Spec, used: &Normalised, result: &mut Vec<Difference>) -> Result<(), String> {
    for item in items(&spec.rules)? {
        let text = item.member("text")?.text()?;
        let lines = used.occurrences(text);
        let count = item.get("count").map_or(Ok(1.0), Value::number)?;
        if (lines.len() as f64) < count {
            let count = item.get("count").map_or_else(|| "1".to_string(), Value::to_string);
            let message = format!("found {} of {count}: {text}", lines.len());
            let mut found = difference("RULE", Some(item.member("row")?), None, message);
            found.line = lines.iter().map(usize::to_string).collect::<Vec<_>>().join(",");
            result.push(found);
        }
    }
    Ok(())
}
