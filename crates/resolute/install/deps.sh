#!/bin/sh

set -eu

say() { printf '%s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }


REFRESH=""
if command -v apt-get >/dev/null 2>&1; then
  INSTALL="apt-get install -y"
  REFRESH="apt-get update"
  JUPYTER="jupyter-nbconvert python3-ipykernel"
elif command -v dnf >/dev/null 2>&1; then
  INSTALL="dnf install -y"
  JUPYTER="python3-nbconvert python3-ipykernel"
elif command -v pacman >/dev/null 2>&1; then
  INSTALL="pacman -S --noconfirm"
  JUPYTER="jupyter-nbconvert python-ipykernel"
elif command -v zypper >/dev/null 2>&1; then
  INSTALL="zypper --non-interactive install"
  JUPYTER="jupyter-nbconvert python3-ipykernel"
else
  echo "Unsupported package manager. Install dependencies manually."
  echo "This script would install: git (Git tool), git-lfs (sharing a project)"
  echo "and jupyter (Notebook tool)."
  echo "The Orchestrate tool needs docker or podman, which this script offers"
  echo "rather than installs."
  echo "The Convert tool uses pandoc, ffmpeg, ImageMagick and LibreOffice; install"
  echo "whichever formats you need. None of this is required - the base binary has"
  echo "zero runtime dependencies."
  exit 1
fi


SUDO=""
PREPARED=""

prepare() {
  [ -z "$PREPARED" ] || return 0
  PREPARED=1
  if [ "$(id -u)" != "0" ]; then
    if command -v sudo >/dev/null 2>&1; then
      SUDO="sudo"
    else
      echo "Installing system packages needs root, and sudo was not found."
      echo "Re-run this script as root."
      exit 1
    fi
  fi
  if [ -n "$REFRESH" ]; then
    said="$($SUDO $REFRESH 2>&1 >/dev/null)" ||
      warn "the package lists could not be refreshed${said:+: $(printf '%s\n' "$said" | tail -n 1)}. Installs below may fail with 'Unable to locate package' until they can be."
  fi
}


INSTALLED=""
FAILED=""

answers() {
  if [ -n "$ready" ]; then
    "$ready"
  else
    lacking="it is installed but not found on PATH"
    command -v "$program" >/dev/null 2>&1
  fi
}

install_one() {
  program="$1"; packages="$2"; what="$3"; ready="${4:-}"; lacking=""

  if answers; then
    say "$program: already installed"
    INSTALLED="$INSTALLED $program"
    return 0
  fi

  prepare
  say "Installing $packages ($what)..."
  said="$($SUDO $INSTALL $packages 2>&1 >/dev/null)" || {
    warn "$packages: install failed${said:+: $(printf '%s\n' "$said" | tail -n 1)}"
    FAILED="$FAILED $program"
    return 0
  }

  if answers; then
    say "$program: installed"
    INSTALLED="$INSTALLED $program"
  else
    warn "$program: $lacking"
    FAILED="$FAILED $program"
  fi
}

say "Resolute optional dependencies"
say ""

install_one git git "Git tool"
if command -v git >/dev/null 2>&1; then
  version="$(git --version | awk '{print $3}')"
  say "git version: $version"
  major="$(printf '%s' "$version" | cut -d. -f1)"
  minor="$(printf '%s' "$version" | cut -d. -f2)"
  case "$major$minor" in
    *[!0-9]*|'') ;;
    *)
      if [ "$major" -lt 2 ] || { [ "$major" -eq 2 ] && [ "$minor" -lt 20 ]; }; then
        warn "git $version is older than 2.20, which the Git tool expects. It is what your repositories provide; a newer git is worth installing by hand."
      fi
      ;;
  esac
fi

install_one git-lfs git-lfs "sharing a project with media or large files"

notebook_answers() {
  if ! command -v jupyter >/dev/null 2>&1; then
    lacking="jupyter is not on PATH"
    return 1
  fi
  if ! jupyter nbconvert --version >/dev/null 2>&1; then
    lacking="jupyter nbconvert does not answer, so notebooks cannot run"
    return 1
  fi
  case "$(jupyter kernelspec list 2>/dev/null)" in
    *" python3 "*) return 0 ;;
  esac
  lacking="jupyter has no python3 kernel (ipykernel), so notebooks cannot run"
  return 1
}

install_one jupyter "$JUPYTER" "Notebook tool" notebook_answers
case " $FAILED " in
  *" jupyter "*) say "  The Notebook tool can still read and edit notebooks; running one needs jupyter nbconvert and a python3 kernel." ;;
esac

if command -v docker >/dev/null 2>&1 || command -v podman >/dev/null 2>&1; then
  answering=""
  silent=""
  for runtime in podman docker; do
    command -v "$runtime" >/dev/null 2>&1 || continue
    if said="$("$runtime" info 2>&1 >/dev/null)"; then
      answering="$runtime"
      break
    fi
    silent="$silent $runtime${said:+ ($(printf '%s\n' "$said" | tail -n 1))}"
  done
  if [ -n "$answering" ]; then
    say "container runtime: $answering answers"
    INSTALLED="$INSTALLED $answering"
  else
    say ""
    say "container runtime: installed and not answering:$silent"
    say "The Orchestrate tool stays unavailable until one answers '<runtime> info'."
  fi
else
  say ""
  say "Orchestrate tool needs docker or podman. Neither is installed."
  say "Install one yourself if you want that tool:"
  [ "$(id -u)" = "0" ] && as_root="" || as_root="sudo "
  say "    $as_root$INSTALL podman"
  say "The Orchestrate tool stays unavailable until then. Nothing else is affected."
fi


say ""
say "Summary"
[ -n "$INSTALLED" ] && say "  available:$INSTALLED"
[ -n "$FAILED" ] && say "  failed:$FAILED"

if [ -z "${EDITOR:-}" ]; then
  say ""
  say "\$EDITOR is not set. The prompt library falls back to vi."
  say "Set \$EDITOR in your shell profile to use your own editor."
fi

say ""
say "None of these are required. Resolute runs without them; the tools that use"
say "them report unavailable and the rest work normally."
say ""
if [ -n "$FAILED" ]; then
  say "Dependency installation complete, with failures:$FAILED."
  say "Run 'resolute doctor' to see which tools are unavailable."
  exit 1
fi
say "Dependency installation complete."
say "Run 'resolute doctor' to verify all tools are available."
