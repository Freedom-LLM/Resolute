#!/usr/bin/env python3

import argparse
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parents[1] / "src"


def strip_test_modules(text):
    out = []
    lines = text.split("\n")
    i = 0
    while i < len(lines):
        if lines[i].strip() == "#[cfg(test)]":
            j = i + 1
            depth = 0
            opened = False
            while j < len(lines):
                depth += lines[j].count("{") - lines[j].count("}")
                if "{" in lines[j]:
                    opened = True
                if opened and depth <= 0:
                    break
                j += 1
            i = j + 1
            continue
        out.append(lines[i])
        i += 1
    return "\n".join(out)


DECLARATIONS = [
    ("const", re.compile(r"^\s*pub (?:static|const) ([A-Z][A-Z0-9_]*)\s*:", re.M)),
    ("field", re.compile(r"^\s*pub ([a-z_][a-z0-9_]*)\s*:", re.M)),
    ("struct", re.compile(r"^pub struct ([A-Z][A-Za-z0-9]*)", re.M)),
]


def main():
    parser = argparse.ArgumentParser(description="List declared items that nothing in the product reads.")
    parser.add_argument(
        "--max",
        type=int,
        default=2,
        help="report names referenced this many times or fewer (default 2)",
    )
    args = parser.parse_args()

    if not ROOT.is_dir():
        print(f"no source tree at {ROOT}", file=sys.stderr)
        return 1

    sources = {p: strip_test_modules(p.read_text(errors="ignore")) for p in ROOT.rglob("*.rs")}

    found = []
    for path, text in sources.items():
        for kind, pattern in DECLARATIONS:
            for match in pattern.finditer(text):
                found.append((kind, match.group(1), path))

    token = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
    sites_of = {}
    for path, text in sources.items():
        short = path.relative_to(ROOT.parent)
        for number, line in enumerate(text.split("\n"), 1):
            stripped = line.strip()
            for name in set(token.findall(line)):
                sites_of.setdefault(name, []).append((short, number, stripped))

    seen = set()
    rows = []
    for kind, name, path in found:
        if (kind, name) in seen:
            continue
        seen.add((kind, name))
        sites = sites_of.get(name, [])
        if len(sites) <= args.max:
            rows.append((len(sites), kind, name, path.relative_to(ROOT.parent), sites))

    rows.sort(key=lambda r: (r[0], r[1], r[2]))
    for count, kind, name, path, sites in rows:
        print(f"{count:3}  {kind:6}  {name:36}  {path}")
        for site, number, line in sites:
            print(f"          {site}:{number}  {line[:96]}")

    print(
        f"\n{len(rows)} declarations referenced {args.max} times or fewer outside test "
        f"modules.\nTHIS IS A LIST TO WALK, NOT A LIST OF DEFECTS: most are declared "
        f"rules held as\nconstants and asserted by a unit test, which is the "
        f"idiom working. Open the ones\nthat look OPERATIONAL - a duration, a limit, "
        f"a count, an event name - and ask which\nrule each is the "
        f"implementation of, and whether anything runs it."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
