#!/bin/sh
set -eu

REPO_URL="https://github.com/lucasmarujo/octo/releases"
SERVICE="octo"
MIN_MAJOR=0
MIN_MINOR=2
MIN_PATCH=63

usage() {
  cat <<'EOF'
Install the Octo server on this machine and keep it running as a service.

  curl -fsSL https://octo.marujo.dev/install.sh | sh
  curl -fsSL https://octo.marujo.dev/install.sh | sh -s -- --no-service

Options:
  --no-service   only install the octo program
  --uninstall    stop the service and remove the program (the data in ~/.local/share/Octo stays)
  --help         show this text

Environment:
  OCTO_VERSION   install this version instead of the latest one (0.2.63 or newer: older ones have no server)
EOF
}

say() { printf '%s\n' "$*"; }
warn() { printf 'octo install: %s\n' "$*" >&2; }
fail() { warn "$*"; exit 1; }

service=1
uninstall=0
for arg in "$@"; do
  case $arg in
    --no-service) service=0 ;;
    --uninstall) uninstall=1 ;;
    -h|--help) usage; exit 0 ;;
    *) usage >&2; fail "unknown option: $arg" ;;
  esac
done

user_id=$(id -u)
if [ "$user_id" = 0 ]; then
  bin_dir=${OCTO_BIN_DIR:-/usr/local/bin}
  unit_dir=${OCTO_UNIT_DIR:-/etc/systemd/system}
  systemctl_user=""
  wanted_by=multi-user.target
else
  [ -n "${HOME:-}" ] || fail "HOME is not set"
  bin_dir=${OCTO_BIN_DIR:-$HOME/.local/bin}
  unit_dir=${OCTO_UNIT_DIR:-${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user}
  systemctl_user="--user"
  wanted_by=default.target
fi
bin="$bin_dir/octo"
unit="$unit_dir/$SERVICE.service"

has_systemd() {
  command -v systemctl >/dev/null 2>&1 && systemctl $systemctl_user show-environment >/dev/null 2>&1
}

if [ "$uninstall" = 1 ]; then
  if has_systemd && [ -f "$unit" ]; then
    systemctl $systemctl_user disable --now "$SERVICE.service" >/dev/null 2>&1 || true
    rm -f "$unit"
    systemctl $systemctl_user daemon-reload >/dev/null 2>&1 || true
    say "Removed the $SERVICE service."
  fi
  rm -f "$bin"
  say "Removed $bin. Your data in ${XDG_DATA_HOME:-$HOME/.local/share}/Octo was kept."
  exit 0
fi

case $(uname -s) in
  Linux) ;;
  Darwin) fail "the Octo server has no macOS build. On a Mac, install the Octo app from https://octo.marujo.dev" ;;
  *) fail "unsupported system: $(uname -s). The Octo server runs on Linux (x86_64 or aarch64)." ;;
esac
case $(uname -m) in
  x86_64|amd64) asset=octo-server-linux-x86_64 ;;
  aarch64|arm64) asset=octo-server-linux-aarch64 ;;
  *) fail "unsupported processor: $(uname -m). The Octo server runs on x86_64 and aarch64." ;;
esac

if [ -n "${OCTO_RELEASE_URL:-}" ]; then
  base=${OCTO_RELEASE_URL%/}
elif [ -n "${OCTO_VERSION:-}" ]; then
  wanted=${OCTO_VERSION#v}
  case $wanted in
    [0-9]*.[0-9]*.[0-9]*) ;;
    *) fail "OCTO_VERSION must look like $MIN_MAJOR.$MIN_MINOR.$MIN_PATCH, not $OCTO_VERSION" ;;
  esac
  major=${wanted%%.*}
  rest=${wanted#*.}
  minor=${rest%%.*}
  patch=${rest#*.}
  patch=${patch%%[!0-9]*}
  case "$major$minor$patch" in
    *[!0-9]*|"") fail "OCTO_VERSION must look like $MIN_MAJOR.$MIN_MINOR.$MIN_PATCH, not $OCTO_VERSION" ;;
  esac
  older=0
  if [ "$major" -lt "$MIN_MAJOR" ]; then
    older=1
  elif [ "$major" -eq "$MIN_MAJOR" ]; then
    if [ "$minor" -lt "$MIN_MINOR" ]; then
      older=1
    elif [ "$minor" -eq "$MIN_MINOR" ] && [ "$patch" -lt "$MIN_PATCH" ]; then
      older=1
    fi
  fi
  [ "$older" = 0 ] || fail "Octo $wanted has no server; the server needs $MIN_MAJOR.$MIN_MINOR.$MIN_PATCH or newer. Nothing was installed."
  base="$REPO_URL/download/v$wanted"
else
  base="$REPO_URL/latest/download"
fi
case $base in
  https://*|file://*) ;;
  *) fail "the release address must be https: $base" ;;
esac

fetch() {
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL --proto '=https,file' --proto-redir '=https' --retry 3 --connect-timeout 15 -o "$2" "$1"
  else
    case $1 in file://*) return 1 ;; esac
    command -v wget >/dev/null 2>&1 || return 1
    wget -q --https-only -T 15 -O "$2" "$1"
  fi
}

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | cut -d' ' -f1
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | cut -d' ' -f1
  else
    return 1
  fi
}

command -v curl >/dev/null 2>&1 || command -v wget >/dev/null 2>&1 || fail "curl or wget is needed to download Octo"

work=$(mktemp -d "${TMPDIR:-/tmp}/octo-install.XXXXXX") || fail "could not create a temporary folder"
trap 'rm -rf "$work"' EXIT
trap 'exit 1' INT TERM

say "Downloading $asset from $base"
fetch "$base/SHA256SUMS" "$work/SHA256SUMS" || fail "could not download $base/SHA256SUMS"
fetch "$base/$asset" "$work/octo" || fail "could not download $base/$asset"

expected=$(awk -v name="$asset" '{ file = $2; sub(/^\*/, "", file); if (file == name) { print $1; exit } }' "$work/SHA256SUMS")
case $expected in
  *[!0-9a-fA-F]*|"") fail "SHA256SUMS has no valid checksum for $asset" ;;
esac
[ "${#expected}" = 64 ] || fail "SHA256SUMS has no valid checksum for $asset"
actual=$(sha256_of "$work/octo") || fail "sha256sum or shasum is needed to verify the download"
if [ "$actual" != "$expected" ]; then
  fail "the SHA-256 of $asset does not match the published one (expected $expected, got $actual). Nothing was installed."
fi
say "SHA-256 verified."

chmod 755 "$work/octo"
version=$("$work/octo" --version 2>/dev/null) || fail "the downloaded program does not run on this system. Nothing was installed."

mkdir -p "$bin_dir" || fail "could not create $bin_dir"
cp "$work/octo" "$bin_dir/.octo.new.$$" || fail "could not write to $bin_dir"
mv -f "$bin_dir/.octo.new.$$" "$bin" || fail "could not install $bin"
say "Installed $version at $bin."

path_note=""
case ":$PATH:" in
  *":$bin_dir:"*) ;;
  *) path_note="$bin_dir is not in your PATH; add it, or call $bin directly." ;;
esac

running=0
if [ "$service" = 1 ]; then
  if has_systemd; then
    mkdir -p "$unit_dir"
    {
      say "[Unit]"
      say "Description=Octo server: agents, routines and queues with no desktop"
      say "After=network-online.target"
      say "Wants=network-online.target"
      say ""
      say "[Service]"
      say "Type=simple"
      [ "$user_id" = 0 ] && say "Environment=HOME=${HOME:-/root}"
      say "ExecStart=/bin/sh -lc 'exec \"$bin\" serve'"
      say "KillMode=process"
      say "Restart=on-failure"
      say "RestartSec=5"
      say ""
      say "[Install]"
      say "WantedBy=$wanted_by"
    } > "$unit"
    if systemctl $systemctl_user daemon-reload \
      && systemctl $systemctl_user enable "$SERVICE.service" >/dev/null 2>&1 \
      && systemctl $systemctl_user restart "$SERVICE.service"; then
      running=1
      say "The $SERVICE service is running and starts again after a reboot or a crash."
    else
      warn "the service was written to $unit but did not start. See: systemctl $systemctl_user status $SERVICE"
    fi
    if [ "$user_id" != 0 ] && command -v loginctl >/dev/null 2>&1; then
      loginctl enable-linger "$(id -un)" >/dev/null 2>&1 \
        || warn "could not enable lingering; the service stops when you log out. Run: sudo loginctl enable-linger $(id -un)"
    fi
  else
    say "systemd is not available here, so no service was set up. Run Octo in the background with:"
    say "  nohup $bin serve >\"\$HOME/octo-serve.log\" 2>&1 &"
  fi
fi

say ""
[ -z "$path_note" ] || say "Note: $path_note"
say "Next steps"
say "  Pair your phone:        $bin pwa        (shows the QR code and the link)"
say "  From another computer:  octo device add-server <this-server-address> --user $(id -un)"
say "                          octo --device <name> state"
[ "$service" = 1 ] || say "  Start the server:       $bin serve"
say "  Upgrade later:          run the same install command again"
