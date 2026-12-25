#!/usr/bin/env bash
# Install Brook from GitHub Releases (Linux x86_64 AppImage).
#
# Usage:
#   curl --proto '=https' --tlsv1.2 -fsSL https://raw.githubusercontent.com/5kyguy/brook/main/scripts/install.sh | bash
#   BROOK_VERSION=v0.1.0 bash scripts/install.sh
#   BROOK_INSTALL_DIR=~/Applications bash scripts/install.sh
#
# Environment:
#   BROOK_VERSION      Release tag (e.g. v0.1.0) or "latest" (default)
#   BROOK_INSTALL_DIR  AppImage directory (default: ~/Applications)
#   BROOK_VERIFY       SHA-256 check against the release SHA256SUMS (default: 1).
#                      The install stops when the file or the entry is missing.
#                      BROOK_VERIFY=0 skips the check and is not recommended.

set -euo pipefail

REPO="5kyguy/brook"
APP_NAME="Brook"
ICON_URL="https://raw.githubusercontent.com/${REPO}/main/backend/icons/icon.png"
# HTTPS only, including redirects, and TLS 1.2 or newer.
CURL_OPTS=(--proto '=https' --proto-redir '=https' --tlsv1.2 -fsSL)

# Temp files from mktemp. The EXIT trap removes whatever is left.
tmp_files=()
cleanup() {
  if [ "${#tmp_files[@]}" -gt 0 ]; then
    rm -f -- "${tmp_files[@]}"
  fi
}
trap cleanup EXIT

err() {
  echo "brook install: $*" >&2
  exit 1
}

warn() {
  echo "brook install: WARNING: $*" >&2
}

need_cmd() {
  command -v "$1" >/dev/null 2>&1 || err "missing required command: $1"
}

curl_get() {
  curl "${CURL_OPTS[@]}" "$@"
}

# XDG_DATA_HOME counts only when it is an absolute path.
data_home() {
  case "${XDG_DATA_HOME:-}" in
    /*) printf '%s\n' "$XDG_DATA_HOME" ;;
    *) printf '%s\n' "${HOME}/.local/share" ;;
  esac
}

# Only x86_64 AppImages are published.
detect_arch() {
  local machine
  machine="$(uname -m)"
  case "$machine" in
    x86_64 | amd64) echo "amd64" ;;
    aarch64 | arm64) err "no ${machine} build is published yet (x86_64 only)" ;;
    *) err "unsupported architecture: ${machine} (x86_64 only)" ;;
  esac
}

api_get() {
  curl_get \
    -H "Accept: application/vnd.github+json" \
    -H "X-GitHub-Api-Version: 2022-11-28" \
    "https://api.github.com/$1"
}

# A tag ends up in URLs, so it must look like vMAJOR.MINOR.PATCH[-pre].
valid_tag() {
  [[ "$1" =~ ^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]]
}

resolve_release_tag() {
  local version="${BROOK_VERSION:-latest}"
  local tag
  if [ "$version" = "latest" ]; then
    tag="$(api_get "repos/${REPO}/releases/latest" | jq -r .tag_name)"
  else
    case "$version" in
      v*) tag="$version" ;;
      *) tag="v${version}" ;;
    esac
  fi
  valid_tag "$tag" || err "invalid release tag: ${tag}"
  echo "$tag"
}

find_asset() {
  local tag="$1"
  local arch="$2"
  local pattern="^${APP_NAME}_[0-9A-Za-z.+-]+_${arch}\\.AppImage$"

  api_get "repos/${REPO}/releases/tags/${tag}" \
    | jq -r --arg pattern "$pattern" '
        .assets[]
        | select(.name | test($pattern))
        | .name + "\t" + .browser_download_url
      ' \
    | head -n 1
}

# Print the lowercase SHA-256 listed for a file name in a SHA256SUMS file.
# Accepts "<hash>  name", "<hash> *name" and an optional leading "./".
# Malformed lines are skipped.
checksum_for() {
  local sums="$1"
  local file="$2"
  awk -v file="$file" '
    NF == 2 && length($1) == 64 && $1 !~ /[^0-9A-Fa-f]/ {
      name = $2
      sub(/^\*/, "", name)
      sub(/^\.\//, "", name)
      if (name == file) { print tolower($1); exit }
    }
  ' "$sums"
}

verify_checksum() {
  local appimage_path="$1"
  local filename="$2"
  local tag="$3"
  local sums_url="https://github.com/${REPO}/releases/download/${tag}/SHA256SUMS"
  local tmp_sums expected actual

  tmp_sums="$(mktemp)"
  tmp_files+=("$tmp_sums")

  if ! curl_get "$sums_url" -o "$tmp_sums"; then
    err "could not download SHA256SUMS for ${tag}; refusing to install an unverified AppImage"
  fi

  expected="$(checksum_for "$tmp_sums" "$filename")"
  if [ -z "$expected" ]; then
    err "no checksum entry for ${filename} in SHA256SUMS; refusing to install"
  fi

  actual="$(sha256sum -- "$appimage_path" | awk '{ print tolower($1) }')"
  if [ "$actual" != "$expected" ]; then
    err "checksum mismatch for ${filename}; refusing to install"
  fi
}

# Escape a value for a bash double-quoted string.
dq_escape() {
  local in="$1" out="" ch i
  for ((i = 0; i < ${#in}; i++)); do
    ch="${in:i:1}"
    case "$ch" in
      '"' | '$' | '`' | "\\") out+="\\${ch}" ;;
      *) out+="$ch" ;;
    esac
  done
  printf '%s' "$out"
}

# Quote one Exec= argument per the Desktop Entry spec: wrap it in double
# quotes, backslash-escape " ` $ \, then apply the string-level escape
# (every \ doubled). A literal % is written %%.
desktop_exec_arg() {
  local in="$1" out="" ch i
  for ((i = 0; i < ${#in}; i++)); do
    ch="${in:i:1}"
    case "$ch" in
      '%') out+='%%' ;;
      '"' | '$' | '`') out+="\\\\${ch}" ;;
      "\\") out+="\\\\\\\\" ;;
      *) out+="$ch" ;;
    esac
  done
  printf '"%s"' "$out"
}

# Write stdin to a temp file beside the target, then rename it into place.
atomic_write() {
  local dest="$1"
  local mode="$2"
  local tmp
  tmp="$(mktemp "$(dirname -- "$dest")/.$(basename -- "$dest").XXXXXX")"
  tmp_files+=("$tmp")
  cat >"$tmp"
  chmod "$mode" "$tmp"
  mv -f -- "$tmp" "$dest"
}

write_launcher() {
  local appimage_path="$1"
  local launcher_path="$2"
  local quoted
  quoted="$(dq_escape "$appimage_path")"
  atomic_write "$launcher_path" 755 <<EOF
#!/usr/bin/env bash
# brook-cli: uninstall
set -euo pipefail
APPIMAGE="${quoted}"
: "\${WEBKIT_DISABLE_DMABUF_RENDERER:=1}"
: "\${WEBKIT_DISABLE_COMPOSITING_MODE:=1}"
export WEBKIT_DISABLE_DMABUF_RENDERER WEBKIT_DISABLE_COMPOSITING_MODE
for lib in /usr/lib/libwayland-client.so.0 /usr/lib64/libwayland-client.so.0; do
  if [ -f "\$lib" ]; then
    export LD_PRELOAD="\${lib}\${LD_PRELOAD:+:\$LD_PRELOAD}"
    break
  fi
done
# Uninstall removes a launcher beside the AppImage. This command lives in
# ~/.local/bin, so remove it once uninstall returns.
for arg in "\$@"; do
  if [ "\$arg" = "--uninstall" ]; then
    set +e
    "\$APPIMAGE" "\$@"
    status=\$?
    set -e
    rm -f -- "\$0"
    exit "\$status"
  fi
done
exec "\$APPIMAGE" "\$@"
EOF
}

write_desktop_entry() {
  local launcher_path="$1"
  local desktop_path="$2"
  local exec_arg
  exec_arg="$(desktop_exec_arg "$launcher_path")"
  atomic_write "$desktop_path" 644 <<EOF
[Desktop Entry]
# brook-cli: desktop-entry
Type=Application
Name=Brook
Comment=Offline local music player
Exec=${exec_arg} %U
Icon=brook
Terminal=false
Categories=AudioVideo;Audio;Music;Player;
StartupWMClass=brook
EOF
}

main() {
  if [ "$(uname -s)" != "Linux" ]; then
    err "Brook installs on Linux only."
  fi
  [ -n "${HOME:-}" ] || err "HOME is not set"

  need_cmd curl
  need_cmd jq
  need_cmd chmod
  need_cmd mktemp

  local bin_dir="${HOME}/.local/bin"
  local install_dir="${BROOK_INSTALL_DIR:-${HOME}/Applications}"
  local data_dir icon_dir desktop_dir
  data_dir="$(data_home)"
  icon_dir="${data_dir}/icons/hicolor/256x256/apps"
  desktop_dir="${data_dir}/applications"
  case "$install_dir" in
    /*) ;;
    *) err "BROOK_INSTALL_DIR must be an absolute path: ${install_dir}" ;;
  esac
  case "$install_dir" in
    *$'\n'*) err "BROOK_INSTALL_DIR must not contain a newline" ;;
  esac

  local verify="${BROOK_VERIFY:-1}"
  case "$verify" in
    1) need_cmd sha256sum ;;
    0)
      warn "BROOK_VERIFY=0: the AppImage will NOT be checked against SHA256SUMS."
      warn "Only skip verification if you trust the download path."
      ;;
    *) err "BROOK_VERIFY must be 1 (verify, default) or 0 (skip): ${verify}" ;;
  esac

  local arch
  arch="$(detect_arch)"

  local tag
  tag="$(resolve_release_tag)"

  local asset_line asset_name asset_url
  asset_line="$(find_asset "$tag" "$arch")"
  if [ -z "$asset_line" ]; then
    err "no AppImage found for ${tag} (${arch}). Check https://github.com/${REPO}/releases"
  fi
  asset_name="${asset_line%%$'\t'*}"
  asset_url="${asset_line#*$'\t'}"
  case "$asset_url" in
    https://*) ;;
    *) err "refusing non-HTTPS download URL: ${asset_url}" ;;
  esac

  mkdir -p "$install_dir" "$bin_dir" "$desktop_dir" "$icon_dir"

  local appimage_path="${install_dir}/${asset_name}"
  local tmp_appimage
  tmp_appimage="$(mktemp "${install_dir}/.${asset_name}.XXXXXX")"
  tmp_files+=("$tmp_appimage")

  echo "Downloading Brook ${tag} (${arch})..."
  curl_get "$asset_url" -o "$tmp_appimage"

  if [ "$verify" = "1" ]; then
    echo "Verifying checksum..."
    verify_checksum "$tmp_appimage" "$asset_name" "$tag"
  fi

  chmod 755 "$tmp_appimage"
  mv -f -- "$tmp_appimage" "$appimage_path"

  write_launcher "$appimage_path" "${bin_dir}/brook"

  echo "Installing icon..."
  local tmp_icon
  tmp_icon="$(mktemp "${icon_dir}/.brook.png.XXXXXX")"
  tmp_files+=("$tmp_icon")
  curl_get "$ICON_URL" -o "$tmp_icon"
  chmod 644 "$tmp_icon"
  mv -f -- "$tmp_icon" "${icon_dir}/brook.png"

  write_desktop_entry "${bin_dir}/brook" "${desktop_dir}/brook.desktop"

  if ! echo ":${PATH}:" | grep -qF ":${bin_dir}:"; then
    echo
    echo "Add ${bin_dir} to your PATH, for example:"
    echo "  export PATH=\"${bin_dir}:\$PATH\""
  fi

  echo
  echo "Brook ${tag} installed."
  echo "Launch with: brook"
  echo "Update with: brook --update"
  echo "Uninstall with: brook --uninstall"
  echo "Remove listening history with: brook --uninstall --clear-history"
}

# Tests source this file with BROOK_INSTALL_SOURCE_ONLY=1 to reach the helpers.
if [ "${BROOK_INSTALL_SOURCE_ONLY:-0}" != "1" ]; then
  main "$@"
fi
