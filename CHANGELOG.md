# Changelog

## [Unreleased]

### Changed

- The app icon, favicon, and in-app mark use the 16×16 Brook pixel icon. Unused copies of the old geometric mark under `frontend/public/assets/` are removed. The mark keeps its dark pixels. In the app it sits on a faint white plate so it reads on the dark surfaces.

### Accessibility

- Track rows, playlist cards, favorites cards, queue rows, and the track context menu work from the keyboard with Enter, Space, and arrow keys
- Space only plays or pauses when focus is not on a field, button, link, or other control
- The seek and volume bars are sliders for screen readers and take arrow, Page Up/Down, Home, and End keys
- Dialogs are announced as dialogs, keep focus inside while open, and return focus when they close; Escape closes the top one first, so the queue closes before the fullscreen player
- The fullscreen player opens from a real button on the cover
- Toggle buttons report whether they are on, icon-only buttons have names, and the lyrics panel has a close button
- With reduced motion on, animations and transitions stop and the visualizer stops drawing
- Form field edges, the scrollbar on hover, and error text meet contrast minimums

### Library

- The scan status shows on the library page, not only inside the local files panel, and is announced
- Empty library, no matches, and load errors show different messages, and errors have a Retry button
- Failed playlist changes (create, rename, delete, add, remove, smart playlist save) show an error instead of failing silently
- Row buttons say what they do: add to playlist, or remove from playlist with a remove icon
- Smart playlist yes/no rules read Yes and No instead of true and false
- Playlist names are always shown as text in the add-to-playlist picker
- Long sessions no longer keep every cover image in memory
- Most played tracks on the stats page show their play counts
- Toasts have a background, and repeat-one shows its badge in the fullscreen player
- A scan marks tracks it cannot find as missing instead of deleting them, so favorites, playlists, history, and stats keep them, and they come back when the file returns
- A scan that cannot read the music folder, hits read errors, or would drop more than half of the library stops with a message and a Retry button instead of removing tracks; a real large drop can still be applied with Mark missing anyway
- The scan status no longer stays on scanning when the scan stops responding

### Install

- The installer and `brook --update` check the AppImage against `SHA256SUMS` by default and stop when the file, its entry, or the checksum does not match; `BROOK_VERIFY=0` skips the check
- Downloads use HTTPS only and are checked before they replace the installed AppImage
- The uninstaller and dev clean script only remove files Brook wrote, and the dev clean script asks before deleting shared data
- aarch64 is no longer listed as supported until an aarch64 AppImage is published

## 0.1.4

### Install

- `brook --update` uses the system curl, so the AppImage library path does not break the release check

### Playback

- The focused player updates the cover when the track changes
- The seek bar stays on the artwork and matches playback
- Lyrics stay on the current line
- Playback position stays with the audio, so the timer, seek bar, and lyrics no longer run ahead on stereo tracks

## 0.1.3

### Install

- `brook --update` replaces the AppImage with the latest GitHub release and leaves the library in place

### Appearance

- The about page shows the current version, the repository, and a link on the name

## 0.1.2

### Playback

- Next and previous stay inside the album or playlist that is playing, and a restart continues that queue
- An older resume that only saved the current track continues that track's album
- `brook --search` prints matching tracks and playlists
- `brook --headless --play-track` plays that track's album
- `brook --headless --play-playlist` plays that playlist

## 0.1.1

### Install

- The AppImage installs to `~/Applications`, and the `brook` command stays in `~/.local/bin`
- `brook --uninstall` removes the AppImage, the command, the desktop entry, and the icon when those files are in different folders

## 0.1.0

### Playback

- Each track decodes while it plays, from a short buffer, and the next queue track is ready before the current one ends
- ReplayGain track gain is applied at playback from file tags, and the files stay unchanged
- Launch restores the last track paused at the saved position
- Media keys and MPRIS can play, pause, seek, change volume, and move through the queue
- `brook --headless` starts playback with no window, and `brook --quit` stops that process
- A later `brook` opens the window on the running session

### Library

- Smart playlists follow saved rules, with a sort and a limit
- Clicking a synced lyric line seeks playback to that time
- Large libraries stay responsive: scans read tags in parallel, lists load a page at a time, and only the visible rows are drawn

### Appearance

- The interface follows the local desktop accent while offline, and uses the bundled monochrome theme when no accent is available
- The shell uses Newsreader and Manrope

### Install

- `brook --uninstall` removes the AppImage, the `brook` command, the desktop entry, and the icon
- `brook --uninstall --clear-history` also removes listening history and cached cover art
- Playlists, likes, and the music folder stay
