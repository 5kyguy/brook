use std::path::{Path, PathBuf};

use tauri::ipc::Response;
use tauri::{AppHandle, Manager, State};

use crate::cover_art;
use crate::library_scan;
use crate::models::{LibraryFacets, Track, TrackFilter};
use crate::paths;
use crate::state::AppState;

/// Run `task` on the blocking thread pool. Sync Tauri commands run on the
/// main thread, so a slow SQLite query or cover decode there freezes the UI;
/// these commands hop off it and only touch `AppState` from the worker.
async fn run_blocking<T, F>(app: AppHandle, task: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&AppState) -> Result<T, String> + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(move || task(app.state::<AppState>().inner()))
        .await
        .map_err(|e| format!("Background task failed: {e}"))?
}

fn resolve_music_root(state: &State<'_, AppState>) -> Result<PathBuf, String> {
    let db = state.db.lock().map_err(|e| e.to_string())?;
    paths::resolve_music_root(&db)
}

#[tauri::command]
pub fn get_music_root(state: State<'_, AppState>) -> Result<String, String> {
    Ok(resolve_music_root(&state)?.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn pick_music_folder() -> Result<Option<String>, String> {
    let folder = rfd::FileDialog::new()
        .set_title("Choose your music folder")
        .pick_folder();
    Ok(folder.map(|path| path.to_string_lossy().into_owned()))
}

#[tauri::command]
pub fn set_music_root(state: State<'_, AppState>, path: String) -> Result<String, String> {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return Err("Music folder path cannot be empty".into());
    }
    let dir = PathBuf::from(trimmed);
    if !dir.is_dir() {
        return Err(format!("Not a folder: {trimmed}"));
    }
    let canonical = dir
        .canonicalize()
        .map_err(|e| format!("Invalid folder: {e}"))?;
    apply_music_root(&state, canonical)
}

fn apply_music_root(state: &State<'_, AppState>, path: PathBuf) -> Result<String, String> {
    if !path.is_dir() {
        return Err(format!("Not a folder: {}", path.display()));
    }
    let path_str = path.to_string_lossy().into_owned();
    let mut db = state.db.lock().map_err(|e| e.to_string())?;
    db.set_setting("music_root", &path_str)?;
    db.reset_library_tracks()?;
    Ok(path_str)
}

#[tauri::command]
pub fn start_library_scan(
    app: AppHandle,
    state: State<'_, AppState>,
    allow_large_drop: Option<bool>,
) -> Result<(), String> {
    library_scan::spawn_background_scan(app, state.inner(), allow_large_drop.unwrap_or(false));
    Ok(())
}

#[tauri::command]
pub async fn get_library_facets(app: AppHandle) -> Result<LibraryFacets, String> {
    run_blocking(app, |state| {
        let db = state.db.lock().map_err(|e| e.to_string())?;
        db.get_library_facets()
    })
    .await
}

#[tauri::command]
pub async fn get_tracks(app: AppHandle, filter: Option<TrackFilter>) -> Result<Vec<Track>, String> {
    run_blocking(app, move |state| {
        let db = state.db.lock().map_err(|e| e.to_string())?;
        db.get_tracks(filter.as_ref())
    })
    .await
}

#[tauri::command]
pub async fn get_tracks_page(
    app: AppHandle,
    filter: Option<TrackFilter>,
) -> Result<crate::models::TracksPage, String> {
    run_blocking(app, move |state| {
        let db = state.db.lock().map_err(|e| e.to_string())?;
        let filter = filter.unwrap_or_default();
        let total = db.get_tracks_count(Some(&filter))?;
        let tracks = db.get_tracks(Some(&filter))?;
        let limit = filter.limit.unwrap_or(0).max(0) as usize;
        let offset = filter.offset.unwrap_or(0).max(0) as usize;
        Ok(crate::models::TracksPage {
            tracks,
            total,
            offset,
            limit,
        })
    })
    .await
}

#[tauri::command]
pub async fn get_tracks_count(
    app: AppHandle,
    filter: Option<TrackFilter>,
) -> Result<usize, String> {
    run_blocking(app, move |state| {
        let db = state.db.lock().map_err(|e| e.to_string())?;
        db.get_tracks_count(filter.as_ref())
    })
    .await
}

#[tauri::command]
pub async fn get_track(app: AppHandle, id: String) -> Result<Track, String> {
    run_blocking(app, move |state| {
        let db = state.db.lock().map_err(|e| e.to_string())?;
        db.get_track(&id)
    })
    .await
}

/// Look up a track's file path. The db guard is dropped on return, so cover
/// extraction, resizing and cache writes never run under the db lock.
fn track_audio_path(state: &AppState, id: &str) -> Result<String, String> {
    let db = state.db.lock().map_err(|e| e.to_string())?;
    Ok(db.get_track_row(id)?.absolute_path)
}

/// Full-resolution cover as raw bytes (empty when the track has none). Raw
/// IPC bytes avoid serialising every byte as a JSON number; the frontend
/// sniffs the MIME type from the magic bytes.
#[tauri::command]
pub async fn get_album_art(app: AppHandle, id: String) -> Result<Response, String> {
    let bytes = run_blocking(app, move |state| {
        let path = track_audio_path(state, &id)?;
        let art = cover_art::get_cover(&state.covers_dir, Path::new(&path), &id)?;
        Ok(art.map(|art| art.data).unwrap_or_default())
    })
    .await?;
    Ok(Response::new(bytes))
}

/// Small JPEG list thumbnail as raw bytes (empty when the track has none).
#[tauri::command]
pub async fn get_album_art_thumb(app: AppHandle, id: String) -> Result<Response, String> {
    let bytes = run_blocking(app, move |state| {
        let path = track_audio_path(state, &id)?;
        let art = cover_art::get_cover_thumb(&state.covers_dir, Path::new(&path), &id)?;
        Ok(art.map(|art| art.data).unwrap_or_default())
    })
    .await?;
    Ok(Response::new(bytes))
}

/// Resolve list thumbnails for many track ids in one IPC round-trip. Rows are
/// read under the db lock in one pass, then thumbnails are generated without
/// the lock so a slow first-request resize does not block other commands.
///
/// The response is binary: for each requested id, in order, a little-endian
/// `u32` byte length followed by that many JPEG bytes (length 0 = no cover).
#[tauri::command]
pub async fn get_album_art_batch(app: AppHandle, ids: Vec<String>) -> Result<Response, String> {
    let body = run_blocking(app, move |state| {
        use std::collections::HashMap;

        let paths: HashMap<String, String> = {
            let db = state.db.lock().map_err(|e| e.to_string())?;
            let mut map = HashMap::with_capacity(ids.len());
            for id in &ids {
                if let Ok(row) = db.get_track_row(id) {
                    map.insert(id.clone(), row.absolute_path);
                }
            }
            map
        };

        let thumbs = ids.iter().map(|id| {
            paths
                .get(id)
                .and_then(|path| {
                    cover_art::get_cover_thumb(&state.covers_dir, Path::new(path), id).ok()
                })
                .flatten()
                .map(|art| art.data)
        });
        Ok(encode_cover_batch(thumbs))
    })
    .await?;
    Ok(Response::new(body))
}

/// Frame each cover as `u32` little-endian length + bytes. A missing cover,
/// or one too large for the length prefix, is written as length 0.
fn encode_cover_batch(items: impl Iterator<Item = Option<Vec<u8>>>) -> Vec<u8> {
    let mut out = Vec::new();
    for item in items {
        let data = item.unwrap_or_default();
        match u32::try_from(data.len()) {
            Ok(len) => {
                out.extend_from_slice(&len.to_le_bytes());
                out.extend_from_slice(&data);
            }
            Err(_) => out.extend_from_slice(&0u32.to_le_bytes()),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::encode_cover_batch;

    #[test]
    fn cover_batch_frames_each_item_in_order() {
        let body = encode_cover_batch(
            vec![
                Some(vec![0xFF, 0xD8]),
                None,
                Some(Vec::new()),
                Some(vec![7]),
            ]
            .into_iter(),
        );
        assert_eq!(
            body,
            vec![2, 0, 0, 0, 0xFF, 0xD8, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 7]
        );
    }

    #[test]
    fn cover_batch_of_nothing_is_empty() {
        assert!(encode_cover_batch(std::iter::empty()).is_empty());
    }
}
