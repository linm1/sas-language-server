//! Tests of SAS028 and SAS030, the rules that read one document.

use lsp_types::{DiagnosticSeverity, Url};

use super::{Finding, findings};
use crate::document::Document;
use crate::language::Dialect;
use crate::text::Encoding;
use crate::workspace::Workspace;

fn found_in(text: &str, rule: &str, encoding: Encoding) -> Vec<Finding> {
    let document = Document::new(Url::parse("file:///a.sas").unwrap(), Dialect::Sas, 1, text.to_string(), encoding);
    findings(&Workspace::default(), &document).into_iter().filter(|finding| finding.rule == rule).collect()
}

fn found(text: &str, rule: &str) -> Vec<Finding> {
    found_in(text, rule, Encoding::Utf16)
}

/// The 0-based line, start character and end character of each finding of a rule.
fn ranges(text: &str, rule: &str, encoding: Encoding) -> Vec<(u32, u32, u32)> {
    found_in(text, rule, encoding)
        .iter()
        .map(|f| {
            assert_eq!(f.range.start.line, f.range.end.line, "{rule} in {text:?}: the range is on one line");
            (f.range.start.line, f.range.start.character, f.range.end.character)
        })
        .collect()
}

fn none(programs: &[&str], rule: &str) {
    for program in programs {
        let found = found(program, rule);
        assert!(found.is_empty(), "{rule} in {program:?}: {:?}", found.iter().map(|f| &f.message).collect::<Vec<_>>());
    }
}

const SAS028_MESSAGE: &str = "The THEN and ELSE actions of this IF statement are the same";
const SAS028_HINT: &str = "Correct the action that is wrong, or keep one action without the IF statement.";

#[test]
fn sas028_example_of_the_specification() {
    let text = "data a;\n  set b;\n  if sex = \"M\" then sexn = 1; else sexn = 1;\n  if trt then do; x = 1; y = \"A\"; end;\n  else do;\n    x = 1;   /* same */\n    Y = \"A\";\n  end;\nrun;\n";
    // Line 3, columns 31 to 35, and line 5, columns 3 to 7, as 0-based characters.
    assert_eq!(ranges(text, "SAS028", Encoding::Utf16), [(2, 30, 34), (4, 2, 6)]);
    for finding in found(text, "SAS028") {
        assert_eq!(finding.message, SAS028_MESSAGE);
        assert_eq!(finding.hint, SAS028_HINT);
        assert_eq!(finding.severity(), DiagnosticSeverity::WARNING);
    }
}

#[test]
fn sas028_compares_letters_outside_quotes_without_case() {
    let upper = "data a;\n  if trt then do; x = 1; y = \"A\"; end;\n  else do; x = 1; Y = \"A\"; end;\nrun;\n";
    assert_eq!(ranges(upper, "SAS028", Encoding::Utf16), [(2, 2, 6)]);
    let keywords = "data a;\n  IF t THEN Sexn = 1; ELSE sexN = 1;\nrun;\n";
    assert_eq!(ranges(keywords, "SAS028", Encoding::Utf16), [(1, 22, 26)]);
    let functions = "data a;\n  if t then y = UPCASE(x); else y = upcase(X);\nrun;\n";
    assert_eq!(ranges(functions, "SAS028", Encoding::Utf16), [(1, 27, 31)]);
    none(
        &[
            "data a;\n  if trt then do; x = 1; y = \"a\"; end;\n  else do; x = 1; y = \"A\"; end;\nrun;\n",
            "data a;\n  if t then y = 'abc'; else y = 'ABC';\nrun;\n",
            "data a;\n  if t then y = \"Yes\"; else y = 'yes';\nrun;\n",
        ],
        "SAS028",
    );
}

#[test]
fn sas028_ignores_comments_and_runs_of_white_space() {
    let comment = "data a;\n  if t then x = /* one */ 1; else x = 1;\nrun;\n";
    assert_eq!(ranges(comment, "SAS028", Encoding::Utf16), [(1, 29, 33)]);
    let spaces = "data a;\n  if t then x  =   1; else x = 1;\nrun;\n";
    assert_eq!(ranges(spaces, "SAS028", Encoding::Utf16), [(1, 22, 26)]);
    let lines = "data a;\n  if t then\n    x = 1;\n  else\n    x = 1;\nrun;\n";
    assert_eq!(ranges(lines, "SAS028", Encoding::Utf16), [(3, 2, 6)]);
    let groups =
        "data a;\n  if t then do;\n    x = 1; * first;\n    y = 2;\n  end;\n  else do; x = 1; y = 2; end;\nrun;\n";
    assert_eq!(ranges(groups, "SAS028", Encoding::Utf16), [(5, 2, 6)]);
    // A comment does not hide a difference.
    none(&["data a;\n  if t then x = 1; else x = /* 1 */ 2;\nrun;\n"], "SAS028");
}

#[test]
fn sas028_needs_the_same_statement_or_the_same_do_group() {
    none(
        &[
            "data a;\n  if t then x = 1; else x = 2;\nrun;\n",
            "data a;\n  if t then x = 1; else y = 1;\nrun;\n",
            "data a;\n  if t then x = 1; else do; x = 1; end;\nrun;\n",
            "data a;\n  if t then do; x = 1; y = 2; end; else do; y = 2; x = 1; end;\nrun;\n",
            "data a;\n  if t then x = 1;\nrun;\n",
            "data a;\n  if t then output; else delete;\nrun;\n",
        ],
        "SAS028",
    );
    let statements = "data a;\n  if t then output; else output;\nrun;\n";
    assert_eq!(ranges(statements, "SAS028", Encoding::Utf16), [(1, 20, 24)]);
}

#[test]
fn sas028_white_space_outside_strings_only_separates_tokens() {
    let text = "data a;\n  if t then x=1; else x = 1;\nrun;\n";
    assert_eq!(ranges(text, "SAS028", Encoding::Utf16), [(1, 17, 21)]);
    let calls = "data a;\n  if t then y=put( x ,3.); else y = put(x, 3.);\nrun;\n";
    assert_eq!(ranges(calls, "SAS028", Encoding::Utf16), [(1, 27, 31)]);
    // White space inside a string is part of the value.
    none(&["data a;\n  if t then y = \"a b\"; else y = \"a  b\";\nrun;\n"], "SAS028");
}

#[test]
fn sas028_checks_each_nested_if_statement_on_its_own() {
    // The ELSE belongs to the inner IF, whose actions are the same.
    let inner = "data a;\n  if a then if b then x=1; else x=1;\nrun;\n";
    assert_eq!(ranges(inner, "SAS028", Encoding::Utf16), [(1, 27, 31)]);
    // The inner `if b` statement has the same actions, the outer statement does not.
    let chain = "data a;\n  if a then x=1; else if b then x=2; else x=2;\nrun;\n";
    assert_eq!(ranges(chain, "SAS028", Encoding::Utf16), [(1, 37, 41)]);
}

#[test]
fn sas028_no_finding_when_the_else_action_is_an_if_statement() {
    none(
        &[
            "data a;\n  if a then x = 1; else if b then x = 1; else x = 2;\nrun;\n",
            "data a;\n  if a then x = 1;\n  else if a then x = 1;\nrun;\n",
        ],
        "SAS028",
    );
}

#[test]
fn sas028_no_finding_when_an_action_is_empty() {
    none(
        &[
            "data a;\n  if t then; else;\nrun;\n",
            "data a;\n  if t then ; else x = 1;\nrun;\n",
            "data a;\n  if t then x = 1; else ;\nrun;\n",
            "data a;\n  if t then do; end; else do; end;\nrun;\n",
            "data a;\n  if t then do; end; else x = 1;\nrun;\n",
        ],
        "SAS028",
    );
}

#[test]
fn sas028_no_finding_when_an_action_holds_macro_code() {
    none(
        &[
            "data a;\n  if t then %setx; else %setx;\nrun;\n",
            "data a;\n  if t then x = %getx(1); else x = %getx(1);\nrun;\n",
            "data a;\n  if t then x = &v; else x = &v;\nrun;\n",
            "data a;\n  if t then x = \"&v\"; else x = \"&v\";\nrun;\n",
            "%macro m;\ndata a;\n  if t then do; %if &d %then %do; x = 1; %end; end;\n  else do; %if &d %then %do; x = 1; %end; end;\nrun;\n%mend m;\n",
            "%macro m;\ndata a;\n  if t then do; %do i = 1 %to 2; x = 1; %end; end;\n  else do; %do i = 1 %to 2; x = 1; %end; end;\nrun;\n%mend m;\n",
        ],
        "SAS028",
    );
}

#[test]
fn sas028_text_in_strings_that_the_macro_processor_does_not_resolve_is_not_macro_code() {
    let percent = "data a;\n  if t then x = \"50%\"; else x = \"50%\";\nrun;\n";
    assert_eq!(ranges(percent, "SAS028", Encoding::Utf16), [(1, 23, 27)]);
    let ampersand = "data a;\n  if t then y = 'R&D'; else y = 'R&D';\nrun;\n";
    assert_eq!(ranges(ampersand, "SAS028", Encoding::Utf16), [(1, 23, 27)]);
    let reference = "data a;\n  if t then y = '&v'; else y = '&v';\nrun;\n";
    assert_eq!(ranges(reference, "SAS028", Encoding::Utf16), [(1, 22, 26)]);
    let call = "data a;\n  if t then y = 'a%b'; else y = 'a%b';\nrun;\n";
    assert_eq!(ranges(call, "SAS028", Encoding::Utf16), [(1, 23, 27)]);
    none(
        &[
            "data a;\n  if t then y = \"&v\"; else y = \"&v\";\nrun;\n",
            "data a;\n  if t then y = \"a%b\"; else y = \"a%b\";\nrun;\n",
            "data a;\n  if t then y = \"%m(1)\"; else y = \"%m(1)\";\nrun;\n",
            "data a;\n  if t then y = &v; else y = &v;\nrun;\n",
            "%macro m;\ndata a;\n  if t then %put x; else %put x;\nrun;\n%mend m;\n",
        ],
        "SAS028",
    );
}

#[test]
fn sas028_applies_to_an_if_statement_in_a_proc_report_compute_block() {
    let text = "proc report data=a;\n  column x y;\n  compute y;\n    if x then call define(_row_, \"style\", \"style=[color=red]\"); else call define(_row_, \"style\", \"style=[color=red]\");\n  endcomp;\nrun;\n";
    // Line 4, column 65.
    assert_eq!(ranges(text, "SAS028", Encoding::Utf16), [(3, 64, 68)]);
}

#[test]
fn sas028_no_finding_for_macro_if_where_or_sql_case() {
    none(
        &[
            "%macro m(a);\n  %if &a = 1 %then %put same; %else %put same;\n%mend m;\n",
            "%macro m(a);\n  %if &a = 1 %then %do; %put same; %end; %else %do; %put same; %end;\n%mend m;\n",
            "data a;\n  set b;\n  where ifn(t, 1, 1) = 1;\nrun;\n",
            "proc sql;\n  create table c as select case when x = 1 then 'A' else 'A' end as y from b;\nquit;\n",
            "proc sql;\n  select * from b where case when x then 1 else 1 end = 1;\nquit;\n",
        ],
        "SAS028",
    );
}

#[test]
fn sas028_columns_count_utf16_code_units_or_bytes() {
    // `é` is one UTF-16 code unit and two UTF-8 bytes, `😀` is two UTF-16 code units and four UTF-8 bytes.
    let text = "data a;\n  if s = \"é😀\" then y = 1; else y = 1;\nrun;\n";
    assert_eq!(ranges(text, "SAS028", Encoding::Utf16), [(1, 27, 31)]);
    assert_eq!(ranges(text, "SAS028", Encoding::Utf8), [(1, 30, 34)]);
}

const OUTSIDE_HINT: &str = "Replace it with the ASCII character it looks like, such as \" ' - or a space.";
const INSIDE_HINT: &str = "Remove the character, or write it with a hex constant when it is intended.";

/// The characters of SAS030 with their Unicode names, and whether SAS030 reports them inside quoted strings.
const CHARACTERS: [(char, &str, bool); 22] = [
    ('\u{2018}', "U+2018 LEFT SINGLE QUOTATION MARK", false),
    ('\u{2019}', "U+2019 RIGHT SINGLE QUOTATION MARK", false),
    ('\u{201C}', "U+201C LEFT DOUBLE QUOTATION MARK", false),
    ('\u{201D}', "U+201D RIGHT DOUBLE QUOTATION MARK", false),
    ('\u{2013}', "U+2013 EN DASH", false),
    ('\u{2014}', "U+2014 EM DASH", false),
    ('\u{2212}', "U+2212 MINUS SIGN", false),
    ('\u{00A0}', "U+00A0 NO-BREAK SPACE", false),
    ('\u{200B}', "U+200B ZERO WIDTH SPACE", true),
    ('\u{200C}', "U+200C ZERO WIDTH NON-JOINER", true),
    ('\u{200D}', "U+200D ZERO WIDTH JOINER", true),
    ('\u{2060}', "U+2060 WORD JOINER", true),
    ('\u{FEFF}', "U+FEFF ZERO WIDTH NO-BREAK SPACE", true),
    ('\u{202A}', "U+202A LEFT-TO-RIGHT EMBEDDING", true),
    ('\u{202B}', "U+202B RIGHT-TO-LEFT EMBEDDING", true),
    ('\u{202C}', "U+202C POP DIRECTIONAL FORMATTING", true),
    ('\u{202D}', "U+202D LEFT-TO-RIGHT OVERRIDE", true),
    ('\u{202E}', "U+202E RIGHT-TO-LEFT OVERRIDE", true),
    ('\u{2066}', "U+2066 LEFT-TO-RIGHT ISOLATE", true),
    ('\u{2067}', "U+2067 RIGHT-TO-LEFT ISOLATE", true),
    ('\u{2068}', "U+2068 FIRST STRONG ISOLATE", true),
    ('\u{2069}', "U+2069 POP DIRECTIONAL ISOLATE", true),
];

#[test]
fn sas030_example_of_the_specification() {
    let text = "data a;\n  x = \u{201C}Yes\u{201D};\n  label y = \"Don\u{2019}t know\";\n  z = \"A\u{200B}B\";   /* U+200B between A and B */\n  w = 5 \u{2212} 2;\nrun;\n";
    // Line 2 columns 7 and 11, line 4 column 9, line 5 column 9, as 0-based characters.
    assert_eq!(ranges(text, "SAS030", Encoding::Utf16), [(1, 6, 7), (1, 10, 11), (3, 8, 9), (4, 8, 9)]);
    // In bytes: `“` and `”` are three bytes each.
    assert_eq!(ranges(text, "SAS030", Encoding::Utf8), [(1, 6, 9), (1, 12, 15), (3, 8, 11), (4, 8, 11)]);
    let found = found(text, "SAS030");
    let messages: Vec<&str> = found.iter().map(|f| f.message.as_str()).collect();
    assert_eq!(
        messages,
        [
            "U+201C LEFT DOUBLE QUOTATION MARK is not SAS syntax",
            "U+201D RIGHT DOUBLE QUOTATION MARK is not SAS syntax",
            "U+200B ZERO WIDTH SPACE is invisible in this string",
            "U+2212 MINUS SIGN is not SAS syntax",
        ]
    );
    let hints: Vec<&str> = found.iter().map(|f| f.hint.as_str()).collect();
    assert_eq!(hints, [OUTSIDE_HINT, OUTSIDE_HINT, INSIDE_HINT, OUTSIDE_HINT]);
    assert!(found.iter().all(|f| f.severity() == DiagnosticSeverity::WARNING));
}

#[test]
fn sas030_every_character_outside_strings() {
    for (character, name, _) in CHARACTERS {
        let text = format!("data a;\n  x = 1 {character} 2;\nrun;\n");
        let found = found(&text, "SAS030");
        assert_eq!(found.len(), 1, "{name}: {:?}", found.iter().map(|f| &f.message).collect::<Vec<_>>());
        assert_eq!(found[0].message, format!("{name} is not SAS syntax"));
        assert_eq!(found[0].hint, OUTSIDE_HINT);
        assert_eq!(ranges(&text, "SAS030", Encoding::Utf16), [(1, 8, 9)], "{name}");
        let bytes = character.len_utf8() as u32;
        assert_eq!(ranges(&text, "SAS030", Encoding::Utf8), [(1, 8, 8 + bytes)], "{name}");
    }
}

#[test]
fn sas030_inside_strings_only_zero_width_characters_and_direction_controls() {
    for (character, name, in_strings) in CHARACTERS {
        for quote in ['"', '\''] {
            let text = format!("data a;\n  x = {quote}A{character}B{quote};\nrun;\n");
            let found = found(&text, "SAS030");
            if in_strings {
                assert_eq!(found.len(), 1, "{name} in {text:?}");
                assert_eq!(found[0].message, format!("{name} is invisible in this string"));
                assert_eq!(found[0].hint, INSIDE_HINT);
                assert_eq!(ranges(&text, "SAS030", Encoding::Utf16), [(1, 8, 9)], "{name}");
            } else {
                assert!(
                    found.is_empty(),
                    "{name} in {text:?}: {:?}",
                    found.iter().map(|f| &f.message).collect::<Vec<_>>()
                );
            }
        }
    }
    // A doubled quote does not end the string.
    let doubled = "data a;\n  x = \"say \"\"hi\"\" \u{2014} \u{200B}\";\n  y = 'it''s \u{2019}';\nrun;\n";
    assert_eq!(ranges(doubled, "SAS030", Encoding::Utf16), [(1, 20, 21)]);
}

#[test]
fn sas030_nothing_inside_comments() {
    none(
        &[
            "data a;\n  x = 1; /* \u{201C}Yes\u{201D} \u{2013} \u{200B} \u{202E} */\nrun;\n",
            "* Don\u{2019}t \u{2014} \u{200B} \u{00A0};\ndata a;\n  x = 1;\nrun;\n",
            "data a;\n  * \u{201C}quoted\u{201D} \u{2212} 1;\n  x = 1;\nrun;\n",
            "%macro m;\n  %* \u{2018}note\u{2019} \u{200D};\n%mend m;\n",
            "/*\n  \u{FEFF} \u{2066} \u{2069}\n*/\ndata a; run;\n",
        ],
        "SAS030",
    );
}

#[test]
fn sas030_byte_order_mark_only_at_the_start_of_the_file() {
    none(&["\u{FEFF}data a;\n  x = 1;\nrun;\n"], "SAS030");
    let later = "\u{FEFF}data a;\n\u{FEFF}  x = 1;\nrun;\n";
    assert_eq!(ranges(later, "SAS030", Encoding::Utf16), [(1, 0, 1)]);
    assert_eq!(ranges(later, "SAS030", Encoding::Utf8), [(1, 0, 3)]);
    let found = found(later, "SAS030");
    assert_eq!(found[0].message, "U+FEFF ZERO WIDTH NO-BREAK SPACE is not SAS syntax");
    // Two marks at the start: the second is not a byte order mark.
    assert_eq!(ranges("\u{FEFF}\u{FEFF}data a; run;\n", "SAS030", Encoding::Utf16), [(0, 1, 2)]);
    assert_eq!(ranges("\u{FEFF}\u{FEFF}data a; run;\n", "SAS030", Encoding::Utf8), [(0, 3, 6)]);
}

#[test]
fn sas030_one_finding_per_character() {
    let text = "data a;\n  x = \u{201C}\u{201C}A\u{2013}\u{2013};\nrun;\n";
    assert_eq!(ranges(text, "SAS030", Encoding::Utf16), [(1, 6, 7), (1, 7, 8), (1, 9, 10), (1, 10, 11)]);
}

#[test]
fn sas030_columns_count_utf16_code_units_or_bytes() {
    // `😀` lies outside the BMP: two UTF-16 code units, four UTF-8 bytes. `é` is one code unit and two bytes.
    let text = "data a;\n  x = \"\u{1F600}\"; y = 5 \u{2013} 2;\n  s = \"\u{e9}\u{200B}x\";\nrun;\n";
    assert_eq!(ranges(text, "SAS030", Encoding::Utf16), [(1, 18, 19), (2, 8, 9)]);
    assert_eq!(ranges(text, "SAS030", Encoding::Utf8), [(1, 20, 23), (2, 9, 12)]);
    let messages: Vec<String> = found(text, "SAS030").into_iter().map(|f| f.message).collect();
    assert_eq!(messages, ["U+2013 EN DASH is not SAS syntax", "U+200B ZERO WIDTH SPACE is invisible in this string"]);
}

#[test]
fn sas030_ignores_other_characters_outside_ascii() {
    none(
        &[
            "data a;\n  x = \"\u{e9}\u{1F600}\u{2026}\";\n  label y = \"\u{201C}Don\u{2019}t\u{201D} \u{2013} \u{00A0}\";\nrun;\n",
            "data a;\n  x = 'caf\u{e9} \u{2212}';\nrun;\n",
        ],
        "SAS030",
    );
}

#[test]
fn sas030_nothing_in_data_lines() {
    let text = "data a;\n  x = \u{201C}A\u{201D};\n  input name $ 1-10;\n  datalines;\nDon\u{2019}t \u{201C}X\u{201D}\nA\u{200B}B \u{2013} C\n;\nrun;\ndata b;\n  input n $;\n  cards;\n\u{2013} \u{00A0}\n;\nrun;\ndata c;\n  input n $;\n  datalines4;\n\u{2014} ; \u{201C}a\u{201D}\n;;;;\nrun;\ndata d;\n  input n $;\n  cards4;\n\u{2212}\u{202E}\n;;;;\nrun;\ndata e;\n  z = 5 \u{2013} 2;\nrun;\n";
    // Line 2 columns 7 and 9, and line 28 column 9. The data lines give nothing.
    assert_eq!(ranges(text, "SAS030", Encoding::Utf16), [(1, 6, 7), (1, 8, 9), (27, 8, 9)]);
    assert_eq!(ranges(text, "SAS030", Encoding::Utf8), [(1, 6, 9), (1, 10, 13), (27, 8, 11)]);
}
