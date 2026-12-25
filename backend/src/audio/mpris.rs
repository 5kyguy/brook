//! MPRIS (Media Player Remote Interfacing Specification) bridge.
//!
//! Linux only. Registers a `brook` player on the session D-Bus so media keys,
//! `playerctl`, and Waybar widgets can observe and control playback.
//!
//! The player thread owns a current-thread tokio runtime with a `LocalSet`
//! (`mpris_server::Player` is not `Send`). It receives [`MprisUpdate`]s from
//! the app and pushes them to D-Bus. Incoming D-Bus commands call the audio
//! engine directly, or the playback session when the command needs the queue
//! (next, previous, shuffle, repeat, and play-from-stopped).

#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use mpris_server::{Metadata, PlaybackStatus, Player, Time, TrackId};
use tauri::{AppHandle, Listener, Manager};
use tokio::sync::mpsc;

use crate::models::{PlaybackStatus as BrookStatus, Track};
use crate::state::AppState;

pub use mpris_server::LoopStatus;

#[derive(Debug, Clone)]
pub enum MprisUpdate {
    Metadata {
        title: String,
        artist: String,
        album: String,
        duration_us: i64,
        art_url: String,
        track_path: String,
    },
    Status(PlaybackStatus),
    Volume(f64),
    Position(std::time::Duration),
    Shuffle(bool),
    Loop(LoopStatus),
}

/// Shared handle held by [`AppState`] so commands can push control changes.
#[derive(Clone)]
pub struct MprisHandle {
    tx: mpsc::UnboundedSender<MprisUpdate>,
}

impl MprisHandle {
    pub fn push(&self, update: MprisUpdate) {
        let _ = self.tx.send(update);
    }
}

/// Launch the MPRIS player and wire Tauri events → D-Bus updates.
///
/// Returns a handle that can push control updates (shuffle/loop) to the player.
pub fn launch(app: AppHandle, covers_dir: PathBuf) -> MprisHandle {
    let (tx, rx) = mpsc::unbounded_channel::<MprisUpdate>();

    spawn_player_thread(app.clone(), rx);

    // Forward Tauri playback events to D-Bus updates.
    forward_events(app, covers_dir, tx.clone());

    MprisHandle { tx }
}

fn spawn_player_thread(app: AppHandle, mut rx: mpsc::UnboundedReceiver<MprisUpdate>) {
    std::thread::Builder::new()
        .name("brook-mpris".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    eprintln!("[brook-mpris] runtime build failed: {e}");
                    return;
                }
            };

            let local = tokio::task::LocalSet::new();
            local.block_on(&rt, async move {
                let player = match Player::builder("brook")
                    .identity("Brook")
                    .can_play(true)
                    .can_pause(true)
                    .can_go_next(true)
                    .can_go_previous(true)
                    .can_seek(true)
                    .can_control(true)
                    .build()
                    .await
                {
                    Ok(p) => p,
                    Err(e) => {
                        eprintln!("[brook-mpris] failed to register on D-Bus: {e}");
                        return;
                    }
                };

                register_callbacks(&player, app);

                // Run the player's D-Bus loop in parallel with the update loop.
                tokio::task::spawn_local(player.run());

                while let Some(update) = rx.recv().await {
                    apply_update(&player, update).await;
                }
            });
        })
        .expect("failed to spawn mpris thread");
}

fn register_callbacks(player: &Player, app: AppHandle) {
    player.connect_play({
        let app = app.clone();
        move |_| {
            transport_play(&app, false);
        }
    });

    player.connect_pause({
        let app = app.clone();
        move |_| {
            let _ = app.state::<AppState>().audio.pause();
        }
    });

    player.connect_play_pause({
        let app = app.clone();
        move |_| {
            transport_play(&app, true);
        }
    });

    player.connect_next({
        let app = app.clone();
        move |_| {
            let _ = crate::session::go_next(&app);
        }
    });

    player.connect_previous({
        let app = app.clone();
        move |_| {
            let _ = crate::session::go_previous(&app);
        }
    });

    player.connect_stop({
        let app = app.clone();
        move |_| {
            let _ = app.state::<AppState>().audio.stop();
        }
    });

    player.connect_set_volume({
        let app = app.clone();
        move |_, v| {
            let _ = app.state::<AppState>().audio.set_volume(v as f32);
        }
    });

    player.connect_set_position({
        let app = app.clone();
        move |_, _track_id, pos| {
            let secs = pos.as_micros() as f64 / 1_000_000.0;
            let _ = app.state::<AppState>().audio.seek(secs);
        }
    });

    player.connect_seek({
        let app = app.clone();
        move |_, offset| {
            let secs = offset.as_micros() as f64 / 1_000_000.0;
            let state = app.state::<AppState>();
            let cur = state.audio.state();
            let target = (cur.position_secs + secs).max(0.0).min(cur.duration_secs);
            let _ = state.audio.seek(target);
        }
    });

    player.connect_set_shuffle({
        let app = app.clone();
        move |_, shuffle| {
            let _ = crate::session::set_shuffle(&app, shuffle);
        }
    });

    player.connect_set_loop_status({
        let app = app.clone();
        move |_, status| {
            let _ = crate::session::set_repeat(
                &app,
                crate::models::RepeatMode::parse(loop_status_to_str(status)),
            );
        }
    });
}

fn transport_play(app: &AppHandle, toggle_if_playing: bool) {
    let status = app.state::<AppState>().audio.state().status;
    match status {
        BrookStatus::Playing if toggle_if_playing => {
            let _ = app.state::<AppState>().audio.pause();
        }
        BrookStatus::Playing => {}
        BrookStatus::Paused => {
            let _ = app.state::<AppState>().audio.resume();
        }
        BrookStatus::Stopped => {
            let _ = crate::session::play_current(app);
        }
    }
}

async fn apply_update(player: &Player, update: MprisUpdate) {
    match update {
        MprisUpdate::Metadata {
            title,
            artist,
            album,
            duration_us,
            art_url,
            track_path,
        } => {
            let mut builder = Metadata::builder()
                .title(title)
                .artist([artist])
                .album(album)
                .length(Time::from_micros(duration_us));
            if let Ok(track_id) = TrackId::try_from(track_path) {
                builder = builder.trackid(track_id);
            }
            if !art_url.is_empty() {
                builder = builder.art_url(art_url);
            }
            let _ = player.set_metadata(builder.build()).await;
        }
        MprisUpdate::Status(s) => {
            let _ = player.set_playback_status(s).await;
        }
        MprisUpdate::Volume(v) => {
            let _ = player.set_volume(v).await;
        }
        MprisUpdate::Position(d) => {
            let time = Time::from_micros(d.as_micros() as i64);
            player.set_position(time);
            let _ = player.seeked(time).await;
        }
        MprisUpdate::Shuffle(s) => {
            let _ = player.set_shuffle(s).await;
        }
        MprisUpdate::Loop(l) => {
            let _ = player.set_loop_status(l).await;
        }
    }
}

fn loop_status_to_str(l: LoopStatus) -> &'static str {
    match l {
        LoopStatus::None => "none",
        LoopStatus::Track => "one",
        LoopStatus::Playlist => "all",
    }
}

fn forward_events(app: AppHandle, covers_dir: PathBuf, tx: mpsc::UnboundedSender<MprisUpdate>) {
    let tx_meta = tx.clone();
    let covers = covers_dir.clone();
    let track_generation = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(1));
    let on_track = move |event: &tauri::Event| {
        let Some(track) = track_from_playback_event(event.payload()) else {
            return;
        };
        let title = track.title.clone().unwrap_or_else(|| "Unknown".to_string());
        let artist = track
            .artist
            .clone()
            .unwrap_or_else(|| "Unknown artist".to_string());
        let album = track.album.clone().unwrap_or_default();
        let duration_us = (track.duration_secs.unwrap_or(0.0) * 1_000_000.0) as i64;
        let art_url = cover_url_for(&covers, &track.id);
        let generation = track_generation.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let _ = tx_meta.send(MprisUpdate::Metadata {
            title,
            artist,
            album,
            duration_us,
            art_url,
            track_path: format!("/dev/skyguy/brook/track/{generation}"),
        });
    };
    // Manual play_track emits track-changed; the gapless engine path emits
    // playback:advanced. Both carry the new Track and must refresh MPRIS
    // metadata, so the desktop controls show the now-playing track.
    let _ = app.listen("playback:track-changed", {
        let on_track = on_track.clone();
        move |event| on_track(&event)
    });
    let _ = app.listen("playback:advanced", {
        let on_track = on_track.clone();
        move |event| on_track(&event)
    });

    let tx_state = tx.clone();
    let _ = app.listen("playback:state", move |event| {
        let Ok(payload) =
            serde_json::from_str::<crate::models::PlaybackStatePayload>(event.payload())
        else {
            return;
        };
        let _ = tx_state.send(MprisUpdate::Status(map_status(payload.status)));
    });

    // Throttle position updates to ~1 second for D-Bus. A jump backward (new
    // track or a seek) is sent immediately so clients do not keep the old spot.
    let tx_pos = tx.clone();
    let last = std::sync::Arc::new(Mutex::new((
        std::time::Instant::now() - std::time::Duration::from_secs(1),
        f64::MAX,
    )));
    let app_for_volume = app.clone();
    let _ = app.listen("playback:position", move |event| {
        let Ok(payload) =
            serde_json::from_str::<crate::models::PlaybackPositionPayload>(event.payload())
        else {
            return;
        };
        let position_secs = payload.position_secs.max(0.0);
        let now = std::time::Instant::now();
        let should_emit = {
            let mut guard = last.lock().expect("mpris throttle lock");
            let (ref mut instant, ref mut prev) = *guard;
            let jumped_back = position_secs + 1.0 < *prev;
            if instant.elapsed() >= std::time::Duration::from_secs(1) || jumped_back {
                *instant = now;
                *prev = position_secs;
                true
            } else {
                false
            }
        };
        if !should_emit {
            return;
        }
        let Some(pos) = position_duration(position_secs) else {
            return;
        };
        let _ = tx_pos.send(MprisUpdate::Position(pos));
        // Also push the current volume so playerctl's volume reflects reality.
        let state = app_for_volume.state::<AppState>();
        let vol = state.audio.state().volume as f64;
        let _ = tx_pos.send(MprisUpdate::Volume(vol));
    });
}

/// A playback position as a `Duration`. NaN, infinite, and out-of-range
/// values return `None` instead of panicking. Negative values clamp to zero.
fn position_duration(secs: f64) -> Option<std::time::Duration> {
    if secs.is_nan() {
        return None;
    }
    std::time::Duration::try_from_secs_f64(secs.max(0.0)).ok()
}

fn track_from_playback_event(payload: &str) -> Option<Track> {
    if let Ok(track) = serde_json::from_str::<Track>(payload) {
        return Some(track);
    }
    serde_json::from_str::<crate::models::PlaybackAdvancedPayload>(payload)
        .ok()
        .map(|payload| payload.track)
}

fn map_status(status: BrookStatus) -> PlaybackStatus {
    match status {
        BrookStatus::Playing => PlaybackStatus::Playing,
        BrookStatus::Paused => PlaybackStatus::Paused,
        BrookStatus::Stopped => PlaybackStatus::Stopped,
    }
}

/// Resolve a `file://` URL for the cached cover of `track_id`, if any.
fn cover_url_for(covers_dir: &Path, track_id: &str) -> String {
    let key = track_id.replace('/', "__");
    for ext in ["jpg", "jpeg", "png", "webp"] {
        let path = covers_dir.join(format!("{key}.{ext}"));
        if path.is_file() {
            if let Ok(url) = path_to_file_url(&path) {
                return url;
            }
        }
    }
    String::new()
}

fn path_to_file_url(path: &std::path::Path) -> Result<String, ()> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::fs::canonicalize(path).map_err(|_| ())?
    };
    let mut s = String::from("file://");
    for &b in abs.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-') {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    Ok(s)
}

#[cfg(test)]
mod position_tests {
    use super::position_duration;
    use std::time::Duration;

    #[test]
    fn position_duration_converts_finite_seconds() {
        assert_eq!(position_duration(0.0), Some(Duration::ZERO));
        assert_eq!(position_duration(1.5), Some(Duration::from_millis(1500)));
    }

    #[test]
    fn position_duration_clamps_negative_to_zero() {
        assert_eq!(position_duration(-3.0), Some(Duration::ZERO));
        assert_eq!(position_duration(f64::NEG_INFINITY), Some(Duration::ZERO));
    }

    #[test]
    fn position_duration_rejects_values_that_would_panic() {
        assert_eq!(position_duration(f64::NAN), None);
        assert_eq!(position_duration(f64::INFINITY), None);
        assert_eq!(position_duration(f64::MAX), None);
    }
}
