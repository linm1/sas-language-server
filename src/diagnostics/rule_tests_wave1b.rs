//! Tests of SAS006 with the macro variables that a call of a workspace macro defines through a parameter.

use lsp_types::{DiagnosticSeverity, Url};

use super::{Finding, findings};
use crate::document::Document;
use crate::language::Dialect;
use crate::text::Encoding;
use crate::workspace::Workspace;

fn parse_in(uri: &str, text: &str, encoding: Encoding) -> Document {
    Document::new(Url::parse(uri).unwrap(), Dialect::Sas, 1, text.to_string(), encoding)
}

/// A workspace that holds other files, as open documents when `open` is true and as files on disk otherwise.
fn workspace(others: &[&str], open: bool, encoding: Encoding) -> Workspace {
    let mut workspace = Workspace::new(encoding);
    for (index, other) in others.iter().enumerate() {
        let document = parse_in(&format!("file:///other{index}.sas"), other, encoding);
        if open {
            workspace.open.insert(document.uri.clone(), document);
        } else {
            workspace.indexed.insert(document.uri, document.symbols);
        }
    }
    workspace
}

fn sas006_in(others: &[&str], open: bool, text: &str, encoding: Encoding) -> Vec<Finding> {
    let document = parse_in("file:///t.sas", text, encoding);
    findings(&workspace(others, open, encoding), &document).into_iter().filter(|f| f.rule == "SAS006").collect()
}

/// The 1-based start line, start column, end line and end column of each SAS006 finding, other files on disk.
fn spans(others: &[&str], text: &str) -> Vec<(u32, u32, u32, u32)> {
    sas006_in(others, false, text, Encoding::Utf16)
        .iter()
        .map(|f| (f.range.start.line + 1, f.range.start.character + 1, f.range.end.line + 1, f.range.end.character + 1))
        .collect()
}

/// The names that SAS006 reports in an ASCII program, other files on disk.
fn undefined(others: &[&str], text: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    sas006_in(others, false, text, Encoding::Utf16)
        .iter()
        .map(|f| {
            assert_eq!(f.range.start.line, f.range.end.line);
            lines[f.range.start.line as usize][f.range.start.character as usize..f.range.end.character as usize]
                .to_string()
        })
        .collect()
}

const M_COUNT: &str = "%macro m_count(data=, mvar=nobs);\n  %global &mvar;\n  proc sql noprint;\n    select count(*) into :&mvar trimmed from &data;\n  quit;\n%mend m_count;\n";

const M_META: &str = "%macro m_meta(prefix=bign);\n  data _null_;\n    set adsl;\n    call symputx(cats(\"&prefix\", trtn), n, \"G\");\n  run;\n%mend m_meta;\n";

const T: &str =
    "%m_count(data=adsl, mvar=N1);\n%m_meta(prefix=nm);\n%m_count(data=adsl);\n%put &n1 &nm1 &NM12 &nobs &n2 &bign1;\n";

#[test]
fn the_example_of_the_specification_reports_n2_and_bign1_as_warnings() {
    for open in [false, true] {
        let found = sas006_in(&[M_COUNT, M_META], open, T, Encoding::Utf16);
        let spans: Vec<_> = found
            .iter()
            .map(|f| (f.range.start.line + 1, f.range.start.character + 1, f.range.end.character + 1))
            .collect();
        assert_eq!(spans, [(4, 28, 30), (4, 32, 37)], "open: {open}");
        assert!(found.iter().all(|f| f.severity() == DiagnosticSeverity::WARNING));
    }
}

#[test]
fn positions_count_utf16_code_units_or_bytes() {
    let text = "%m_count(data=adsl, mvar=n1);\n%put \"é\" &n1 &n2;\n";
    let columns = |encoding| {
        sas006_in(&[M_COUNT], false, text, encoding)
            .iter()
            .map(|f| (f.range.start.line + 1, f.range.start.character + 1, f.range.end.character + 1))
            .collect::<Vec<_>>()
    };
    assert_eq!(columns(Encoding::Utf16), [(2, 15, 17)]);
    assert_eq!(columns(Encoding::Utf8), [(2, 16, 18)]);
}

#[test]
fn let_of_a_parameter_defines_the_argument() {
    let definition = "%macro setv(name=);\n  %let &name = 1;\n%mend setv;\n";
    assert_eq!(undefined(&[definition], "%setv(name=abc);\n%put &abc &abcd;\n"), ["abcd"]);
    let no_space = "%macro setv(name=);\n  %let &name=1;\n%mend setv;\n";
    assert_eq!(undefined(&[no_space], "%setv(name=abc);\n%put &abc &abcd;\n"), ["abcd"]);
}

#[test]
fn global_of_a_parameter_defines_the_argument() {
    let definition = "%macro g(v=);\n  %global &v;\n%mend g;\n";
    assert_eq!(undefined(&[definition], "%g(v=foo);\n%put &foo &foo2;\n"), ["foo2"]);
}

#[test]
fn local_of_a_parameter_defines_nothing() {
    let local = "%macro l(v=);\n  %local &v;\n%mend l;\n";
    assert_eq!(undefined(&[local], "%l(v=foo);\n%put &foo;\n"), ["foo"]);
    let local_and_let = "%macro l(v=);\n  %local &v;\n  %let &v = 1;\n%mend l;\n";
    assert_eq!(undefined(&[local_and_let], "%l(v=foo);\n%put &foo;\n"), ["foo"]);
}

#[test]
fn into_a_parameter_defines_the_argument() {
    let definition = "%macro q(mv=);\n  proc sql noprint;\n    select count(*) into :&mv from t;\n  quit;\n%mend q;\n";
    assert_eq!(undefined(&[definition], "%q(mv=cnt);\n%put &cnt &cnt1;\n"), ["cnt1"]);
}

#[test]
fn into_a_range_of_a_parameter_defines_every_name_with_the_prefix() {
    let definition =
        "%macro q(pre=);\n  proc sql noprint;\n    select name into :&pre.1 - from t;\n  quit;\n%mend q;\n";
    assert_eq!(undefined(&[definition], "%q(pre=nm);\n%put &nm1 &NM23 &x1;\n"), ["x1"]);
}

#[test]
fn call_symput_symputx_and_symputn_with_a_double_quoted_parameter_define_the_argument() {
    for routine in ["symput", "symputx", "symputn"] {
        let definition = format!("%macro s(v=);\n  data _null_;\n    call {routine}(\"&v\", 1);\n  run;\n%mend s;\n");
        assert_eq!(undefined(&[&definition], "%s(v=foo);\n%put &foo &foo1;\n"), ["foo1"], "{routine}");
    }
}

#[test]
fn call_symput_with_the_parameter_inside_a_function_defines_every_name_with_the_prefix() {
    for routine in ["symput", "symputx"] {
        let definition = format!(
            "%macro s(p=);\n  data _null_;\n    set a;\n    call {routine}(cats(\"&p\", i), 1);\n  run;\n%mend s;\n"
        );
        assert_eq!(undefined(&[&definition], "%s(p=bn);\n%put &bn1 &BN22 &b1;\n"), ["b1"], "{routine}");
    }
}

#[test]
fn a_single_quoted_parameter_defines_nothing() {
    let definition = "%macro s(mvar=);\n  data _null_;\n    call symputx('&mvar', 1);\n  run;\n%mend s;\n";
    assert_eq!(undefined(&[definition], "%s(mvar=foo);\n%put &foo;\n"), ["foo"]);
}

#[test]
fn a_target_that_adds_text_to_the_parameter_defines_every_name_with_the_prefix() {
    let dot = "%macro p(pre=);\n  %let &pre.n = 1;\n%mend p;\n";
    assert_eq!(undefined(&[dot], "%p(pre=ab);\n%put &abn &AB7 &c;\n"), ["c"]);
    let ampersand = "%macro p(pre=);\n  %do i = 1 %to 3;\n    %global &pre&i;\n  %end;\n%mend p;\n";
    assert_eq!(undefined(&[ampersand], "%p(pre=ab);\n%put &ab1 &abc &c;\n"), ["c"]);
}

#[test]
fn an_exact_target_defines_only_the_argument() {
    assert_eq!(undefined(&[M_COUNT], "%m_count(data=a, mvar=tot);\n%put &tot &tot1 &to;\n"), ["tot1", "to"]);
}

#[test]
fn the_default_value_counts_only_when_the_call_does_not_give_the_parameter() {
    assert_eq!(undefined(&[M_COUNT], "%m_count(data=a);\n%put &nobs &nobs1;\n"), ["nobs1"]);
    assert_eq!(undefined(&[M_COUNT], "%m_count(data=a, mvar=n1);\n%put &n1 &nobs;\n"), ["nobs"]);
    assert_eq!(undefined(&[M_META], "%m_meta();\n%put &bign1 &nm1;\n"), ["nm1"]);
    assert_eq!(undefined(&[M_META], "%m_meta(prefix=nm);\n%put &nm1 &bign1;\n"), ["bign1"]);
}

#[test]
fn an_argument_with_a_name_followed_by_a_macro_trigger_defines_every_name_with_the_name_as_prefix() {
    let text = "%let i = 1;\n%m_count(data=a, mvar=x&i);\n%put &x1 &XY &y1;\n";
    assert_eq!(undefined(&[M_COUNT], text), ["y1"]);
    let text = "%m_count(data=a, mvar=cnt%eval(1 + 1));\n%put &cnt2 &cn;\n";
    assert_eq!(undefined(&[M_COUNT], text), ["cn"]);
}

#[test]
fn an_argument_that_starts_with_a_macro_trigger_defines_nothing() {
    let text = "%let name = a;\n%let l = b c;\n%m_count(data=x, mvar=&name);\n%m_count(data=x, mvar=%scan(&l, 1));\n%put &a &b &nobs;\n";
    assert_eq!(undefined(&[M_COUNT], text), ["a", "b", "nobs"]);
}

#[test]
fn a_parameter_used_only_outside_a_target_defines_nothing() {
    let definition = "%macro m(ds=);\n  data &ds;\n    x = \"&ds\";\n  run;\n  %put &ds;\n%mend m;\n";
    assert_eq!(undefined(&[definition], "%m(ds=abc);\n%put &abc;\n"), ["abc"]);
}

#[test]
fn a_call_of_a_macro_that_no_file_defines_defines_nothing() {
    assert_eq!(undefined(&[], "%m_count(data=a, mvar=n1);\n%put &n1;\n"), ["n1"]);
}

#[test]
fn names_are_compared_without_letter_case() {
    let definition = "%MACRO M_Count(DATA=, Mvar=NOBS);\n  %GLOBAL &MVAR;\n  %LET &mVar = 0;\n%MEND M_Count;\n";
    assert_eq!(undefined(&[definition], "%m_count(data=a, MVAR=Total);\n%put &TOTAL &total &nobs;\n"), ["nobs"]);
    assert_eq!(undefined(&[definition], "%M_COUNT(data=a);\n%put &Nobs;\n"), Vec::<String>::new());
}

#[test]
fn a_call_after_the_use_defines_the_variable() {
    assert_eq!(undefined(&[M_COUNT], "%put &n1 &n2;\n%m_count(data=a, mvar=n1);\n"), ["n2"]);
}

#[test]
fn a_call_in_another_file_defines_the_variable_for_every_file() {
    let call = "%m_count(data=adsl, mvar=n1);\n%m_meta(prefix=nm);\n";
    let text = "%put &n1 &nm2 &n2;\n";
    assert_eq!(undefined(&[M_COUNT, M_META, call], text), ["n2"]);
    for open in [false, true] {
        let found = sas006_in(&[M_COUNT, M_META, call], open, text, Encoding::Utf16);
        assert_eq!(found.len(), 1, "open: {open}");
    }
}

#[test]
fn the_macros_of_the_clean_study_define_their_variables() {
    let m_util = "%macro m_trtmeta(data=adam.adsl, trtvar=trt01an, prefix=bign, where=1);\n  %local i k;\n  data _null_;\n    set _arms end=eof;\n    call symputx(cats(\"&prefix\", trtn), nsubj, \"G\");\n    if eof then call symputx(\"k\", _n_, \"L\");\n  run;\n%mend m_trtmeta;\n%macro m_nobs(data=, mvar=nrec);\n  %global &mvar;\n  data _null_;\n    if 0 then set &data nobs=n;\n    call symputx(\"&mvar\", n, \"G\");\n    stop;\n  run;\n%mend m_nobs;\n";
    let text = "%m_trtmeta();\n%m_nobs(data=adam.adlb, mvar=nlbrec);\n%put &bign1 &bign3 &nlbrec &nrec;\n";
    assert_eq!(spans(&[m_util], text), [(3, 29, 3, 33)]);
}

#[test]
fn a_double_quoted_parameter_joined_with_more_text_defines_every_name_with_the_prefix() {
    for argument in ["\"&pre\" || strip(put(i, best.))", "\"&pre\"||put(i,1.)"] {
        let definition = format!(
            "%macro m_cat(pre=x);\n  data _null_;\n    do i = 1 to 3;\n      call symputx({argument}, i, \"G\");\n    end;\n  run;\n%mend m_cat;\n"
        );
        let call = "%m_cat(pre=arm);\n";
        assert_eq!(undefined(&[&definition, call], "%put &arm1 &ARM23 &ar1;\n"), ["ar1"], "{argument}");
    }
}

#[test]
fn a_double_quoted_parameter_followed_by_white_space_and_a_comma_defines_only_the_argument() {
    let definition = "%macro s(v=);\n  data _null_;\n    call symputx(\"&v\" , 1);\n  run;\n%mend s;\n";
    assert_eq!(undefined(&[definition, "%s(v=foo);\n"], "%put &foo &foo2;\n"), ["foo2"]);
}

#[test]
fn local_blocks_a_parameter_only_when_it_names_the_parameter_alone() {
    for local in ["%local i &mv._tmp;", "%local &mv&i;", "%local &mv._tmp i;"] {
        let file = format!("%macro h(mv=);\n  {local}\n  %global &mv;\n  %let &mv = 1;\n%mend h;\n%h(mv=hh);\n");
        assert_eq!(undefined(&[&file], "%put &hh;\n"), Vec::<String>::new(), "{local}");
    }
    let blocking = "%macro h(mv=);\n  %local &mv;\n  %let &mv = 1;\n%mend h;\n%h(mv=hh);\n";
    assert_eq!(undefined(&[blocking], "%put &hh;\n"), ["hh"]);
}
