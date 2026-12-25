pub mod models;

pub mod paths {
    use std::path::PathBuf;

    use crate::db::Database;

    pub fn default_music_root() -> Result<PathBuf, String> {
        dirs::home_dir()
            .map(|home| home.join("Music"))
            .ok_or_else(|| "Could not resolve home directory".to_string())
    }

    pub fn resolve_music_root(db: &Database) -> Result<PathBuf, String> {
        if let Some(value) = db.get_setting("music_root")? {
            if !value.is_empty() {
                return Ok(PathBuf::from(value));
            }
        }
        default_music_root()
    }
}

pub mod scanner {
    use std::path::{Path, PathBuf};

    use serde::Serialize;

    pub const AUDIO_EXTENSIONS: &[&str] = &["mp3", "flac", "m4a", "aac", "ogg", "opus", "wav"];

    #[derive(Debug, Clone, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct ScannedFile {
        pub id: String,
        pub relative_path: String,
        pub absolute_path: String,
        pub extension: String,
        pub file_size: u64,
        pub modified_ms: u128,
        pub has_lrc: bool,
        pub lrc_path: Option<String>,
    }

    /// Audio files under a music root, plus directories the walk could not read.
    #[derive(Debug, Default)]
    pub struct ScanWalk {
        pub files: Vec<ScannedFile>,
        /// Directories or files the walk could not read.
        pub errors: usize,
        pub first_error: Option<String>,
        /// Absolute paths of unreadable directories (or files) below the root.
        /// Tracks under these paths stay available; tracks elsewhere can still
        /// be marked missing.
        pub unreadable_dirs: Vec<PathBuf>,
    }

    impl ScanWalk {
        pub fn is_complete(&self) -> bool {
            self.unreadable_dirs.is_empty() && self.errors == 0
        }

        fn record_error(&mut self, path: Option<&Path>, message: String) {
            self.errors += 1;
            if self.first_error.is_none() {
                self.first_error = Some(message);
            }
            if let Some(path) = path {
                if !self.unreadable_dirs.iter().any(|seen| seen == path) {
                    self.unreadable_dirs.push(path.to_path_buf());
                }
            }
        }
    }

    fn is_ignorable_walk_error(err: &walkdir::Error) -> bool {
        if err.loop_ancestor().is_some() {
            return true;
        }
        let Some(path) = err.path() else {
            return false;
        };
        let Some(io) = err.io_error() else {
            return false;
        };
        let symlink = std::fs::symlink_metadata(path)
            .map(|meta| meta.file_type().is_symlink())
            .unwrap_or(false);
        if !symlink {
            return false;
        }
        if io.kind() == std::io::ErrorKind::NotFound {
            return true;
        }
        #[cfg(unix)]
        {
            if io.raw_os_error() == Some(40) {
                return true;
            }
        }
        io.kind() == std::io::ErrorKind::InvalidInput || io.to_string().contains("symbolic link")
    }

    /// Walk `music_root`. Fails when the root is missing or unreadable; read
    /// errors below the root are recorded per path so the caller can protect
    /// only those subtrees. `on_progress` is called with the number of walk
    /// entries visited so a long walk still counts as scan activity.
    pub fn scan_files(music_root: &Path) -> Result<ScanWalk, String> {
        scan_files_with_progress(music_root, &mut |_| {})
    }

    pub fn scan_files_with_progress(
        music_root: &Path,
        on_progress: &mut dyn FnMut(usize),
    ) -> Result<ScanWalk, String> {
        if !music_root.is_dir() {
            return Err(format!(
                "Music folder not found: {}. Check that its drive is mounted.",
                music_root.display()
            ));
        }
        std::fs::read_dir(music_root).map_err(|e| {
            format!(
                "Music folder is not readable: {} ({e})",
                music_root.display()
            )
        })?;

        let mut walk = ScanWalk::default();
        let mut visited = 0usize;
        let mut last_progress = std::time::Instant::now();

        for entry in walkdir::WalkDir::new(music_root)
            .follow_links(true)
            .into_iter()
        {
            visited += 1;
            if visited == 1
                || visited % 500 == 0
                || last_progress.elapsed() >= std::time::Duration::from_secs(1)
            {
                on_progress(visited);
                last_progress = std::time::Instant::now();
            }

            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => {
                    if is_ignorable_walk_error(&e) {
                        continue;
                    }
                    let path = e.path().map(Path::to_path_buf);
                    walk.record_error(path.as_deref().or(Some(music_root)), e.to_string());
                    continue;
                }
            };
            let path = entry.path();
            if !path.is_file() {
                continue;
            }

            let Some(ext) = audio_extension(path) else {
                continue;
            };
            let Some(stem) = file_stem(path) else {
                continue;
            };

            let absolute_path = path.to_path_buf();
            let relative_path = absolute_path
                .strip_prefix(music_root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| absolute_path.to_string_lossy().into_owned());

            let metadata = match std::fs::metadata(path) {
                Ok(metadata) => metadata,
                Err(e) => {
                    walk.record_error(Some(path), format!("{}: {e}", path.display()));
                    continue;
                }
            };

            let lrc = resolve_lrc(path, &stem);
            let has_lrc = lrc.is_some();

            walk.files.push(ScannedFile {
                id: relative_path.clone(),
                relative_path,
                absolute_path: absolute_path.to_string_lossy().into_owned(),
                extension: ext,
                file_size: metadata.len(),
                modified_ms: metadata
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_millis())
                    .unwrap_or(0),
                has_lrc,
                lrc_path: lrc.map(|p| p.to_string_lossy().into_owned()),
            });
        }

        walk.files
            .sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
        on_progress(visited);
        Ok(walk)
    }

    /// Relative prefixes under `music_root` for unreadable paths. An empty
    /// prefix means the root itself was unreadable and every track is protected.
    pub fn unreadable_prefixes(music_root: &Path, unreadable: &[PathBuf]) -> Vec<String> {
        let mut prefixes = Vec::new();
        for path in unreadable {
            if path == music_root {
                prefixes.push(String::new());
                continue;
            }
            let relative = path
                .strip_prefix(music_root)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_else(|_| path.to_string_lossy().replace('\\', "/"));
            let trimmed = relative.trim_matches('/').to_string();
            if trimmed.is_empty() {
                prefixes.push(String::new());
            } else {
                prefixes.push(trimmed);
            }
        }
        prefixes.sort();
        prefixes.dedup();
        prefixes
    }

    fn file_stem(path: &Path) -> Option<String> {
        path.file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_string)
    }

    fn audio_extension(path: &Path) -> Option<String> {
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_lowercase())
            .filter(|ext| AUDIO_EXTENSIONS.contains(&ext.as_str()))
            .map(|ext| ext.to_string())
    }

    fn resolve_lrc(audio_path: &Path, stem: &str) -> Option<PathBuf> {
        let lrc = audio_path
            .parent()
            .map(|p| p.join(format!("{stem}.lrc")))
            .unwrap_or_else(|| audio_path.with_extension("lrc"));
        lrc.is_file().then_some(lrc)
    }
}

pub mod metadata {
    use std::path::Path;

    use lofty::file::{AudioFile, TaggedFileExt};
    use lofty::probe::Probe;
    use lofty::tag::Accessor;

    #[derive(Debug, Clone, Default)]
    pub struct TrackMetadata {
        pub title: Option<String>,
        pub artist: Option<String>,
        pub album: Option<String>,
        pub genre: Option<String>,
        pub year: Option<i32>,
        pub duration_secs: Option<f64>,
        pub embedded_lyrics: Option<String>,
        /// ReplayGain track gain in dB (e.g. -7.43 means reduce by 7.43 dB).
        pub replay_gain_track_db: Option<f64>,
        /// ReplayGain track peak amplitude (0..1), used to clamp the applied gain.
        pub replay_gain_track_peak: Option<f64>,
    }

    pub fn read_metadata(path: &Path) -> Result<TrackMetadata, String> {
        let tagged = Probe::open(path)
            .map_err(|e| format!("Failed to open {}: {e}", path.display()))?
            .read()
            .map_err(|e| format!("Failed to read tags from {}: {e}", path.display()))?;

        let properties = tagged.properties();
        let duration_secs = properties.duration().as_secs_f64();
        let duration_secs = if duration_secs > 0.0 {
            Some(duration_secs)
        } else {
            None
        };

        let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
        let mut meta = TrackMetadata {
            duration_secs,
            ..Default::default()
        };

        if let Some(tag) = tag {
            meta.title = tag.title().map(|s| s.to_string());
            meta.artist = tag.artist().map(|s| s.to_string());
            meta.album = tag.album().map(|s| s.to_string());
            meta.genre = tag.genre().map(|s| s.to_string());
            meta.year = tag.year().map(|y| y as i32);
            meta.embedded_lyrics = extract_embedded_lyrics(tag);
            extract_replaygain(tag, &mut meta);
        }

        if meta.title.is_none() {
            meta.title = path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(str::to_string);
        }

        Ok(meta)
    }

    fn extract_embedded_lyrics(tag: &lofty::tag::Tag) -> Option<String> {
        for item in tag.items() {
            if let lofty::tag::ItemValue::Text(text) = item.value() {
                let key = format!("{:?}", item.key()).to_lowercase();
                if key.contains("lyric") || key.contains("unsync") {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
        }
        None
    }

    /// Read read-only ReplayGain tags (REPLAYGAIN_TRACK_GAIN / REPLAYGAIN_TRACK_PEAK)
    /// from any tag format lofty exposes. Values look like "-7.43 dB" or "0.98123";
    /// we parse the leading numeric token.
    fn extract_replaygain(tag: &lofty::tag::Tag, meta: &mut TrackMetadata) {
        for item in tag.items() {
            let lofty::tag::ItemValue::Text(text) = item.value() else {
                continue;
            };
            let key = format!("{:?}", item.key()).to_lowercase();
            let key = key.replace('_', "");
            let value = match parse_replaygain_value(text) {
                Some(v) => v,
                None => continue,
            };
            if key.contains("replaygaintrackgain") {
                meta.replay_gain_track_db = Some(value);
            } else if key.contains("replaygaintrackpeak") {
                meta.replay_gain_track_peak = Some(value);
            }
        }
    }

    fn parse_replaygain_value(text: &str) -> Option<f64> {
        text.split_whitespace()
            .next()
            .and_then(|token| token.parse::<f64>().ok())
    }
}

pub mod lyrics {
    use std::fs;
    use std::io::Read;
    use std::path::Path;

    use serde::Serialize;

    use crate::db::TrackRow;

    #[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
    #[serde(rename_all = "lowercase")]
    pub enum LyricsSource {
        Lrc,
        Embedded,
        None,
    }

    #[derive(Debug, Clone, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct LyricsResult {
        pub source: LyricsSource,
        pub text: Option<String>,
    }

    pub fn resolve_for_track(track: &TrackRow) -> Result<LyricsResult, String> {
        if let Some(lrc_path) = &track.lrc_path {
            let path = Path::new(lrc_path);
            if let Some(text) = read_lrc_capped(path)? {
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    return Ok(LyricsResult {
                        source: LyricsSource::Lrc,
                        text: Some(trimmed.to_string()),
                    });
                }
            }
        }

        if let Some(text) = &track.embedded_lyrics {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Ok(LyricsResult {
                    source: LyricsSource::Embedded,
                    text: Some(trimmed.to_string()),
                });
            }
        }

        Ok(LyricsResult {
            source: LyricsSource::None,
            text: None,
        })
    }

    /// Largest `.lrc` file read into memory. Real lyric files are a few KB;
    /// the cap stops a huge file from exhausting memory on track change.
    pub const MAX_LRC_BYTES: u64 = 1024 * 1024;

    /// Read a sidecar `.lrc`, or `None` when it is missing, not a regular
    /// file (FIFOs and devices would block or never end), or over
    /// [`MAX_LRC_BYTES`] so the caller falls back to embedded lyrics.
    fn read_lrc_capped(path: &Path) -> Result<Option<String>, String> {
        let Ok(meta) = fs::metadata(path) else {
            return Ok(None);
        };
        if !meta.is_file() {
            return Ok(None);
        }
        let too_large = || {
            eprintln!(
                "[brook] skipping lyrics file over {MAX_LRC_BYTES} bytes: {}",
                path.display()
            );
            Ok(None)
        };
        if meta.len() > MAX_LRC_BYTES {
            return too_large();
        }
        let read_error =
            |e: std::io::Error| format!("Failed to read lyrics file {}: {e}", path.display());
        let file = fs::File::open(path).map_err(read_error)?;
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        // `take` also bounds a file that grew after the metadata check.
        file.take(MAX_LRC_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(read_error)?;
        if bytes.len() as u64 > MAX_LRC_BYTES {
            return too_large();
        }
        String::from_utf8(bytes)
            .map(Some)
            .map_err(|e| format!("Failed to read lyrics file {}: {e}", path.display()))
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn temp_dir() -> std::path::PathBuf {
            let dir = std::env::temp_dir().join(format!(
                "brook-lrc-test-{}-{}",
                std::process::id(),
                uuid::Uuid::new_v4()
            ));
            fs::create_dir_all(&dir).unwrap();
            dir
        }

        #[test]
        fn reads_lrc_within_the_cap() {
            let dir = temp_dir();
            let path = dir.join("song.lrc");
            fs::write(&path, "[00:01.00]hello\n").unwrap();
            assert_eq!(
                read_lrc_capped(&path).unwrap().as_deref(),
                Some("[00:01.00]hello\n")
            );
            let at_cap = dir.join("cap.lrc");
            fs::write(&at_cap, vec![b'a'; MAX_LRC_BYTES as usize]).unwrap();
            assert_eq!(
                read_lrc_capped(&at_cap).unwrap().map(|s| s.len() as u64),
                Some(MAX_LRC_BYTES)
            );
            let _ = fs::remove_dir_all(&dir);
        }

        #[test]
        fn skips_oversized_missing_and_non_file_lrc() {
            let dir = temp_dir();
            let big = dir.join("big.lrc");
            fs::write(&big, vec![b'a'; MAX_LRC_BYTES as usize + 1]).unwrap();
            assert_eq!(read_lrc_capped(&big).unwrap(), None);
            assert_eq!(read_lrc_capped(&dir.join("missing.lrc")).unwrap(), None);
            assert_eq!(read_lrc_capped(&dir).unwrap(), None);
            let _ = fs::remove_dir_all(&dir);
        }
    }
}

mod cli;

pub mod audio;
pub mod commands;
pub mod cover_art;
pub mod db;
pub mod dev_log;
pub mod library_scan;
pub mod playback_session;
pub mod queue;
pub mod session;
pub mod state;
pub mod theme;

use tauri::Manager;

use state::AppState;

#[cfg(target_os = "linux")]
fn configure_linux_webview() {
    if std::env::var_os("APPIMAGE").is_none() {
        return;
    }

    // AppImage on rolling distros (Arch, etc.) can crash in WebKitGPUProcess when
    // bundled EGL libs mismatch the host Mesa stack.
    unsafe {
        if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
            std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }
        if std::env::var_os("WEBKIT_DISABLE_COMPOSITING_MODE").is_none() {
            std::env::set_var("WEBKIT_DISABLE_COMPOSITING_MODE", "1");
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn configure_linux_webview() {}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    configure_linux_webview();
    let headless = arg_flag("--headless");
    let quit = arg_flag("--quit");
    if arg_flag("--uninstall") {
        if let Err(error) = uninstall(arg_flag("--clear-history")) {
            eprintln!("brook: {error}");
            std::process::exit(1);
        }
    }
    if arg_flag("--search") {
        let query = arg_value("--search").unwrap_or_default();
        if let Err(error) = cli::print_search(&query) {
            eprintln!("brook: {error}");
            std::process::exit(1);
        }
        return;
    }
    if arg_flag("--update") {
        if let Err(error) = update() {
            eprintln!("brook: {error}");
            std::process::exit(1);
        }
        return;
    }

    tauri::Builder::default()
        // Single-instance guard: a second launch hands its argv to the
        // running process and exits. `--search` and `--update` never reach
        // this plugin. Play flags run here and do not open a window.
        // `--headless` alone is a no-op when a session is already up. A
        // normal launch opens the window. `--quit` and `--uninstall` exit.
        // File removal for `--uninstall` already happened in this process,
        // before the builder started.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            // The D-Bus callback is not the GTK thread. Window creation has to
            // hop to the main thread.
            let app = app.clone();
            let argv = argv.clone();
            let _ = app.clone().run_on_main_thread(move || {
                let uninstalling = argv.iter().any(|arg| arg == "--uninstall");
                if uninstalling || argv.iter().any(|arg| arg == "--quit") {
                    if uninstalling && argv.iter().any(|arg| arg == "--clear-history") {
                        if let Err(error) = clear_listening_history(Some(&app)) {
                            eprintln!("brook: {error}");
                        }
                    }
                    app.exit(0);
                    return;
                }
                if apply_play_argv(&app, &argv) {
                    return;
                }
                if argv.iter().any(|arg| arg == "--headless") {
                    return;
                }
                present_main_window(&app);
            });
        }))
        .plugin(tauri_plugin_opener::init())
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let keep_alive = window
                    .app_handle()
                    .try_state::<AppState>()
                    .is_some_and(|state| state.started_headless);
                if keep_alive {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .setup(move |app| {
            if arg_flag("--uninstall") || quit {
                app.handle().exit(0);
                return Ok(());
            }

            let setup_timer = dev_log::Timer::new("setup", "tauri setup");

            let app_data = app.path().app_data_dir().map_err(|e| e.to_string())?;
            std::fs::create_dir_all(&app_data).map_err(|e| e.to_string())?;
            setup_timer.log_step("app_data_dir");

            let db_path = app_data.join("brook.db");
            let covers_dir = app_data.join("covers");
            std::fs::create_dir_all(&covers_dir).map_err(|e| e.to_string())?;

            let db_timer = dev_log::Timer::new("setup", "database open + migrate");
            let db = db::Database::open(&db_path)?;
            db_timer.finish(format!("db_path={}", db_path.display()));

            #[cfg(target_os = "linux")]
            let mpris_handle = {
                let mpris_timer = dev_log::Timer::new("setup", "MPRIS launch");
                let handle = crate::audio::mpris::launch(app.handle().clone(), covers_dir.clone());
                mpris_timer.finish("registered");
                Some(handle)
            };
            #[cfg(not(target_os = "linux"))]
            let mpris_handle: Option<()> = None;

            app.manage(AppState::new(
                db,
                app.handle().clone(),
                covers_dir,
                mpris_handle,
                headless,
            ));
            session::install(app.handle());
            session::restore_resume(app.handle());
            apply_play_argv(app.handle(), &std::env::args().collect::<Vec<_>>());
            commands::theme::install(app.handle())?;
            setup_timer.log_step("AppState ready");

            if !headless {
                create_main_window(app.handle())?;
            }

            let app_handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    let state = app_handle.state::<AppState>();
                    let charts_timer =
                        dev_log::Timer::new("setup", "refresh_chart_playlists_if_due (background)");
                    let mut db = match state.db.lock() {
                        Ok(guard) => guard,
                        Err(e) => {
                            dev_log::append("setup", &format!("charts refresh lock error: {e}"));
                            return;
                        }
                    };
                    if let Err(e) = db.refresh_chart_playlists_if_due() {
                        dev_log::append("setup", &format!("charts refresh error: {e}"));
                    } else {
                        charts_timer.finish("ok");
                    }
                })
                .await;
            });

            setup_timer.finish(if headless {
                "headless session ready (charts deferred)"
            } else {
                "window ready (charts deferred)"
            });
            dev_log::append(
                "setup",
                &format!("dev logs → {}", dev_log::log_file_path().display()),
            );
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::library::get_music_root,
            commands::library::pick_music_folder,
            commands::library::set_music_root,
            commands::library::start_library_scan,
            commands::library::get_library_facets,
            commands::library::get_tracks,
            commands::library::get_tracks_page,
            commands::library::get_tracks_count,
            commands::library::get_track,
            commands::library::get_album_art,
            commands::library::get_album_art_thumb,
            commands::library::get_album_art_batch,
            commands::lyrics::read_lyrics,
            commands::favorites::toggle_favorite,
            commands::favorites::get_favorites,
            commands::playlists::get_playlists,
            commands::playlists::get_playlist_tracks,
            commands::playlists::create_playlist,
            commands::playlists::create_smart_playlist,
            commands::playlists::update_smart_playlist,
            commands::playlists::get_smart_playlist_config,
            commands::playlists::update_playlist,
            commands::playlists::delete_playlist,
            commands::playlists::add_to_playlist,
            commands::playlists::remove_from_playlist,
            commands::playback::get_playback_state,
            commands::playback::get_resume_state,
            commands::playback::save_resume_state,
            commands::playback::load_track_paused,
            commands::playback::play_track,
            commands::playback::set_upcoming_track,
            commands::playback::pause,
            commands::playback::resume,
            commands::playback::seek,
            commands::playback::set_volume,
            commands::playback::set_visualizer_active,
            commands::playback::stop,
            #[cfg(target_os = "linux")]
            commands::playback::set_mpris_controls,
            commands::queue::get_queue,
            commands::queue::play_queue,
            commands::queue::queue_insert_next,
            commands::queue::queue_append,
            commands::queue::queue_remove,
            commands::queue::queue_reorder,
            commands::queue::queue_jump,
            commands::queue::queue_clear,
            commands::queue::queue_toggle_shuffle,
            commands::queue::queue_cycle_repeat,
            commands::queue::queue_next,
            commands::queue::queue_previous,
            commands::queue::play_current,
            commands::stats::get_stats,
            commands::stats::get_stats_years,
            commands::stats::get_yearly_wrap,
            commands::stats::get_recent_tracks,
            commands::dev::dev_log_append,
            commands::theme::get_shared_theme,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            if let tauri::RunEvent::ExitRequested { api, code, .. } = event {
                let keep_alive = code.is_none()
                    && app
                        .try_state::<AppState>()
                        .is_some_and(|state| state.started_headless);
                if keep_alive {
                    api.prevent_exit();
                }
            }
        });
}

fn arg_flag(flag: &str) -> bool {
    std::env::args().any(|arg| arg == flag)
}

fn arg_value(flag: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    argv_value(&args, flag)
}

fn argv_value(args: &[String], flag: &str) -> Option<String> {
    let pos = args.iter().position(|arg| arg == flag)?;
    match args.get(pos + 1) {
        Some(value) if !value.starts_with('-') => Some(value.clone()),
        _ => Some(String::new()),
    }
}

/// `--play-track` queues that track's album. `--play-playlist` queues the playlist.
/// Returns whether a play flag was present.
fn apply_play_argv(app: &tauri::AppHandle, argv: &[String]) -> bool {
    let track = argv_value(argv, "--play-track").filter(|id| !id.is_empty());
    let playlist = argv_value(argv, "--play-playlist").filter(|id| !id.is_empty());
    if track.is_none() && playlist.is_none() {
        return false;
    }
    if app.try_state::<AppState>().is_none() {
        eprintln!("brook: player is still starting");
        return true;
    }
    if let Some(id) = track {
        if let Err(error) = session::play_track_album(app, &id) {
            eprintln!("brook: {error}");
        }
        return true;
    }
    if let Some(id) = playlist {
        if let Err(error) = session::play_playlist(app, &id) {
            eprintln!("brook: {error}");
        }
    }
    true
}

const RELEASE_REPO: &str = "5kyguy/brook";

/// HTTPS only, including redirects, and TLS 1.2 or newer.
const CURL_HTTPS_ARGS: [&str; 5] = ["--proto", "=https", "--proto-redir", "=https", "--tlsv1.2"];

/// Replace this AppImage with the latest GitHub release. The library stays.
/// A running player is asked to quit. The mounted file is deleted after it exits.
fn update() -> Result<(), String> {
    let current = std::env::var_os("APPIMAGE")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_file())
        .ok_or_else(|| {
            "this copy was not installed as an AppImage, so it cannot update itself".to_string()
        })?;
    let install_dir = current
        .parent()
        .ok_or_else(|| format!("could not find the folder for {}", current.display()))?;

    println!("Checking for a Brook update...");
    let release = fetch_latest_release()?;
    let latest = release.tag_name.trim();
    match cmp_versions(env!("CARGO_PKG_VERSION"), latest) {
        Some(std::cmp::Ordering::Equal) => {
            println!("Brook {latest} is already current.");
            return Ok(());
        }
        Some(std::cmp::Ordering::Greater) => {
            println!(
                "This build ({}) is newer than the latest release ({latest}).",
                env!("CARGO_PKG_VERSION")
            );
            return Ok(());
        }
        Some(std::cmp::Ordering::Less) => {}
        None => {
            return Err(format!("could not compare versions with {latest}"));
        }
    }

    let arch = appimage_arch()?;
    let asset = release_asset(&release.assets, arch)?;
    let dest = install_dir.join(&asset.name);
    if dest == current {
        println!("Brook {latest} is already current.");
        return Ok(());
    }

    println!("Downloading Brook {latest}...");
    let partial = dest.with_extension("partial");
    if let Err(error) = curl_to_file(&asset.browser_download_url, &partial) {
        let _ = std::fs::remove_file(&partial);
        return Err(error);
    }
    if let Err(error) = verify_release_checksum(&partial, &asset.name, latest) {
        let _ = std::fs::remove_file(&partial);
        return Err(error);
    }
    std::fs::rename(&partial, &dest)
        .map_err(|error| format!("could not save {}: {error}", dest.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755));
    }

    let launcher = launcher_for(&current).unwrap_or_else(|| {
        dirs::home_dir()
            .map(|home| home.join(".local/bin/brook"))
            .unwrap_or_else(|| std::path::PathBuf::from("brook"))
    });
    if let Some(parent) = launcher.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("could not create {}: {error}", parent.display()))?;
    }
    write_file_atomic(&launcher, &launcher_script(&dest), 0o755)?;

    schedule_old_appimage_removal(&current);
    let _ = std::process::Command::new(&dest).arg("--quit").status();

    println!("Brook {latest} installed.");
    println!("Start it with: brook");
    Ok(())
}

#[derive(serde::Deserialize)]
struct GithubRelease {
    tag_name: String,
    assets: Vec<GithubAsset>,
}

#[derive(serde::Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

/// Host tools must not inherit the AppImage library path. System curl is built
/// against the system nghttp2; the copy bundled in the AppImage is older and
/// curl exits with an undefined-symbol error.
fn system_command(program: &str) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    command.env_remove("LD_LIBRARY_PATH");
    command.env_remove("LD_PRELOAD");
    command
}

fn fetch_latest_release() -> Result<GithubRelease, String> {
    let url = format!("https://api.github.com/repos/{RELEASE_REPO}/releases/latest");
    let output = system_command("curl")
        .args(CURL_HTTPS_ARGS)
        .args([
            "-fsSL",
            "--max-time",
            "30",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "X-GitHub-Api-Version: 2022-11-28",
            &url,
        ])
        .output()
        .map_err(|error| format!("could not run curl: {error}"))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        let detail = detail.trim();
        if detail.is_empty() {
            return Err("could not read the latest Brook release".to_string());
        }
        return Err(format!("could not read the latest Brook release: {detail}"));
    }
    serde_json::from_slice(&output.stdout)
        .map_err(|error| format!("could not read the latest Brook release: {error}"))
}

fn appimage_arch() -> Result<&'static str, String> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("amd64"),
        "aarch64" => Ok("aarch64"),
        other => Err(format!("unsupported architecture: {other}")),
    }
}

fn release_asset<'a>(assets: &'a [GithubAsset], arch: &str) -> Result<&'a GithubAsset, String> {
    let suffix = format!("_{arch}.AppImage");
    assets
        .iter()
        .find(|asset| asset.name.starts_with("Brook_") && asset.name.ends_with(&suffix))
        .ok_or_else(|| format!("no AppImage found for {arch}"))
}

fn curl_to_file(url: &str, dest: &std::path::Path) -> Result<(), String> {
    let status = system_command("curl")
        .args(CURL_HTTPS_ARGS)
        .args(["-fL", "--retry", "3", "--max-time", "300", "-o"])
        .arg(dest)
        .arg(url)
        .status()
        .map_err(|error| format!("could not run curl: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("could not download {url}"))
    }
}

/// Check the download against the release `SHA256SUMS`. A missing file, a
/// missing entry, or a mismatch stops the update: an unverified AppImage is
/// never installed.
fn verify_release_checksum(
    path: &std::path::Path,
    filename: &str,
    tag: &str,
) -> Result<(), String> {
    let url = format!("https://github.com/{RELEASE_REPO}/releases/download/{tag}/SHA256SUMS");
    let output = system_command("curl")
        .args(CURL_HTTPS_ARGS)
        .args(["-fsSL", "--max-time", "30", &url])
        .output()
        .map_err(|error| format!("could not run curl: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "could not download SHA256SUMS for {tag}; refusing to install an unverified AppImage"
        ));
    }
    let sums = String::from_utf8_lossy(&output.stdout);
    let Some(expected) = checksum_for(&sums, filename) else {
        return Err(format!(
            "no checksum entry for {filename} in SHA256SUMS; refusing to install"
        ));
    };
    let hashed = system_command("sha256sum")
        .arg("--")
        .arg(path)
        .output()
        .map_err(|error| format!("could not run sha256sum: {error}"))?;
    if !hashed.status.success() {
        return Err("could not hash the downloaded AppImage".to_string());
    }
    let actual = String::from_utf8_lossy(&hashed.stdout);
    let actual = actual.split_whitespace().next().unwrap_or("");
    if checksum_matches(actual, &expected) {
        Ok(())
    } else {
        Err(format!(
            "checksum mismatch for {filename}; refusing to install"
        ))
    }
}

/// The SHA-256 listed for `filename` in a `SHA256SUMS` file, lowercased.
/// Accepts `<hash>  name`, `<hash> *name`, and an optional leading `./`.
/// Lines without a 64-digit hex hash and one name are skipped.
fn checksum_for(sums: &str, filename: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?;
        if parts.next().is_some() || !is_sha256_hex(hash) {
            return None;
        }
        let name = name.strip_prefix('*').unwrap_or(name);
        let name = name.strip_prefix("./").unwrap_or(name);
        (name == filename).then(|| hash.to_ascii_lowercase())
    })
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn checksum_matches(actual: &str, expected: &str) -> bool {
    is_sha256_hex(actual) && actual.eq_ignore_ascii_case(expected)
}

/// Write `contents` to a temp file beside `path`, then rename it into place,
/// so a failed write never leaves a truncated launcher behind.
fn write_file_atomic(path: &std::path::Path, contents: &str, mode: u32) -> Result<(), String> {
    use std::io::Write;
    let parent = path
        .parent()
        .ok_or_else(|| format!("could not find the folder for {}", path.display()))?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| format!("invalid file name: {}", path.display()))?;
    let tmp = parent.join(format!(".{name}.tmp-{}", std::process::id()));
    let result = (|| {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(mode);
        }
        #[cfg(not(unix))]
        let _ = mode;
        let mut file = options.open(&tmp)?;
        file.write_all(contents.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    result.map_err(|error| {
        let _ = std::fs::remove_file(&tmp);
        format!("could not write {}: {error}", path.display())
    })
}

fn launcher_script(appimage: &std::path::Path) -> String {
    let path = bash_double_quote_escape(&appimage.display().to_string());
    format!(
        r#"#!/usr/bin/env bash
# brook-cli: uninstall
set -euo pipefail
APPIMAGE="{path}"
: "${{WEBKIT_DISABLE_DMABUF_RENDERER:=1}}"
: "${{WEBKIT_DISABLE_COMPOSITING_MODE:=1}}"
export WEBKIT_DISABLE_DMABUF_RENDERER WEBKIT_DISABLE_COMPOSITING_MODE
for lib in /usr/lib/libwayland-client.so.0 /usr/lib64/libwayland-client.so.0; do
  if [ -f "$lib" ]; then
    export LD_PRELOAD="${{lib}}${{LD_PRELOAD:+:$LD_PRELOAD}}"
    break
  fi
done
# Uninstall removes a launcher beside the AppImage. This command lives in
# ~/.local/bin, so remove it once uninstall returns.
for arg in "$@"; do
  if [ "$arg" = "--uninstall" ]; then
    set +e
    "$APPIMAGE" "$@"
    status=$?
    set -e
    rm -f -- "$0"
    exit "$status"
  fi
done
exec "$APPIMAGE" "$@"
"#
    )
}

/// Escape a value for a bash double-quoted string.
fn bash_double_quote_escape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, '"' | '\\' | '$' | '`') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn schedule_old_appimage_removal(old: &std::path::Path) {
    let quoted = shell_single_quote(&old.display().to_string());
    let script = format!(
        "old={quoted}\nfor _ in $(seq 1 150); do\n  if rm -f -- \"$old\" 2>/dev/null; then exit 0; fi\n  sleep 0.2\ndone\n"
    );
    let _ = std::process::Command::new("setsid")
        .args(["bash", "-c", &script])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

fn shell_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn version_parts(tag: &str) -> Option<Vec<u64>> {
    let tag = tag.trim().trim_start_matches('v');
    if tag.is_empty() {
        return None;
    }
    let mut parts = Vec::new();
    for piece in tag.split('.') {
        if piece.is_empty() || piece.chars().any(|ch| !ch.is_ascii_digit()) {
            return None;
        }
        parts.push(piece.parse().ok()?);
    }
    Some(parts)
}

fn cmp_versions(current: &str, latest: &str) -> Option<std::cmp::Ordering> {
    let mut current = version_parts(current)?;
    let mut latest = version_parts(latest)?;
    let len = current.len().max(latest.len());
    current.resize(len, 0);
    latest.resize(len, 0);
    Some(current.cmp(&latest))
}

/// Remove the AppImage install: the bundle, the `brook` command, the desktop
/// entry, and the icon. The music folder stays. `clear_history` also removes
/// listening history and cached cover art.
fn uninstall(clear_history: bool) -> Result<(), String> {
    let appimage = std::env::var_os("APPIMAGE")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_file())
        .ok_or_else(|| {
            "this copy was not installed as an AppImage, so nothing was removed".to_string()
        })?;

    let mut failed = false;
    if let Some(launcher) = launcher_for(&appimage) {
        failed |= !remove_install_file(&launcher);
    }
    if let Some(data) = xdg_data_home() {
        failed |= !remove_install_file(&data.join("applications/brook.desktop"));
        failed |= !remove_install_file(&data.join("icons/hicolor/256x256/apps/brook.png"));
    }
    failed |= !remove_install_file(&appimage);
    if clear_history {
        if let Err(error) = clear_listening_history(None) {
            eprintln!("brook: {error}");
        }
    }
    if failed {
        return Err("uninstall did not remove every file".to_string());
    }
    println!("Brook uninstalled.");
    Ok(())
}

/// App data directory from `tauri.conf.json` identifier `dev.skyguy.brook`.
fn app_data_dir() -> Option<std::path::PathBuf> {
    xdg_data_home().map(|data| data.join("dev.skyguy.brook"))
}

/// Delete listening history and cached cover art. Tracks, likes, and playlists stay.
fn clear_listening_history(app: Option<&tauri::AppHandle>) -> Result<(), String> {
    let cleared = if let Some(state) = app.and_then(|app| app.try_state::<AppState>()) {
        let mut db = state
            .db
            .lock()
            .map_err(|_| "listening history database is busy".to_string())?;
        db.clear_listening_history()?;
        true
    } else {
        clear_listening_history_file()?
    };
    let covers_removed = remove_cover_cache()?;
    if cleared {
        println!("removed listening history");
    }
    if let Some(covers) = covers_removed {
        println!("removed {}", covers.display());
    }
    Ok(())
}

fn clear_listening_history_file() -> Result<bool, String> {
    let Some(dir) = app_data_dir() else {
        return Err("could not find the home directory".to_string());
    };
    let db_path = dir.join("brook.db");
    if !db_path.is_file() {
        return Ok(false);
    }
    let mut db = db::Database::open(&db_path)?;
    db.clear_listening_history()?;
    Ok(true)
}

fn remove_cover_cache() -> Result<Option<std::path::PathBuf>, String> {
    let Some(covers) = app_data_dir().map(|dir| dir.join("covers")) else {
        return Ok(None);
    };
    if !covers.exists() {
        return Ok(None);
    }
    std::fs::remove_dir_all(&covers)
        .map_err(|error| format!("could not remove {}: {error}", covers.display()))?;
    Ok(Some(covers))
}

fn launcher_for(appimage: &std::path::Path) -> Option<std::path::PathBuf> {
    launcher_candidates(appimage)
        .into_iter()
        .find(|launcher| launcher != appimage && launcher_text_matches(launcher, appimage))
}

/// The AppImage lives in `~/Applications`. The `brook` command is
/// `~/.local/bin/brook`, or a `brook` script beside the bundle.
fn launcher_candidates(appimage: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut paths = Vec::new();
    if let Some(parent) = appimage.parent() {
        paths.push(parent.join("brook"));
    }
    if let Some(home) = dirs::home_dir() {
        paths.push(home.join(".local/bin/brook"));
    }
    paths
}

fn launcher_text_matches(launcher: &std::path::Path, appimage: &std::path::Path) -> bool {
    let Ok(text) = std::fs::read_to_string(launcher) else {
        return false;
    };
    if text.contains(&appimage.display().to_string()) {
        return true;
    }
    let Some(recorded) = recorded_appimage(&text) else {
        return false;
    };
    let Some(running_name) = appimage.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let Some(recorded_name) = recorded.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    let Some(recorded_stem) = recorded_name.strip_suffix(".AppImage") else {
        return false;
    };
    running_name
        .strip_suffix(".AppImage")
        .is_some_and(|name| name.starts_with(&format!("{recorded_stem}_")))
}

fn recorded_appimage(text: &str) -> Option<std::path::PathBuf> {
    text.lines().find_map(|line| {
        let path = line.trim().strip_prefix("APPIMAGE=")?.trim_matches('"');
        (!path.is_empty()).then(|| std::path::PathBuf::from(path))
    })
}

fn xdg_data_home() -> Option<std::path::PathBuf> {
    xdg_data_home_from(std::env::var_os("XDG_DATA_HOME"), dirs::home_dir())
}

/// The XDG Base Directory spec says relative paths are invalid and must be
/// ignored, so an empty or relative `XDG_DATA_HOME` falls back to
/// `$HOME/.local/share`.
fn xdg_data_home_from(
    env: Option<std::ffi::OsString>,
    home: Option<std::path::PathBuf>,
) -> Option<std::path::PathBuf> {
    if let Some(path) = env.map(std::path::PathBuf::from) {
        if path.is_absolute() {
            return Some(path);
        }
    }
    home.map(|home| home.join(".local/share"))
}

/// `true` when the path is gone. A missing file counts as success.
fn remove_install_file(path: &std::path::Path) -> bool {
    match std::fs::remove_file(path) {
        Ok(()) => {
            println!("removed {}", path.display());
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Err(error) => {
            eprintln!("brook: could not remove {}: {error}", path.display());
            false
        }
    }
}

/// Smallest window the layout stays usable at: sidebar, track list and the
/// player bar all fit, and the narrow-width breakpoints still apply.
const MIN_WINDOW_WIDTH: f64 = 720.0;
const MIN_WINDOW_HEIGHT: f64 = 480.0;

fn create_main_window(app: &tauri::AppHandle) -> Result<(), String> {
    if app.get_webview_window("main").is_some() {
        return Ok(());
    }
    tauri::WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App("index.html".into()))
        .title("Brook")
        .inner_size(1280.0, 800.0)
        .min_inner_size(MIN_WINDOW_WIDTH, MIN_WINDOW_HEIGHT)
        .resizable(true)
        .build()
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn present_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        return;
    }
    if let Err(error) = create_main_window(app) {
        eprintln!("[brook] failed to open window: {error}");
    }
}

#[cfg(test)]
mod scanner_tests {
    use super::scanner::scan_files;

    fn temp_root(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "brook-scan-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn missing_root_is_an_error() {
        let root = temp_root("missing").join("not-mounted");
        let err = scan_files(&root).unwrap_err();
        assert!(err.contains("not found"), "{err}");
    }

    #[test]
    fn complete_walk_lists_audio_files() {
        let root = temp_root("ok");
        std::fs::create_dir_all(root.join("album")).unwrap();
        std::fs::write(root.join("album/b.flac"), b"x").unwrap();
        std::fs::write(root.join("a.mp3"), b"x").unwrap();
        std::fs::write(root.join("notes.txt"), b"x").unwrap();

        let walk = scan_files(&root).unwrap();
        assert!(walk.is_complete());
        let ids: Vec<_> = walk.files.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["a.mp3", "album/b.flac"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_subfolder_marks_walk_incomplete() {
        use std::os::unix::fs::PermissionsExt;

        let root = temp_root("denied");
        let locked = root.join("locked");
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::write(locked.join("hidden.flac"), b"x").unwrap();
        std::fs::write(root.join("a.flac"), b"x").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();

        // Root can read anything; skip cleanly when the permission bit did not stick.
        if std::fs::read_dir(&locked).is_ok() {
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
        let walk = scan_files(&root).unwrap();
        assert!(!walk.is_complete());
        assert_eq!(walk.files.len(), 1);
        assert!(walk.unreadable_dirs.iter().any(|path| path == &locked));
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn dangling_symlink_and_loop_do_not_fail_the_walk() {
        let root = temp_root("symlinks");
        std::fs::write(root.join("keep.flac"), b"x").unwrap();
        std::os::unix::fs::symlink("missing-target", root.join("dangling.flac")).unwrap();
        std::os::unix::fs::symlink("loop-b", root.join("loop-a")).unwrap();
        std::os::unix::fs::symlink("loop-a", root.join("loop-b")).unwrap();

        let walk = scan_files(&root).unwrap();
        assert!(walk.is_complete(), "{:?}", walk.first_error);
        assert!(walk.unreadable_dirs.is_empty());
        let ids: Vec<_> = walk.files.iter().map(|f| f.id.as_str()).collect();
        assert_eq!(ids, ["keep.flac"]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn unreadable_lost_found_is_recorded_without_hiding_other_files() {
        use std::os::unix::fs::PermissionsExt;

        let root = temp_root("lost-found");
        let lost = root.join("lost+found");
        std::fs::create_dir_all(&lost).unwrap();
        std::fs::write(lost.join("hidden.flac"), b"x").unwrap();
        std::fs::write(root.join("keep.flac"), b"x").unwrap();
        std::fs::set_permissions(&lost, std::fs::Permissions::from_mode(0o000)).unwrap();

        if std::fs::read_dir(&lost).is_ok() {
            std::fs::set_permissions(&lost, std::fs::Permissions::from_mode(0o755)).unwrap();
            let _ = std::fs::remove_dir_all(&root);
            return;
        }
        let walk = scan_files(&root).unwrap();
        assert_eq!(walk.files.len(), 1);
        assert_eq!(walk.files[0].id, "keep.flac");
        let prefixes = super::scanner::unreadable_prefixes(&root, &walk.unreadable_dirs);
        assert!(prefixes.iter().any(|prefix| prefix == "lost+found"));
        std::fs::set_permissions(&lost, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod tests {
    use super::launcher_for;

    #[test]
    fn launcher_is_the_sibling_script_that_points_at_the_appimage() {
        let dir = std::env::temp_dir().join(format!("brook-uninstall-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let appimage = dir.join("Brook_0.0.6_amd64.AppImage");
        std::fs::write(&appimage, b"appimage").unwrap();
        let launcher = dir.join("brook");
        std::fs::write(
            &launcher,
            format!(
                "#!/bin/bash\nAPPIMAGE=\"{}\"\nexec \"$APPIMAGE\" \"$@\"\n",
                appimage.display()
            ),
        )
        .unwrap();

        assert_eq!(launcher_for(&appimage), Some(launcher.clone()));
        assert_eq!(launcher_for(&dir.join("missing.AppImage")), None);

        let moved = dir.join("Brook_0.0.6_amd64_deadbeef.AppImage");
        std::fs::write(&moved, b"appimage").unwrap();
        std::fs::write(
            &launcher,
            "#!/bin/bash\n# brook-cli: uninstall\nAPPIMAGE=\"/tmp/not/Brook_0.0.6_amd64.AppImage\"\n",
        )
        .unwrap();
        assert_eq!(launcher_for(&moved), Some(launcher));
        assert_eq!(launcher_for(&dir.join("Other.AppImage")), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn system_command_drops_the_appimage_library_path() {
        let mut command = super::system_command("sh");
        command.args([
            "-c",
            r#"printf '%s:%s' "${LD_LIBRARY_PATH-unset}" "${LD_PRELOAD-unset}""#,
        ]);
        // The child inherits this process environment. env_remove must still
        // drop the AppImage path that was present when curl is started.
        std::env::set_var("LD_LIBRARY_PATH", "/from/appimage/usr/lib");
        std::env::set_var("LD_PRELOAD", "/usr/lib/libwayland-client.so.0");
        let output = command.output().unwrap();
        std::env::remove_var("LD_LIBRARY_PATH");
        std::env::remove_var("LD_PRELOAD");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8(output.stdout).unwrap(), "unset:unset");
    }

    #[test]
    fn update_compares_release_tags() {
        assert_eq!(
            super::cmp_versions("0.1.1", "v0.1.2"),
            Some(std::cmp::Ordering::Less)
        );
        assert_eq!(
            super::cmp_versions("0.1.2", "v0.1.2"),
            Some(std::cmp::Ordering::Equal)
        );
        assert_eq!(
            super::cmp_versions("0.1.2", "v0.1.1"),
            Some(std::cmp::Ordering::Greater)
        );
        assert!(super::cmp_versions("0.1.2", "latest").is_none());
    }

    #[test]
    fn update_picks_the_appimage_for_this_arch() {
        let assets = vec![
            super::GithubAsset {
                name: "SHA256SUMS".into(),
                browser_download_url: "https://example.invalid/sums".into(),
            },
            super::GithubAsset {
                name: "Brook_0.1.2_amd64.AppImage".into(),
                browser_download_url: "https://example.invalid/amd64".into(),
            },
            super::GithubAsset {
                name: "Brook_0.1.2_aarch64.AppImage".into(),
                browser_download_url: "https://example.invalid/arm".into(),
            },
        ];
        let asset = super::release_asset(&assets, "amd64").unwrap();
        assert_eq!(asset.name, "Brook_0.1.2_amd64.AppImage");
        assert!(super::release_asset(&assets, "armv7").is_err());
    }

    #[test]
    fn launcher_script_points_at_the_new_appimage() {
        let script = super::launcher_script(std::path::Path::new(
            "/tmp/Applications/Brook_0.1.2_amd64.AppImage",
        ));
        assert!(script.contains("APPIMAGE=\"/tmp/Applications/Brook_0.1.2_amd64.AppImage\""));
        assert!(script.contains("brook-cli: uninstall"));
        assert!(script.contains("--uninstall"));
    }

    #[test]
    fn launcher_script_escapes_shell_metacharacters_in_the_path() {
        let script = super::launcher_script(std::path::Path::new(
            "/tmp/a \"b\" $(touch x) `id` \\/Brook_0.1.2_amd64.AppImage",
        ));
        assert!(script.contains(
            r#"APPIMAGE="/tmp/a \"b\" \$(touch x) \`id\` \\/Brook_0.1.2_amd64.AppImage""#
        ));
    }

    const HASH_A: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    const HASH_B: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

    #[test]
    fn checksum_for_matches_the_bare_file_name() {
        let sums = format!(
            "{HASH_B}  Brook_0.1.4_aarch64.AppImage\n{HASH_A}  Brook_0.1.4_amd64.AppImage\n"
        );
        assert_eq!(
            super::checksum_for(&sums, "Brook_0.1.4_amd64.AppImage").as_deref(),
            Some(HASH_A)
        );
    }

    #[test]
    fn checksum_for_strips_a_leading_dot_slash_and_binary_marker() {
        let sums = format!("{HASH_A}  ./Brook_0.1.4_amd64.AppImage\n");
        assert_eq!(
            super::checksum_for(&sums, "Brook_0.1.4_amd64.AppImage").as_deref(),
            Some(HASH_A)
        );
        let sums = format!("{HASH_A} *./Brook_0.1.4_amd64.AppImage\n");
        assert_eq!(
            super::checksum_for(&sums, "Brook_0.1.4_amd64.AppImage").as_deref(),
            Some(HASH_A)
        );
    }

    #[test]
    fn checksum_for_lowercases_the_hash() {
        let sums = format!("{}  Brook_0.1.4_amd64.AppImage\n", HASH_A.to_uppercase());
        assert_eq!(
            super::checksum_for(&sums, "Brook_0.1.4_amd64.AppImage").as_deref(),
            Some(HASH_A)
        );
    }

    #[test]
    fn checksum_for_reports_a_missing_entry() {
        let sums = format!("{HASH_A}  Brook_0.1.3_amd64.AppImage\n");
        assert!(super::checksum_for(&sums, "Brook_0.1.4_amd64.AppImage").is_none());
        assert!(super::checksum_for("", "Brook_0.1.4_amd64.AppImage").is_none());
        // A different directory is not the same file.
        let sums = format!("{HASH_A}  dist/Brook_0.1.4_amd64.AppImage\n");
        assert!(super::checksum_for(&sums, "Brook_0.1.4_amd64.AppImage").is_none());
    }

    #[test]
    fn checksum_for_skips_malformed_lines() {
        let sums = format!(
            "garbage\nnothex  Brook_0.1.4_amd64.AppImage\n{}  Brook_0.1.4_amd64.AppImage\n{HASH_A}  Brook_0.1.4_amd64.AppImage extra\n{HASH_B}  Brook_0.1.4_amd64.AppImage\n",
            &HASH_A[..63]
        );
        assert_eq!(
            super::checksum_for(&sums, "Brook_0.1.4_amd64.AppImage").as_deref(),
            Some(HASH_B)
        );
    }

    #[test]
    fn checksum_matches_rejects_a_mismatch() {
        assert!(super::checksum_matches(HASH_A, HASH_A));
        assert!(super::checksum_matches(&HASH_A.to_uppercase(), HASH_A));
        assert!(!super::checksum_matches(HASH_B, HASH_A));
        assert!(!super::checksum_matches("", HASH_A));
    }

    #[test]
    fn xdg_data_home_ignores_relative_and_empty_values() {
        let home = Some(std::path::PathBuf::from("/home/u"));
        let fallback = Some(std::path::PathBuf::from("/home/u/.local/share"));
        assert_eq!(
            super::xdg_data_home_from(Some("/data".into()), home.clone()),
            Some(std::path::PathBuf::from("/data"))
        );
        assert_eq!(
            super::xdg_data_home_from(Some("relative/share".into()), home.clone()),
            fallback
        );
        assert_eq!(
            super::xdg_data_home_from(Some("".into()), home.clone()),
            fallback
        );
        assert_eq!(super::xdg_data_home_from(None, home.clone()), fallback);
        assert_eq!(super::xdg_data_home_from(Some("rel".into()), None), None);
    }

    #[test]
    fn write_file_atomic_replaces_the_file_and_leaves_no_temp() {
        let dir = std::env::temp_dir().join(format!("brook-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("brook");
        std::fs::write(&path, "old").unwrap();
        super::write_file_atomic(&path, "new", 0o755).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
        }
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name() != "brook")
            .collect();
        assert!(leftovers.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
