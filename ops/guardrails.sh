#!/usr/bin/env bash
set -uo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SB="$ROOT/crates/resolute"
FAIL=0; WARN=0

ok()   { printf '  \033[32mOK\033[0m    %s\n' "$1"; }
bad()  { printf '  \033[31mFAIL\033[0m  %s\n' "$1"; FAIL=$((FAIL+1)); }
warn() { printf '  \033[33mWARN\033[0m  %s\n' "$1"; WARN=$((WARN+1)); }

echo "Resolute guardrails — $ROOT"
echo

echo "structure"
for d in crates/resolute crates/resolute/src crates/resolute/tests \
         crates/resolute/docs ops; do
  [ -d "$ROOT/$d" ] && ok "$d/ present" || bad "$d/ missing"
done
for f in crates/resolute/VERSION Cargo.toml Cargo.lock README.md .gitignore; do
  [ -f "$ROOT/$f" ] && ok "$f present" || bad "$f missing"
done

echo
echo "git"
if [ -d "$ROOT/.git" ]; then
  ok "git repository initialized"
  if [ -n "$(git -C "$ROOT" status --porcelain 2>/dev/null)" ]; then
    warn "uncommitted changes present"
  else
    ok "working tree clean"
  fi
  COMMITS=$(git -C "$ROOT" rev-list --count HEAD 2>/dev/null || echo 0)
  ok "$COMMITS commit(s) on $(git -C "$ROOT" rev-parse --abbrev-ref HEAD 2>/dev/null || echo '?')"
else
  bad "not a git repository"
fi

echo
echo "version"
if [ -f "$SB/VERSION" ]; then
  VER="$(tr -d '[:space:]' < "$SB/VERSION")"
  if [[ "$VER" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$ ]]; then
    ok "VERSION = $VER"
    [ "$VER" = "0.0.0" ] && warn "still 0.0.0 — bump before the first package"
    case "$VER" in
      *-*) warn "$VER is a pre-release — a final release drops the suffix" ;;
    esac
  else
    bad "VERSION '$VER' is not semver"
  fi
fi

echo
echo "hygiene"
if [ -d "$SB/src" ]; then
  HITS=$(grep -rIn --exclude-dir=.git --exclude=docs_gate.rs 'resolute/work\|\.\./work' "$SB/src" "$SB/tests" 2>/dev/null \
         | grep -vE '^[^:]*:[0-9]+: *(///|//!|//|#)' \
         | cut -d: -f1 | sort -u | wc -l)
  [ "$HITS" -eq 0 ] && ok "no code references crates/resolute/work/ (docs_gate.rs states the rule and is exempt)" \
                     || bad "$HITS file(s) reference work/ in code — it is scratch, gitignored"
fi
if [ -d "$ROOT/.git" ]; then
  TRACKED=$(git -C "$ROOT" ls-files crates/resolute/work 2>/dev/null | grep -v '\.gitkeep$' | wc -l)
  [ "$TRACKED" -eq 0 ] && ok "crates/resolute/work/ not tracked" \
                       || bad "$TRACKED scratch file(s) tracked by git"
fi
SEC=$(find "$ROOT" -name '.env' -o -name '*.key' -o -name '*.pem' 2>/dev/null | grep -v '\.git/' | wc -l)
[ "$SEC" -eq 0 ] && ok "no secret files in tree" || warn "$SEC secret-looking file(s) — check .gitignore covers them"

echo
if [ "$FAIL" -gt 0 ]; then
  printf '\033[31m%d failure(s)\033[0m, %d warning(s)\n' "$FAIL" "$WARN"; exit 1
fi
printf '\033[32mall checks passed\033[0m — %d warning(s)\n' "$WARN"
