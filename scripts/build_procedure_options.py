#!/usr/bin/env python3
"""Writes data/procedures/options.json, the options of the PROC statement of each procedure.

Usage: python scripts/build_procedure_options.py <checkout of the SAS extension for VS Code>

The checkout is at the commit COMMIT. docs/validation/PROCEDURE_OPTIONS.md describes the files that are read and the
table that is written.
"""

import json
import re
import sys
from pathlib import Path

COMMIT = "fbb748e7cb5ef5a1dac5ed440f0a2ea2bce4d8fb"
FOLDER = "server/pubsdata/Procedures/en"
DATA = Path(__file__).resolve().parent.parent / "data" / "procedures"
SOURCE = {
    "url": "https://github.com/sassoftware/vscode-sas-extension",
    "commit": COMMIT,
    "path": FOLDER,
    "licence": "Apache-2.0",
    "copyright": "SAS Institute Inc.",
    "changes": "The names and aliases of the options of each PROC statement were taken without their descriptions, "
    "written in lower case without values, sorted, and joined with the options of data/procedures/sas94.json.",
}
# The procedures whose options SAS034 checks.
REVIEWED = (
    "append compare contents corr datasets format freq genmod glm lifetest logistic means mixed phreg print printto "
    "rank reg report sgpanel sgplot sgrender sort summary tabulate transpose univariate"
).split()
SAS_NAME = re.compile(r"[a-z_][a-z0-9_]*")


def option_names(text: str) -> set[str]:
    """Returns the option names of a source name, which can list several names with commas."""
    # Quoted text and the selectors and values in parentheses or braces hold no option names, and their commas separate
    # none. Quoted text goes first, then the innermost groups, so that nested groups go too.
    text = re.sub(r"\"[^\"]*\"|'[^']*'", "", text)
    removed = 1
    while removed:
        text, removed = re.subn(r"\([^(){}]*\)|\{[^(){}]*\}", "", text)
    # A quotation mark or group that is not closed holds the rest of the text.
    text = re.sub(r"[({\"'].*", "", text, flags=re.S)
    names = (re.split(r"[=({]", part)[0].strip().lower() for part in text.split(","))
    return {name for name in names if SAS_NAME.fullmatch(name)}


def proc_statement(file: Path) -> tuple[str, set[str]]:
    """Returns the lower-case name of the procedure of a file and the options of its PROC statement.

    The name comes from the statement, because HPFRECON.json describes PROC HPFRECONCILE. FMTC2ITM.json names its
    statement without the word PROC.
    """
    statements = {statement["name"]: statement for statement in json.loads(file.read_text("utf-8"))["statements"]}
    name = next((name for name in statements if name.startswith("PROC ")), file.stem)
    options = set()
    for argument in statements[name].get("arguments", []):
        for text in [argument["name"], *argument.get("aliases", [])]:
            options |= option_names(text)
    return name.removeprefix("PROC ").lower(), options


def add_supplement(procedures: dict[str, set[str]], supplement: dict) -> None:
    """Adds the options of the supplement to the options of their procedures."""
    for procedure in REVIEWED:
        if procedure not in procedures or procedure not in supplement:
            sys.exit(f"{procedure} has no entry in the source or in the supplement")
        entry = supplement[procedure]
        for option in entry["options"]:
            if not option.get("source"):
                sys.exit(f"{procedure}: {option['names']} has no source")
        for option in entry["options"] + entry["tolerated"]:
            procedures[procedure].update(option["names"])


def main() -> None:
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    files = [file for file in (Path(sys.argv[1]) / FOLDER).glob("*.json") if file.stem != "DATA"]
    procedures = dict(map(proc_statement, files))
    supplement = json.loads((DATA / "sas94.json").read_text("utf-8"))["procedures"]
    add_supplement(procedures, supplement)
    # One line for each procedure keeps the file small and its differences readable.
    lines = ",\n".join(
        f"{json.dumps(name)}:"
        + json.dumps({"reviewed": name in REVIEWED, "options": sorted(options)}, separators=(",", ":"))
        for name, options in sorted(procedures.items())
    )
    text = f'{{"source":{json.dumps(SOURCE, indent=1)},\n"procedures":{{\n{lines}\n}}}}\n'
    (DATA / "options.json").write_text(text, "utf-8", newline="\n")


if __name__ == "__main__":
    main()
