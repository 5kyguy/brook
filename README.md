# Brook

Fully offline desktop music player. Plays files from `$HOME/Music` (or a folder you pick in Settings) with a native desktop UI. Rust handles scan, playback, and storage; no network required.

## Quick start

```bash
bun install
bun run tauri:dev
```

Requires [Rust](https://rustup.rs/), [Bun](https://bun.sh/), and [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/). Put audio files in `$HOME/Music`.

## Install (Linux)

Requires `curl`, `jq`, and `libfuse2` (for AppImage). The AppImage installs to `~/Applications` and the `brook` command to `~/.local/bin`.

```bash
curl -fsSL https://raw.githubusercontent.com/5kyguy/brook/main/scripts/install.sh | bash
```

The installer reads these environment variables:

| Variable | Default | Effect |
| -------- | ------- | ------ |
| `BROOK_VERSION` | `latest` | Release tag to install, for example `v0.1.4` |
| `BROOK_INSTALL_DIR` | `~/Applications` | Directory for the AppImage |
| `BROOK_VERIFY` | `1` | Checks the AppImage against the release `SHA256SUMS`; the install stops if the file is missing or does not match. Set to `0` to skip the check (not recommended) |

```bash
curl -fsSL https://raw.githubusercontent.com/5kyguy/brook/main/scripts/install.sh | BROOK_VERSION=v0.1.4 BROOK_VERIFY=1 bash
```

## Command line

| Command | What it does |
| ------- | ------------ |
| `brook` | Opens the player, or brings up the window of a running session |
| `brook --headless` | Starts playback with no window and restores the saved track paused. A later `brook` opens the window on that session |
| `brook --quit` | Stops the running session |
| `brook --search <query>` | Prints matching tracks and playlists as JSON and exits. An empty query lists playlists only |
| `brook --headless --play-track <id>` | Queues that track's album and starts it. A running session handles it without opening a window |
| `brook --headless --play-playlist <id>` | Queues that playlist and starts the first track |
| `brook --update` | Replaces an AppImage install with the latest GitHub release and quits a running player. Playlists, likes, and the music folder stay |
| `brook --uninstall` | Removes the AppImage, the `brook` command, the desktop entry, and the icon. The music folder and listening history stay |
| `brook --uninstall --clear-history` | Also removes listening history and cached cover art. Playlists, likes, and the music folder stay |

## License

[MIT](LICENSE)
