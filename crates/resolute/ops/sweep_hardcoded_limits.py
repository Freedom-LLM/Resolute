#!/usr/bin/env python3

import re
import sys
from pathlib import Path

SRC = Path(__file__).resolve().parents[1] / "src"

CONST = re.compile(
    r"^\s*(?:pub(?:\([^)]*\))?\s+)?const\s+([A-Z][A-Z0-9_]*)\s*:\s*"
    r"([A-Za-z0-9_:<>]+)\s*=\s*([^;]+);"
)
INLINE = re.compile(r"Duration::from_(secs|millis|micros)\((\d[\d_]*)\)")
MARKER = re.compile(r"GOVERNANCE:\s*(necessary|inferred)\b\s*-?\s*(.*)")

IS_A_BOUND = re.compile(
    r"(MAX|MIN|LIMIT|CAP|TIMEOUT|THRESHOLD|DEADLINE|WINDOW|RATE|DEPTH|RETRIES|IDLE|"
    r"RETRY|EXPIRY|GRACE|QUOTA|CEILING|BUDGET|INTERVAL|BYTES|SIZE|COUNT|"
    r"CONCURRENT|BACKOFF|ATTEMPTS)"
)
NOT_A_BOUND = re.compile(
    r"^(BAR_WIDTH|PROMPT_WIDTH|FIELD_LINES|CODE_INDENT|RIGHT_MARGIN|GB|MB|"
    r"SECONDS_PER_DAY|SECONDS_PER_HOUR|TASK_ID_HEX_DIGITS|PLACEHOLDER_WINDOW|"
    r"MIN_PARTICLES|MAX_PARTICLES|CLIMB_FRAMES|FLASH_FRAMES|BURST_FRAMES|"
    r"FADE_FRAMES|FRAME_MS|URGENT_PRIORITY)$"
)
NUMERIC = re.compile(r"^(u8|u16|u32|u64|usize|i8|i16|i32|i64|isize|f32|f64|Duration)$")


def numeric(ty):
    return NUMERIC.match(ty.split("::")[-1]) is not None


def test_block_lines(lines):
    inside = set()
    i = 0
    while i < len(lines):
        if lines[i].strip() == "#[cfg(test)]":
            j = i + 1
            depth = 0
            opened = False
            while j < len(lines):
                if not opened and "{" not in lines[j] and lines[j].rstrip().endswith(";"):
                    break
                depth += lines[j].count("{") - lines[j].count("}")
                if "{" in lines[j]:
                    opened = True
                if opened and depth <= 0:
                    break
                j += 1
            for k in range(i, min(j + 1, len(lines))):
                inside.add(k)
            i = j + 1
            continue
        i += 1
    return inside


def entries():
    found = []
    for path in sorted(SRC.rglob("*.rs")):
        lines = path.read_text(encoding="utf-8").splitlines()
        in_tests = test_block_lines(lines)
        for number, line in enumerate(lines, start=1):
            if number - 1 in in_tests:
                continue
            match = CONST.match(line)
            if match:
                name, ty, value = match.group(1), match.group(2), match.group(3).strip()
                if not numeric(ty):
                    continue
                if not IS_A_BOUND.search(name) or NOT_A_BOUND.match(name):
                    continue
                found.append(
                    {
                        "file": str(path.relative_to(SRC)),
                        "line": number,
                        "what": f"{name}: {ty} = {value}",
                        "mark": marker_near(lines, number),
                    }
                )
                continue
            for inline in INLINE.finditer(line):
                if line.lstrip().startswith("//"):
                    continue
                found.append(
                    {
                        "file": str(path.relative_to(SRC)),
                        "line": number,
                        "what": f"Duration::from_{inline.group(1)}({inline.group(2)})",
                        "mark": marker_near(lines, number),
                    }
                )
    return found


def marker_near(lines, number):
    index = number - 2
    while index >= 0:
        line = lines[index].strip()
        found = MARKER.search(line)
        if found:
            return (found.group(1), found.group(2).strip())
        if not line.startswith("//"):
            return None
        index -= 1
    return None


def main():
    only = None
    if "--module" in sys.argv:
        only = sys.argv[sys.argv.index("--module") + 1]
    rows = entries()
    if only:
        rows = [row for row in rows if row["file"].startswith(only)]
    unmarked = [row for row in rows if row["mark"] is None]
    necessary = [row for row in rows if row["mark"] and row["mark"][0] == "necessary"]
    inferred = [row for row in rows if row["mark"] and row["mark"][0] == "inferred"]

    if "--unmarked" in sys.argv:
        for row in unmarked:
            print(f"{row['file']}:{row['line']}  {row['what']}")
        print(f"\n{len(unmarked)} unmarked of {len(rows)}")
        return

    print(f"{len(rows)} hard-coded bounds in the product (tests excluded)")
    print(f"  necessary  {len(necessary)}")
    print(f"  inferred   {len(inferred)}   <- these are the ones that need a decision")
    print(f"  UNMARKED   {len(unmarked)}   <- the walk")
    if inferred:
        print("\nINFERRED — each of these needs a decision:")
        for row in inferred:
            print(f"  {row['file']}:{row['line']}  {row['what']}")
            print(f"      {row['mark'][1]}")


if __name__ == "__main__":
    main()
