//! A SAS reader just good enough to find seeding sites in the clinical corpus: it masks comments, string contents and
//! data lines, splits statements at `;`, and groups them into steps and macro definitions. It reads only the corpus,
//! which is ASCII and written in one style. It is not a parser of SAS and shares no code with the validator.

use std::collections::BTreeSet;

pub struct Statement {
    /// Byte offset of the first character that is not white space.
    pub start: usize,
    /// Byte offset of the `;`.
    pub semicolon: usize,
    /// Index of the enclosing `%macro`, `None` in open code.
    pub in_macro: Option<usize>,
    pub step: Option<usize>,
}

pub struct Step {
    /// `data` or the procedure name.
    pub name: String,
    pub statements: Vec<usize>,
}

pub struct Source {
    pub path: String,
    pub text: String,
    /// `text` in lower case with comments, string contents and data lines blanked. Same length as `text`.
    pub code: String,
    /// Offsets of the opening and closing quote of every string literal.
    pub strings: Vec<(usize, usize)>,
    pub statements: Vec<Statement>,
    pub steps: Vec<Step>,
}

pub fn is_name(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// The names, `%names` and `&names` of a piece of code.
pub fn words(code: &str) -> Vec<&str> {
    code.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '%' || c == '&'))
        .filter(|word| !word.is_empty())
        .collect()
}

/// The offset and name of every `marker` followed by a name, such as `&x` or `%m`.
pub fn marked(code: &str, marker: u8) -> Vec<(usize, &str)> {
    let bytes = code.as_bytes();
    (0..bytes.len())
        .filter(|&i| bytes[i] == marker && bytes.get(i + 1).is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_'))
        .map(|i| {
            let end = (i + 1..bytes.len()).find(|&j| !is_name(bytes[j])).unwrap_or(bytes.len());
            (i, &code[i + 1..end])
        })
        .collect()
}

impl Source {
    pub fn new(path: &str, text: String) -> Source {
        assert!(text.is_ascii(), "{path}: the corpus is ASCII, so bytes and columns agree");
        let (code, strings) = mask(&text);
        let mut source = Source { path: path.to_string(), text, code, strings, statements: Vec::new(), steps: vec![] };
        source.split();
        source
    }

    pub fn line(&self, offset: usize) -> usize {
        self.text[..offset].bytes().filter(|&byte| byte == b'\n').count() + 1
    }

    pub fn code_of(&self, statement: &Statement) -> &str {
        &self.code[statement.start..statement.semicolon]
    }

    pub fn first_word(&self, statement: &Statement) -> &str {
        words(self.code_of(statement)).first().copied().unwrap_or("")
    }

    fn split(&mut self) {
        let (mut start, mut macros, mut open_macros, mut step) = (0, 0, Vec::new(), None::<usize>);
        for (semicolon, _) in self.code.match_indices(';') {
            let from = start + (self.code[start..semicolon].len() - self.code[start..semicolon].trim_start().len());
            start = semicolon + 1;
            if from >= semicolon {
                continue;
            }
            let found = words(&self.code[from..semicolon]);
            let first = found.first().copied().unwrap_or("");
            let option = self.code[from + first.len()..semicolon].trim_start().starts_with('=');
            if first == "%macro" {
                open_macros.push(macros);
                macros += 1;
                step = None;
            }
            if (first == "data" || first == "proc") && !option {
                let name = if first == "data" { "data" } else { found.get(1).copied().unwrap_or("") };
                self.steps.push(Step { name: name.to_string(), statements: Vec::new() });
                step = Some(self.steps.len() - 1);
            }
            let index = self.statements.len();
            if let Some(step) = step {
                self.steps[step].statements.push(index);
            }
            self.statements.push(Statement { start: from, semicolon, in_macro: open_macros.last().copied(), step });
            let interactive = step.is_some_and(|i| matches!(self.steps[i].name.as_str(), "sql" | "datasets"));
            if first == "quit" || (first == "run" && !interactive) || first == "%mend" {
                step = None;
            }
            if first == "%mend" {
                open_macros.pop();
            }
        }
    }

    /// Whether the step holds a macro call statement, `%IF` or `%DO`, which the contract lets a rule skip.
    pub fn has_macro(&self, step: usize, macros: &BTreeSet<String>) -> bool {
        self.steps[step].statements.iter().any(|&i| self.is_macro_code(&self.statements[i], macros))
    }

    /// Whether a statement holds `%IF` or `%DO`, or is a call of a corpus macro. A call inside an expression, such as
    /// `x = %m(a);`, is not a macro call statement.
    pub fn is_macro_code(&self, statement: &Statement, macros: &BTreeSet<String>) -> bool {
        let code = self.code_of(statement);
        let called = marked(code, b'%').first().is_some_and(|(at, name)| *at == 0 && macros.contains(*name));
        called || marked(code, b'%').iter().any(|(_, name)| *name == "if" || *name == "do")
    }
}

/// Returns the masked code and the string literals.
fn mask(text: &str) -> (String, Vec<(usize, usize)>) {
    let bytes = text.as_bytes();
    let mut code = text.to_ascii_lowercase().into_bytes();
    let mut strings = Vec::new();
    let blank = |code: &mut Vec<u8>, from: usize, to: usize| {
        code[from..to].iter_mut().filter(|byte| **byte != b'\n' && **byte != b'\r').for_each(|byte| *byte = b' ');
    };
    let find = |from: usize, what: &str| text[from..].find(what).map_or(bytes.len(), |i| from + i);
    let (mut i, mut statement_start) = (0, true);
    while i < bytes.len() {
        let byte = bytes[i];
        if byte == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let end = (find(i + 2, "*/") + 2).min(bytes.len());
            blank(&mut code, i, end);
            i = end;
        } else if statement_start && (byte == b'*' || (byte == b'%' && bytes.get(i + 1) == Some(&b'*'))) {
            let end = (find(i, ";") + 1).min(bytes.len());
            blank(&mut code, i, end);
            i = end;
        } else if byte == b'"' || byte == b'\'' {
            let mut end = i + 1;
            while end < bytes.len() && (bytes[end] != byte || bytes.get(end + 1) == Some(&byte)) {
                end += if bytes[end] == byte { 2 } else { 1 };
            }
            strings.push((i, end.min(bytes.len() - 1)));
            blank(&mut code, i + 1, end.min(bytes.len()));
            i = end + 1;
            statement_start = false;
        } else if byte == b';' {
            let previous = text[..i].rsplit(';').next().unwrap_or("").trim().to_ascii_lowercase();
            i += 1;
            statement_start = true;
            if previous.ends_with("datalines") || previous.ends_with("cards") {
                let end = find(i, "\n;");
                blank(&mut code, i, end);
                i = end;
            }
        } else {
            statement_start &= byte.is_ascii_whitespace();
            i += 1;
        }
    }
    (String::from_utf8(code).expect("the corpus is ASCII"), strings)
}
