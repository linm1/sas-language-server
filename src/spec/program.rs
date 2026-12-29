//! A QC program as the comparison reads it: its code without comments, and its DATALINES blocks.

/// The DATALINES lines of a dataset with their line numbers.
pub type Block = Vec<(usize, String)>;

/// The code of a program, one line for each line of its text, and its blocks by dataset name.
#[derive(Default)]
pub struct Program {
    pub code: Vec<String>,
    blocks: Vec<(String, Block)>,
}

impl Program {
    /// Returns the block of a dataset when it has lines.
    pub fn block(&self, name: &str) -> Option<&Block> {
        self.blocks.iter().find(|(known, _)| known == name).map(|(_, block)| block).filter(|block| !block.is_empty())
    }
}

/// White space as Python knows it.
pub fn is_space(character: char) -> bool {
    character.is_whitespace() || matches!(character, '\x1c'..='\x1f')
}

pub fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(is_space).filter(|word| !word.is_empty())
}

/// Splits a text at the line ends of Python's universal newlines and `splitlines`.
fn lines(text: &str) -> Vec<&str> {
    let ends =
        |c: char| matches!(c, '\n' | '\r' | '\x0b' | '\x0c' | '\x1c'..='\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}');
    let mut found = Vec::new();
    let (mut start, mut returned) = (0, false);
    for (at, character) in text.char_indices() {
        if ends(character) {
            if !(returned && character == '\n') {
                found.push(&text[start..at]);
            }
            start = at + character.len_utf8();
        }
        returned = character == '\r';
    }
    if start < text.len() {
        found.push(&text[start..]);
    }
    found
}

pub fn parse(text: &str) -> Program {
    let mut program = Program::default();
    let mut quote = None;
    let (mut in_comment, mut in_star) = (false, false);
    let mut block: Option<usize> = None;
    let mut statement = String::new();
    // Whether the statement holds only white space so far, which is not searched again for every character.
    let mut blank = true;
    let mut dataset = String::new();
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for (index, line) in lines(text).into_iter().enumerate() {
        if let Some(open) = block {
            if line.trim_start_matches(is_space).starts_with(';') {
                block = None;
            } else {
                program.blocks[open].1.push((index + 1, line.to_string()));
            }
            program.code.push(String::new());
            continue;
        }
        let mut out = String::new();
        let mut characters = line.chars().peekable();
        while let Some(character) = characters.next() {
            let next = characters.peek().copied();
            if in_comment {
                if character == '*' && next == Some('/') {
                    characters.next();
                    in_comment = false;
                }
                continue;
            }
            if in_star {
                in_star = character != ';';
            } else if let Some(open) = quote {
                out.push(character);
                statement.push(character);
                blank &= is_space(character);
                if character == open {
                    quote = None;
                }
            } else if character == '/' && next == Some('*') {
                characters.next();
                in_comment = true;
            } else if blank && (character == '*' || character == '%' && next == Some('*')) {
                in_star = true;
            } else {
                out.push(character);
                if matches!(character, '"' | '\'') {
                    quote = Some(character);
                }
                if character != ';' {
                    statement.push(character);
                    blank &= is_space(character);
                    continue;
                }
                let lower = statement.to_lowercase();
                let found: Vec<&str> = words(&lower).collect();
                if found.len() > 1 && found[0] == "data" {
                    let name = found[1].split('(').next().unwrap_or_default();
                    dataset = name.strip_prefix("work.").unwrap_or(name).to_string();
                } else if found == ["datalines"] || found == ["cards"] {
                    let known = program.blocks.iter().position(|(name, _)| *name == dataset);
                    block = Some(known.unwrap_or_else(|| {
                        program.blocks.push((dataset.clone(), Vec::new()));
                        program.blocks.len() - 1
                    }));
                }
                statement.clear();
                blank = true;
            }
        }
        statement.push(' ');
        program.code.push(out);
    }
    program
}

/// One string, lower-cased outside quotes and single-spaced, with the line number of each character.
pub struct Normalised {
    text: Vec<char>,
    lines: Vec<usize>,
}

pub fn normalise<S: AsRef<str>>(source: &[S]) -> Normalised {
    let mut result = Normalised { text: Vec::new(), lines: Vec::new() };
    let mut quote = None;
    for (index, line) in source.iter().enumerate() {
        for character in line.as_ref().chars().chain(['\n']) {
            let mut push = |character: char| {
                result.text.push(character);
                result.lines.push(index + 1);
            };
            match quote {
                Some(open) => {
                    if character == open {
                        quote = None;
                    }
                    push(character);
                }
                None if is_space(character) => {
                    if result.text.last().is_some_and(|last| *last != ' ') {
                        result.text.push(' ');
                        result.lines.push(index + 1);
                    }
                }
                None => {
                    if matches!(character, '"' | '\'') {
                        quote = Some(character);
                    }
                    character.to_lowercase().for_each(push);
                }
            }
        }
    }
    result
}

fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

impl Normalised {
    /// Returns the line numbers where a needle starts, on word boundaries.
    pub fn occurrences(&self, needle: &str) -> Vec<usize> {
        let mut wanted = normalise(&[needle]).text;
        while wanted.last().is_some_and(|c| is_space(*c)) {
            wanted.pop();
        }
        let head = wanted.first().is_some_and(|c| is_word(*c));
        let tail = wanted.last().is_some_and(|c| is_word(*c));
        let mut found = Vec::new();
        let mut at = 0;
        while at + wanted.len() <= self.text.len() && !wanted.is_empty() {
            let end = at + wanted.len();
            if self.text[at..end] == wanted[..]
                && !(head && at > 0 && (is_word(self.text[at - 1]) || self.text[at - 1] == '&'))
                && !(tail && self.text.get(end).is_some_and(|c| is_word(*c)))
            {
                found.push(self.lines[at]);
                at = end;
            } else {
                at += 1;
            }
        }
        found
    }
}
