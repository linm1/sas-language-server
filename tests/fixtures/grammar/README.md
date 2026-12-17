# Grammar fixtures

`tests/corpus.rs`, `tests/incremental.rs`, `tests/fast_path.rs` and the `external_sweep` test of `tests/clinical_eval.rs` read the SAS programs of this folder.

- `probes/` holds the probe programs of tree-sitter-sas 0.1.0 (commit f266ecf). They are licensed under the Apache License 2.0, whose text is in the `LICENSE` file at the root of this repository.
- `sources.txt` lists the repositories of the external corpus at their pinned commits. It comes from the same commit of tree-sitter-sas, and its two comment lines are rewritten for this repository.
- `external/` holds the external corpus, which is not committed. The tests read it when it exists and skip it when it is missing. The server job of `.github/workflows/ci.yml` checks it out with the same commands as below.

```sh
grep -v '^#' sources.txt | while read -r directory url commit _; do
  git init --quiet "external/$directory" &&
    git -C "external/$directory" config core.longpaths true &&
    git -C "external/$directory" fetch --quiet --depth 1 "$url" "$commit" &&
    git -C "external/$directory" checkout --quiet FETCH_HEAD || exit 1
done
```

Run the commands in this folder. Each line of `sources.txt` names a directory, a URL, a commit and a licence. The loop stops with exit status 1 when a repository fails to check out. `core.longpaths` lets Git for Windows check out the files whose paths are longer than 260 characters.
