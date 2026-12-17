# Agent instructions

This repository contains a language server for SAS, DS2 and CASL and its VS Code client extension in `editors/vscode`. The `Layout` section of `README.md` lists the source files.

## The grammar repository

The server parses with the grammars of [tree-sitter-sas-lang](https://crates.io/crates/tree-sitter-sas-lang), `tree-sitter-ds2` and `tree-sitter-casl`. `Cargo.toml` declares them as crates.io dependencies at 0.1.0, and `rust-toolchain.toml` pins the Rust version that tree-sitter 0.27 needs.

- The server refers to node types and fields of the grammars by name. A name that the grammar no longer has makes the server stop finding the node without a compile error. `src/node-types.json` of each grammar lists the names, and `AGENTS.md` of tree-sitter-sas describes the trees.
- The SAS highlights and folds queries are the `HIGHLIGHTS_QUERY` and `FOLDS_QUERY` constants of `tree-sitter-sas-lang`, and the DS2 and CASL queries are the constants of `tree-sitter-ds2` and `tree-sitter-casl`.
- `tests/corpus.rs`, `tests/incremental.rs`, `tests/fast_path.rs` and the `external_sweep` test of `tests/clinical_eval.rs` read the probe programs in `tests/fixtures/grammar/probes`, which are committed, and the external corpus in `tests/fixtures/grammar/external`, which is checked out and ignored by git. The tests skip a missing corpus, and `tests/incremental.rs` then asserts a lower minimum of compared edits. `tests/fixtures/grammar/README.md` shows how to check out the pinned commits of `sources.txt`, and `TREE_SITTER_SAS_DIR` names a tree-sitter-sas repository whose `test/fixtures` is read instead.
- A change that needs a grammar change is made in the grammar crates first, and `Cargo.toml` then takes their new version.

## Checks

These commands are run before a change is complete. CI runs the same checks with the external corpus checked out.

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
cd editors/vscode && npm run compile && npm test
```

## Common causes of bugs

- The agent that writes the source also writes the tests. The tests then check what the source does, not what the editor should show, and the same wrong assumption appears in both.
- A fact about SAS is written from memory or from the name of a keyword. SAS documentation is the reference for syntax and behaviour.
- A position is computed in bytes and sent as a UTF-16 position, or the reverse. Positions are converted with `src/text.rs`, and tests use text with characters outside ASCII in both encodings.
- A feature that works on the open document ignores the other files of the workspace, or the reverse. Definitions, references and rename are tested with a definition and a use in two files.
- A name is compared with its letter case. SAS names are compared without letter case.
- A grammar node type is renamed in tree-sitter-sas and the server still uses the old name.

## Workflow for changes

A change is made by separate agents in four steps. An agent that has not seen the previous steps of the change is a fresh agent.

1. **Specification.** The change is described as expected behaviour, with SAS programs, the requests and the responses that the client receives, and with references to SAS documentation and the Language Server Protocol specification.
2. **Tests.** At least two agents write tests from the specification without reading the source code of the change. Each agent reviews the tests of the other against the specification. A disagreement is decided by the documentation, and expected responses are written by hand. The tests fail on the current source, or the agents state why a test already passes.
3. **Source.** A different agent writes the source code that makes the tests pass. This agent does not change the tests. A test that this agent considers wrong is reported to the test agents with the reason, and the test agents decide whether it changes.
4. **Review.** The test agents and one fresh agent decide independently whether the change is correct. The fresh agent receives the specification, the diff and the results of the checks, not the conversation of the earlier steps. The change is complete when all reviewers accept it. A rejection names the program, the request and the wrong response, and the change returns to step 2 or step 3.

## Comments and documentation

Comments state what the code does and under what condition, in plain sentences. Clauses are not joined with colons, semicolons or dashes. A comment does not describe the change that introduced it. Documentation files describe the current behaviour of the code.

## Editing SAS files

After editing a `.sas` file, call the `validate_sas` tool of the `sas` MCP server with that file, and fix the errors and warnings that it reports.
