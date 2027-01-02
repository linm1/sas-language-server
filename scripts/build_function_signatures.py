#!/usr/bin/env python3
"""Writes data/functions/signatures.json, the signatures of the functions that src/builtins.rs lacks.

Usage: python scripts/build_function_signatures.py <checkout of the SAS extension for VS Code>

The checkout is at the commit COMMIT. The section "Signatures of functions" of docs/validation/PROCEDURE_OPTIONS.md
describes the signatures. A function whose syntax text has several forms or cannot be read has its name only.
"""

import html
import json
import re
import sys
from pathlib import Path

COMMIT = "fbb748e7cb5ef5a1dac5ed440f0a2ea2bce4d8fb"
FILE = "server/pubsdata/Functions/en/base.json"
ROOT = Path(__file__).resolve().parent.parent
SOURCE = {
    "url": "https://github.com/sassoftware/vscode-sas-extension",
    "commit": COMMIT,
    "path": FILE,
    "licence": "Apache-2.0",
    "copyright": "SAS Institute Inc.",
    "changes": "The names and parameter names of the functions that src/builtins.rs lacks were taken without their "
    "descriptions, and the parameters were written in one form.",
}
TOKEN = re.compile(r"\s*(\.\.\.|[<>,]|[A-Za-z0-9_][A-Za-z0-9_-]*(?:\(s\))?)")


def listed_functions() -> set[str]:
    """Returns the lower-case names of the functions of src/builtins.rs."""
    source = (ROOT / "src" / "builtins.rs").read_text("utf-8")
    body = source.split("pub static FUNCTIONS", 1)[1].split("\n};", 1)[0]
    return set(re.findall(r'^ +"(\w+)" \(', body, re.M))


def argument_text(name: str, syntax: str) -> str | None:
    """Returns the text between the parentheses of a syntax text with one form, without its markup."""
    text = html.unescape(re.sub(r"</?sub>", "", syntax)).replace("\u2026", "...")
    text = re.sub(r"[*'\"]", "", text)
    form = re.fullmatch(rf"\s*(?:[\w-]+\s*=\s*)?{name}\s*\((.*)\)\s*;?\s*", text, re.S | re.I)
    return form and form[1]


def parameter_groups(text: str) -> list[list[str]] | None:
    """Returns the required parameters as the first group and the parameters of each pair of brackets as a further one.

    The result is None when the text holds anything but names, commas, brackets and ellipses, when a comma or a bracket
    is missing or too much, and when a parameter follows a closed bracket, because it is then not clear which
    parameters a call can leave out.
    """
    groups = [[]]
    depth = at = 0
    previous = None
    closed = False
    text = text.strip()
    while at < len(text):
        match = TOKEN.match(text, at)
        if match is None:
            return None
        token, at = match[1], match.end()
        if token == "<":
            depth += 1
            closed = False
            groups.append([])
            continue
        if token == ">":
            depth -= 1
            closed = True
            if depth < 0:
                return None
            continue
        if token == ",":
            if previous in (None, ","):
                return None
        elif token == "..." or not (closed or previous not in (None, ",", "...")):
            groups[-1].append(token)
        else:
            return None
        previous = token
    return groups if depth == 0 and previous != "," else None


def join_repeated(groups: list[list[str]]) -> list[list[str]] | None:
    """Returns the groups with `value-1, value-2, ..., value-n` as the one parameter `value...`.

    The result is None when the parameters around an ellipsis do not have one name with different numbers.
    """
    items = [(group, name) for group, names in enumerate(groups) for name in names]
    names = [name for _, name in items]
    if "..." in names:
        first = names.index("...")
        if first == 0:
            return None
        stem = re.sub(r"[-_]?\d+$", "", names[first - 1])
        numbered = re.compile(rf"{re.escape(stem)}[-_]?(\d+|[A-Za-z])?")
        if not all(name == "..." or numbered.fullmatch(name) for name in names[first:]):
            return None
        while first > 0 and numbered.fullmatch(names[first - 1]):
            first -= 1
        items = [*items[:first], (items[first][0], f"{stem}...")]
    elif any(re.search(r"-n$", name) for name in names):
        # A last number without an ellipsis, as in `excerpt-1,<excerpt-n>`.
        return None
    return [[name for at, name in items if at == group] for group in range(len(groups))]


def signature(name: str, syntax: str) -> str:
    """Returns the name in upper case with its parameters, or without them when the syntax text does not give them."""
    text = argument_text(name, syntax)
    groups = text is not None and parameter_groups(text)
    groups = groups and join_repeated(groups)
    if not groups:
        return name.upper()
    required, *optional = groups
    label = ", ".join(required)
    optional = [", ".join(group) for group in optional if group]
    for group in optional:
        label += f" <, {group}" if label else f"<{group}"
    return f"{name.upper()}({label}{'>' * len(optional)})"


def main() -> None:
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    listed = listed_functions()
    functions = {
        function["name"].lower(): signature(function["name"], function.get("syntax", {}).get("help", ""))
        for function in json.loads((Path(sys.argv[1]) / FILE).read_text("utf-8"))
        if function["name"].lower() not in listed
    }
    lines = ",\n".join(f"{json.dumps(name)}:{json.dumps(label)}" for name, label in sorted(functions.items()))
    text = f'{{"source":{json.dumps(SOURCE, indent=1)},\n"functions":{{\n{lines}\n}}}}\n'
    (ROOT / "data" / "functions" / "signatures.json").write_text(text, "utf-8", newline="\n")


if __name__ == "__main__":
    main()
