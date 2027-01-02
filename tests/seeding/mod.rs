//! The catalogue of SAS error classes and the mutation operators that seed them. The classes come from the SAS 9.4
//! documentation; the accepted rule IDs are the reading of `docs/validation/CONTRACT.md` recorded in
//! `docs/validation/EVAL.md`. No mutation changes the number of lines of a file, so the clean and the mutated file
//! can be compared finding by finding.

mod procs;
mod source;

use std::collections::{BTreeMap, BTreeSet};

pub use procs::proc_statements;
pub use source::Source;
use source::{Statement, is_name, marked, words};

/// Class, static (decidable from the source text alone) or runtime, and the rules that are correct for it. An empty
/// list is a gap of the contract: any error or warning at the site counts.
pub const CATALOGUE: &[(&str, bool, &[&str])] = &[
    ("missing_semicolon", true, &["SAS001", "SAS002"]),
    ("unbalanced_paren", true, &["SAS001", "SAS002"]),
    ("unbalanced_quote", true, &["SAS001", "SAS002", "SAS008"]),
    ("missing_run_before_use", true, &["SAS020"]),
    ("macro_without_mend", true, &["SAS003", "SAS002", "SAS001"]),
    ("mend_name_mismatch", true, &["SAS004"]),
    ("macro_do_without_end", true, &["SAS002", "SAS001"]),
    ("end_without_do", true, &["SAS011", "SAS002", "SAS001"]),
    ("nested_open_if", true, &["SAS012"]),
    ("open_then_not_do", true, &["SAS012"]),
    ("open_iterative_do", true, &["SAS012"]),
    ("misspelled_proc", true, &["SAS013"]),
    ("unknown_proc_option", true, &["SAS034"]),
    ("sort_without_by", true, &["SAS010"]),
    ("merge_without_by", true, &["SAS022"]),
    ("first_last_not_in_by", true, &["SAS021"]),
    ("symputx_same_step", true, &["SAS020"]),
    ("amp_in_single_quotes", true, &["SAS025"]),
    ("ods_not_closed", true, &["SAS023"]),
    ("include_missing_file", true, &["SAS024"]),
    ("misspelled_keyword_param", true, &["SAS027"]),
    ("undefined_macro_var", true, &["SAS006"]),
    ("undefined_macro_call", true, &["SAS026"]),
    ("goto_missing_label", true, &["SAS005"]),
    ("data_do_without_end", true, &["SAS002", "SAS001"]),
    ("misspelled_function", true, &[]),
    ("identical_branches", true, &["SAS028"]),
    ("first_assignment_truncation", true, &["SAS029"]),
    ("lookalike_character", true, &["SAS030", "SAS001", "SAS002"]),
    ("misspelled_variable", false, &[]),
    ("missing_input_dataset", false, &[]),
    ("type_mismatch", false, &[]),
    ("by_not_sorted", false, &[]),
    ("many_to_many_merge", false, &[]),
    ("duplicate_transpose_id", false, &[]),
    ("length_truncation", false, &[]),
];

pub fn entry(class: &str) -> (&'static str, bool, &'static [&'static str]) {
    *CATALOGUE.iter().find(|entry| entry.0 == class).unwrap_or_else(|| panic!("unknown seed class {class}"))
}

/// A line where a finding is right, with the rules that are right there. An empty list accepts any rule.
#[derive(Clone)]
pub struct Anchor {
    pub line: usize,
    pub rules: Vec<&'static str>,
    /// The range of the name that a SAS034 finding has to have. Without it, only the line counts.
    pub range: Option<Range>,
}

/// Line, column, end line and end column, 1-based, with columns in UTF-16 code units and the end after the last one.
pub type Range = [usize; 4];

/// The name that `unknown_proc_option` invents. Hand-written seeds may write it in any letter case.
pub const INVENTED: &str = "zzbogus";

pub struct Seed {
    pub class: &'static str,
    pub is_static: bool,
    /// The corpus file that was mutated, or the hand-written seed file.
    pub file: String,
    pub text: String,
    /// The first anchor is the line of the defect. Further anchors are other places where the same defect may rightly
    /// be reported, such as the place where a removed closer belonged.
    pub anchors: Vec<Anchor>,
    /// Written by hand, so there is no clean original.
    pub hand_written: bool,
}

/// Replaces the bytes `from..to`.
type Edit = (usize, usize, String);

/// The bytes `from..to` replaced by spaces, with the line breaks kept.
fn blank(source: &Source, from: usize, to: usize) -> Edit {
    let kept = source.text[from..to].chars().map(|c| if c == '\n' || c == '\r' { c } else { ' ' }).collect();
    (from, to, kept)
}

fn insert(at: usize, text: &str) -> Edit {
    (at, at, text.to_string())
}

fn blank_statement(source: &Source, statement: &Statement) -> Edit {
    blank(source, statement.start, statement.semicolon + 1)
}

/// The range of an ASCII word of `length` that starts `skipped` columns after byte `offset`.
fn range(source: &Source, offset: usize, skipped: usize, length: usize) -> Range {
    let line = source.line(offset);
    let line_start = source.text[..offset].rfind('\n').map_or(0, |at| at + 1);
    let column = source.text[line_start..offset].encode_utf16().count() + 1 + skipped;
    [line, column, line, column + length]
}

struct Seeder<'a> {
    source: &'a Source,
    /// Names of the macros of the corpus with their keyword parameters.
    macros: &'a BTreeMap<String, Vec<String>>,
    macro_names: BTreeSet<String>,
    /// The masked body of each macro of the corpus, between its `%macro` and its `%mend`.
    bodies: &'a BTreeMap<String, String>,
    variables: &'a BTreeSet<String>,
    seeds: Vec<Seed>,
}

impl<'a> Seeder<'a> {
    fn add(&mut self, class: &str, edits: Vec<Edit>, anchors: Vec<Anchor>) {
        let (class, is_static, _) = entry(class);
        let mut text = self.source.text.clone();
        let mut edits = edits;
        edits.sort_by_key(|edit| std::cmp::Reverse((edit.0, edit.1)));
        for (from, to, replacement) in edits {
            text.replace_range(from..to, &replacement);
        }
        let file = self.source.path.clone();
        self.seeds.push(Seed { class, is_static, file, text, anchors, hand_written: false });
    }

    /// An anchor at the line of `offset` with the rules of the class.
    fn at(&self, class: &str, offset: usize) -> Anchor {
        Anchor { line: self.source.line(offset), rules: entry(class).2.to_vec(), range: None }
    }

    /// Like `at`, but a gap when the contract lets the rule skip the step because it could generate the missing part.
    fn skippable(&self, class: &str, offset: usize, step: Option<usize>) -> Anchor {
        let mut anchor = self.at(class, offset);
        if step.is_some_and(|step| self.source.has_macro(step, &self.macro_names)) {
            anchor.rules.clear();
        }
        anchor
    }

    /// Like `skippable`, for SAS021 and SAS022: a macro call does not make a gap when the macro cannot write a BY
    /// statement, as the exception of the contract for these rules says.
    fn skippable_by(&self, class: &str, offset: usize, step: usize) -> Anchor {
        let mut anchor = self.at(class, offset);
        if self.source.has_macro(step, &self.macro_names) && !self.calls_without_by(step) {
            anchor.rules.clear();
        }
        anchor
    }

    /// Whether the macro code of a step is only call statements of corpus macros whose bodies hold no word `by`, no
    /// `%include` and no call of another macro, with arguments that hold no `&`, `%` or word `by`. A call inside an
    /// expression is not macro code.
    fn calls_without_by(&self, step: usize) -> bool {
        let source = self.source;
        let body_without_by = |name: &str| {
            self.bodies.get(name).is_some_and(|body| {
                !words(body).iter().any(|w| w.trim_start_matches('%') == "by")
                    && marked(body, b'%').iter().all(|(_, called)| SAS_MACRO_WORDS.contains(called))
            })
        };
        source.steps[step].statements.iter().all(|&index| {
            let statement = &source.statements[index];
            let code = source.code_of(statement);
            if code.starts_with('&') || marked(code, b'%').iter().any(|(_, n)| matches!(*n, "if" | "do" | "include")) {
                return false;
            }
            if !code.starts_with('%') {
                return true;
            }
            let Some(&(_, name)) = marked(code, b'%').first() else { return false };
            let after = statement.start + 1 + name.len();
            let mut depth = 0;
            let close = source.code[after..statement.semicolon]
                .bytes()
                .position(|byte| {
                    depth += match byte {
                        b'(' => 1,
                        b')' => -1,
                        _ => 0,
                    };
                    depth == 0
                })
                .map_or(after, |i| after + i);
            let arguments = source.text[after..close].to_ascii_lowercase();
            self.macro_names.contains(name)
                && body_without_by(name)
                && !arguments.contains(['&', '%'])
                && !words(&arguments).contains(&"by")
        })
    }

    fn one(&mut self, class: &str, edit: Edit, offset: usize) {
        let anchor = self.at(class, offset);
        self.add(class, vec![edit], vec![anchor]);
    }

    fn step_name(&self, statement: &Statement) -> &'a str {
        let source = self.source;
        statement.step.map_or("", |step| source.steps[step].name.as_str())
    }

    fn semicolons(&mut self) {
        let source = self.source;
        let assignment = |statement: &Statement| {
            let code = source.code_of(statement);
            let name = code.bytes().take_while(|&b| is_name(b)).count();
            name > 0 && code[name..].trim_start().starts_with('=') && statement.step.is_some()
        };
        for pair in source.statements.windows(2) {
            let (this, next) = (&pair[0], &pair[1]);
            let (first, after) = (source.first_word(this), source.first_word(next));
            let boundary = matches!(first, "run" | "quit")
                && ["data", "proc", "title", "title1", "footnote", "footnote1", "ods", "options", "libname"]
                    .contains(&after);
            let assignments = assignment(this) && assignment(next) && self.step_name(this) == "data";
            let header = first == "proc" && matches!(after, "by" | "var" | "tables" | "column");
            if boundary || assignments || header {
                let mut anchors = vec![self.at("missing_semicolon", this.semicolon)];
                // The next statement becomes a part of the PROC statement, so its first word is a name there.
                if header && procs::REVIEWED.contains(&self.step_name(this)) {
                    // The `;` becomes a space, so the columns of the next statement stay.
                    let word = Some(range(source, next.start, 0, after.len()));
                    anchors.push(Anchor { line: source.line(next.start), rules: vec!["SAS034"], range: word });
                }
                // `proc sort data=a by x;` has no BY statement left, so SAS010 at the PROC is right too.
                let sort = header && after == "by" && self.step_name(this) == "sort";
                if sort && !this.step.is_some_and(|step| source.has_macro(step, &self.macro_names)) {
                    anchors.push(self.at("sort_without_by", this.start));
                }
                self.add("missing_semicolon", vec![blank(source, this.semicolon, this.semicolon + 1)], anchors);
            }
        }
    }

    /// An invented option at the end of each PROC statement that SAS034 checks, once with a value and once bare.
    fn unknown_proc_options(&mut self) {
        let source = self.source;
        for statement in proc_statements(source) {
            for (value, bare) in [("=1", false), ("", true)] {
                let mut anchor = self.at("unknown_proc_option", statement.end);
                // The name follows one space.
                anchor.range = Some(range(source, statement.end, 1, INVENTED.len()));
                if bare && statement.macro_code {
                    anchor.rules.clear();
                }
                let text = format!(" {INVENTED}{value}");
                self.add("unknown_proc_option", vec![insert(statement.end, &text)], vec![anchor]);
            }
        }
    }

    fn parens_and_quotes(&mut self) {
        let source = self.source;
        for statement in &source.statements {
            if source.first_word(statement) != "%put"
                && let Some(found) = source.code_of(statement).find(')')
            {
                let at = statement.start + found;
                self.one("unbalanced_paren", blank(source, at, at + 1), at);
            }
        }
        for &(open, close) in &source.strings {
            self.one("unbalanced_quote", blank(source, close, close + 1), open);
        }
    }

    /// `%macro`, `%mend`, `%do`, `%end` and the rules of open code.
    fn macro_blocks(&mut self) {
        let source = self.source;
        let mut definitions = Vec::new();
        let mut blocks = Vec::new();
        for (index, statement) in source.statements.iter().enumerate() {
            let code = source.code_of(statement);
            let first = source.first_word(statement);
            if first == "%macro" {
                definitions.push(statement.start);
            }
            if first == "%mend" {
                let opened = definitions.pop().expect("every %mend of the corpus has its %macro");
                let at = self.at("macro_without_mend", opened);
                let closed = self.at("macro_without_mend", statement.start);
                self.add("macro_without_mend", vec![blank_statement(source, statement)], vec![at, closed]);
                if words(code).len() > 1 {
                    self.one("mend_name_mismatch", insert(statement.semicolon, "x"), statement.start);
                }
            }
            if words(code).contains(&"%do") {
                blocks.push(index);
                self.open_code(statement);
            }
            if first == "%end" {
                let opened = &source.statements[blocks.pop().expect("every %end of the corpus has its %do")];
                let mut anchors = vec![
                    self.at("macro_do_without_end", opened.start),
                    self.at("macro_do_without_end", statement.start),
                ];
                let mend = source.statements[index..].iter().find(|s| source.first_word(s) == "%mend");
                if let Some(mend) = mend.filter(|_| statement.in_macro.is_some()) {
                    anchors.push(self.at("macro_do_without_end", mend.start));
                }
                self.add("macro_do_without_end", vec![blank_statement(source, statement)], anchors);
                self.one("end_without_do", insert(statement.semicolon + 1, " %end;"), statement.start);
                if opened.in_macro.is_none() {
                    let keyword = opened.start + source.code_of(opened).find("%do").expect("opens with %do");
                    let edits = vec![blank(source, keyword, opened.semicolon), blank_statement(source, statement)];
                    let anchor = self.at("open_then_not_do", opened.start);
                    self.add("open_then_not_do", edits, vec![anchor]);
                }
            }
        }
    }

    /// Seeds at the `%do` of an open-code block.
    fn open_code(&mut self, statement: &Statement) {
        if statement.in_macro.is_some() {
            return;
        }
        let nested = " %if 1 %then %do; %put NOTE: nested; %end;";
        self.one("nested_open_if", insert(statement.semicolon + 1, nested), statement.start);
        self.one("open_iterative_do", insert(statement.semicolon, " i = 1 %to 2"), statement.start);
    }

    fn steps(&mut self) {
        let source = self.source;
        for (number, step) in source.steps.iter().enumerate() {
            let statements: Vec<&Statement> = step.statements.iter().map(|&i| &source.statements[i]).collect();
            let header = statements[0];
            if step.name != "data"
                && let Some(found) = words(source.code_of(header)).get(1)
            {
                let at = header.start + source.code_of(header).find(found).expect("the word is in the code");
                let mut swapped = found.as_bytes().to_vec();
                swapped.swap(0, 1);
                let swapped = String::from_utf8(swapped).expect("ASCII");
                self.one("misspelled_proc", (at, at + found.len(), swapped), header.start);
            }
            let by = statements.iter().find(|s| source.first_word(s) == "by");
            if step.name == "sort"
                && let Some(by) = by
            {
                let anchor = self.skippable("sort_without_by", header.start, Some(number));
                self.add("sort_without_by", vec![blank_statement(source, by)], vec![anchor]);
            }
            if step.name == "data" {
                self.data_step(number, &statements);
            }
        }
    }

    fn data_step(&mut self, number: usize, statements: &[&Statement]) {
        let source = self.source;
        let mut uses = Vec::new();
        for statement in statements {
            let code = source.code_of(statement);
            for prefix in ["first.", "last."] {
                for (found, _) in code.match_indices(prefix) {
                    let at = statement.start + found + prefix.len();
                    if source.code.as_bytes()[at] != b'&' {
                        uses.push(at);
                    }
                }
            }
        }
        for &at in &uses {
            let anchor = self.skippable_by("first_last_not_in_by", at, number);
            self.add("first_last_not_in_by", vec![insert(at, "zz_")], vec![anchor]);
        }
        let merge = statements.iter().find(|s| source.first_word(s) == "merge");
        let by = statements.iter().find(|s| source.first_word(s) == "by");
        if let Some(by) = by {
            let firsts: Vec<Anchor> =
                uses.iter().map(|&at| self.skippable_by("first_last_not_in_by", at, number)).collect();
            let edits = vec![blank_statement(source, by)];
            if let Some(merge) = merge {
                let mut anchors = vec![self.skippable_by("merge_without_by", merge.start, number)];
                anchors.extend(firsts);
                self.add("merge_without_by", edits, anchors);
            } else if !firsts.is_empty() {
                self.add("first_last_not_in_by", edits, firsts);
            }
        }
        self.data_blocks(number, statements);
        self.truncations(number, statements);
    }

    /// An ELSE action replaced by the action of its IF-THEN statement, when both are one statement on one line.
    fn identical_branches(&mut self) {
        let source = self.source;
        for pair in source.statements.windows(2) {
            let (this, next) = (&pair[0], &pair[1]);
            let code = source.code_of(this);
            let found = words(code);
            if self.step_name(this) != "data"
                || source.first_word(this) != "if"
                || source.first_word(next) != "else"
                || found.iter().filter(|w| **w == "then").count() != 1
                || code.contains(['&', '%'])
                || source.code_of(next).contains(['&', '%'])
            {
                continue;
            }
            let then = code.find(" then").expect("the statement has THEN") + " then".len();
            let action = source.text[this.start + then..this.semicolon].trim();
            let else_action = source.text[next.start + "else".len()..next.semicolon].trim();
            let first = |action: &str| words(&action.to_ascii_lowercase()).first().map(|w| w.to_string());
            let compound = |action: &str| matches!(first(action).as_deref(), None | Some("do" | "if"));
            if compound(action) || compound(else_action) || action.contains('\n') || else_action.contains('\n') {
                continue;
            }
            if action == else_action {
                continue;
            }
            let edit = (next.start + "else".len(), next.semicolon, format!(" {action}"));
            self.one("identical_branches", edit, next.start);
        }
    }

    /// A first assignment of a one-character constant to a variable, inserted on the line of the DATA statement before
    /// every statement that reads data, when a later statement assigns a longer constant to the variable.
    fn truncations(&mut self, number: usize, statements: &[&Statement]) {
        let source = self.source;
        let header = statements[0];
        let last = statements.last().expect("a step has statements");
        let code = &source.code[header.start..last.semicolon];
        if source.has_macro(number, &self.macro_names)
            || code.contains(['&', '%'])
            || code.replace(' ', "").contains("length=")
        {
            return;
        }
        // The assignments of a quoted constant without suffix, by variable: the offset of the quote and the length.
        // The length is `None` when a double-quoted constant holds `&` or `%`, which resolve to text of unknown length.
        let mut constants: BTreeMap<&str, Vec<(usize, Option<usize>)>> = BTreeMap::new();
        for statement in &statements[1..] {
            for &(open, close) in source.strings.iter().filter(|s| s.0 > statement.start && s.0 < statement.semicolon) {
                let before = source.code[statement.start..open].trim_end();
                let Some(target) = before.strip_suffix('=').map(str::trim_end) else { continue };
                let name = target.bytes().rev().take_while(|&b| is_name(b)).count();
                let rest = target[..target.len() - name].trim_end();
                let assigned = rest.is_empty() || rest.ends_with(" then") || rest.ends_with("else") || rest == "then";
                let ascii = source.text[open..close].is_ascii();
                if name == 0 || !assigned || !ascii || !source.code[close + 1..statement.semicolon].trim().is_empty() {
                    continue;
                }
                let macro_text = source.text[open..open + 1] == *"\"" && source.text[open..close].contains(['&', '%']);
                let quote = &source.text[open..open + 1];
                let length = source.text[open + 1..close].replace(&quote.repeat(2), quote).chars().count();
                let length = (!macro_text).then_some(length);
                constants.entry(&target[target.len() - name..]).or_default().push((open, length));
            }
        }
        let declared = |variable: &str| {
            words(source.code_of(header)).contains(&variable)
                || statements.iter().any(|s| {
                    let found = words(source.code_of(s));
                    let declaring = ["length", "attrib", "format", "informat", "array", "retain", "input"];
                    found.first().is_some_and(|first| declaring.contains(first)) && found.contains(&variable)
                })
        };
        for (variable, assignments) in constants {
            let longer: Vec<usize> = assignments.iter().filter(|a| a.1.is_some_and(|n| n > 1)).map(|a| a.0).collect();
            if longer.is_empty() || declared(variable) || assignments.iter().any(|a| a.1.is_none()) {
                continue;
            }
            let first = format!(" if 0 then {variable} = \"x\";");
            let anchors = longer.iter().map(|&at| self.at("first_assignment_truncation", at)).collect();
            self.add("first_assignment_truncation", vec![insert(header.semicolon + 1, &first)], anchors);
        }
    }

    /// A zero-width character or a direction control after the first character of the first string of each step that
    /// is not a path, a name or macro text.
    fn lookalike_characters(&mut self) {
        let source = self.source;
        let characters = ['\u{200B}', '\u{2060}', '\u{FEFF}', '\u{202E}'];
        let mut done = BTreeSet::new();
        for &(open, close) in &source.strings {
            let Some(statement) = source.statements.iter().find(|s| s.start <= open && open < s.semicolon) else {
                continue;
            };
            let Some(step) = statement.step else { continue };
            let content = &source.text[open + 1..close];
            let code = source.code_of(statement);
            let excluded = ["%", "&", "file", "libname", "include", "ods", "symput", "symget"];
            if done.contains(&step)
                || content.chars().count() < 2
                || content.contains(['"', '\'', '&', '%'])
                || source.code.as_bytes().get(close + 1).is_some_and(|&b| is_name(b))
                || excluded.iter().any(|word| code.contains(word))
            {
                continue;
            }
            done.insert(step);
            let character = characters[self.seeds.len() % characters.len()];
            let after_first = open + 1 + content.chars().next().map_or(0, char::len_utf8);
            self.one("lookalike_character", insert(after_first, &character.to_string()), open);
        }
    }

    /// `do` and `select` with their `end`.
    fn data_blocks(&mut self, number: usize, statements: &[&Statement]) {
        let source = self.source;
        let mut open = Vec::new();
        for statement in statements {
            let found = words(source.code_of(statement));
            let first = found.first().copied().unwrap_or("");
            if first == "select" || first == "do" || found.last() == Some(&"do") {
                open.push(statement.start);
            } else if first == "end" {
                let opened = open.pop().expect("every end of the corpus has its do");
                let run = statements.last().expect("a step has statements");
                let anchors = [opened, statement.start, run.start]
                    .map(|at| self.skippable("data_do_without_end", at, Some(number)));
                self.add("data_do_without_end", vec![blank_statement(source, statement)], anchors.to_vec());
            }
        }
    }

    /// Removing the `run;` of a step that creates a macro variable which is referenced before the next step.
    fn runs_and_symputs(&mut self) {
        let source = self.source;
        for step in source.steps.iter().filter(|step| step.name == "data") {
            let mut created = Vec::new();
            for &index in &step.statements {
                let statement = &source.statements[index];
                let code = source.code_of(statement);
                if !words(code).iter().any(|w| *w == "symput" || *w == "symputx") {
                    continue;
                }
                let literal = source.strings.iter().find(|s| s.0 > statement.start && s.0 < statement.semicolon);
                let Some(&(from, to)) = literal else { continue };
                let name = &source.text[from + 1..to];
                let first_argument = source.code[statement.start..from].trim_end().ends_with('(');
                if !first_argument || !name.bytes().all(is_name) {
                    continue;
                }
                created.push(name.to_ascii_lowercase());
                let reference = format!(" zz_ref = \"&{name}\";");
                self.one("symputx_same_step", insert(statement.semicolon + 1, &reference), statement.start);
            }
            let last = *step.statements.last().expect("a step has statements");
            let run = &source.statements[last];
            if source.first_word(run) != "run" || created.is_empty() {
                continue;
            }
            let next = source.statements[last + 1..]
                .iter()
                .take_while(|s| !matches!(source.first_word(s), "data" | "proc" | "%macro"))
                .find_map(|s| {
                    let text = source.text[s.start..s.semicolon].to_ascii_lowercase();
                    let found = marked(&text, b'&').iter().find(|r| created.iter().any(|c| c == r.1)).map(|r| r.0);
                    found.map(|at| s.start + at)
                });
            if let Some(at) = next {
                let mut anchor = self.at("missing_run_before_use", at);
                // Without its `run;` the step takes in the statements up to the next step, and their macro code.
                let mut joined = source.statements[last + 1..]
                    .iter()
                    .take_while(|s| !matches!(source.first_word(s), "data" | "proc" | "%macro" | "%mend"));
                if joined.any(|s| source.is_macro_code(s, &self.macro_names)) {
                    anchor.rules.clear();
                }
                self.add("missing_run_before_use", vec![blank_statement(source, run)], vec![anchor]);
            }
        }
    }

    fn quotes_around_references(&mut self) {
        let source = self.source;
        for &(open, close) in &source.strings {
            let content = &source.text[open + 1..close];
            let lower = content.to_ascii_lowercase();
            let references = marked(&lower, b'&');
            if source.text.as_bytes()[open] != b'"' || content.contains('\'') || references.is_empty() {
                continue;
            }
            let statement = source.statements.iter().find(|s| s.start <= open && open < s.semicolon);
            let code = statement.map_or("", |s| source.code_of(s));
            let exempt = ["symget", "symput", "prx", "resolve", "execute", "%str", "%nrstr"];
            if exempt.iter().any(|word| code.contains(word)) {
                continue;
            }
            let mut anchor = self.at("amp_in_single_quotes", open);
            if !references.iter().any(|r| self.variables.contains(r.1)) {
                anchor.rules.clear();
            }
            let edits = vec![(open, open + 1, "'".to_string()), (close, close + 1, "'".to_string())];
            self.add("amp_in_single_quotes", edits, vec![anchor]);
        }
    }

    fn ods_and_include(&mut self) {
        let source = self.source;
        for (index, statement) in source.statements.iter().enumerate() {
            let found = words(source.code_of(statement));
            let first = found.first().copied().unwrap_or("");
            if first == "%include" {
                let literal = source.strings.iter().find(|s| s.0 > statement.start && s.0 < statement.semicolon);
                if let Some(&(from, to)) = literal
                    && !source.text[from..to].contains(['&', '%'])
                    && let Some(dot) = source.text[from..to].rfind(".sas")
                {
                    self.one("include_missing_file", insert(from + dot, "_missing"), statement.start);
                }
            }
            let destinations = ["rtf", "pdf", "excel", "html", "powerpoint", "word", "tagsets"];
            let Some(&destination) = found.get(1).filter(|d| first == "ods" && destinations.contains(d)) else {
                continue;
            };
            let same = |s: &&Statement| words(source.code_of(s)).starts_with(&["ods", destination]);
            let closes = |s: &Statement| words(source.code_of(s)).contains(&"close");
            if !closes(statement) || source.statements[index + 1..].iter().filter(same).any(closes) {
                continue;
            }
            let opened = source.statements[..index].iter().filter(same).rfind(|s| {
                let code = source.code_of(s).replace(' ', "");
                code.contains("file=") || code.contains("body=")
            });
            if let Some(opened) = opened {
                let anchor = self.at("ods_not_closed", opened.start);
                self.add("ods_not_closed", vec![blank_statement(source, statement)], vec![anchor]);
            }
        }
    }

    fn macro_references(&mut self) {
        let (source, macros) = (self.source, self.macros);
        for (at, name) in marked(&source.code, b'%') {
            let Some(parameters) = macros.get(name) else { continue };
            let after = at + 1 + name.len();
            self.one("undefined_macro_call", insert(after, "zz"), at);
            if !source.code[after..].starts_with('(') {
                continue;
            }
            let (mut depth, mut expect) = (0, false);
            for (i, byte) in source.code.bytes().enumerate().skip(after) {
                match byte {
                    b'(' => {
                        depth += 1;
                        expect = depth == 1;
                    }
                    b')' => depth -= 1,
                    b',' => expect = depth == 1,
                    _ if expect && is_name(byte) => {
                        expect = false;
                        let length = source.code[i..].bytes().take_while(|&b| is_name(b)).count();
                        let keyword = &source.code[i..i + length];
                        if parameters.iter().any(|p| p == keyword)
                            && source.code[i + length..].trim_start().starts_with('=')
                        {
                            let anchors =
                                vec![self.at("misspelled_keyword_param", i), self.at("misspelled_keyword_param", at)];
                            self.add("misspelled_keyword_param", vec![insert(i + length, "x")], anchors);
                        }
                    }
                    _ if !byte.is_ascii_whitespace() => expect = false,
                    _ => {}
                }
                if depth == 0 {
                    break;
                }
            }
        }
        // Once per statement, in code or in a double-quoted string.
        for statement in &source.statements {
            let text = source.text[statement.start..statement.semicolon].to_ascii_lowercase();
            let found = marked(&text, b'&').into_iter().find(|r| self.variables.contains(r.1));
            if let Some((offset, name)) = found {
                let at = statement.start + offset;
                self.one("undefined_macro_var", insert(at + 1 + name.len(), "zz"), at);
            }
        }
    }

    fn labels_and_functions(&mut self) {
        const FUNCTIONS: &[&str] = &[
            "abs",
            "cats",
            "catx",
            "ceil",
            "coalesce",
            "coalescec",
            "compress",
            "floor",
            "index",
            "input",
            "length",
            "max",
            "min",
            "missing",
            "n",
            "propcase",
            "put",
            "round",
            "scan",
            "strip",
            "substr",
            "sum",
            "upcase",
            "vvalue",
            "yrdif",
        ];
        let source = self.source;
        for statement in &source.statements {
            if !matches!(self.step_name(statement), "data" | "sql") {
                continue;
            }
            let code = source.code_of(statement);
            for (i, byte) in code.bytes().enumerate() {
                let start_of_name = is_name(byte)
                    && (i == 0
                        || !matches!(code.as_bytes()[i - 1], b'%' | b'.' | b'&') && !is_name(code.as_bytes()[i - 1]));
                if !start_of_name {
                    continue;
                }
                let length = code[i..].bytes().take_while(|&b| is_name(b)).count();
                let (name, rest) = (&code[i..i + length], code[i + length..].trim_start());
                if FUNCTIONS.contains(&name) && rest.starts_with('(') {
                    let at = statement.start + i;
                    self.one("misspelled_function", insert(at + length, "q"), at);
                }
                if (name == "goto" || name == "link") && self.step_name(statement) == "data" {
                    let label = rest.bytes().take_while(|&b| is_name(b)).count();
                    let at = statement.semicolon - rest.len() + label;
                    self.one("goto_missing_label", insert(at, "zz"), statement.start + i);
                }
            }
        }
    }

    /// Defects that need the data or a session to show. No rule of the contract covers them.
    fn runtime(&mut self) {
        let source = self.source;
        for statement in &source.statements {
            let code = source.code_of(statement);
            let first = source.first_word(statement);
            let step = self.step_name(statement);
            let input = ["raw.", "sdtm.", "adam."].iter().flat_map(|lib| code.match_indices(lib)).find(|(found, _)| {
                let before = code[..*found].trim_end();
                ["data=", "set", "from", "join"].iter().any(|word| before.ends_with(word))
            });
            if let Some((found, _)) = input {
                let name = code[found..].bytes().take_while(|&b| is_name(b) || b == b'.').count();
                self.one("missing_input_dataset", insert(statement.start + found + name, "_x"), statement.start);
            }
            if first == "keep" {
                let end = code[4..].trim_start();
                let at = statement.semicolon - end.len() + end.bytes().take_while(|&b| is_name(b)).count();
                self.one("misspelled_variable", insert(at, "_q"), statement.start);
            }
            if matches!(first, "if" | "where") && step == "data" {
                let literal = source.strings.iter().find(|s| {
                    s.0 > statement.start && s.0 < statement.semicolon && {
                        let before = source.code[statement.start..s.0].trim_end();
                        before.ends_with('=') && !before.contains("then")
                    }
                });
                if let Some(&(from, to)) = literal {
                    self.one("type_mismatch", (from, to + 1, "1".to_string()), from);
                }
            }
            if step == "sort" && first == "by" {
                let names = words(code);
                if names.len() >= 3 && names[1] != "descending" && names[2] != "descending" {
                    let swapped = format!("by {} {}", names[2], names[1]);
                    let rest = names[3..].iter().map(|n| format!(" {n}")).collect::<String>();
                    self.one("by_not_sorted", (statement.start, statement.semicolon, swapped + &rest), statement.start);
                }
            }
            if step == "sort"
                && let Some(found) = code.find("nodupkey")
            {
                let at = statement.start + found;
                self.one("many_to_many_merge", blank(source, at, at + "nodupkey".len()), at);
            }
            if step == "transpose" && first == "by" {
                let names = words(code);
                let edit = if names.len() > 2 {
                    let last = names[names.len() - 1];
                    let at = statement.semicolon - last.len();
                    blank(source, at, statement.semicolon)
                } else {
                    blank_statement(source, statement)
                };
                self.one("duplicate_transpose_id", edit, statement.start);
            }
            if first == "length"
                && let Some(found) = code.find('$')
            {
                let digits = code[found + 1..].trim_start();
                let width = digits.bytes().take_while(u8::is_ascii_digit).count();
                if digits[..width].parse::<u32>().is_ok_and(|width| width >= 8) {
                    let at = statement.semicolon - digits.len();
                    self.one("length_truncation", (at, at + width, "2".to_string()), statement.start);
                }
            }
        }
    }
}

/// The macros of the corpus with their keyword parameters.
fn macro_definitions(sources: &[Source]) -> BTreeMap<String, Vec<String>> {
    let mut macros = BTreeMap::new();
    for source in sources {
        for statement in source.statements.iter().filter(|s| source.first_word(s) == "%macro") {
            let code = source.code_of(statement);
            let name = words(code)[1].to_string();
            let parameters = code.split_once('(').map_or("", |(_, rest)| rest);
            let keywords = parameters.split(',').filter_map(|p| Some(p.split_once('=')?.0.trim().to_string()));
            assert!(macros.insert(name, keywords.collect()).is_none(), "{}: macro defined twice", source.path);
        }
    }
    macros
}

/// The masked body of each macro of the corpus.
fn macro_bodies(sources: &[Source]) -> BTreeMap<String, String> {
    let mut bodies = BTreeMap::new();
    for source in sources {
        let mut open = Vec::new();
        for statement in &source.statements {
            match source.first_word(statement) {
                "%macro" => open.push((words(source.code_of(statement))[1], statement.semicolon + 1)),
                "%mend" => {
                    let (name, from) = open.pop().expect("every %mend of the corpus has its %macro");
                    bodies.insert(name.to_string(), source.code[from..statement.start].to_string());
                }
                _ => {}
            }
        }
    }
    bodies
}

/// The macro functions, autocall macros and macro statements of the SAS 9.4 Macro Language Reference, and the keywords
/// of `%IF` and `%DO`. A body may use them without calling another macro. `%by` is left out, because it holds the word
/// `by`, and `%include` is left out, because it is not a macro statement.
const SAS_MACRO_WORDS: &[&str] = &[
    // Macro functions.
    "bquote",
    "nrbquote",
    "eval",
    "index",
    "length",
    "quote",
    "nrquote",
    "scan",
    "qscan",
    "str",
    "nrstr",
    "substr",
    "qsubstr",
    "superq",
    "symexist",
    "symglobl",
    "symlocal",
    "sysevalf",
    "sysfunc",
    "qsysfunc",
    "sysget",
    "sysmacexec",
    "sysmacexist",
    "sysmexecdepth",
    "sysmexecname",
    "sysprod",
    "unquote",
    "upcase",
    "qupcase",
    "kindex",
    "klength",
    "kscan",
    "qkscan",
    "ksubstr",
    "qksubstr",
    "kupcase",
    "qkupcase",
    // Autocall macros supplied with SAS.
    "cmpres",
    "qcmpres",
    "compstor",
    "datatyp",
    "left",
    "qleft",
    "lowcase",
    "qlowcase",
    "trim",
    "qtrim",
    "verify",
    "kverify",
    "kcmpres",
    "qkcmpres",
    "kleft",
    "qkleft",
    "klowcase",
    "qklowcase",
    "ktrim",
    "qktrim",
    // Macro statements and the keywords of %IF and %DO.
    "abort",
    "copy",
    "display",
    "do",
    "to",
    "while",
    "until",
    "end",
    "global",
    "goto",
    "if",
    "then",
    "else",
    "input",
    "let",
    "local",
    "put",
    "return",
    "symdel",
    "syscall",
    "sysexec",
    "syslput",
    "sysmacdelete",
    "sysrput",
    "window",
];

/// The macro variables that the source text of the corpus defines, plus the automatic ones it uses.
fn macro_variables(sources: &[Source], macros: &BTreeMap<String, Vec<String>>) -> BTreeSet<String> {
    let mut variables: BTreeSet<String> = macros.values().flatten().cloned().collect();
    variables.extend(["syscc", "sqlobs", "sysdate9"].map(String::from));
    for source in sources {
        for statement in &source.statements {
            let code = source.code_of(statement);
            let found = words(code);
            for (i, word) in found.iter().enumerate() {
                if matches!(*word, "%let" | "%do") {
                    variables.extend(found.get(i + 1).filter(|w| !w.starts_with('%')).map(|w| w.to_string()));
                }
                if matches!(*word, "%global" | "%local") {
                    variables.extend(found[i + 1..].iter().map(|w| w.to_string()));
                }
            }
            if let Some((_, into)) = code.split_once("into") {
                variables.extend(into.split(':').skip(1).filter_map(|p| words(p).first().map(|w| w.to_string())));
            }
            if found.contains(&"symputx")
                && let Some(&(from, to)) =
                    source.strings.iter().find(|s| s.0 > statement.start && s.0 < statement.semicolon)
            {
                variables.insert(source.text[from + 1..to].to_ascii_lowercase());
            }
        }
    }
    variables
}

/// Every seed of every applicable site of the clean files.
pub fn mutants(sources: &[Source]) -> Vec<Seed> {
    let macros = macro_definitions(sources);
    let variables = macro_variables(sources, &macros);
    let bodies = macro_bodies(sources);
    let mut seeds = Vec::new();
    for source in sources {
        let mut seeder = Seeder {
            source,
            macros: &macros,
            macro_names: macros.keys().cloned().collect(),
            bodies: &bodies,
            variables: &variables,
            seeds: Vec::new(),
        };
        seeder.semicolons();
        seeder.parens_and_quotes();
        seeder.macro_blocks();
        seeder.steps();
        seeder.runs_and_symputs();
        seeder.quotes_around_references();
        seeder.ods_and_include();
        seeder.macro_references();
        seeder.labels_and_functions();
        seeder.identical_branches();
        seeder.lookalike_characters();
        seeder.runtime();
        // Last, because `lookalike_characters` picks its character by the number of seeds before it.
        seeder.unknown_proc_options();
        seeds.append(&mut seeder.seeds);
    }
    seeds
}

/// A hand-written seed file. Each defect line carries the marker `/*@class*/`.
pub fn hand_written(name: &str, text: String) -> Seed {
    let mut classes = Vec::new();
    let mut anchors = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if let Some((_, marker)) = line.split_once("/*@") {
            let class = marker.split_once("*/").expect("the marker is closed").0;
            classes.push(entry(class));
            anchors.push(Anchor { line: index + 1, rules: entry(class).2.to_vec(), range: None });
        }
    }
    assert_eq!(classes.len(), 1, "{name}: a seed file marks one defect line");
    let (class, is_static, _) = classes[0];
    if class == "unknown_proc_option" {
        let line = text.lines().nth(anchors[0].line - 1).expect("the marker line");
        let lower = line.to_ascii_lowercase();
        let found: Vec<usize> = lower.match_indices(INVENTED).map(|(at, _)| at).collect();
        assert_eq!(found.len(), 1, "{name}: the marked line holds {INVENTED} once");
        let column = line[..found[0]].encode_utf16().count() + 1;
        anchors[0].range = Some([anchors[0].line, column, anchors[0].line, column + INVENTED.len()]);
    }
    Seed { class, is_static, file: name.to_string(), text, anchors, hand_written: true }
}
