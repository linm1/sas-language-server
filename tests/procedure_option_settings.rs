//! Black-box tests of the settings of SAS034, of its option table, of the supplement of the table and of the
//! third-party notices, as `docs/validation/PROCEDURE_OPTIONS.md` describes them.

use std::fs;

use serde::Deserialize;
use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};
use serde_json::{Value, json};

#[path = "support/procedure_options.rs"]
mod harness;

use harness::*;

#[test]
fn the_procedure_options_setting_accepts_whole_names_of_one_procedure() {
    verify(
        "setting",
        Some(&json!({ "procedureOptions": { "print": ["zzbogus"] } })),
        &[
            "proc print data=a zzbogus; run;",
            "proc print data=a zzbogus=1; run;",
            "PROC PRINT DATA=A ZZBOGUS; RUN;",
            "proc means data=a «zzbogus»; run;",
            "proc print data=a «zzbog»; run;",
            "proc print data=a «zzbogusx»=1; run;",
            "proc print data=a zzbogus «zzother»; run;",
            "proc print data=a «zzone» zzbogus «zztwo»; run;",
        ],
    );
    // Names of the setting are compared without letter case and without a `=` at their end.
    verify(
        "setting-case",
        Some(&json!({ "sasLanguageServer": { "procedureOptions": { "PRINT": ["ZzBoGuS="], "Means": ["zzother"] } } })),
        &[
            "proc print data=a zzBOGUS; run;",
            "proc Means data=a ZZOTHER=1; run;",
            "proc print data=a «zzother»; run;",
            "proc means data=a «zzbogus»; run;",
        ],
    );
    verify(
        "setting-whole",
        Some(&json!({ "procedureOptions": { "print": ["zzboguslong"] } })),
        &["proc print data=a «zzbogus»; run;", "proc print data=a zzboguslong; run;"],
    );
}

#[test]
fn the_agent_tools_and_the_language_server_follow_the_settings() {
    const PROGRAM: &str = "proc print data=a zzbogus; run;\nproc notaproc x=1; run;\n";
    let accepted = json!({ "procedureOptions": { "print": ["zzbogus"] } });
    let off = json!({ "diagnostics": { "procedureOptions": false } });
    let procedures = json!({ "procedures": ["notaproc"] });
    // The settings with the number of SAS034 and SAS013 findings of the program.
    let cases = [(json!({}), 1, 1), (accepted, 0, 1), (off, 0, 1), (procedures, 1, 0)];

    let root = tree("agent-settings", &[]);
    for (settings, sas034, sas013) in &cases {
        let mut mcp = Mcp::start(&root, Some(settings));
        let counts = (mcp.findings(PROGRAM, "SAS034").len(), mcp.findings(PROGRAM, "SAS013").len());
        assert_eq!(counts, (*sas034, *sas013), "validate_sas {settings}");
        let found = &check("check-settings", Some(settings), &[PROGRAM])[0];
        assert_eq!((of_rule(found, "SAS034").len(), of_rule(found, "SAS013").len()), (*sas034, *sas013), "{settings}");

        let mut lsp = Lsp::start("utf-16", settings.clone());
        lsp.open(PROGRAM);
        let counts = (lsp.published("SAS034").len(), lsp.published("SAS013").len());
        assert_eq!(counts, (*sas034, *sas013), "initializationOptions {settings}");
        lsp.finish();
    }
    fs::remove_dir_all(root).unwrap();

    let mut lsp = Lsp::start("utf-16", json!({}));
    lsp.open(PROGRAM);
    assert_eq!(lsp.published("SAS034").len(), 1);
    for (settings, sas034, sas013) in cases.into_iter().rev().chain([(json!({}), 1, 1)]) {
        lsp.configure(settings.clone());
        let counts = (lsp.published("SAS034").len(), lsp.published("SAS013").len());
        assert_eq!(counts, (sas034, sas013), "didChangeConfiguration {settings}");
    }
    lsp.finish();
}

/// The keys of a JSON object in the order of the text, with duplicates.
struct Keys(Vec<String>);

impl<'de> Deserialize<'de> for Keys {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Keys, D::Error> {
        struct Collect;
        impl<'de> Visitor<'de> for Collect {
            type Value = Keys;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Keys, A::Error> {
                let mut keys = Vec::new();
                while let Some((key, _)) = map.next_entry::<String, IgnoredAny>()? {
                    keys.push(key);
                }
                Ok(Keys(keys))
            }
        }
        deserializer.deserialize_map(Collect)
    }
}

/// The keys of an object in alphabetical order.
fn keys(value: &Value) -> Vec<&str> {
    let mut keys: Vec<&str> =
        value.as_object().unwrap_or_else(|| panic!("not an object: {value}")).keys().map(String::as_str).collect();
    keys.sort_unstable();
    keys
}

/// True for a SAS name in lower case, which holds letters, digits and underscores and does not start with a digit.
fn sas_name(name: &str) -> bool {
    name.starts_with(|first: char| first.is_ascii_lowercase() || first == '_')
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The texts of an array, which are option names as SAS names in lower case.
fn names<'a>(value: &'a Value, place: &str) -> Vec<&'a str> {
    let array = value.as_array().unwrap_or_else(|| panic!("{place}: not an array: {value}"));
    let names: Vec<&str> = array.iter().map(|name| name.as_str().unwrap()).collect();
    for name in &names {
        assert!(sas_name(name), "{place}: {name:?} is not a SAS name in lower case");
    }
    names
}

#[test]
fn the_option_table_has_the_shape_of_the_specification() {
    #[derive(Deserialize)]
    struct Ordered {
        procedures: Keys,
    }
    let text = repository("data/procedures/options.json");
    let table = options_table();
    assert_eq!(keys(&table), ["procedures", "source"]);
    let source = &table["source"];
    assert_eq!(keys(source), ["changes", "commit", "copyright", "licence", "path", "url"]);
    assert_eq!(source["url"], "https://github.com/sassoftware/vscode-sas-extension");
    assert_eq!(source["commit"], "fbb748e7cb5ef5a1dac5ed440f0a2ea2bce4d8fb");
    assert_eq!(source["path"], "server/pubsdata/Procedures/en");
    assert_eq!(source["licence"], "Apache-2.0");
    assert_eq!(source["copyright"], "SAS Institute Inc.");
    assert!(source["changes"].as_str().is_some_and(|changes| !changes.is_empty()), "{source}");

    let order = serde_json::from_str::<Ordered>(&text).unwrap().procedures.0;
    assert!(order.windows(2).all(|pair| pair[0] < pair[1]), "the procedures are not sorted and unique: {order:?}");
    assert!(order.iter().all(|name| *name == name.to_lowercase()), "{order:?}");
    assert!(!order.iter().any(|name| name == "data"), "the DATA step is not a procedure");
    for name in ["arima", "bart", "download", "gammod"].into_iter().chain(REVIEWED) {
        assert!(order.iter().any(|known| known == name), "no entry for {name}");
    }

    let mut reviewed = Vec::new();
    for (procedure, entry) in table["procedures"].as_object().unwrap() {
        assert_eq!(keys(entry), ["options", "reviewed"], "{procedure}");
        if entry["reviewed"].as_bool().unwrap() {
            reviewed.push(procedure.as_str());
        }
        let options = names(&entry["options"], procedure);
        assert!(options.windows(2).all(|pair| pair[0] < pair[1]), "{procedure} is not sorted and unique: {options:?}");
    }
    // A source name that lists several names gives each of them, and the text from `(` on is left out.
    // The source names `errspendmin` only with a `(` after it, as `ERRSPENDMIN(ALPHA)=`.
    let listed =
        [("callrfc", "abapfunction"), ("callrfc", "abapfunc"), ("seqtest", "boundaryadj"), ("seqtest", "errspendmin")];
    for (procedure, name) in listed {
        let options = names(&table["procedures"][procedure]["options"], procedure);
        assert!(options.contains(&name), "{procedure} lacks {name}");
    }
    for procedure in ["means", "summary"] {
        let options = names(&table["procedures"][procedure]["options"], procedure);
        assert!(!options.iter().any(|name| name.contains("keyword")), "{procedure} holds a placeholder: {options:?}");
    }
    reviewed.sort_unstable();
    assert_eq!(reviewed, REVIEWED);
}

/// True when an address is a page of an official SAS host.
fn official(url: &Value) -> bool {
    let address = url.as_str().and_then(|url| url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")));
    let host = address.and_then(|address| address.split('/').next());
    host.is_some_and(|host| host == "sas.com" || host.ends_with(".sas.com"))
}

#[test]
fn the_supplement_names_its_sources_and_is_part_of_the_table() {
    let supplement: Value = serde_json::from_str(&repository("data/procedures/sas94.json")).unwrap();
    let table = options_table();
    assert_eq!(keys(&supplement), ["procedures"]);
    assert_eq!(keys(&supplement["procedures"]), REVIEWED);
    for (procedure, entry) in supplement["procedures"].as_object().unwrap() {
        assert!(keys(entry).iter().all(|key| ["options", "pages", "tolerated"].contains(key)), "{procedure}");
        let list = |key: &str| entry[key].as_array().cloned().unwrap_or_default();
        assert!(!list("pages").is_empty(), "{procedure} names no page");
        for page in list("pages") {
            assert_eq!(keys(&page), ["read", "url"], "{procedure}");
            assert!(official(&page["url"]), "{procedure}: {page}");
            assert!(page["read"] == "complete" || page["read"] == "partial", "{procedure}: {page}");
        }
        let generated = names(&table["procedures"][procedure]["options"], procedure);
        let mut documented = Vec::new();
        for option in list("options") {
            assert_eq!(keys(&option), ["names", "source"], "{procedure}");
            assert!(official(&option["source"]), "{procedure}: {option}");
            documented.extend(names(&option["names"], procedure).iter().map(|name| name.to_string()));
        }
        let mut supplemented = documented.clone();
        for option in list("tolerated") {
            assert_eq!(keys(&option), ["names", "reason"], "{procedure}");
            assert!(option["reason"].as_str().is_some_and(|reason| !reason.is_empty()), "{procedure}: {option}");
            for name in names(&option["names"], procedure) {
                assert!(!documented.iter().any(|known| known == name), "{procedure}: {name} is tolerated and listed");
                supplemented.push(name.to_string());
            }
        }
        for name in supplemented {
            assert!(generated.contains(&name.as_str()), "{procedure}: {name} is not in the table");
        }
    }
}

#[test]
fn the_third_party_notices_name_the_source_and_the_changes() {
    let notices = repository("THIRD_PARTY_NOTICES.md");
    for text in [
        "sassoftware/vscode-sas-extension",
        "fbb748e7cb5ef5a1dac5ed440f0a2ea2bce4d8fb",
        "SAS Institute Inc.",
        "Apache License",
        "2.0",
    ] {
        assert!(notices.contains(text), "THIRD_PARTY_NOTICES.md does not name {text}");
    }
    let lower = notices.to_lowercase();
    assert!(lower.contains("change") || lower.contains("modif"), "the notices do not say what was changed");
}
