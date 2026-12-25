#!/usr/bin/env bash
# Remove a Brook AppImage install.
#
# Usage:
#   bash scripts/uninstall.sh [--clear-history]
#
# Prefer the installed command (brook --uninstall). This script remains for
# installs that are not on PATH. The launcher and desktop entry are removed
# only when they carry the marker the installer writes.

set -euo pipefail

APP_ID="dev.skyguy.brook"
LAUNCHER_MARKER="brook-cli: uninstall"
DESKTOP_MARKER="brook-cli: desktop-entry"

usage() {
  cat <<'EOF'
Usage: bash scripts/uninstall.sh [--clear-history]

  --clear-history  also remove listening history and cached cover art
EOF
}

CLEAR_HISTORY=0
for arg in "$@"; do
  case "$arg" in
    --clear-history) CLEAR_HISTORY=1 ;;
    -h | --help)
      usage
      exit 0
      ;;
    *)
      echo "brook uninstall: unknown option: ${arg}" >&2
      usage >&2
      exit 1
      ;;
  esac
done

launcher="$(command -v brook || true)"
if [ -n "$launcher" ] && grep -qF "$LAUNCHER_MARKER" "$launcher" 2>/dev/null; then
  exec "$launcher" --uninstall "$@"
fi

if [ -z "${HOME:-}" ]; then
  echo "brook uninstall: HOME is not set" >&2
  exit 1
fi

# XDG_DATA_HOME counts only when it is an absolute path.
case "${XDG_DATA_HOME:-}" in
  /*) DATA_DIR="$XDG_DATA_HOME" ;;
  *) DATA_DIR="${HOME}/.local/share" ;;
esac
BIN_DIR="${HOME}/.local/bin"
INSTALL_DIR="${BROOK_INSTALL_DIR:-${HOME}/Applications}"
ICON_PATH="${DATA_DIR}/icons/hicolor/256x256/apps/brook.png"
DESKTOP_PATH="${DATA_DIR}/applications/brook.desktop"
APP_DATA_DIR="${DATA_DIR}/${APP_ID}"

removed=0

exists() {
  [ -e "$1" ] || [ -L "$1" ]
}

remove_path() {
  local path="$1"
  if exists "$path"; then
    rm -f -- "$path"
    echo "removed ${path}"
    removed=1
  fi
}

keep_path() {
  echo "kept $1 (not written by the Brook installer)" >&2
}

is_brook_launcher() {
  [ -f "$1" ] && grep -qF "$LAUNCHER_MARKER" "$1" 2>/dev/null
}

# Entries from older installers have no marker but set StartupWMClass=brook.
is_brook_desktop_entry() {
  [ -f "$1" ] || return 1
  grep -qF "$DESKTOP_MARKER" "$1" 2>/dev/null && return 0
  grep -qx 'StartupWMClass=brook' "$1" 2>/dev/null && grep -qx 'Name=Brook' "$1" 2>/dev/null
}

# Same tables as Database::clear_listening_history in backend/src/db/mod.rs.
clear_history() {
  local db="${APP_DATA_DIR}/brook.db"
  local covers="${APP_DATA_DIR}/covers"
  local status=0

  if [ -f "$db" ]; then
    if ! command -v sqlite3 >/dev/null 2>&1; then
      echo "brook uninstall: sqlite3 not found; listening history in ${db} was kept" >&2
      status=1
    elif sqlite3 -bail "$db" <<'SQL'
.timeout 2000
BEGIN;
DELETE FROM play_history;
DELETE FROM listening_stats;
DELETE FROM app_settings WHERE key = 'resume_state';
DELETE FROM playlist_tracks WHERE playlist_id IN (
  '__brook_weekly_top__',
  '__brook_monthly_top__',
  '__brook_quarterly_top__',
  '__brook_yearly_top__'
);
COMMIT;
SQL
    then
      echo "removed listening history"
    else
      echo "brook uninstall: could not clear listening history in ${db}" >&2
      status=1
    fi
  fi

  if [ -d "$covers" ]; then
    rm -rf -- "$covers"
    echo "removed ${covers}"
  fi
  return "$status"
}

main() {
  echo "brook is not on PATH; removing files under ${INSTALL_DIR}" >&2
  shopt -s nullglob

  local launcher_path="${BIN_DIR}/brook"
  if exists "$launcher_path"; then
    if is_brook_launcher "$launcher_path"; then
      remove_path "$launcher_path"
    else
      keep_path "$launcher_path"
    fi
  fi

  local path
  for path in "${BIN_DIR}"/Brook_*.AppImage "${INSTALL_DIR}"/brook.AppImage "${INSTALL_DIR}"/Brook_*.AppImage; do
    remove_path "$path"
  done

  if exists "$DESKTOP_PATH"; then
    if is_brook_desktop_entry "$DESKTOP_PATH"; then
      remove_path "$DESKTOP_PATH"
    else
      keep_path "$DESKTOP_PATH"
    fi
  fi

  # The icon has no marker. Remove it only next to a Brook install.
  if exists "$ICON_PATH"; then
    if [ "$removed" -eq 1 ]; then
      remove_path "$ICON_PATH"
    else
      keep_path "$ICON_PATH"
    fi
  fi

  local history_failed=0
  if [ "$CLEAR_HISTORY" -eq 1 ]; then
    clear_history || history_failed=1
  fi

  if [ "$removed" -eq 0 ]; then
    echo "No Brook install found."
  else
    echo "Brook uninstalled."
  fi
  if [ "$history_failed" -eq 1 ]; then
    exit 1
  fi
}

main
