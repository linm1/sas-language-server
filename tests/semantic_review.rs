//! Constructs of SAS031 and SAS032 and of \`spec\` and \`scaffold\` that a review found. All names are invented.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};

/// A temporary directory that is removed at the end of its test.
struct Work(PathBuf);

impl Work {
    fn new(name: &str) -> Work {
        let base = std::env::temp_dir().join(format!("sas-review-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(base.join("spec")).unwrap();
        Work(base)
    }

    fn write(&self, name: &str, text: &str) {
        fs::write(self.0.join(name), text).unwrap();
    }

    fn run(&self, arguments: &[&str]) -> (i32, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_sas-language-server"))
            .args(arguments)
            .env_remove("SAS_LANGUAGE_SERVER_SETTINGS")
            .current_dir(&self.0)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let mut text = String::from_utf8(output.stdout).unwrap();
        text += &String::from_utf8(output.stderr).unwrap();
        (output.status.code().unwrap(), text)
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Asserts whether each program is reported by the rule.
fn verify(name: &str, rule: &str, reported: bool, programs: &[&str]) {
    let work = Work::new(&format!("{name}-{reported}"));
    for program in programs {
        work.write("a.sas", program);
        let (_, output) = work.run(&["check", "a.sas"]);
        assert_eq!(output.contains(rule), reported, "{program}\n{output}");
    }
}

#[test]
fn sas030_reads_between_and_the_table_of_the_column() {
    verify(
        "SAS031",
        "SAS031",
        true,
        &[
            "proc sql; select * from a, b where b.kind='NUM' and strip(put(a.num,best12.))=b.txt and a.n between 1 and 9; quit;\n",
            "proc sql; select * from a, b where b.kind='NUM' and strip(put(a.num,best12.))=b.txt; quit;\ndata c; txt=put(x,8.); run;\n",
            "data c; set d; txt=put(x,8.); run;\nproc sql; select * from a, b where b.kind='NUM' and strip(put(a.num,best12.))=b.txt; quit;\n",
        ],
    );
    verify(
        "SAS031",
        "SAS031",
        false,
        &[
            "data b; set c; txt=put(x,8.); run;\nproc sql; select * from a, b where b.kind='NUM' and strip(put(a.num,best12.))=b.txt; quit;\n",
            "data c; set d; txt=put(x,8.); run;\ndata b; set c; run;\nproc sql; select * from a, b as t where t.kind='NUM' and strip(put(a.num,best12.))=t.txt; quit;\n",
        ],
    );
}

const NUMBERED: &str = "proc sql; create table t as select id, x from src; quit;\ndata a; set t; seq=_n_; run;\nproc sort data=a; by id seq; run;\n";

#[test]
fn sas032_reads_the_by_group_and_the_copies() {
    let numbered = |step: &str| format!("{NUMBERED}data out; set a;\n{step}\nrun;\n");
    let bad = [
        numbered("by id seq; if first.id;"),
        numbered("by id; if first.id; chosen = x; keep id chosen;"),
        numbered("by id; if last.id; chosen = strip(x); keep id chosen;"),
        numbered("by id; if first.id and not last.id;"),
    ];
    let good = [
        numbered("by id; if first.id and last.id;"),
        numbered("by id; if not (first.id and last.id) then delete;"),
        numbered("by id; if first.id then n = 0; n + 1; if last.id; total = n; keep id total;"),
    ];
    verify("SAS032", "SAS032", true, &bad.iter().map(String::as_str).collect::<Vec<_>>());
    verify("SAS032", "SAS032", false, &good.iter().map(String::as_str).collect::<Vec<_>>());
}

fn variable(row: u32, name: &str, kind: &str, length: &str, format: &str) -> String {
    format!(
        r#"{{"row":{row},"order":{row},"name":"{name}","label":"","type":"{kind}","length":{length},"format":"{format}"}}"#
    )
}

#[test]
fn spec_reads_schema_aliases_and_missing_rows_as_the_reference_does() {
    let work = Work::new("spec-types");
    let program = "data spec_var;\ninput NAME $ TYPE $ @@;\ndatalines;\nX num\n;\nrun;\ndata param_lk;\ninput a $;\ndatalines;\nA|1|Alpha\n;\nrun;\nx=1;\n";
    work.write("a.sas", program);
    work.write("spec/variables.json", r#"[{"order":1,"name":"X","type":"integer"}]"#);
    assert_eq!(work.run(&["spec", "a.sas", "spec"]).0, 0);
    work.write("spec/specdata.json", r#"{"schema":true}"#);
    assert_eq!(work.run(&["spec", "a.sas", "spec"]).0, 2);
    work.write("spec/specdata.json", r#"{"schema":1}"#);
    work.write("spec/params.json", r#"[{"row":1,"paramcd":"A","param":"Alpha"}]"#);
    work.write("spec/aliases.json", r#"{"param_group":{"A":1}}"#);
    let (code, output) = work.run(&["spec", "a.sas", "spec"]);
    assert_eq!(code, 1, "{output}");
    assert!(output.contains("A window group 1, expected 1"), "{output}");
    work.write("spec/params.json", r#"[{"row":1,"paramcd":1,"param":"Alpha"}]"#);
    work.write("spec/aliases.json", r#"{"param_group":{"1":"G"}}"#);
    assert_eq!(work.run(&["spec", "a.sas", "spec"]).0, 2);
}

#[test]
fn spec_matches_a_long_list_of_swapped_variables() {
    let work = Work::new("long-order");
    let count = 4000;
    let variables: Vec<String> = (1..=count).map(|i| variable(i, &format!("V{i}"), "integer", "8", "")).collect();
    let pairs: Vec<String> = (1..=count / 2).map(|i| format!("V{} num V{} num", 2 * i, 2 * i - 1)).collect();
    work.write("spec/variables.json", &format!("[{}]", variables.join(",")));
    work.write("a.sas", &format!("data spec_var;\ndatalines;\n{}\n;\nrun;\n", pairs.join("\n")));
    let (code, output) = work.run(&["spec", "a.sas", "spec"]);
    assert_eq!(code, 1);
    assert_eq!(output.lines().filter(|line| line.starts_with("DIFF ORDER")).count(), (count / 2) as usize);
}

#[test]
fn scaffold_passes_spec_for_variables_and_parameters() {
    let work = Work::new("scaffold-whole");
    let variables = [
        variable(1, "PARAMCD", "text", "\"8\"", ""),
        variable(2, "PARAM", "text", "20.0", ""),
        variable(3, "NOLENGTH", "text", "\"~ASDATA\"", ""),
        variable(4, "BIG", "float", "12", "8.2"),
    ];
    work.write("spec/variables.json", &format!("[{}]", variables.join(",")));
    work.write("spec/params.json", r#"[{"row":1,"paramcd":"A","param":"Alpha one"}]"#);
    work.write("spec/aliases.json", r#"{"param_group":{"A":"GRP1"}}"#);
    let (code, scaffold) = work.run(&["scaffold", "spec"]);
    assert_eq!(code, 0, "{scaffold}");
    assert!(scaffold.contains("PARAM length=$20") && scaffold.contains("BIG length=8"), "{scaffold}");
    assert!(scaffold.contains("length to resolve: NOLENGTH"), "{scaffold}");
    assert!(!scaffold.contains("    NOLENGTH\n    ;") && !scaffold.contains("PARAMN ="), "{scaffold}");
    work.write("a.sas", &scaffold);
    assert_eq!(work.run(&["check", "a.sas"]), (0, String::new()), "{scaffold}");
    let (code, output) = work.run(&["spec", "a.sas", "spec"]);
    assert_eq!(code, 0, "{output}\n{scaffold}");
}

#[test]
fn scaffold_refuses_names_lengths_and_formats_that_are_not_sas() {
    let work = Work::new("scaffold-invalid");
    for item in [
        variable(1, "ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567", "integer", "8", ""),
        variable(1, "X", "integer", "8", "BEST12.."),
        variable(1, "X", "integer", "2", ""),
        variable(1, "X", "text", "40000", ""),
    ] {
        work.write("spec/variables.json", &format!("[{item}]"));
        let (code, output) = work.run(&["scaffold", "spec"]);
        assert_eq!(code, 2, "{item}: {output}");
        assert!(output.starts_with("SPEC "), "{output}");
    }
}

/// Variants of each rule that are reported, and exceptions that are not.
#[test]
fn sas030_variants_and_exceptions() {
    let bad = [r##"proc sql noprint;
 create table z as select t.k, u.v from t, u
 where u.TYPE = "ID" /* c */ and trim(left(put(t.id, best8.))) = strip(u.txt);
quit;
"##];
    let good = [
        r##"proc sql; select * from t, u where (u.type='ID' and t.a=u.a) or strip(put(t.id,best8.))=u.txt; quit;
"##,
        r##"proc sql; select * from t, u where not (u.type='ID') and strip(put(t.id,best8.))=u.txt; quit;
"##,
        r##"proc sql; select * from t, u where u.type='ID' and strip(put(t.id,z8.))=u.txt; quit;
"##,
        r##"data b; set c; if prxmatch('/^\d+$/', strip(raw)) then txt = strip(put(input(raw, best32.), best32.)); else txt = strip(raw); run;
proc sql; select * from a, b where b.kind='NUM' and strip(put(a.num,best12.))=b.txt; quit;
"##,
        r##"data b; set c; txt = put(x, 8.); if y then do; txt = raw; end; run;
proc sql; select * from a, b where b.kind='NUM' and strip(put(a.num,best12.))=b.txt; quit;
"##,
        r##"proc sql; select * from a, (select put(x,best12.) as txt from c) as b where b.kind='NUM' and strip(put(a.num,best12.))=b.txt; quit;
"##,
    ];
    verify("SAS031-v", "SAS031", true, &bad);
    verify("SAS031-v", "SAS031", false, &good);
}

#[test]
fn sas032_variants_and_exceptions() {
    let bad = [
        r##"proc sql; create table q as select * from src; quit;
data r; set q; rownum = _n_; run;
data r2; set r; where x>0; run;
proc sort data=r2; by id rownum; run;
data s; set r2; by id;
 if last.id then do;
  flag='Y'; output;
 end;
run;
"##,
        r##"proc sql; create table b as select id, visit, max(v) as v from a group by id, visit; quit;
data c; set b; seq=_n_; run;
proc sort data=c; by id seq; run;
data d; set c; by id; if last.id; run;
"##,
    ];
    let good = [
        r##"proc sql; create table q as select * from src; quit;
data r; set q; n = _n_; run;
data r; set r; n = visit; run;
proc sort data=r; by id n; run;
data s; set r; by id; if last.id; run;
"##,
        r##"proc sql; create table q as select * from src; quit;
proc sort data=q; by id dt; run;
data r; set q; n = _n_; run;
proc sort data=r; by id n; run;
data s; set r; by id; if last.id; run;
"##,
        r##"proc sql; create table q as select * from src; quit;
%resort(q);
data r; set q; n = _n_; run;
proc sort data=r; by id n; run;
data s; set r; by id; if last.id; run;
"##,
        r##"proc sql; create table b as select id, visit, max(v) as v from a group by id, visit; quit;
data c; set b; seq=_n_; run;
proc sort data=c; by id visit seq; run;
data d; set c; by id visit; if last.visit; run;
"##,
        r##"proc sql; create table b as select distinct id, visit from a; quit;
data c; set b; seq=_n_; run;
proc sort data=c; by id visit seq; run;
data d; set c; by id visit; if last.visit; run;
"##,
        r##"proc sql; create table q as select * from src; quit;
data r; set q; n=_n_; run;
data r; set r; if x then y=1; else n=visit; run;
proc sort data=r; by id n; run;
data s; set r; by id; if last.id; run;
"##,
        r##"proc sql; create table q as select * from src; quit;
data r; set q; n=_n_; run;
data r; set r; call missing(n); run;
proc sort data=r; by id n; run;
data s; set r; by id; if last.id; run;
"##,
        r##"proc sql; create table t as select id, x from src; quit;
data a; set t; seq=_n_; run;
proc sort data=a; by id seq; run;
data out; set a; by id; retain hi; if first.id then hi=x; else if x>hi then hi=x; if last.id; keep id hi; run;
"##,
    ];
    verify("SAS032-v", "SAS032", true, &bad);
    verify("SAS032-v", "SAS032", false, &good);
}

const UNORDERED: &str = "proc sql; create table a as select * from src; quit;\n";

fn kept_first(query: &str, subset: &str) -> String {
    format!("{query}data b; set a; r=_n_; run;\nproc sort data=b; by id r; run;\ndata c; set b; by id; {subset} run;\n")
}

#[test]
fn sas030_resolves_an_alias_within_its_table() {
    let condition = "b.kind='X' and strip(put(a.x,best12.))=b.id";
    let bad = format!("proc sql; select put(a.x,best12.) as id from a join b on {condition}; quit;\n");
    verify("alias", "SAS031", true, &[bad.as_str()]);
    let view =
        format!("proc sql; select * from a, (select put(n,best12.) as id from c) as b where {condition}; quit;\n");
    let whole = format!(
        "proc sql; select * from c; quit;\ndata b; set c; id=put(n,8.); run;\nproc sql; select * from a, (select * from b) as b where {condition}; quit;\n"
    );
    verify("alias", "SAS031", false, &[view.as_str(), whole.as_str()]);
}

#[test]
fn sas030_reads_deeply_nested_queries_at_once() {
    let mut query = "select * from src".to_string();
    for level in 0..40 {
        query = format!("select * from ({query}) as t{level}");
    }
    let program = format!("proc sql; {query} where t39.kind='NUM' and strip(put(t39.num,best12.))=t39.txt; quit;\n");
    verify("deep", "SAS031", true, &[program.as_str()]);
}

#[test]
fn sas032_needs_both_boundaries_to_be_true_and_a_query_without_remerge() {
    let remerged = "proc sql; create table a as select id,x,max(x) as mx from src group by id; quit;\n";
    let renamed = "proc sql; create table a as select t.id, t.x as y, count(*) as n from src as t group by id; quit;\n";
    let grouped = "proc sql; create table a as select t.id, max(x) as mx from src as t group by id; quit;\n";
    let bad = [
        kept_first(UNORDERED, "if first.id and last.id=0;"),
        kept_first(UNORDERED, "if first.id and last.id ne 1;"),
        kept_first(remerged, "if first.id;"),
        kept_first(renamed, "if first.id;"),
    ];
    let good = [
        kept_first(UNORDERED, "if first.id=1 and last.id=1;"),
        kept_first(UNORDERED, "if 1=first.id and last.id eq 1;"),
        kept_first(grouped, "if first.id;"),
    ];
    verify("both", "SAS032", true, &bad.iter().map(String::as_str).collect::<Vec<_>>());
    verify("both", "SAS032", false, &good.iter().map(String::as_str).collect::<Vec<_>>());
}

#[test]
fn a_macro_branch_is_silent_for_a_compared_key() {
    let text = "proc sql; select * from a, b where b.kind='NUM' and strip(put(a.num,best12.))=b.txt; quit;\n";
    verify("branch", "SAS031", true, &[text]);
    let branch = format!("%macro m(flag);\n%if &flag = 1 %then %do;\n{text}%end;\n%mend m;\n");
    verify("branch", "SAS031", false, &[branch.as_str()]);
}

#[test]
fn spec_reads_only_a_regular_program_file() {
    let work = Work::new("spec-device");
    work.write("spec/variables.json", r#"[{"order":1,"name":"X","type":"integer"}]"#);
    let device = if cfg!(windows) { "NUL" } else { "/dev/null" };
    assert_eq!(work.run(&["spec", device, "spec"]).0, 2);
}

#[test]
fn spec_reads_a_byte_order_mark_the_work_library_and_names_in_any_case() {
    let work = Work::new("spec-names");
    work.write("spec/variables.json", r#"[{"order":1,"row":2,"name":"Age","type":"integer"}]"#);
    work.write("a.sas", "\u{feff}data work.spec_var;\ninput NAME $ TYPE $ @@;\ndatalines;\nAge num\n;\nrun;\nage=1;\n");
    let (code, output) = work.run(&["spec", "a.sas", "spec"]);
    assert!(code == 0 && output.ends_with("\n0 difference(s)\n"), "{output}");
    let (code, scaffold) = work.run(&["scaffold", "spec"]);
    assert_eq!(code, 0, "{scaffold}");
    work.write("b.sas", &scaffold);
    let (code, output) = work.run(&["spec", "b.sas", "spec"]);
    assert_eq!(code, 0, "{output}");
    work.write(
        "spec/variables.json",
        r#"[{"order":1,"row":2,"name":"Age","type":"integer"},{"order":2,"row":3,"name":"AGE","type":"integer"}]"#,
    );
    assert_eq!(work.run(&["spec", "a.sas", "spec"]).0, 2);
}

#[test]
fn scaffold_reads_a_null_paramn_and_refuses_empty_fields_and_options() {
    let work = Work::new("scaffold-fields");
    work.write("spec/variables.json", &format!("[{}]", variable(1, "PARAMCD", "text", "8", "")));
    work.write("spec/params.json", r#"[{"row":1,"paramcd":"A","param":"Alpha","paramn":null}]"#);
    work.write("spec/aliases.json", r#"{"param_group":{"A":"G"}}"#);
    let (code, scaffold) = work.run(&["scaffold", "spec"]);
    assert_eq!(code, 0, "{scaffold}");
    assert!(!scaffold.contains("PARAMN ="), "{scaffold}");
    for aliases in [r#"{"param_group":{"A":""}}"#, r#"{"param_group":{"A":"G|H"}}"#] {
        work.write("spec/aliases.json", aliases);
        assert_eq!(work.run(&["scaffold", "spec"]).0, 2, "{aliases}");
    }
    let (code, output) = work.run(&["scaffold", "--help"]);
    assert_eq!(code, 2);
    assert!(!output.contains("variables.json"), "{output}");
}
