#!/usr/bin/env bash
# ppd installer: installs the `ppd` binary and adds the Claude Code plugin
# (which also gives Claude the ppd MCP server and hooks).
#
#   curl -fsSL https://raw.githubusercontent.com/Zzareb/plan-proof-done/main/install.sh | bash
#   ./install.sh                from a clone: builds that checkout
#   ./install.sh --from-source  build with cargo instead of downloading
#   ./install.sh --no-plugin    binary only
#   ./install.sh --yes          no questions: install the plugin too
#
# It downloads a prebuilt binary from the latest GitHub release when one fits
# this machine (Linux or macOS, x86_64 or arm64) and checks its SHA-256.
# Otherwise it builds with cargo, cloning the repo to $PPD_SRC first when not
# run from a clone.
set -euo pipefail

REPO="${PPD_GITHUB:-Zzareb/plan-proof-done}"
REPO_URL="${PPD_REPO:-https://github.com/$REPO}"
SRC_DIR="${PPD_SRC:-$HOME/.local/share/ppd}"
BIN_DIR="${PPD_BIN_DIR:-$HOME/.local/bin}"
RELEASES="${PPD_RELEASES:-https://github.com/$REPO/releases/latest/download}"
TMPD="$(mktemp -d)"
trap 'rm -rf "$TMPD"' EXIT
WITH_PLUGIN=1
FROM_SOURCE=0
YES="${PPD_YES:-0}"

say()  { printf '\033[1;34m==>\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33mwarning:\033[0m %s\n' "$*" >&2; }
die()  { printf '\033[1;31merror:\033[0m %b\n' "$*" >&2; exit 1; }

usage() {
  cat <<USAGE
Usage: install.sh [--from-source] [--no-plugin] [--yes]

Installs ppd: a prebuilt binary from the latest GitHub release when one fits
this machine, otherwise built from source with cargo. If Claude Code is found
(on PATH or where its installers put it), it asks before installing the ppd
plugin (updated when older, left alone when current). The plugin brings the
MCP server, the hooks and /ppd:plan. Without a terminal to ask on, it installs
the plugin.

  --from-source  build with cargo even if a prebuilt binary exists
  --no-plugin    do not install the Claude Code plugin
  -y, --yes      answer yes to every question (PPD_YES=1 does the same)
  -h, --help     show this help

Environment:
  PPD_BIN_DIR  where to put the prebuilt binary ($BIN_DIR)
  PPD_SRC      where to clone the source for a build ($SRC_DIR)
  PPD_REPO     repository to clone ($REPO_URL)
USAGE
}

for arg in "$@"; do
  case "$arg" in
    --no-plugin) WITH_PLUGIN=0 ;;
    -y|--yes) YES=1 ;;
    --from-source) FROM_SOURCE=1 ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; die "unknown option: $arg" ;;
  esac
done

# Run from a clone of plan-proof-done: build that checkout, it may hold unreleased changes.
script_dir=""
if [ -n "${BASH_SOURCE[0]:-}" ] && [ -f "${BASH_SOURCE[0]}" ]; then
  script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
fi
if [ -n "$script_dir" ] && grep -qs '^name = "plan-proof-done"' "$script_dir/Cargo.toml"; then
  FROM_SOURCE=1
fi

# --- prebuilt binary --------------------------------------------------------
# The release asset name for this machine, or nothing.
release_target() {
  local os arch
  os="$(uname -s)"; arch="$(uname -m)"
  case "$arch" in
    x86_64|amd64) arch=x86_64 ;;
    arm64|aarch64) arch=aarch64 ;;
    *) return 1 ;;
  esac
  case "$os" in
    Linux) echo "$arch-unknown-linux-musl" ;;
    Darwin) echo "$arch-apple-darwin" ;;
    *) return 1 ;;
  esac
}

fetch() { # url dest
  if command -v curl >/dev/null; then curl -fsSL --proto '=https' --tlsv1.2 -o "$2" "$1"
  elif command -v wget >/dev/null; then wget -q -O "$2" "$1"
  else return 1; fi
}

sha256() {
  if command -v sha256sum >/dev/null; then sha256sum "$1" | awk '{print $1}'
  else shasum -a 256 "$1" | awk '{print $1}'; fi
}

install_prebuilt() {
  local target tmp name url want have
  target="$(release_target)" || { warn "no prebuilt binary for $(uname -s) $(uname -m)"; return 1; }
  name="ppd-$target"
  url="$RELEASES/$name.tar.gz"
  tmp="$TMPD"
  say "Downloading $name from the latest release"
  fetch "$url" "$tmp/$name.tar.gz" || { warn "could not download $url"; return 1; }
  fetch "$url.sha256" "$tmp/$name.tar.gz.sha256" || { warn "could not download the checksum"; return 1; }
  want="$(awk '{print $1}' "$tmp/$name.tar.gz.sha256")"
  have="$(sha256 "$tmp/$name.tar.gz")"
  [ -n "$want" ] && [ "$want" = "$have" ] || die "checksum mismatch for $name.tar.gz (expected $want, got $have)"
  # The checksum comes from the same place as the archive; the attestation proves
  # GitHub Actions built it from this repository. Checked when gh is signed in.
  if [ -z "${PPD_RELEASES:-}" ] && command -v gh >/dev/null && gh auth status >/dev/null 2>&1; then
    gh attestation verify "$tmp/$name.tar.gz" --repo "$REPO" >/dev/null 2>&1 \
      || die "$name.tar.gz has no valid build attestation from $REPO; not installing it"
    say "Build attestation verified"
  fi
  tar -xzf "$tmp/$name.tar.gz" -C "$tmp"
  mkdir -p "$BIN_DIR"
  install -m 755 "$tmp/$name/ppd" "$BIN_DIR/ppd"
  PPD_BIN="$BIN_DIR/ppd"
  say "Installed $("$PPD_BIN" --version) to $PPD_BIN"
  case ":$PATH:" in
    *":$BIN_DIR:"*) ;;
    *) warn "$BIN_DIR is not on your PATH. Add this to your shell profile:
    export PATH=\"$BIN_DIR:\$PATH\"" ;;
  esac
}

# --- build from source ------------------------------------------------------
install_from_source() {
  command -v git >/dev/null || die "git is required."
  if ! command -v cargo >/dev/null; then
    if [ -x "$HOME/.cargo/bin/cargo" ]; then
      export PATH="$HOME/.cargo/bin:$PATH"
    else
      die "Rust (cargo) is required to build ppd. Install it with:\n\n  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh\n\nthen open a new terminal and run this script again."
    fi
  fi

  # ppd needs this Rust version or newer (rust-version in Cargo.toml).
  MIN_RUST="1.88"
  rust_have="$(rustc --version 2>/dev/null | awk '{print $2}')"
  if [ -n "$rust_have" ] && [ "$(printf '%s\n%s\n' "$MIN_RUST" "$rust_have" | sort -V | head -n1)" != "$MIN_RUST" ]; then
    die "ppd needs Rust $MIN_RUST or newer; you have $rust_have. Update it with:\n\n  rustup update stable"
  fi

  if [ -n "$script_dir" ] && grep -qs '^name = "plan-proof-done"' "$script_dir/Cargo.toml"; then
    SRC="$script_dir"
    say "Using source in $SRC"
  elif [ -d "$SRC_DIR/.git" ]; then
    SRC="$SRC_DIR"
    say "Updating source in $SRC"
    git -C "$SRC" pull --ff-only
  else
    SRC="$SRC_DIR"
    say "Cloning $REPO_URL into $SRC"
    mkdir -p "$(dirname "$SRC")"
    git clone --depth 1 "$REPO_URL" "$SRC"
  fi

  say "Building ppd (first build takes a minute or two)"
  cargo install --path "$SRC" --locked --force

  local cargo_bin="${CARGO_HOME:-$HOME/.cargo}/bin"
  PPD_BIN="$cargo_bin/ppd"
  case ":$PATH:" in
    *":$cargo_bin:"*) ;;
    *) warn "$cargo_bin is not on your PATH. Add this to your shell profile:
    export PATH=\"$cargo_bin:\$PATH\"" ;;
  esac
}

SRC=""
PPD_BIN=""
if [ "$FROM_SOURCE" = 1 ] || ! install_prebuilt; then
  [ "$FROM_SOURCE" = 1 ] || say "Falling back to a build from source"
  install_from_source
fi

# --- Claude Code plugin --------------------------------------------------------
# ask "question" default(y|n): 0 for yes. --yes answers yes; without a terminal
# (e.g. in CI) the default holds. Reads /dev/tty, so it works under curl | bash.
ask() {
  [ "$YES" = 1 ] && return 0
  local hint="[y/N]" reply=""
  [ "$2" = y ] && hint="[Y/n]"
  if ! { : </dev/tty; } 2>/dev/null; then [ "$2" = y ]; return; fi
  printf '\033[1;34m==>\033[0m %s %s ' "$1" "$hint" >/dev/tty
  read -r reply </dev/tty || reply=""
  case "$reply" in
    [yYoO]*) return 0 ;;
    [nN]*) return 1 ;;
    *) [ "$2" = y ] ;;
  esac
}

# Find the Claude Code CLI: on PATH first, then where its installers put it.
find_claude() {
  if command -v claude >/dev/null 2>&1; then command -v claude; return 0; fi
  local c
  for c in "$HOME/.claude/local/claude" "$HOME/.local/bin/claude" \
           "$HOME/.npm-global/bin/claude" "$HOME/.bun/bin/claude" \
           /opt/homebrew/bin/claude /usr/local/bin/claude; do
    if [ -x "$c" ]; then printf '%s\n' "$c"; return 0; fi
  done
  return 1
}

# Print the installed ppd plugin as "<version> <enabled>", or nothing.
installed_plugin() {
  "$CLAUDE" plugin list --json 2>/dev/null | tr -d ' \n\t' |
    grep -o '{"id":"ppd@plan-proof-done"[^}]*}' | head -n1 |
    sed -e 's/.*"version":"\([^"]*\)".*"enabled":\([a-z]*\).*/\1 \2/' -e 't' -e 's/.*/unknown true/'
}

CLAUDE=""
if [ "$WITH_PLUGIN" = 1 ]; then
  # The plugin's version matches the binary's (a test keeps them in step).
  want="$("$PPD_BIN" --version 2>/dev/null | awk '{print $2}')"
  # A local clone when there is one, else the GitHub repository.
  MARKET="${SRC:-$REPO}"
  if CLAUDE="$(find_claude)"; then
    say "Found Claude Code: $CLAUDE ($("$CLAUDE" --version 2>/dev/null | head -n1))"
    read -r have enabled <<<"$(installed_plugin)" || true
    if "$CLAUDE" plugin marketplace list 2>/dev/null | grep -qw plan-proof-done; then
      "$CLAUDE" plugin marketplace update plan-proof-done >/dev/null || warn "could not update the plan-proof-done marketplace"
    else
      "$CLAUDE" plugin marketplace add "$MARKET" >/dev/null || warn "could not add the plan-proof-done marketplace"
    fi
    if [ -z "${have:-}" ]; then
      if ask "Install the ppd plugin in Claude Code (MCP server, hooks and /ppd:plan)?" y; then
        say "Installing the ppd plugin ${want:+$want }in Claude Code"
        "$CLAUDE" plugin install ppd@plan-proof-done || warn "could not install the plugin; in Claude Code run: /plugin install ppd@plan-proof-done"
      else
        say "Skipped the plugin. Later: claude plugin install ppd@plan-proof-done"
      fi
    elif [ "$have" = "$want" ]; then
      say "The ppd plugin $have is already installed"
    else
      say "Updating the ppd plugin from $have to $want"
      "$CLAUDE" plugin update ppd@plan-proof-done || warn "could not update the plugin; in Claude Code run: /plugin update ppd@plan-proof-done"
    fi
    if [ "${enabled:-true}" = false ]; then
      say "Enabling the ppd plugin"
      "$CLAUDE" plugin enable ppd@plan-proof-done || warn "could not enable the plugin; in Claude Code run: /plugin enable ppd@plan-proof-done"
    fi
  elif [ -d "$HOME/.claude" ]; then
    warn "Claude Code settings were found in ~/.claude, but not the \`claude\` command, so the plugin was skipped.
Put \`claude\` on your PATH and run this script again, or in Claude Code:
    /plugin marketplace add $MARKET
    /plugin install ppd@plan-proof-done"
  else
    warn "Claude Code was not found, so the plugin was skipped. Later, in Claude Code:
    /plugin marketplace add $MARKET
    /plugin install ppd@plan-proof-done"
  fi
fi

say "Done. In a project, run /ppd:plan in Claude Code to start a plan, and \`ppd\` to review it."
