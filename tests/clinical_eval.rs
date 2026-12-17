//! Measures `sas-language-server check` as a black box on the synthetic study in `tests/clinical`: no finding on the
//! clean programs, and precision and recall on seeded errors. A second test sweeps the probe programs in
//! `tests/fixtures/grammar` and, when it is checked out, the external corpus of real-world programs.
//! `TREE_SITTER_SAS_DIR` names a tree-sitter-sas repository whose `test/fixtures` is swept instead. See
//! `docs/validation/EVAL.md`.

mod seeding;

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use seeding::{CATALOGUE, Seed, Source};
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
}

/// The error and warning findings of each file of a report.
fn findings(report: &Value) -> BTreeMap<String, Vec<Finding>> {
    let mut all = BTreeMap::new();
    for file in report["files"].as_array().into_iter().flatten() {
        let found = file["findings"].as_array().into_iter().flatten();
        let kept = found
            .filter(|f| matches!(f["severity"].as_str(), Some("error" | "warning")))
            .map(|f| Finding {
                rule: f["rule"].as_str().expect("a finding has a rule").to_string(),
                line: f["line"].as_u64().expect("a finding has a line") as usize,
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

/// Whether the finding is right for the seed at one of the anchors.
fn matches(finding: &Finding, anchors: &[seeding::Anchor]) -> bool {
    anchors.iter().any(|anchor| {
        (anchor.line..=anchor.line + 2).contains(&finding.line)
            && (anchor.rules.is_empty() || anchor.rules.contains(&finding.rule.as_str()))
    })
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
    assert!(seeds.iter().filter(|s| s.is_static).count() >= 300);
    for &(class, is_static, _) in CATALOGUE {
        let count = seeds.iter().filter(|s| s.class == class).count();
        assert!(!is_static || count >= 5, "{class} has {count} seeds");
    }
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
    let (mut rule_new, mut rule_matched, mut syntax_new, mut syntax_matched) = (0, 0, 0, 0);
    let mut records = Vec::new();
    for (seed, found) in seeds.iter().zip(&results) {
        let original = if seed.hand_written { None } else { clean.get(&seed.file) };
        let new = new_findings(found, original.map_or(&[], Vec::as_slice));
        let matched = new.iter().filter(|f| matches(f, &seed.anchors)).count();
        let detected = matched > 0;
        let covered = !seed.anchors[0].rules.is_empty();
        new_total += new.len();
        matched_total += matched;
        secondary_only += usize::from(detected && !new.iter().any(|f| matches(f, &seed.anchors[..1])));
        let tally = classes.entry(seed.class).or_default();
        tally.add(covered, detected);
        tally.unmatched += new.len() - matched;
        if seed.is_static { &mut all_static } else { &mut runtime }.add(covered, detected);
        if seed.is_static && SYNTAX_CLASSES.contains(&seed.class) {
            syntax_tally.add(covered, detected);
            (syntax_new, syntax_matched) = (syntax_new + new.len(), syntax_matched + matched);
        } else if seed.is_static {
            rule_tally.add(covered, detected);
            (rule_new, rule_matched) = (rule_new + new.len(), rule_matched + matched);
        }
        records.push(json!({
            "class": seed.class,
            "kind": if seed.is_static { "static" } else { "runtime" },
            "file": seed.file,
            "line": seed.anchors[0].line,
            "mutated": seed.text.lines().nth(seed.anchors[0].line - 1),
            "anchors": seed.anchors.iter().map(|a| json!({ "line": a.line, "rules": a.rules })).collect::<Vec<_>>(),
            "detected": detected,
            "findings": new.iter()
                .map(|f| json!({ "rule": f.rule, "line": f.line, "matched": matches(f, &seed.anchors) }))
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
    let syntax_precision = ratio(syntax_matched, syntax_new);
    let syntax_recall = ratio(syntax_tally.detected, syntax_tally.seeds);
    println!(
        "rule classes: precision {rule_precision:.3} ({rule_matched}/{rule_new}), covered recall {rule_recall:.3} ({}/{}), recall over all {:.3}",
        rule_tally.covered_detected,
        rule_tally.covered,
        ratio(rule_tally.detected, rule_tally.seeds)
    );
    println!(
        "syntax classes: precision {syntax_precision:.3} ({syntax_matched}/{syntax_new}), recall {syntax_recall:.3} ({}/{})",
        syntax_tally.detected, syntax_tally.seeds
    );

    let output = manifest().join("target/clinical-eval.json");
    fs::create_dir_all(output.parent().unwrap()).unwrap();
    let summary = json!({
        "clean_findings": clean_findings, "precision": precision, "recall_static": recall_static,
        "recall_covered_static": recall_covered, "detection_runtime": recall_runtime,
        "secondary_anchor_only": secondary_only,
        "rule_classes": { "precision": rule_precision, "recall_covered": rule_recall },
        "syntax_classes": { "precision": syntax_precision, "recall": syntax_recall },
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
    // The syntax classes depend on where the grammar recovers. These floors stop a regression.
    if syntax_recall < 0.90 {
        failures.push(format!("syntax-class recall {syntax_recall:.3} is below 0.90"));
    }
    if syntax_precision < 0.75 {
        failures.push(format!("syntax-class precision {syntax_precision:.3} is below 0.75"));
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

    let mut by_rule: BTreeMap<String, Vec<Value>> = BTreeMap::new();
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
        for (file, found) in findings(&report) {
            for finding in found {
                by_rule.entry(finding.rule).or_default().push(json!({ "file": file, "line": finding.line }));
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
}
