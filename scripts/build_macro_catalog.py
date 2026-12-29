#!/usr/bin/env python3
"""Writes a macro catalogue from a folder of Markdown files, one per macro.

Usage: python scripts/build_macro_catalog.py <markdown folder> <output.json>

Section 5 of docs/study/SPEC.md describes the files that are read and the catalogue that is written. A catalogue that
is built from a private macro library is not committed.
"""

import json
import re
import sys
from collections.abc import Iterator
from pathlib import Path

VALUE = re.compile(r"^[A-Z][A-Z0-9_]*$")
# A pipe that a backslash does not escape separates two cells.
CELL_SEPARATOR = re.compile(r"(?<!\\)\|")
FENCE = ("```", "~~~")


def lines_outside_code(text: str) -> Iterator[str]:
    """Returns the lines of a Markdown text without those of its code blocks."""
    fence = None
    for line in text.splitlines():
        stripped = line.strip()
        if fence is None and stripped.startswith(FENCE):
            fence = stripped[:3]
        elif fence is not None:
            if stripped.startswith(fence):
                fence = None
        else:
            yield line


def sections(lines: Iterator[str]) -> tuple[str | None, dict[str, list[str]]]:
    """Returns the level 1 heading and the lines of each part, keyed by the lower-case text of its level 2 heading.

    The lines between the level 1 heading and the first level 2 heading have the key "".
    """
    name = None
    parts = {}
    current = None
    for line in lines:
        heading = re.match(r"^(#{1,6})\s+(.*?)\s*#*\s*$", line)
        if heading and len(heading.group(1)) == 1 and name is None:
            name = heading.group(2)
            current = parts.setdefault("", [])
        elif heading and len(heading.group(1)) == 2 and name is not None:
            current = parts.setdefault(heading.group(2).lower(), [])
        elif current is not None:
            current.append(line)
    return name, parts


def first_paragraph(lines: list[str]) -> str | None:
    """Returns the first paragraph of the lines as one line, or None."""
    words = []
    for line in lines:
        stripped = line.strip()
        starts_other_block = stripped.startswith(("#", "|"))
        if not stripped or starts_other_block:
            if words:
                break
            continue
        words.append(stripped)
    return " ".join(words) or None


def cells(row: str) -> list[str]:
    """Returns the texts of the cells of a table row."""
    row = row.strip()
    row = row[1:] if row.startswith("|") else row
    row = row[:-1] if row.endswith("|") and not row.endswith("\\|") else row
    return [cell.replace("\\|", "|").strip() for cell in CELL_SEPARATOR.split(row)]


def plain(text: str) -> str:
    """Returns the text of a cell without the Markdown marks around it."""
    return text.strip().strip("`*").strip()


def accepted_values(text: str) -> list[str] | None:
    """Returns the values of a list of upper-case words, or None for any other text."""
    text = plain(text)
    if "|" in text:
        words = text.split("|")
    elif ", " in text:
        words = text.split(", ")
    else:
        return None
    words = [plain(word) for word in words]
    return words if all(VALUE.match(word) for word in words) else None


def parameters(lines: list[str]) -> list[dict[str, object]]:
    """Returns the parameters of the first table of the lines."""
    rows = []
    for line in lines:
        if line.strip().startswith("|"):
            rows.append(cells(line))
        elif rows:
            break
    if not rows:
        return []
    header = [plain(cell).lower() for cell in rows[0]]
    found = []
    for row in rows[1:]:
        if all(re.fullmatch(r":?-*:?", cell) for cell in row):
            continue
        cell = dict(zip(header, row))
        name = plain(cell.get("parameter", "")).replace("\\", "")
        name = name.rstrip("=").strip()
        if not name:
            continue
        parameter: dict[str, object] = {"name": name}
        default = plain(cell.get("default value", ""))
        if default.upper() == "REQUIRED":
            parameter["required"] = True
        else:
            parameter["default"] = default
        values = accepted_values(cell.get("acceptable values", ""))
        if values:
            parameter["values"] = values
        if cell.get("description"):
            parameter["description"] = cell["description"]
        found.append(parameter)
    return found


def macro(path: Path) -> dict[str, object] | None:
    """Returns the description of the macro of a file, or None when the file has no level 1 heading."""
    name, parts = sections(lines_outside_code(path.read_text(encoding="utf-8-sig")))
    if name is None:
        return None
    entry: dict[str, object] = {"name": plain(name).lstrip("%").split("(")[0].strip()}
    description = first_paragraph(parts.get("purpose") or parts[""])
    if description:
        entry["description"] = description
    entry["parameters"] = parameters(parts.get("parameters", []))
    return entry if entry["name"] else None


def main(arguments: list[str]) -> int:
    if len(arguments) != 2:
        print("usage: build_macro_catalog.py <markdown folder> <output.json>", file=sys.stderr)
        return 2
    folder, output = Path(arguments[0]), Path(arguments[1])
    if not folder.is_dir():
        print(f"{folder} is not a folder", file=sys.stderr)
        return 1
    macros = []
    for path in sorted(folder.glob("*.md")):
        entry = macro(path)
        # A file without a parameter table, such as a README, does not describe a macro.
        if entry is None or not entry["parameters"]:
            print(f"skipped {path.name}", file=sys.stderr)
        else:
            macros.append(entry)
    catalogue = {"schema": 1, "macros": macros}
    output.write_text(json.dumps(catalogue, indent=2) + "\n", encoding="utf-8")
    print(f"wrote {len(macros)} macros to {output}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
