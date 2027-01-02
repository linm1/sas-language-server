//! Measures `sas-language-server check` as a black box on the synthetic study in `tests/clinical`: no finding on the
//! clean programs, and precision and recall on seeded errors, with SAS034 also scored alone. A second test sweeps the
//! probe programs in `tests/fixtures/grammar` and, when it is checked out, the external corpus of real-world programs.
//! `TREE_SITTER_SAS_DIR` names a tree-sitter-sas repository whose `test/fixtures` is swept instead. See
//! `docs/validation/EVAL.md`.

mod seeding;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use seeding::{CATALOGUE, INVENTED, Range, Seed, Source, proc_statements};
use serde_json::{Value, json};

const TIMEOUT: Duration = Duration::from_secs(120);
/// Mutants of files without macro definitions are checked this many to a `check` process.
const BATCH: usize = 40;
/// Longest argument list given to one process; Windows allows 32,767 characters.
const ARGUMENTS: usize = 20_000;

fn manifest() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn sas_files(directory: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(directory) else { return };
    for path in entries.filter_map(Result::ok).map(|entry| entry.path()) {
        if path.is_dir() {
            sas_files(&path, files);
        } else if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("sas")) {
            files.push(path);
        }
    }
}

fn relative(path: &Path, root: &Path) -> String {
    path.strip_prefix(root).expect("the file is under the root").to_string_lossy().replace('\\', "/")
}

/// The clean programs, by their path relative to the study root.
fn corpus() -> Vec<Source> {
    let root = manifest().join("tests/clinical");
    let mut files = Vec::new();
    sas_files(&root, &mut files);
    files.sort();
    files.iter().map(|path| Source::new(&relative(path, &root), fs::read_to_string(path).unwrap())).collect()
}

fn seeds(sources: &[Source]) -> Vec<Seed> {
    let mut seeds = seeding::mutants(sources);
    let mut files = Vec::new();
    sas_files(&manifest().join("tests/seeds"), &mut files);
    files.sort();
    seeds.extend(files.iter().map(|path| {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        seeding::hand_written(&name, fs::read_to_string(path).unwrap())
    }));
    seeds
}

/// Runs `check` on the files and returns its JSON. Any exit code but 0 and 1, output that is not the JSON of the
/// contract, or no exit in time is an error.
fn check(root: &Path, fail_on: &str, files: &[String]) -> Result<Value, String> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_sas-language-server"))
        .args(["check", "--root", ".", "--format", "json", "--fail-on", fail_on])
        .args(files)
        .current_dir(root)
        .env_remove("SAS_LANGUAGE_SERVER_SETTINGS")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    let read = |mut stream: Box<dyn Read + Send>| {
        thread::spawn(move || {
            let mut text = String::new();
            let _ = stream.read_to_string(&mut text);
            text
        })
    };
    let stdout = read(Box::new(child.stdout.take().unwrap()));
    let stderr = read(Box::new(child.stderr.take().unwrap()));
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            break status;
        }
        if start.elapsed() > TIMEOUT {
            let _ = child.kill();
            return Err(format!("no exit within {TIMEOUT:?}"));
        }
        thread::sleep(Duration::from_millis(2));
    };
    let (stdout, stderr) = (stdout.join().unwrap_or_default(), stderr.join().unwrap_or_default());
    let first_lines = |text: &str| text.lines().take(3).collect::<Vec<_>>().join(" | ");
    match (status.code(), serde_json::from_str::<Value>(&stdout)) {
        (Some(0 | 1), Ok(report)) if report["files"].is_array() => Ok(report),
        (code, _) => {
            Err(format!("exit code {code:?}, stderr: {}; stdout: {}", first_lines(&stderr), first_lines(&stdout)))
        }
    }
}

#[derive(Clone)]
struct Finding {
    rule: String,
    line: usize,
    range: Range,
    message: String,
}

/// The error and warning findings of each file of a report.
fn findings(report: &Value) -> BTreeMap<String, Vec<Finding>> {
    let mut all = BTreeMap::new();
    for file in report["files"].as_array().into_iter().flatten() {
        let found = file["findings"].as_array().into_iter().flatten();
        let kept = found
            .filter(|f| matches!(f["severity"].as_str(), Some("error" | "warning")))
            .map(|f| {
                let number =
                    |key: &str| f[key].as_u64().unwrap_or_else(|| panic!("a finding has `{key}`: {f}")) as usize;
                Finding {
                    rule: f["rule"].as_str().expect("a finding has a rule").to_string(),
                    line: number("line"),
                    range: ["line", "column", "end_line", "end_column"].map(number),
                    message: f["message"].as_str().expect("a finding has a message").to_string(),
                }
            })
            .collect();
        all.insert(file["path"].as_str().expect("a file has a path").replace('\\', "/"), kept);
    }
    all
}

fn write_study(root: &Path, sources: &[Source]) {
    for source in sources {
        let path = root.join(&source.path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, &source.text).unwrap();
    }
}

/// The seeds of each `check` process. A mutant of a file that defines macros replaces the file and is checked alone, so
/// that the workspace holds one definition of each macro. Other mutants are siblings of their original, many to a
/// process.
fn plan(sources: &[Source], seeds: &[Seed]) -> Vec<Vec<(usize, String)>> {
    let defines_macros = |seed: &Seed| {
        seed.text.to_ascii_lowercase().contains("%macro")
            || sources.iter().any(|s| s.path == seed.file && s.code.contains("%macro"))
    };
    let (alone, shared): (Vec<usize>, Vec<usize>) = (0..seeds.len()).partition(|&i| defines_macros(&seeds[i]));
    let mut runs: Vec<Vec<(usize, String)>> = alone.iter().map(|&i| vec![(i, seeds[i].file.clone())]).collect();
    let sibling = |&i: &usize| (i, format!("{}__s{i}.sas", seeds[i].file.trim_end_matches(".sas")));
    runs.extend(shared.chunks(BATCH).map(|batch| batch.iter().map(sibling).collect()));
    runs
}

/// The findings of each seed. Each thread works in its own copy of the study and restores it after every process.
fn execute(work: &Path, sources: &[Source], seeds: &[Seed]) -> Vec<Vec<Finding>> {
    let runs = plan(sources, seeds);
    let next = AtomicUsize::new(0);
    let workers = thread::available_parallelism().map_or(4, usize::from);
    let mut all = vec![Vec::new(); seeds.len()];
    thread::scope(|scope| {
        let (runs, next) = (&runs, &next);
        let handles: Vec<_> = (0..workers)
            .map(|worker| {
                scope.spawn(move || {
                    let root = work.join(format!("worker{worker}"));
                    write_study(&root, sources);
                    let mut results = Vec::new();
                    while let Some(run) = runs.get(next.fetch_add(1, Ordering::Relaxed)) {
                        for (index, name) in run {
                            fs::write(root.join(name), &seeds[*index].text).unwrap();
                        }
                        let files: Vec<String> = run.iter().map(|f| f.1.clone()).collect();
                        let report = check(&root, "warning", &files)
                            .unwrap_or_else(|error| panic!("check failed on {files:?} in {}: {error}", root.display()));
                        let mut found = findings(&report);
                        for (index, name) in run {
                            let listed =
                                found.remove(name).unwrap_or_else(|| panic!("{name} is missing from the report"));
                            results.push((*index, listed));
                            match sources.iter().find(|s| s.path == *name) {
                                Some(original) => fs::write(root.join(name), &original.text).unwrap(),
                                None => fs::remove_file(root.join(name)).unwrap(),
                            }
                        }
                    }
                    results
                })
            })
            .collect();
        for handle in handles {
            for (index, listed) in handle.join().expect("a worker panicked") {
                all[index] = listed;
            }
        }
    });
    all
}

/// The findings that the clean file does not have, by rule and line.
fn new_findings(mutated: &[Finding], clean: &[Finding]) -> Vec<Finding> {
    let mut remaining = clean.to_vec();
    mutated
        .iter()
        .filter(|f| match remaining.iter().position(|c| c.rule == f.rule && c.line == f.line) {
            Some(found) => {
                remaining.swap_remove(found);
                false
            }
            None => true,
        })
        .cloned()
        .collect()
}

/// Whether the finding is right for the seed at one of the anchors. A SAS034 finding at an anchor with a range has
/// to have exactly that range.
fn matches<'a>(finding: &Finding, anchors: impl IntoIterator<Item = &'a seeding::Anchor>) -> bool {
    anchors.into_iter().any(|anchor| {
        let place = match anchor.range {
            Some(range) if finding.rule == "SAS034" => finding.range == range,
            _ => (anchor.line..=anchor.line + 2).contains(&finding.line),
        };
        place && (anchor.rules.is_empty() || anchor.rules.contains(&finding.rule.as_str()))
    })
}

/// Whether the invented name of an `unknown_proc_option` seed has a value.
fn has_value(seed: &Seed) -> bool {
    let [line, _, _, end_column] = seed.anchors[0].range.expect("the seed has the range of its name");
    let text = seed.text.lines().nth(line - 1).expect("the line of the seed");
    text.encode_utf16().nth(end_column - 1) == Some(u16::from(b'='))
}

/// The number of places of the clean files that have an `unknown_proc_option` seed.
fn seeded_statements(seeds: &[Seed]) -> usize {
    let mutants = seeds.iter().filter(|s| s.class == "unknown_proc_option" && !s.hand_written);
    mutants.map(|s| (&s.file, s.anchors[0].range)).collect::<BTreeSet<_>>().len()
}

/// SAS034 scored alone, so that the other rules cannot hide it.
#[derive(Default)]
struct UnknownOption {
    /// New SAS034 findings over the seeds of every class, and those of them that an anchor accepting SAS034 matches.
    new: usize,
    right: usize,
    /// The seeds of the clean files whose invented name has a value, and those of them that are found.
    valued: usize,
    valued_found: usize,
}

impl UnknownOption {
    fn add(&mut self, seed: &Seed, new: &[Finding]) {
        // A gap anchor accepts no rule, so a SAS034 finding there is false.
        let accepting = || seed.anchors.iter().filter(|anchor| anchor.rules.contains(&"SAS034"));
        let of_rule = || new.iter().filter(|f| f.rule == "SAS034");
        self.new += of_rule().count();
        self.right += of_rule().filter(|f| matches(f, accepting())).count();
        if seed.class == "unknown_proc_option" && !seed.hand_written && has_value(seed) {
            self.valued += 1;
            self.valued_found += usize::from(of_rule().any(|f| matches(f, accepting())));
        }
    }
}

#[derive(Default)]
struct Tally {
    seeds: usize,
    detected: usize,
    covered: usize,
    covered_detected: usize,
    /// New findings that match no anchor: what this class costs in precision.
    unmatched: usize,
}

impl Tally {
    fn add(&mut self, covered: bool, detected: bool) {
        self.seeds += 1;
        self.detected += usize::from(detected);
        self.covered += usize::from(covered);
        self.covered_detected += usize::from(covered && detected);
    }
}

fn ratio(part: usize, whole: usize) -> f64 {
    if whole == 0 { 0.0 } else { part as f64 / whole as f64 }
}

fn counts(seeds: &[Seed]) -> String {
    let mut text = String::from("class                      kind     seeds  covered\n");
    for &(class, is_static, _) in CATALOGUE {
        let of_class: Vec<&Seed> = seeds.iter().filter(|s| s.class == class).collect();
        let covered = of_class.iter().filter(|s| !s.anchors[0].rules.is_empty()).count();
        let kind = if is_static { "static" } else { "runtime" };
        text += &format!("{class:<26} {kind:<8} {:>5}  {covered:>7}\n", of_class.len());
    }
    let static_seeds = seeds.iter().filter(|s| s.is_static).count();
    text + &format!("total: {} seeds, {static_seeds} static\n", seeds.len())
}

#[test]
fn seeds_are_well_formed() {
    let sources = corpus();
    let lines: usize = sources.iter().map(|s| s.text.lines().count()).sum();
    assert!(sources.len() >= 30 && lines >= 3000, "{} programs, {lines} lines", sources.len());
    let seeds = seeds(&sources);
    println!("{} programs, {lines} lines\n{}", sources.len(), counts(&seeds));
    for seed in &seeds {
        if let Some(source) = sources.iter().find(|s| !seed.hand_written && s.path == seed.file) {
            let what = format!("{} in {} line {}", seed.class, seed.file, seed.anchors[0].line);
            assert_ne!(seed.text, source.text, "{what} changes nothing");
            assert_eq!(seed.text.lines().count(), source.text.lines().count(), "{what} moves lines");
        }
    }
    for seed in seeds.iter().filter(|s| s.class == "unknown_proc_option") {
        let [line, column, _, end_column] = seed.anchors[0].range.expect("the seed has the range of its name");
        let units: Vec<u16> = seed.text.lines().nth(line - 1).unwrap().encode_utf16().collect();
        let name = String::from_utf16(&units[column - 1..end_column - 1]).unwrap();
        assert!(name.eq_ignore_ascii_case(INVENTED), "{}:{line}:{column} holds {name}", seed.file);
        if let Some(source) = sources.iter().find(|s| !seed.hand_written && s.path == seed.file) {
            let value = if has_value(seed) { "=1" } else { "" };
            let restored = seed.text.replacen(&format!(" {INVENTED}{value};"), ";", 1);
            assert_eq!(restored, source.text, "{}:{line} inserts the name before the `;`", seed.file);
        }
    }
    let mut next_statements = 0;
    for seed in seeds.iter().filter(|s| s.class == "missing_semicolon") {
        for anchor in seed.anchors.iter().filter(|a| a.rules.contains(&"SAS034")) {
            let [line, column, _, end_column] = anchor.range.expect("the anchor has the range of a word");
            let units: Vec<u16> = seed.text.lines().nth(line - 1).unwrap().encode_utf16().collect();
            let word = String::from_utf16(&units[column - 1..end_column - 1]).unwrap().to_ascii_lowercase();
            let next = ["by", "var", "tables", "column"].contains(&word.as_str());
            assert!(next, "{}:{line}:{column} holds {word}", seed.file);
            next_statements += 1;
        }
    }
    assert!(next_statements > 0, "no lost `;` accepts SAS034");
    let mut procedures: BTreeMap<String, usize> = BTreeMap::new();
    let mut with_macro_code = 0;
    for source in &sources {
        for statement in proc_statements(source) {
            let ends = source.statements.iter().any(|s| s.semicolon == statement.end);
            assert!(ends, "{}:{} does not end a statement", source.path, source.line(statement.end));
            *procedures.entry(statement.procedure).or_default() += 1;
            with_macro_code += usize::from(statement.macro_code);
        }
    }
    let statements = seeded_statements(&seeds);
    println!("PROC statements seeded: {statements}, with macro code outside option values: {with_macro_code}");
    for (procedure, count) in &procedures {
        println!("  {procedure:<12} {count:>3}");
    }
    assert_eq!(statements, procedures.values().sum::<usize>(), "each PROC statement is seeded");
    assert!(statements >= 100, "{statements} PROC statements are seeded");
    assert!(seeds.iter().filter(|s| s.is_static).count() >= 300);
    for &(class, is_static, _) in CATALOGUE {
        let count = seeds.iter().filter(|s| s.class == class).count();
        assert!(!is_static || count >= 5, "{class} has {count} seeds");
    }
}

/// The `;` of a PROC statement is found outside comments, strings and macro calls, and macro code in an option value
/// does not make the bare seed a gap.
#[test]
fn seeds_unknown_options_before_the_end_of_the_proc_statement() {
    let program = r#"proc sort data=a /* ; */
  out=b(label="x;y")
  nodupkey;
  by x;
run;
proc print data=a split=';' ; run;
proc report data=a title=%str(a;b) nowd; run;
proc freq data=&ds(where=(x="%m")) out=&lib..b style(report)={width=100%}; run;
proc means data=a &opts; run;
proc freq data=a %opts(x=1) noprint; run;
proc print data=a &a=b; run;
proc print data=a %if &x %then noobs; run;
proc print data=a &x.zz = 1; run;
proc print data=a title=%str(a%);b) noobs; run;
proc sql; quit;
proc ttest data=a; run;
"#;
    let source = Source::new("synthetic.sas", program.to_string());
    let seeded: Vec<(usize, String, bool)> = seeding::mutants(std::slice::from_ref(&source))
        .iter()
        .filter(|seed| seed.class == "unknown_proc_option")
        .map(|seed| {
            let line = seed.anchors[0].line;
            let mutated = seed.text.lines().nth(line - 1).unwrap().to_string();
            (line, mutated, seed.anchors[0].rules.is_empty())
        })
        .collect();

    // Line, mutated line of the seed with a value, and whether the bare seed is a gap.
    let expected = [
        (3, "  nodupkey zzbogus=1;", false),
        (6, "proc print data=a split=';'  zzbogus=1; run;", false),
        (7, "proc report data=a title=%str(a;b) nowd zzbogus=1; run;", false),
        (8, r#"proc freq data=&ds(where=(x="%m")) out=&lib..b style(report)={width=100%} zzbogus=1; run;"#, false),
        (9, "proc means data=a &opts zzbogus=1; run;", true),
        (10, "proc freq data=a %opts(x=1) noprint zzbogus=1; run;", true),
        (11, "proc print data=a &a=b zzbogus=1; run;", true),
        (12, "proc print data=a %if &x %then noobs zzbogus=1; run;", true),
        (13, "proc print data=a &x.zz = 1 zzbogus=1; run;", true),
        (14, "proc print data=a title=%str(a%);b) noobs zzbogus=1; run;", false),
    ];
    let expected: Vec<(usize, String, bool)> = expected
        .into_iter()
        .flat_map(|(line, valued, gap)| {
            // The seed with a value is covered in every statement.
            [(line, valued.to_string(), false), (line, valued.replace("zzbogus=1", "zzbogus"), gap)]
        })
        .collect();
    assert_eq!(seeded, expected);
}

/// The separate score of SAS034 on made-up findings.
#[test]
fn sas034_alone_counts_only_the_findings_at_an_anchor_that_accepts_it() {
    let finding = |line, range| Finding { rule: "SAS034".to_string(), line, range, message: String::new() };
    let anchor = |line, rules: &[&'static str], range| seeding::Anchor { line, rules: rules.to_vec(), range };
    let seed = |class, anchors| Seed {
        class,
        is_static: true,
        file: "a.sas".to_string(),
        text: "proc print data=a zzbogus=1;\n".to_string(),
        anchors,
        hand_written: false,
    };
    let invented = [1, 19, 1, 26];
    let option = seed("unknown_proc_option", vec![anchor(1, &["SAS034"], Some(invented))]);
    let gap = seed("misspelled_function", vec![anchor(1, &[], None)]);
    let next_word = [2, 3, 2, 6];
    let semicolon = seed(
        "missing_semicolon",
        vec![anchor(1, &["SAS001", "SAS002"], None), anchor(2, &["SAS034"], Some(next_word))],
    );

    let mut score = UnknownOption::default();
    score.add(&option, &[finding(1, invented)]);
    assert_eq!((score.new, score.right, score.valued, score.valued_found), (1, 1, 1, 1), "the exact range");
    score.add(&option, &[finding(1, [1, 20, 1, 26])]);
    assert_eq!((score.new, score.right, score.valued, score.valued_found), (2, 1, 2, 1), "another range");
    score.add(&gap, &[finding(1, invented)]);
    assert_eq!((score.new, score.right), (3, 1), "a gap anchor accepts no rule");
    score.add(&semicolon, &[finding(2, next_word)]);
    assert_eq!((score.new, score.right), (4, 2), "the next statement after a lost `;`");
    score.add(&semicolon, &[finding(2, [2, 7, 2, 8])]);
    assert_eq!((score.new, score.right), (5, 2), "another word of the next statement");
}

/// No clean program has a SAS034 finding. The same run checks one program that has to have one.
#[test]
fn clinical_clean_study_has_no_unknown_proc_option() {
    let mut sources = corpus();
    let canary = "zz_canary.sas";
    sources.push(Source::new(canary, "proc print data=sashelp.class zzbogus=1; run;\n".to_string()));
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join("clinical-unknown-option");
    let _ = fs::remove_dir_all(&root);
    write_study(&root, &sources);
    let names: Vec<String> = sources.iter().map(|s| s.path.clone()).collect();
    let report = check(&root, "warning", &names).unwrap_or_else(|error| panic!("`check`: {error}"));
    let checked = findings(&report);
    assert_eq!(checked.len(), names.len(), "one entry per program");
    let found: Vec<String> = checked
        .iter()
        .flat_map(|(file, found)| {
            let of_rule = found.iter().filter(|f| f.rule == "SAS034");
            of_rule.map(move |f| format!("{file} {:?} {}", f.range, f.message))
        })
        .collect();
    assert_eq!(found, [format!("{canary} [1, 31, 1, 38] PROC PRINT has no option zzbogus")]);
}

/// The classes whose detection depends on where the grammar recovers from a syntax error.
const SYNTAX_CLASSES: [&str; 3] = ["missing_semicolon", "unbalanced_paren", "unbalanced_quote"];

/// Findings on clean files that come from valid SAS that the grammar of tree-sitter-sas does not parse. Each one
/// needs a grammar change, and the list shrinks when the grammar is fixed.
const KNOWN_GRAMMAR_GAPS: [(&str, &str); 6] = [
    ("macros/m_desc.sas:31 SAS001", "a format whose decimals come from a macro variable, as in 8.&d1"),
    ("macros/m_desc.sas:33 SAS001", "a format whose decimals come from a macro variable, as in 8.&d1"),
    ("macros/m_desc.sas:34 SAS001", "a format whose decimals come from a macro variable, as in 8.&d1"),
    ("tlf/l_deaths.sas:44 SAS001", "a character format such as $sexf. on a PROC REPORT DEFINE statement"),
    ("tlf/t_exposure.sas:58 SAS002", "a macro argument that contains (%), as in label=Dose intensity (%)"),
    ("tlf/t_lab_shift.sas:73 SAS001", "a character format such as $nrindf. on a PROC REPORT DEFINE statement"),
];

#[test]
fn clinical_eval() {
    let sources = corpus();
    let mut seeds = seeds(&sources);
    println!("{}", counts(&seeds));

    let work = Path::new(env!("CARGO_TARGET_TMPDIR")).join("clinical-eval");
    let _ = fs::remove_dir_all(&work);
    let clean_root = work.join("clean");
    write_study(&clean_root, &sources);
    let names: Vec<String> = sources.iter().map(|s| s.path.clone()).collect();
    let report = check(&clean_root, "warning", &names)
        .unwrap_or_else(|error| panic!("`check` is not implemented or does not follow the contract: {error}"));
    let clean = findings(&report);
    // The contract drops SAS006 in a file with a SAS001, SAS002, SAS003 or SAS008 finding, so a misspelled macro variable there is a gap.
    for seed in seeds.iter_mut().filter(|seed| seed.class == "undefined_macro_var") {
        let syntax = clean.get(&seed.file).is_some_and(|found| {
            found.iter().any(|f| matches!(f.rule.as_str(), "SAS001" | "SAS002" | "SAS003" | "SAS008"))
        });
        if syntax {
            seed.anchors.iter_mut().for_each(|anchor| anchor.rules.clear());
        }
    }
    // The baseline has exactly one entry for each program, so that none can drop out of the gate on clean files.
    assert_eq!(report["files"].as_array().map(Vec::len), Some(names.len()), "one entry per clean program");
    assert!(names.iter().all(|name| clean.contains_key(name)), "a clean program is missing from the report");

    let results = execute(&work, &sources, &seeds);

    let mut classes: BTreeMap<&str, Tally> = BTreeMap::new();
    let (mut all_static, mut runtime) = (Tally::default(), Tally::default());
    let (mut new_total, mut matched_total, mut secondary_only) = (0, 0, 0);
    // Totals of the rule classes and of the syntax classes, scored separately. See EVAL.md.
    let (mut rule_tally, mut syntax_tally) = (Tally::default(), Tally::default());
    // The rule classes without `unknown_proc_option`, whose many seeds would hide a loss of another rule.
    let mut other_rules = Tally::default();
    let (mut rule_new, mut rule_matched, mut syntax_new, mut syntax_matched) = (0, 0, 0, 0);
    let mut records = Vec::new();
    let mut unknown_option = UnknownOption::default();
    for (seed, found) in seeds.iter().zip(&results) {
        let original = if seed.hand_written { None } else { clean.get(&seed.file) };
        let new = new_findings(found, original.map_or(&[], Vec::as_slice));
        let matched = new.iter().filter(|f| matches(f, &seed.anchors)).count();
        let detected = matched > 0;
        let covered = !seed.anchors[0].rules.is_empty();
        new_total += new.len();
        matched_total += matched;
        secondary_only += usize::from(detected && !new.iter().any(|f| matches(f, &seed.anchors[..1])));
        unknown_option.add(seed, &new);
        let tally = classes.entry(seed.class).or_default();
        tally.add(covered, detected);
        tally.unmatched += new.len() - matched;
        if seed.is_static { &mut all_static } else { &mut runtime }.add(covered, detected);
        if seed.is_static && SYNTAX_CLASSES.contains(&seed.class) {
            syntax_tally.add(covered, detected);
            (syntax_new, syntax_matched) = (syntax_new + new.len(), syntax_matched + matched);
        } else if seed.is_static {
            rule_tally.add(covered, detected);
            if seed.class != "unknown_proc_option" {
                other_rules.add(covered, detected);
            }
            (rule_new, rule_matched) = (rule_new + new.len(), rule_matched + matched);
        }
        records.push(json!({
            "class": seed.class,
            "kind": if seed.is_static { "static" } else { "runtime" },
            "file": seed.file,
            "line": seed.anchors[0].line,
            "mutated": seed.text.lines().nth(seed.anchors[0].line - 1),
            "anchors": seed.anchors.iter()
                .map(|a| json!({ "line": a.line, "rules": a.rules, "range": a.range }))
                .collect::<Vec<_>>(),
            "detected": detected,
            "findings": new.iter()
                .map(|f| json!({
                    "rule": f.rule, "line": f.line, "range": f.range, "matched": matches(f, &seed.anchors),
                }))
                .collect::<Vec<_>>(),
        }));
    }

    let precision = ratio(matched_total, new_total);
    let recall_static = ratio(all_static.detected, all_static.seeds);
    let recall_covered = ratio(all_static.covered_detected, all_static.covered);
    let recall_runtime = ratio(runtime.detected, runtime.seeds);
    println!("class                      seeds  detected  recall  unmatched");
    for (class, tally) in &classes {
        let recall = ratio(tally.detected, tally.seeds);
        println!("{class:<26} {:>5}  {:>8}  {recall:.3}  {:>9}", tally.seeds, tally.detected, tally.unmatched);
    }
    let clean_findings: Vec<String> = clean
        .iter()
        .flat_map(|(file, found)| found.iter().map(move |f| format!("{file}:{} {}", f.line, f.rule)))
        .collect();
    println!("findings on clean files: {}", clean_findings.len());
    println!("precision: {precision:.3} ({matched_total}/{new_total} new findings match a seed)");
    println!("recall, static: {recall_static:.3} ({}/{})", all_static.detected, all_static.seeds);
    println!("recall, covered static: {recall_covered:.3} ({}/{})", all_static.covered_detected, all_static.covered);
    println!("detection, runtime: {recall_runtime:.3} ({}/{})", runtime.detected, runtime.seeds);
    println!("seeds detected only at a secondary anchor: {secondary_only}");
    let rule_precision = ratio(rule_matched, rule_new);
    let rule_recall = ratio(rule_tally.covered_detected, rule_tally.covered);
    let other_recall = ratio(other_rules.covered_detected, other_rules.covered);
    let syntax_precision = ratio(syntax_matched, syntax_new);
    let syntax_recall = ratio(syntax_tally.detected, syntax_tally.seeds);
    println!(
        "rule classes: precision {rule_precision:.3} ({rule_matched}/{rule_new}), covered recall {rule_recall:.3} ({}/{}), recall over all {:.3}",
        rule_tally.covered_detected,
        rule_tally.covered,
        ratio(rule_tally.detected, rule_tally.seeds)
    );
    println!(
        "rule classes without unknown_proc_option: covered recall {other_recall:.3} ({}/{})",
        other_rules.covered_detected, other_rules.covered
    );
    println!(
        "syntax classes: precision {syntax_precision:.3} ({syntax_matched}/{syntax_new}), recall {syntax_recall:.3} ({}/{})",
        syntax_tally.detected, syntax_tally.seeds
    );

    let statements = seeded_statements(&seeds);
    let options = classes.get("unknown_proc_option").expect("the class has seeds");
    let option_precision = ratio(unknown_option.right, unknown_option.new);
    let option_recall = ratio(options.covered_detected, options.covered);
    let valued_recall = ratio(unknown_option.valued_found, unknown_option.valued);
    println!(
        "SAS034 alone: {statements} PROC statements, {} seeds ({} covered), {} found, {} false findings",
        options.seeds,
        options.covered,
        options.covered_detected,
        unknown_option.new - unknown_option.right
    );
    println!(
        "SAS034 alone: precision {option_precision:.3} ({}/{}), recall {option_recall:.3}, with a value {valued_recall:.3} ({}/{})",
        unknown_option.right, unknown_option.new, unknown_option.valued_found, unknown_option.valued
    );

    let output = manifest().join("target/clinical-eval.json");
    fs::create_dir_all(output.parent().unwrap()).unwrap();
    let summary = json!({
        "clean_findings": clean_findings, "precision": precision, "recall_static": recall_static,
        "recall_covered_static": recall_covered, "detection_runtime": recall_runtime,
        "secondary_anchor_only": secondary_only,
        "rule_classes": {
            "precision": rule_precision, "recall_covered": rule_recall,
            "recall_covered_without_unknown_proc_option": other_recall,
        },
        "syntax_classes": { "precision": syntax_precision, "recall": syntax_recall },
        "unknown_proc_option": {
            "statements": statements, "seeds": options.seeds, "covered": options.covered,
            "found": options.covered_detected, "false": unknown_option.new - unknown_option.right,
            "precision": option_precision, "recall": option_recall, "recall_with_value": valued_recall,
        },
        "seeds": records,
    });
    fs::write(&output, serde_json::to_string_pretty(&summary).unwrap()).unwrap();

    let mut failures = Vec::new();
    let unexpected: Vec<&String> =
        clean_findings.iter().filter(|f| !KNOWN_GRAMMAR_GAPS.iter().any(|(known, _)| known == f)).collect();
    if !unexpected.is_empty() {
        failures.push(format!(
            "findings on clean files:\n  {}",
            unexpected.iter().map(|f| f.as_str()).collect::<Vec<_>>().join("\n  ")
        ));
    }
    if rule_precision < 0.98 {
        failures.push(format!("rule-class precision {rule_precision:.3} is below 0.98"));
    }
    if rule_recall < 0.95 {
        failures.push(format!("rule-class recall on covered seeds {rule_recall:.3} is below 0.95"));
    }
    if other_recall < 0.95 {
        failures.push(format!("rule-class recall without unknown_proc_option {other_recall:.3} is below 0.95"));
    }
    // The syntax classes depend on where the grammar recovers. These floors stop a regression.
    if syntax_recall < 0.90 {
        failures.push(format!("syntax-class recall {syntax_recall:.3} is below 0.90"));
    }
    if syntax_precision < 0.75 {
        failures.push(format!("syntax-class precision {syntax_precision:.3} is below 0.75"));
    }
    if option_precision < 0.98 {
        failures.push(format!("SAS034 precision {option_precision:.3} is below 0.98"));
    }
    if option_recall < 0.95 {
        failures.push(format!("SAS034 recall on covered seeds {option_recall:.3} is below 0.95"));
    }
    if valued_recall < 0.95 {
        failures.push(format!("SAS034 finds an option with a value in {valued_recall:.3} of the statements"));
    }
    if statements < 100 {
        failures.push(format!("only {statements} PROC statements are seeded"));
    }
    assert!(failures.is_empty(), "{}\nsee {}", failures.join("\n"), output.display());
}

/// The clean study defines every macro variable it uses. 33 of them are created by a workspace macro from a parameter,
/// such as `%m_count(data=adam.adsl, mvar=n1);` and `%m_trtmeta(prefix=bign);`, so the calls define them.
#[test]
fn clinical_clean_study_has_no_undefined_macro_variable_or_macro() {
    let names: Vec<String> = corpus().iter().map(|s| s.path.clone()).collect();
    let output = Command::new(env!("CARGO_BIN_EXE_sas-language-server"))
        .args(["check", "--root", ".", "--format", "json", "--include-info"])
        .args(&names)
        .current_dir(manifest().join("tests/clinical"))
        .env_remove("SAS_LANGUAGE_SERVER_SETTINGS")
        .output()
        .unwrap();
    let report: Value = serde_json::from_slice(&output.stdout).expect("`check` writes the JSON of the contract");
    assert_eq!(report["files"].as_array().map(Vec::len), Some(names.len()), "one entry per clean program");
    let found: Vec<String> = report["files"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|file| {
            let path = file["path"].as_str().unwrap_or("");
            let found = file["findings"].as_array().into_iter().flatten();
            found
                .filter(|f| matches!(f["rule"].as_str(), Some("SAS006" | "SAS026")))
                .map(move |f| format!("{path}:{} {}", f["line"], f["message"]))
        })
        .collect();
    assert!(found.is_empty(), "{} findings:\n  {}", found.len(), found.join("\n  "));
}

/// The number of `.sas` files that the checked out external corpus has at least.
const EXTERNAL_FILES: usize = 350;

/// Real-world programs that no language model wrote. Nothing is asserted about the findings: a person audits
/// `target/external-sweep.json`.
#[test]
fn external_sweep() {
    let root = std::env::var_os("TREE_SITTER_SAS_DIR")
        .map(|repository| PathBuf::from(repository).join("test/fixtures"))
        .unwrap_or_else(|| manifest().join("tests/fixtures/grammar"));
    let mut files = Vec::new();
    sas_files(&root, &mut files);
    files.sort();
    assert!(!files.is_empty(), "no .sas file under {}. Set TREE_SITTER_SAS_DIR", root.display());
    let names: Vec<String> = files.iter().map(|path| relative(path, &root)).collect();

    let external = names.iter().filter(|name| name.starts_with("external/")).count();
    if root.join("external").is_dir() {
        assert!(external >= EXTERNAL_FILES, "the external corpus has only {external} files");
    }

    let mut by_rule: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut truncated = Vec::new();
    let mut from = 0;
    while from < names.len() {
        let mut length = 0;
        let fits = names[from..].iter().take_while(|name| {
            length += name.len() + 1;
            length < ARGUMENTS
        });
        let to = from + fits.count();
        let report = check(&root, "error", &names[from..to])
            .unwrap_or_else(|error| panic!("`check` on files {from}..{to} from {}: {error}", names[from]));
        assert_eq!(report["files"].as_array().map(Vec::len), Some(to - from), "every file given is listed");
        let files = report["files"].as_array().into_iter().flatten();
        truncated.extend(files.filter(|file| file["truncated"] == true).map(|file| file["path"].clone()));
        for (file, found) in findings(&report) {
            for finding in found {
                by_rule.entry(finding.rule).or_default().push(json!({
                    "file": file, "line": finding.line, "column": finding.range[1], "message": finding.message,
                }));
            }
        }
        from = to;
    }

    println!("{} files", names.len());
    for (rule, found) in &by_rule {
        println!("{rule}: {}", found.len());
    }
    let output = manifest().join("target/external-sweep.json");
    fs::create_dir_all(output.parent().unwrap()).unwrap();
    fs::write(output, serde_json::to_string_pretty(&by_rule).unwrap()).unwrap();
    assert!(truncated.is_empty(), "truncated files: {truncated:?}");
}
