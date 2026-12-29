//! SAS031 and SAS032 through `sas-language-server check`. Each rule has programs that it reports, with the line of the
//! finding, and programs on which it is silent.

use std::fs;
use std::process::{Command, Stdio};

use serde_json::Value;

const RULES: [&str; 2] = ["SAS031", "SAS032"];

/// Checks a program and returns the exit code and the rule, severity and line of each finding of the two rules.
fn check(name: &str, text: &str) -> (i32, Vec<(String, String, u64)>) {
    let root = std::env::temp_dir().join(format!("sas-semantic-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("a.sas"), text).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_sas-language-server"))
        .args(["check", "--format", "json", "a.sas"])
        .env_remove("SAS_LANGUAGE_SERVER_SETTINGS")
        .current_dir(&root)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    fs::remove_dir_all(&root).unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let found = report["files"][0]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|finding| RULES.contains(&finding["rule"].as_str().unwrap()))
        .map(|finding| {
            let text = |key: &str| finding[key].as_str().unwrap().to_string();
            (text("rule"), text("severity"), finding["line"].as_u64().unwrap())
        })
        .collect();
    (output.status.code().unwrap(), found)
}

fn assert_reports(name: &str, rule: &str, text: &str, line: u64) {
    let (code, found) = check(name, text);
    assert_eq!(found, [(rule.to_string(), "warning".to_string(), line)], "{name}:\n{text}");
    assert_eq!(code, 1, "{name}");
}

fn assert_silent(name: &str, text: &str) {
    assert_eq!(check(name, text).1, [], "{name}:\n{text}");
}

/// Changes the letter case of everything outside quoted text, which SAS compares without case.
fn mixed_case(text: &str) -> String {
    let mut quote = None;
    let mut upper = false;
    text.chars()
        .map(|character| match quote {
            Some(open) => {
                if character == open {
                    quote = None;
                }
                character
            }
            None if character == '\'' || character == '"' => {
                quote = Some(character);
                character
            }
            None => {
                upper = !upper;
                if upper { character.to_ascii_uppercase() } else { character.to_ascii_lowercase() }
            }
        })
        .collect()
}

/// Every bad program is reported as written, in mixed case and inside a macro, and is silent inside a comment and
/// inside quoted text. Every good program is silent.
fn verify(rule: &str, bad: &[(&str, u64)], good: &[&str]) {
    for (index, (text, line)) in bad.iter().enumerate() {
        let name = format!("{rule}-bad{index}");
        assert_reports(&name, rule, text, *line);
        assert_reports(&format!("{name}-case"), rule, &mixed_case(text), *line);
        assert_reports(&format!("{name}-macro"), rule, &format!("%macro m;\n{text}%mend m;\n%m\n"), line + 1);
        assert_silent(&format!("{name}-comment"), &format!("/*\n{text}*/\n"));
        let quoted = text.replace('\'', "''");
        assert_silent(&format!("{name}-quoted"), &format!("data _null_;\n  x = '{quoted}';\nrun;\n"));
    }
    for (index, text) in good.iter().enumerate() {
        assert_silent(&format!("{rule}-good{index}"), text);
    }
}

#[test]
fn sas032_unordered_row_tiebreak() {
    let bad = [
        (
            r##"proc sql;
    create table work.b as select * from work.a;
quit;
data work.c;
    set work.b;
    seq=_n_;
run;
proc sort data=work.c;
    by usubjid visit seq;
run;
data work.d(keep=usubjid visit value);
    set work.c;
    by usubjid visit;
    if last.visit;
run;
"##,
            9,
        ),
        (
            r##"proc sql;
    create table work.b as select usubjid,score,value from work.a;
quit;
data work.c;
    set work.b;
    idx=_n_;
run;
proc sort data=work.c;
    by usubjid descending score idx;
run;
data work.d(keep=usubjid value);
    set work.c;
    by usubjid;
    if first.usubjid;
run;
"##,
            9,
        ),
        (
            r##"proc sql;
    create table work.c as select a.*,b.value from work.a a left join work.b b on a.id=b.id;
quit;
data work.d;
    set work.c;
    ord=_n_;
run;
proc sort data=work.d;
    by usubjid visit descending ord;
run;
data work.e(keep=usubjid visit value);
    set work.d;
    by usubjid visit;
    if first.visit then output;
run;
"##,
            9,
        ),
    ];
    let good = [
        r##"proc sql;
    create table work.b as select usubjid,visit,value from work.a order by usubjid,visit,value;
quit;
data work.c;
    set work.b;
    seq=_n_;
run;
proc sort data=work.c;
    by usubjid visit seq;
run;
data work.d(keep=usubjid visit value);
    set work.c;
    by usubjid visit;
    if last.visit;
run;
"##,
        r##"proc sql;
    create table work.b as select * from work.a;
quit;
data work.c;
    set work.b;
    seq=_n_;
run;
proc sort data=work.c;
    by usubjid visit seq;
run;
data work.d;
    set work.c;
    by usubjid visit;
    group_start=first.visit;
run;
"##,
        r##"proc sql;
    create table work.b as select * from work.a;
quit;
data work.c;
    set work.b;
    seq=_n_;
run;
proc sort data=work.c;
    by usubjid visit seq;
run;
data work.d(keep=usubjid visit n);
    set work.c;
    by usubjid visit;
    if first.visit then n=0;
    n+1; if last.visit then output;
run;
"##,
    ];
    verify("SAS032", &bad, &good);
}

#[test]
fn sas030_compared_text_key() {
    let bad = [
        (
            r##"proc sql;
    create table work.c as
    select a.*,b.value from work.a a left join work.b b
    on a.usubjid=b.usubjid
    and b.keyname='SEQ'
    and strip(put(a.seq,best12.))=b.keytext;
quit;
"##,
            6,
        ),
        (
            r##"proc sql;
    create table work.c as
    select a.visit,b.value from work.a a inner join work.b b
    on b.keyname='VISIT'
    and strip(b.raw)=strip(put(a.visit,best32.));
quit;
"##,
            5,
        ),
        (
            r##"data work.c;
    set work.b;
    keytext=strip(raw);
run;
proc sql;
    create table work.d as
    select a.*,b.value from work.a a left join work.c b
    on a.usubjid=b.usubjid and not missing(b.keytext)
    and ((b.keyname='SEQ' and strip(put(a.seq,best16.))=b.keytext)
    or (b.keyname='CODE' and a.code=b.keytext));
quit;
"##,
            9,
        ),
    ];
    let good = [
        r##"data work.c;
    set work.b;
    if prxmatch('/^\d+$/',strip(raw)) then num=input(raw,?? best32.);
    else num=.;
run;
proc sql;
    create table work.d as
    select a.*,b.value from work.a a left join work.c b
    on b.keyname='SEQ' and not missing(b.num) and a.seq=b.num;
quit;
"##,
        r##"proc sql;
    create table work.c as
    select a.*,b.value from work.a a left join work.b b
    on a.usubjid=b.usubjid
    and b.keyname='CODE'
    and strip(a.code)=strip(b.keytext);
quit;
"##,
        r##"proc sql;
    create table work.c as
    select a.*,b.value from work.a a left join work.b b
    on b.keyname='SEQ' and not missing(b.seq)
    and strip(put(a.seq,best12.))=strip(put(b.seq,best12.));
quit;
"##,
    ];
    verify("SAS031", &bad, &good);
}

#[test]
fn sas030_reads_a_where_clause_like_an_on_clause() {
    let text = r##"proc sql;
    create table work.c as
    select a.*,b.value from work.a a, work.b b
    where a.usubjid=b.usubjid
    and b.keyname='SEQ'
    and strip(put(a.seq,best12.))=b.keytext;
quit;
"##;
    assert_reports("where", "SAS031", text, 6);
}

/// Without a discriminator that names the numeric column the comparison cannot be decided.
#[test]
fn sas030_needs_a_discriminator_that_names_the_numeric_column() {
    let text = r##"proc sql;
    create table work.c as
    select a.*,b.value from work.a a left join work.b b
    on a.usubjid=b.usubjid
    and b.keyname='SEQ'
    and strip(put(a.seq,best12.))=b.keytext;
quit;
"##;
    assert_reports("discriminator-control", "SAS031", text, 6);
    assert_silent("discriminator", &text.replace("'SEQ'", "'OTHER'"));
}
