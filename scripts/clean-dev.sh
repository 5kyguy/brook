#!/usr/bin/env bash
# Reset Brook to a clean slate for manual testing: app data (SQLite, Tauri cache),
# frontend build output, and Rust/Tauri build artifacts.
#
# App data is shared with an installed Brook (same identifier, dev.skyguy.brook),
# so removing it deletes your real library, playlists, likes, and history.
# The script lists those paths and asks before it removes them.
#
# Usage:
#   ./scripts/clean-dev.sh               # remove data + build (asks before data)
#   ./scripts/clean-dev.sh -y            # same, no prompt (also --yes, -f, --force)
#   ./scripts/clean-dev.sh --data-only
#   ./scripts/clean-dev.sh --build-only  # never touches app data
#   ./scripts/clean-dev.sh --fast        # skip backend/target (quicker rebuild)
#   ./scripts/clean-dev.sh -n            # dry run — print paths only
#
# Close the running Brook app before cleaning app data.

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_ID="dev.skyguy.brook"

DATA_ONLY=false
BUILD_ONLY=false
FAST=false
DRY_RUN=false
ASSUME_YES=false

usage() {
  awk 'NR > 1 && /^#/ { sub(/^# ?/, ""); print; next } NR > 1 { exit }' "$0"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --data-only) DATA_ONLY=true ;;
    --build-only) BUILD_ONLY=true ;;
    --fast) FAST=true ;;
    -n | --dry-run) DRY_RUN=true ;;
    -y | --yes | -f | --force) ASSUME_YES=true ;;
    -h | --help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
  shift
done

if $DATA_ONLY && $BUILD_ONLY; then
  echo "Use only one of --data-only or --build-only." >&2
  exit 1
fi

DO_DATA=true
DO_BUILD=true
if $DATA_ONLY; then DO_BUILD=false; fi
if $BUILD_ONLY; then DO_DATA=false; fi

removed=0

rm_path() {
  local path="$1"
  if [[ -e "$path" || -L "$path" ]]; then
    if $DRY_RUN; then
      echo "would remove: $path"
    else
      rm -rf -- "$path"
      echo "removed: $path"
    fi
    removed=$((removed + 1))
  fi
}

# An XDG base directory counts only when it is an absolute path.
xdg_dir() {
  case "$1" in
    /*) printf '%s\n' "$1" ;;
    *) printf '%s\n' "$2" ;;
  esac
}

app_data_dirs() {
  if [[ "${OS:-}" == "Windows_NT" ]] || [[ -n "${APPDATA:-}" && -d "${APPDATA:-}" ]]; then
    [[ -n "${APPDATA:-}" ]] && printf '%s\n' "${APPDATA}/${APP_ID}"
    [[ -n "${LOCALAPPDATA:-}" ]] && printf '%s\n' "${LOCALAPPDATA}/${APP_ID}"
    return 0
  fi
  if [[ -z "${HOME:-}" ]]; then
    echo "HOME is not set; refusing to guess app data paths." >&2
    return 1
  fi
  if [[ "$(uname -s)" == "Darwin" ]]; then
    printf '%s\n' \
      "${HOME}/Library/Application Support/${APP_ID}" \
      "${HOME}/Library/Caches/${APP_ID}" \
      "${HOME}/Library/WebKit/${APP_ID}" \
      "${HOME}/Library/Saved Application State/${APP_ID}.savedState"
    return 0
  fi
  printf '%s\n' \
    "$(xdg_dir "${XDG_DATA_HOME:-}" "${HOME}/.local/share")/${APP_ID}" \
    "$(xdg_dir "${XDG_CACHE_HOME:-}" "${HOME}/.cache")/${APP_ID}" \
    "$(xdg_dir "${XDG_CONFIG_HOME:-}" "${HOME}/.config")/${APP_ID}"
}

# Absolute paths ending in the app identifier only.
DATA_DIRS=()
collect_data_dirs() {
  local listing dir
  listing="$(app_data_dirs)" || exit 1
  while IFS= read -r dir; do
    [[ -n "$dir" ]] || continue
    case "$dir" in
      /*/"${APP_ID}" | /*/"${APP_ID}.savedState" | [A-Za-z]:*"${APP_ID}") DATA_DIRS+=("$dir") ;;
      *) echo "skipping unexpected app data path: $dir" >&2 ;;
    esac
  done <<<"$listing"
}

confirm_data() {
  local existing=() dir answer
  for dir in "${DATA_DIRS[@]}"; do
    if [[ -e "$dir" || -L "$dir" ]]; then
      existing+=("$dir")
    fi
  done
  if [[ ${#existing[@]} -eq 0 ]] || $DRY_RUN || $ASSUME_YES; then
    return 0
  fi
  echo "This deletes Brook app data (library, playlists, likes, listening history, settings)."
  echo "An installed Brook uses the same data:"
  printf '  %s\n' "${existing[@]}"
  if [[ ! -t 0 ]]; then
    echo "No terminal to confirm. Re-run with --yes, or use --build-only." >&2
    exit 1
  fi
  read -r -p "Type 'delete' to remove it: " answer
  if [[ "$answer" != "delete" ]]; then
    echo "Aborted. Nothing was removed." >&2
    exit 1
  fi
}

clean_build() {
  echo "== Build artifacts =="
  rm_path "${ROOT}/frontend/dist"
  rm_path "${ROOT}/dist"
  rm_path "${ROOT}/backend/gen"
  rm_path "${ROOT}/node_modules/.vite"
  if ! $FAST; then
    rm_path "${ROOT}/backend/target"
  else
    echo "(skipped backend/target; use without --fast for a full Rust clean)"
  fi
}

clean_data() {
  local dir
  echo "== App data (DB, Tauri/WebView storage, cache) =="
  for dir in "${DATA_DIRS[@]}"; do
    rm_path "$dir"
  done
  echo ""
  echo "UI prefs in localStorage (theme, last track id) live in the paths above when using Tauri."
  echo "Music files under \$HOME/Music are never touched."
}

echo "Brook dev clean (identifier: ${APP_ID})"
echo "Project: ${ROOT}"
echo ""

if $DO_DATA; then
  collect_data_dirs
  confirm_data
  clean_data
  echo ""
fi

if $DO_BUILD; then
  clean_build
  echo ""
fi

if [[ $removed -eq 0 ]]; then
  echo "Nothing to remove — already clean."
else
  if $DRY_RUN; then
    echo "Dry run: ${removed} path(s) would be removed."
  else
    echo "Done. ${removed} path(s) removed."
    echo "Run: bun run tauri:dev"
  fi
fi
