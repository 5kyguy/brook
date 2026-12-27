#!/usr/bin/env bash
# Rebuild Brook icons from the 16×16 pixel mark.
# Nearest-neighbor scaling keeps the pixels sharp. `tauri icon` is not used
# for the PNGs because it smooths them. Opaque pixels stay the source ink.
set -euo pipefail
cd "$(dirname "$0")/.."

python3 - <<'PY'
from PIL import Image
from pathlib import Path

src = Image.open("backend/brook-icon.png").convert("RGBA")
if src.size != (16, 16):
    raise SystemExit(f"backend/brook-icon.png must be 16×16, got {src.size}")

def nearest(size: int, dest: str) -> None:
    src.resize((size, size), Image.Resampling.NEAREST).save(dest, optimize=True)

nearest(1024, "backend/app-icon.png")
for path in Path("backend/icons").rglob("*.png"):
    im = Image.open(path)
    if im.size[0] == im.size[1]:
        nearest(im.size[0], str(path))
nearest(256, "frontend/public/assets/appicon.png")
nearest(32, "frontend/public/assets/favicon.png")
PY

if command -v magick >/dev/null 2>&1; then
  tmp="$(mktemp -d)"
  trap 'rm -rf "$tmp"' EXIT
  python3 - <<PY
from PIL import Image
src = Image.open("backend/brook-icon.png").convert("RGBA")
for size in (16, 24, 32, 48, 64, 256):
    src.resize((size, size), Image.Resampling.NEAREST).save("$tmp/icon-%d.png" % size)
PY
  magick "$tmp"/icon-16.png "$tmp"/icon-24.png "$tmp"/icon-32.png \
    "$tmp"/icon-48.png "$tmp"/icon-64.png "$tmp"/icon-256.png \
    backend/icons/icon.ico
fi
