pub mod charts;
mod dates;
pub mod stats;

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OpenFlags};
use uuid::Uuid;

use crate::metadata::TrackMetadata;
use crate::models::{
    LibraryFacets, Playlist, PlaylistKind, SmartPlaylistConfig, Track, TrackFilter,
};
use crate::scanner::ScannedFile;

/// Libraries smaller than this skip the steep-drop guard.
pub const STEEP_DROP_MIN_TRACKS: usize = 10;

/// Why a scan kept unseen tracks available instead of marking them missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PruneRefusal {
    /// The walk returned no audio files (empty folder or unmounted drive).
    EmptyWalk,
    /// More than half of a library of at least [`STEEP_DROP_MIN_TRACKS`]
    /// tracks disappeared in one scan.
    SteepDrop,
}

/// True when `id` is exactly `prefix` or lives under `prefix/`.
/// `/music/a` does not match `/music/ab`.
pub fn track_id_under_prefix(id: &str, prefix: &str) -> bool {
    if prefix.is_empty() {
        return true;
    }
    id == prefix
        || id
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Result of [`Database::reconcile_seen_tracks`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReconcileOutcome {
    /// Distinct ids the scan saw.
    pub seen: usize,
    /// Available (`missing = 0`) tracks before marking.
    pub active_before: usize,
    /// Available tracks the scan did not see.
    pub unseen: usize,
    /// Missing tracks that came back.
    pub restored: usize,
    /// Tracks newly marked missing (0 when refused).
    pub marked_missing: usize,
    /// Unseen active tracks kept because they sit under an unreadable path.
    pub protected: usize,
    pub refused: Option<PruneRefusal>,
}

/// Decide whether marking `unseen` of `active_before` tracks missing is safe.
/// `unseen` here is the count that would actually be marked, after protecting
/// tracks under unreadable directories.
pub fn prune_refusal(
    seen: usize,
    active_before: usize,
    unseen: usize,
    allow_large_drop: bool,
) -> Option<PruneRefusal> {
    if unseen == 0 {
        return None;
    }
    if seen == 0 {
        return Some(PruneRefusal::EmptyWalk);
    }
    if !allow_large_drop
        && active_before >= STEEP_DROP_MIN_TRACKS
        && unseen.saturating_mul(2) > active_before
    {
        return Some(PruneRefusal::SteepDrop);
    }
    None
}

#[derive(Debug, Clone)]
pub struct TrackRow {
    pub id: String,
    pub relative_path: String,
    pub absolute_path: String,
    pub extension: String,
    pub file_size: u64,
    pub modified_ms: i128,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i32>,
    pub duration_secs: Option<f64>,
    pub has_lrc: bool,
    pub lrc_path: Option<String>,
    pub embedded_lyrics: Option<String>,
    /// ReplayGain track gain in dB (negative usually reduces volume).
    pub replay_gain_track_db: Option<f64>,
    /// ReplayGain track peak (0..1) used to clamp the gain to avoid clipping.
    pub replay_gain_track_peak: Option<f64>,
}

pub struct Database {
    conn: Connection,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self, String> {
        let conn = Connection::open(path).map_err(|e| e.to_string())?;
        conn.execute_batch("PRAGMA foreign_keys = ON;")
            .map_err(|e| e.to_string())?;
        let db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    /// Read a database another process may be writing. Does not migrate.
    pub fn open_readonly(path: &Path) -> Result<Self, String> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|e| e.to_string())?;
        conn.busy_timeout(std::time::Duration::from_secs(3))
            .map_err(|e| e.to_string())?;
        conn.execute_batch("PRAGMA query_only = ON;")
            .map_err(|e| e.to_string())?;
        Ok(Self { conn })
    }

    fn migrate(&self) -> Result<(), String> {
        let sql = include_str!("../../migrations/001_init.sql");
        self.conn.execute_batch(sql).map_err(|e| e.to_string())?;
        self.migrate_stats_charts()?;
        self.migrate_track_genre()?;
        self.migrate_smart_playlists()?;
        self.migrate_track_availability()
    }

    /// Soft-delete columns for tracks whose file was not found by a scan.
    /// Missing rows stay in `tracks` so `favorites`, `playlist_tracks`,
    /// `play_history` and `listening_stats` keep valid foreign keys, and come
    /// back as soon as a later scan sees the file again.
    fn migrate_track_availability(&self) -> Result<(), String> {
        if !self.tracks_has_column("missing")? {
            self.conn
                .execute(
                    "ALTER TABLE tracks ADD COLUMN missing INTEGER NOT NULL DEFAULT 0",
                    [],
                )
                .map_err(|e| e.to_string())?;
        }
        if !self.tracks_has_column("missing_since")? {
            self.conn
                .execute("ALTER TABLE tracks ADD COLUMN missing_since INTEGER", [])
                .map_err(|e| e.to_string())?;
        }
        self.conn
            .execute_batch(
                "DROP INDEX IF EXISTS idx_tracks_missing;
                 CREATE INDEX IF NOT EXISTS idx_tracks_missing ON tracks(missing) WHERE missing != 0;",
            )
            .map_err(|e| e.to_string())
    }

    fn migrate_smart_playlists(&self) -> Result<(), String> {
        self.conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS smart_playlist_rules (
                    playlist_id TEXT PRIMARY KEY REFERENCES playlists(id) ON DELETE CASCADE,
                    config     TEXT NOT NULL
                );",
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    fn migrate_track_genre(&self) -> Result<(), String> {
        if !self.tracks_has_column("genre")? {
            self.conn
                .execute("ALTER TABLE tracks ADD COLUMN genre TEXT", [])
                .map_err(|e| e.to_string())?;
        }
        self.migrate_replaygain()
    }

    fn tracks_has_column(&self, name: &str) -> Result<bool, String> {
        let mut stmt = self
            .conn
            .prepare("PRAGMA table_info(tracks)")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| e.to_string())?;
        for col in rows.flatten() {
            if col == name {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn migrate_replaygain(&self) -> Result<(), String> {
        if !self.tracks_has_column("replay_gain_track_db")? {
            self.conn
                .execute(
                    "ALTER TABLE tracks ADD COLUMN replay_gain_track_db REAL",
                    [],
                )
                .map_err(|e| e.to_string())?;
        }
        if !self.tracks_has_column("replay_gain_track_peak")? {
            self.conn
                .execute(
                    "ALTER TABLE tracks ADD COLUMN replay_gain_track_peak REAL",
                    [],
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn migrate_stats_charts(&self) -> Result<(), String> {
        self.conn
            .execute_batch(
                "CREATE INDEX IF NOT EXISTS idx_play_history_played_at ON play_history(played_at);
                 CREATE INDEX IF NOT EXISTS idx_play_history_track_id ON play_history(track_id);",
            )
            .map_err(|e| e.to_string())?;

        let has_kind = self.playlists_has_kind_column()?;
        if !has_kind {
            self.conn
                .execute(
                    "ALTER TABLE playlists ADD COLUMN kind TEXT NOT NULL DEFAULT 'user'",
                    [],
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn playlists_has_kind_column(&self) -> Result<bool, String> {
        let mut stmt = self
            .conn
            .prepare("PRAGMA table_info(playlists)")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|e| e.to_string())?;
        for name in rows.flatten() {
            if name == "kind" {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT value FROM app_settings WHERE key = ?1")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query(params![key]).map_err(|e| e.to_string())?;
        if let Some(row) = rows.next().map_err(|e| e.to_string())? {
            Ok(Some(row.get(0).map_err(|e| e.to_string())?))
        } else {
            Ok(None)
        }
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Last-saved playback position for resume-on-launch.
    pub fn get_resume_state(&self) -> Result<Option<crate::models::ResumeState>, String> {
        match self.get_setting("resume_state")? {
            Some(json) => serde_json::from_str(&json)
                .map(Some)
                .map_err(|e| format!("Failed to parse resume state: {e}")),
            None => Ok(None),
        }
    }

    pub fn set_resume_state(&self, state: &crate::models::ResumeState) -> Result<(), String> {
        let json = serde_json::to_string(state).map_err(|e| e.to_string())?;
        self.set_setting("resume_state", &json)
    }

    pub fn get_scan_fingerprints(
        &self,
    ) -> Result<std::collections::HashMap<String, (i64, i64)>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, modified_ms, file_size FROM tracks")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut map = std::collections::HashMap::new();
        for row in rows {
            let (id, mtime, size) = row.map_err(|e| e.to_string())?;
            map.insert(id, (mtime, size));
        }
        Ok(map)
    }

    /// Reconcile the tracks table with the ids one scan saw on disk.
    ///
    /// Seen ids go into a temp table (no bound-parameter limit), previously
    /// missing tracks that are back get restored, and unseen available tracks
    /// are marked `missing` instead of deleted. Tracks under `unreadable_prefixes`
    /// stay available. Marking is skipped when the walk found nothing or the
    /// drop looks like a mass disappearance (see [`prune_refusal`]); restores
    /// always apply. `allow_large_drop` skips the steep-drop refusal.
    pub fn reconcile_seen_tracks(
        &mut self,
        seen_ids: &[String],
        unreadable_prefixes: &[String],
        allow_large_drop: bool,
    ) -> Result<ReconcileOutcome, String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        tx.execute_batch(
            "CREATE TEMP TABLE IF NOT EXISTS scan_seen_ids (id TEXT PRIMARY KEY) WITHOUT ROWID;
             DELETE FROM scan_seen_ids;
             CREATE TEMP TABLE IF NOT EXISTS scan_protected_prefixes (prefix TEXT PRIMARY KEY) WITHOUT ROWID;
             DELETE FROM scan_protected_prefixes;",
        )
        .map_err(|e| e.to_string())?;
        {
            let mut insert = tx
                .prepare("INSERT OR IGNORE INTO scan_seen_ids (id) VALUES (?1)")
                .map_err(|e| e.to_string())?;
            for id in seen_ids {
                insert.execute(params![id]).map_err(|e| e.to_string())?;
            }
        }
        {
            let mut insert = tx
                .prepare("INSERT OR IGNORE INTO scan_protected_prefixes (prefix) VALUES (?1)")
                .map_err(|e| e.to_string())?;
            for prefix in unreadable_prefixes {
                insert.execute(params![prefix]).map_err(|e| e.to_string())?;
            }
        }

        let seen: i64 = tx
            .query_row("SELECT COUNT(*) FROM scan_seen_ids", [], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        let active_before: i64 = tx
            .query_row("SELECT COUNT(*) FROM tracks WHERE missing = 0", [], |row| {
                row.get(0)
            })
            .map_err(|e| e.to_string())?;
        let unseen: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM tracks t
                 WHERE t.missing = 0
                   AND NOT EXISTS (SELECT 1 FROM scan_seen_ids s WHERE s.id = t.id)",
                [],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        let protected: i64 = tx
            .query_row(
                "SELECT COUNT(*) FROM tracks t
                 WHERE t.missing = 0
                   AND NOT EXISTS (SELECT 1 FROM scan_seen_ids s WHERE s.id = t.id)
                   AND EXISTS (
                     SELECT 1 FROM scan_protected_prefixes p
                     WHERE p.prefix = ''
                        OR t.id = p.prefix
                        OR substr(t.id, 1, length(p.prefix) + 1) = p.prefix || '/'
                   )",
                [],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        let restored = tx
            .execute(
                "UPDATE tracks SET missing = 0, missing_since = NULL
                 WHERE missing != 0 AND id IN (SELECT id FROM scan_seen_ids)",
                [],
            )
            .map_err(|e| e.to_string())?;

        let seen = seen.max(0) as usize;
        let active_before = active_before.max(0) as usize;
        let unseen = unseen.max(0) as usize;
        let protected = protected.max(0) as usize;
        let markable = unseen.saturating_sub(protected);
        let refused = prune_refusal(seen, active_before, markable, allow_large_drop);

        let marked_missing = if refused.is_none() && markable > 0 {
            tx.execute(
                "UPDATE tracks SET missing = 1, missing_since = ?1
                 WHERE missing = 0
                   AND NOT EXISTS (SELECT 1 FROM scan_seen_ids s WHERE s.id = tracks.id)
                   AND NOT EXISTS (
                     SELECT 1 FROM scan_protected_prefixes p
                     WHERE p.prefix = ''
                        OR tracks.id = p.prefix
                        OR substr(tracks.id, 1, length(p.prefix) + 1) = p.prefix || '/'
                   )",
                params![now_ms()],
            )
            .map_err(|e| e.to_string())?
        } else {
            0
        };

        tx.execute("DELETE FROM scan_seen_ids", [])
            .map_err(|e| e.to_string())?;
        tx.execute("DELETE FROM scan_protected_prefixes", [])
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;

        Ok(ReconcileOutcome {
            seen,
            active_before,
            unseen,
            restored,
            marked_missing,
            protected,
            refused,
        })
    }

    /// Playback and queue loads use this so a missing file fails with a clear
    /// message instead of a decoder error. Stats and `get_track` still see
    /// missing rows so history stays intact.
    pub fn ensure_track_available(&self, id: &str) -> Result<(), String> {
        let missing: i64 = self
            .conn
            .query_row(
                "SELECT missing FROM tracks WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .map_err(|e| format!("Track not found: {id} ({e})"))?;
        if missing != 0 {
            return Err("file unavailable".into());
        }
        Ok(())
    }

    pub fn begin_batch(&mut self) -> Result<(), String> {
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())
    }

    pub fn commit_batch(&mut self) -> Result<(), String> {
        self.conn.execute_batch("COMMIT").map_err(|e| e.to_string())
    }

    pub fn get_library_facets(&self) -> Result<LibraryFacets, String> {
        let mut artist_stmt = self
            .conn
            .prepare(
                "SELECT DISTINCT artist FROM tracks
                 WHERE missing = 0 AND artist IS NOT NULL AND TRIM(artist) != ''
                 ORDER BY artist COLLATE NOCASE",
            )
            .map_err(|e| e.to_string())?;
        let artists = artist_stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;

        let mut album_stmt = self
            .conn
            .prepare(
                "SELECT DISTINCT album FROM tracks
                 WHERE missing = 0 AND album IS NOT NULL AND TRIM(album) != ''
                 ORDER BY album COLLATE NOCASE",
            )
            .map_err(|e| e.to_string())?;
        let albums = album_stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;

        let mut year_stmt = self
            .conn
            .prepare(
                "SELECT DISTINCT year FROM tracks
                 WHERE missing = 0 AND year IS NOT NULL
                 ORDER BY year DESC",
            )
            .map_err(|e| e.to_string())?;
        let years = year_stmt
            .query_map([], |row| row.get::<_, i32>(0))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;

        let track_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM tracks WHERE missing = 0", [], |row| {
                row.get(0)
            })
            .map_err(|e| e.to_string())?;

        Ok(LibraryFacets {
            artists,
            albums,
            years,
            track_count: track_count.max(0) as usize,
        })
    }

    pub fn upsert_track(&mut self, file: &ScannedFile, meta: &TrackMetadata) -> Result<(), String> {
        let scanned_at = now_ms();
        self.conn
            .execute(
                "INSERT INTO tracks (
                    id, absolute_path, extension, file_size, modified_ms,
                    title, artist, album, genre, year, duration_secs,
                    has_lrc, lrc_path, embedded_lyrics, scanned_at,
                    replay_gain_track_db, replay_gain_track_peak
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
                ON CONFLICT(id) DO UPDATE SET
                    absolute_path = excluded.absolute_path,
                    extension = excluded.extension,
                    file_size = excluded.file_size,
                    modified_ms = excluded.modified_ms,
                    title = excluded.title,
                    artist = excluded.artist,
                    album = excluded.album,
                    genre = excluded.genre,
                    year = excluded.year,
                    duration_secs = excluded.duration_secs,
                    has_lrc = excluded.has_lrc,
                    lrc_path = excluded.lrc_path,
                    embedded_lyrics = excluded.embedded_lyrics,
                    scanned_at = excluded.scanned_at,
                    replay_gain_track_db = excluded.replay_gain_track_db,
                    replay_gain_track_peak = excluded.replay_gain_track_peak,
                    missing = 0,
                    missing_since = NULL",
                params![
                    file.id,
                    file.absolute_path,
                    file.extension,
                    file.file_size as i64,
                    file.modified_ms as i64,
                    meta.title,
                    meta.artist,
                    meta.album,
                    meta.genre,
                    meta.year,
                    meta.duration_secs,
                    i32::from(file.has_lrc),
                    file.lrc_path,
                    meta.embedded_lyrics,
                    scanned_at,
                    meta.replay_gain_track_db,
                    meta.replay_gain_track_peak,
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_track_row(&self, id: &str) -> Result<TrackRow, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, id, absolute_path, extension, file_size, modified_ms,
                        title, artist, album, genre, year, duration_secs,
                        has_lrc, lrc_path, embedded_lyrics,
                        replay_gain_track_db, replay_gain_track_peak
                 FROM tracks WHERE id = ?1",
            )
            .map_err(|e| e.to_string())?;
        let row = stmt
            .query_row(params![id], map_track_row_full)
            .map_err(|e| format!("Track not found: {id} ({e})"))?;
        Ok(row)
    }

    pub fn get_track(&self, id: &str) -> Result<Track, String> {
        let row = self.get_track_row(id)?;
        Ok(row_to_track(row, self.is_favorite(id)?))
    }

    /// Tracks on one album, same artist, ordered by file id (the relative path).
    /// `artist` empty or missing matches rows whose artist is null.
    pub fn album_track_ids(
        &self,
        artist: Option<&str>,
        album: &str,
    ) -> Result<Vec<String>, String> {
        let artist = artist.filter(|value| !value.is_empty());
        let mode: i32 = i32::from(artist.is_some());
        let artist_value = artist.unwrap_or("");
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id FROM tracks
                 WHERE missing = 0
                   AND album = ?1
                   AND (
                     (?2 = 1 AND artist = ?3)
                     OR (?2 = 0 AND artist IS NULL)
                   )
                 ORDER BY id ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![album, mode, artist_value], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    /// Tracks and playlists for the bar picker. An empty query lists playlists only.
    pub fn search_library_json(&self, query: &str) -> Result<String, String> {
        let tracks = self.search_tracks(query)?;
        let playlists = self.search_playlists(query)?;
        serde_json::to_string(&serde_json::json!({
            "tracks": tracks,
            "playlists": playlists,
        }))
        .map_err(|e| e.to_string())
    }

    fn search_tracks(&self, query: &str) -> Result<Vec<serde_json::Value>, String> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let pattern = like_contains(query);
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id,
                        COALESCE(NULLIF(title, ''), id),
                        COALESCE(artist, ''),
                        COALESCE(album, '')
                 FROM tracks
                 WHERE missing = 0
                   AND (title LIKE ?1 ESCAPE '\\' OR artist LIKE ?1 ESCAPE '\\'
                        OR album LIKE ?1 ESCAPE '\\' OR id LIKE ?1 ESCAPE '\\')
                 ORDER BY title COLLATE NOCASE ASC, id ASC
                 LIMIT 12",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![pattern], |row| {
                Ok(serde_json::json!({
                    "id": row.get::<_, String>(0)?,
                    "title": row.get::<_, String>(1)?,
                    "artist": row.get::<_, String>(2)?,
                    "album": row.get::<_, String>(3)?,
                }))
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    fn search_playlists(&self, query: &str) -> Result<Vec<serde_json::Value>, String> {
        let query = query.trim();
        let pattern = like_contains(query);
        let sql = if query.is_empty() {
            "SELECT id, name FROM playlists
             ORDER BY
               CASE kind
                 WHEN 'weekly_top' THEN 1
                 WHEN 'monthly_top' THEN 2
                 WHEN 'quarterly_top' THEN 3
                 WHEN 'yearly_top' THEN 4
                 ELSE 10
               END,
               name COLLATE NOCASE ASC
             LIMIT 8"
        } else {
            "SELECT id, name FROM playlists
             WHERE name LIKE ?1 ESCAPE '\\'
             ORDER BY
               CASE kind
                 WHEN 'weekly_top' THEN 1
                 WHEN 'monthly_top' THEN 2
                 WHEN 'quarterly_top' THEN 3
                 WHEN 'yearly_top' THEN 4
                 ELSE 10
               END,
               name COLLATE NOCASE ASC
             LIMIT 8"
        };
        let mut stmt = self.conn.prepare(sql).map_err(|e| e.to_string())?;
        let map = |row: &rusqlite::Row<'_>| {
            Ok(serde_json::json!({
                "id": row.get::<_, String>(0)?,
                "name": row.get::<_, String>(1)?,
            }))
        };
        let rows = if query.is_empty() {
            stmt.query_map([], map)
        } else {
            stmt.query_map(params![pattern], map)
        }
        .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn get_tracks(&self, filter: Option<&TrackFilter>) -> Result<Vec<Track>, String> {
        let filter = filter.cloned().unwrap_or_default();
        let mut sql = String::from(
            "SELECT t.id, t.id, t.absolute_path, t.extension, t.file_size, t.modified_ms,
                    t.title, t.artist, t.album, t.genre, t.year, t.duration_secs,
                    t.has_lrc, t.lrc_path, t.embedded_lyrics,
                    CASE WHEN f.track_id IS NOT NULL THEN 1 ELSE 0 END AS is_favorite
             FROM tracks t
             LEFT JOIN favorites f ON f.track_id = t.id
             WHERE t.missing = 0",
        );

        let mut bind: Vec<rusqlite::types::Value> = Vec::new();

        if let Some(artist) = filter.artist.filter(|s| !s.is_empty()) {
            sql.push_str(" AND t.artist = ?");
            bind.push(artist.into());
        }
        if let Some(album) = filter.album.filter(|s| !s.is_empty()) {
            sql.push_str(" AND t.album = ?");
            bind.push(album.into());
        }
        if let Some(year) = filter.year {
            sql.push_str(" AND t.year = ?");
            bind.push(year.into());
        }
        if let Some(query) = filter
            .query
            .as_ref()
            .map(|q| q.trim())
            .filter(|q| !q.is_empty())
        {
            sql.push_str(
                " AND (t.title LIKE ? ESCAPE '\\' OR t.artist LIKE ? ESCAPE '\\' \
                 OR t.album LIKE ? ESCAPE '\\' OR t.id LIKE ? ESCAPE '\\')",
            );
            let pattern = like_contains(query);
            bind.push(pattern.clone().into());
            bind.push(pattern.clone().into());
            bind.push(pattern.clone().into());
            bind.push(pattern.into());
        }

        let sort_by = filter.sort_by.as_deref().unwrap_or("title");
        let sort_order = filter.sort_order.as_deref().unwrap_or("asc");
        let sort_dir = if sort_order.eq_ignore_ascii_case("desc") {
            "DESC"
        } else {
            "ASC"
        };
        let order_by = match sort_by {
            "artist" => format!("t.artist COLLATE NOCASE {sort_dir}"),
            "album" => format!("t.album COLLATE NOCASE {sort_dir}"),
            "year" => format!("t.year {sort_dir}"),
            "dateAdded" | "date_added" => format!("t.scanned_at {sort_dir}"),
            _ => format!("t.title COLLATE NOCASE {sort_dir}"),
        };
        // `t.id` is unique, so equal sort keys still page in a stable order.
        sql.push_str(&format!(" ORDER BY {order_by}, t.id ASC"));

        if let Some(limit) = filter.limit {
            let limit = limit.max(0);
            sql.push_str(" LIMIT ? OFFSET ?");
            bind.push(limit.into());
            let offset = filter.offset.unwrap_or(0).max(0);
            bind.push(offset.into());
        }

        let mut stmt = self.conn.prepare(&sql).map_err(|e| e.to_string())?;

        fn collect_tracks(mut rows: rusqlite::Rows<'_>) -> Result<Vec<Track>, String> {
            let mut tracks = Vec::new();
            while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                let track_row = map_track_row(row).map_err(|e| e.to_string())?;
                let is_favorite: i32 = row.get(15).map_err(|e| e.to_string())?;
                tracks.push(row_to_track(track_row, is_favorite != 0));
            }
            Ok(tracks)
        }

        let param_refs: Vec<&dyn rusqlite::ToSql> =
            bind.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
        let rows = stmt
            .query(param_refs.as_slice())
            .map_err(|e| e.to_string())?;
        collect_tracks(rows)
    }

    fn is_favorite(&self, track_id: &str) -> Result<bool, String> {
        let count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM favorites WHERE track_id = ?1",
                params![track_id],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        Ok(count > 0)
    }

    /// Count of tracks matching `filter`, ignoring `limit`/`offset`. Used by
    /// the paged list to size a scroll sentinel without re-running the row
    /// query.
    pub fn get_tracks_count(&self, filter: Option<&TrackFilter>) -> Result<usize, String> {
        let filter = filter.cloned().unwrap_or_default();
        let mut sql = String::from("SELECT COUNT(*) FROM tracks t WHERE t.missing = 0");
        let mut bind: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(artist) = filter.artist.filter(|s| !s.is_empty()) {
            sql.push_str(" AND t.artist = ?");
            bind.push(artist.into());
        }
        if let Some(album) = filter.album.filter(|s| !s.is_empty()) {
            sql.push_str(" AND t.album = ?");
            bind.push(album.into());
        }
        if let Some(year) = filter.year {
            sql.push_str(" AND t.year = ?");
            bind.push(year.into());
        }
        if let Some(query) = filter
            .query
            .as_ref()
            .map(|q| q.trim())
            .filter(|q| !q.is_empty())
        {
            sql.push_str(
                " AND (t.title LIKE ? ESCAPE '\\' OR t.artist LIKE ? ESCAPE '\\' \
                 OR t.album LIKE ? ESCAPE '\\' OR t.id LIKE ? ESCAPE '\\')",
            );
            let pattern = like_contains(query);
            bind.push(pattern.clone().into());
            bind.push(pattern.clone().into());
            bind.push(pattern.clone().into());
            bind.push(pattern.into());
        }
        let param_refs: Vec<&dyn rusqlite::ToSql> =
            bind.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
        let count: i64 = self
            .conn
            .query_row(&sql, param_refs.as_slice(), |row| row.get(0))
            .map_err(|e| e.to_string())?;
        Ok(count.max(0) as usize)
    }

    pub fn toggle_favorite(&self, track_id: &str) -> Result<bool, String> {
        self.get_track_row(track_id)?;
        if self.is_favorite(track_id)? {
            self.conn
                .execute(
                    "DELETE FROM favorites WHERE track_id = ?1",
                    params![track_id],
                )
                .map_err(|e| e.to_string())?;
            Ok(false)
        } else {
            self.conn
                .execute(
                    "INSERT INTO favorites (track_id, added_at) VALUES (?1, ?2)",
                    params![track_id, now_ms()],
                )
                .map_err(|e| e.to_string())?;
            Ok(true)
        }
    }

    pub fn get_favorites(&self) -> Result<Vec<Track>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT t.id, t.id, t.absolute_path, t.extension, t.file_size, t.modified_ms,
                        t.title, t.artist, t.album, t.genre, t.year, t.duration_secs,
                        t.has_lrc, t.lrc_path, t.embedded_lyrics
                 FROM tracks t
                 INNER JOIN favorites f ON f.track_id = t.id
                 WHERE t.missing = 0
                 ORDER BY f.added_at DESC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], map_track_row)
            .map_err(|e| e.to_string())?;
        rows.map(|row| row.map(|r| row_to_track(r, true)))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn get_playlists(&self) -> Result<Vec<Playlist>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT p.id, p.name, p.created_at, p.updated_at, p.kind,
                        COUNT(t.id) AS track_count
                 FROM playlists p
                 LEFT JOIN playlist_tracks pt ON pt.playlist_id = p.id
                 LEFT JOIN tracks t ON t.id = pt.track_id AND t.missing = 0
                 GROUP BY p.id
                 ORDER BY
                   CASE p.kind
                     WHEN 'weekly_top' THEN 1
                     WHEN 'monthly_top' THEN 2
                     WHEN 'quarterly_top' THEN 3
                     WHEN 'yearly_top' THEN 4
                     ELSE 10
                   END,
                   p.updated_at DESC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |row| {
                Ok(Playlist {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    created_at: row.get(2)?,
                    updated_at: row.get(3)?,
                    kind: PlaylistKind::from_db_str(row.get::<_, String>(4)?.as_str()),
                    track_count: row.get(5)?,
                })
            })
            .map_err(|e| e.to_string())?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())
    }

    pub fn get_playlist_tracks(&self, playlist_id: &str) -> Result<Vec<Track>, String> {
        // Smart playlists are evaluated live from their rules, not stored rows.
        let playlist = self.get_playlist_by_id(playlist_id)?;
        if matches!(playlist.kind, PlaylistKind::Smart) {
            if let Some(config) = self.get_smart_playlist_config(playlist_id)? {
                return self.evaluate_smart_playlist(&config);
            }
            return Ok(Vec::new());
        }

        let mut stmt = self
            .conn
            .prepare(
                "SELECT t.id, t.id, t.absolute_path, t.extension, t.file_size, t.modified_ms,
                        t.title, t.artist, t.album, t.genre, t.year, t.duration_secs,
                        t.has_lrc, t.lrc_path, t.embedded_lyrics
                 FROM tracks t
                 INNER JOIN playlist_tracks pt ON pt.track_id = t.id
                 WHERE pt.playlist_id = ?1 AND t.missing = 0
                 ORDER BY pt.position ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![playlist_id], map_track_row)
            .map_err(|e| e.to_string())?;
        let mut tracks = Vec::new();
        for row in rows {
            let track_row = row.map_err(|e| e.to_string())?;
            let is_favorite = self.is_favorite(&track_row.id)?;
            tracks.push(row_to_track(track_row, is_favorite));
        }
        Ok(tracks)
    }

    /// Saved configuration for a smart playlist, or `None` if it is not smart.
    pub fn get_smart_playlist_config(
        &self,
        playlist_id: &str,
    ) -> Result<Option<SmartPlaylistConfig>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT config FROM smart_playlist_rules WHERE playlist_id = ?1")
            .map_err(|e| e.to_string())?;
        let mut rows = stmt
            .query(params![playlist_id])
            .map_err(|e| e.to_string())?;
        if let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let json: String = row.get(0).map_err(|e| e.to_string())?;
            let config = serde_json::from_str(&json)
                .map_err(|e| format!("Failed to parse smart playlist rules: {e}"))?;
            Ok(Some(config))
        } else {
            Ok(None)
        }
    }

    pub fn create_smart_playlist(
        &self,
        name: &str,
        config: &SmartPlaylistConfig,
    ) -> Result<Playlist, String> {
        let name = validate_playlist_name(name)?;
        validate_smart_playlist_config(config)?;
        let id = Uuid::new_v4().to_string();
        let now = now_ms();
        let json = serde_json::to_string(config).map_err(|e| e.to_string())?;
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO playlists (id, name, created_at, updated_at, kind) VALUES (?1, ?2, ?3, ?4, 'smart')",
            params![id, name, now, now],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "INSERT INTO smart_playlist_rules (playlist_id, config) VALUES (?1, ?2)",
            params![id, json],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(Playlist {
            id,
            name,
            created_at: now,
            updated_at: now,
            track_count: 0,
            kind: PlaylistKind::Smart,
        })
    }

    pub fn update_smart_playlist(
        &self,
        id: &str,
        name: Option<&str>,
        config: Option<&SmartPlaylistConfig>,
    ) -> Result<Playlist, String> {
        self.ensure_user_playlist(id)?;
        let name = name.map(validate_playlist_name).transpose()?;
        if let Some(config) = config {
            validate_smart_playlist_config(config)?;
        }
        let now = now_ms();
        let tx = self
            .conn
            .unchecked_transaction()
            .map_err(|e| e.to_string())?;
        if let Some(name) = name {
            tx.execute(
                "UPDATE playlists SET name = ?1, updated_at = ?2 WHERE id = ?3",
                params![name, now, id],
            )
            .map_err(|e| e.to_string())?;
        }
        if let Some(config) = config {
            let json = serde_json::to_string(config).map_err(|e| e.to_string())?;
            tx.execute(
                "INSERT INTO smart_playlist_rules (playlist_id, config) VALUES (?1, ?2)
                 ON CONFLICT(playlist_id) DO UPDATE SET config = excluded.config",
                params![id, json],
            )
            .map_err(|e| e.to_string())?;
            tx.execute(
                "UPDATE playlists SET updated_at = ?1 WHERE id = ?2",
                params![now, id],
            )
            .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        self.get_playlist_by_id(id)
    }

    /// Evaluate a smart playlist config into a live track list. Rules that
    /// fail to parse (bad value for the field/op) are skipped so one bad rule
    /// never blanks the whole playlist.
    pub fn evaluate_smart_playlist(
        &self,
        config: &SmartPlaylistConfig,
    ) -> Result<Vec<Track>, String> {
        let mut sql = String::from(
            "SELECT t.id, t.id, t.absolute_path, t.extension, t.file_size, t.modified_ms,
                    t.title, t.artist, t.album, t.genre, t.year, t.duration_secs,
                    t.has_lrc, t.lrc_path, t.embedded_lyrics,
                    CASE WHEN f.track_id IS NOT NULL THEN 1 ELSE 0 END AS is_favorite
             FROM tracks t
             LEFT JOIN favorites f ON f.track_id = t.id
             LEFT JOIN listening_stats s ON s.track_id = t.id
             WHERE t.missing = 0",
        );
        let mut bind: Vec<rusqlite::types::Value> = Vec::new();

        for rule in &config.rules {
            match smart_rule_fragment(rule) {
                Some((fragment, value)) => {
                    sql.push_str(" AND ");
                    sql.push_str(&fragment);
                    if let Some(v) = value {
                        bind.push(v);
                    }
                }
                None => {
                    eprintln!(
                        "[brook] skipping invalid smart playlist rule: {:?} {:?} {:?}",
                        rule.field, rule.op, rule.value
                    );
                }
            }
        }

        let order_by = smart_order_by(config.sort_by.as_deref(), config.sort_order.as_deref());
        sql.push_str(&format!(" ORDER BY {order_by}"));

        if let Some(limit) = config.limit {
            let limit = limit.max(0);
            sql.push_str(" LIMIT ?");
            bind.push(limit.into());
        }

        let mut stmt = self.conn.prepare(&sql).map_err(|e| e.to_string())?;
        let param_refs: Vec<&dyn rusqlite::ToSql> =
            bind.iter().map(|v| v as &dyn rusqlite::ToSql).collect();
        let rows = stmt
            .query(param_refs.as_slice())
            .map_err(|e| e.to_string())?;
        let mut tracks = Vec::new();
        let mut rows = rows;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let track_row = map_track_row(row).map_err(|e| e.to_string())?;
            let is_favorite: i32 = row.get(15).map_err(|e| e.to_string())?;
            tracks.push(row_to_track(track_row, is_favorite != 0));
        }
        Ok(tracks)
    }

    pub fn create_playlist(&self, name: &str) -> Result<Playlist, String> {
        let id = Uuid::new_v4().to_string();
        let now = now_ms();
        self.conn
            .execute(
                "INSERT INTO playlists (id, name, created_at, updated_at, kind) VALUES (?1, ?2, ?3, ?4, 'user')",
                params![id, name, now, now],
            )
            .map_err(|e| e.to_string())?;
        Ok(Playlist {
            id,
            name: name.to_string(),
            created_at: now,
            updated_at: now,
            track_count: 0,
            kind: PlaylistKind::User,
        })
    }

    fn get_playlist_by_id(&self, id: &str) -> Result<Playlist, String> {
        self.conn
            .query_row(
                "SELECT p.id, p.name, p.created_at, p.updated_at, p.kind,
                        COUNT(t.id) AS track_count
                 FROM playlists p
                 LEFT JOIN playlist_tracks pt ON pt.playlist_id = p.id
                 LEFT JOIN tracks t ON t.id = pt.track_id AND t.missing = 0
                 WHERE p.id = ?1
                 GROUP BY p.id",
                params![id],
                |row| {
                    Ok(Playlist {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        created_at: row.get(2)?,
                        updated_at: row.get(3)?,
                        kind: PlaylistKind::from_db_str(row.get::<_, String>(4)?.as_str()),
                        track_count: row.get(5)?,
                    })
                },
            )
            .map_err(|e| format!("Playlist not found: {id} ({e})"))
    }

    pub fn update_playlist(&self, id: &str, name: Option<&str>) -> Result<Playlist, String> {
        self.ensure_user_playlist(id)?;
        if let Some(name) = name {
            let now = now_ms();
            let updated = self
                .conn
                .execute(
                    "UPDATE playlists SET name = ?1, updated_at = ?2 WHERE id = ?3",
                    params![name, now, id],
                )
                .map_err(|e| e.to_string())?;
            if updated == 0 {
                return Err(format!("Playlist not found: {id}"));
            }
        }
        self.get_playlist_by_id(id)
    }

    fn ensure_user_playlist(&self, id: &str) -> Result<(), String> {
        if charts::is_chart_playlist_id(id) {
            return Err("Chart playlists are updated automatically".into());
        }
        Ok(())
    }

    /// Playlists that can hold manually added tracks: user playlists only.
    /// Chart playlists update automatically; smart playlists are rule-based.
    fn ensure_manual_track_playlist(&self, id: &str) -> Result<(), String> {
        let playlist = self.get_playlist_by_id(id)?;
        if playlist.kind.is_chart() {
            return Err("Chart playlists are updated automatically".into());
        }
        if matches!(playlist.kind, PlaylistKind::Smart) {
            return Err("Smart playlists are rule-based; edit the rules instead".into());
        }
        Ok(())
    }

    pub fn add_to_playlist(&self, playlist_id: &str, track_id: &str) -> Result<(), String> {
        self.ensure_manual_track_playlist(playlist_id)?;
        self.get_playlist_by_id(playlist_id)?;
        self.get_track_row(track_id)?;

        let position: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(position), -1) + 1 FROM playlist_tracks WHERE playlist_id = ?1",
                params![playlist_id],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;

        self.conn
            .execute(
                "INSERT OR IGNORE INTO playlist_tracks (playlist_id, track_id, position)
                 VALUES (?1, ?2, ?3)",
                params![playlist_id, track_id, position],
            )
            .map_err(|e| e.to_string())?;

        self.conn
            .execute(
                "UPDATE playlists SET updated_at = ?1 WHERE id = ?2",
                params![now_ms(), playlist_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn delete_playlist(&self, id: &str) -> Result<(), String> {
        self.ensure_user_playlist(id)?;
        let deleted = self
            .conn
            .execute("DELETE FROM playlists WHERE id = ?1", params![id])
            .map_err(|e| e.to_string())?;
        if deleted == 0 {
            return Err(format!("Playlist not found: {id}"));
        }
        Ok(())
    }

    pub fn remove_from_playlist(&self, playlist_id: &str, track_id: &str) -> Result<(), String> {
        self.ensure_manual_track_playlist(playlist_id)?;
        let deleted = self
            .conn
            .execute(
                "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND track_id = ?2",
                params![playlist_id, track_id],
            )
            .map_err(|e| e.to_string())?;
        if deleted == 0 {
            return Err(format!("Track not in playlist: {track_id}"));
        }
        self.conn
            .execute(
                "UPDATE playlists SET updated_at = ?1 WHERE id = ?2",
                params![now_ms(), playlist_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Drop play history, listening stats, resume, and chart lists built from them.
    /// Tracks, likes, and user playlists stay.
    pub fn clear_listening_history(&mut self) -> Result<(), String> {
        self.conn
            .busy_timeout(std::time::Duration::from_secs(2))
            .map_err(|e| e.to_string())?;
        self.conn
            .execute_batch(
                "DELETE FROM play_history;
                 DELETE FROM listening_stats;
                 DELETE FROM app_settings WHERE key = 'resume_state';",
            )
            .map_err(|e| e.to_string())?;
        for id in [
            charts::ID_WEEKLY_TOP,
            charts::ID_MONTHLY_TOP,
            charts::ID_QUARTERLY_TOP,
            charts::ID_YEARLY_TOP,
        ] {
            self.conn
                .execute(
                    "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
                    params![id],
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Drop scanned library data when the music root changes (stats/history too).
    pub fn reset_library_tracks(&mut self) -> Result<(), String> {
        self.conn
            .execute("DELETE FROM play_history", [])
            .map_err(|e| e.to_string())?;
        self.conn
            .execute("DELETE FROM listening_stats", [])
            .map_err(|e| e.to_string())?;
        self.conn
            .execute("DELETE FROM tracks", [])
            .map_err(|e| e.to_string())?;
        for id in [
            charts::ID_WEEKLY_TOP,
            charts::ID_MONTHLY_TOP,
            charts::ID_QUARTERLY_TOP,
            charts::ID_YEARLY_TOP,
        ] {
            self.conn
                .execute(
                    "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
                    params![id],
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

fn map_track_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<TrackRow> {
    Ok(TrackRow {
        id: row.get(0)?,
        relative_path: row.get(1)?,
        absolute_path: row.get(2)?,
        extension: row.get(3)?,
        file_size: row.get::<_, i64>(4)? as u64,
        modified_ms: row.get::<_, i64>(5)? as i128,
        title: row.get::<_, Option<String>>(6)?,
        artist: row.get::<_, Option<String>>(7)?,
        album: row.get::<_, Option<String>>(8)?,
        genre: row.get::<_, Option<String>>(9)?,
        year: row.get::<_, Option<i32>>(10)?,
        duration_secs: row.get::<_, Option<f64>>(11)?,
        has_lrc: row.get::<_, i32>(12)? != 0,
        lrc_path: row.get::<_, Option<String>>(13)?,
        embedded_lyrics: row.get::<_, Option<String>>(14)?,
        replay_gain_track_db: None,
        replay_gain_track_peak: None,
    })
}

/// Mapper for SELECTs that include the ReplayGain columns (indices 15,16).
/// Used by `get_track_row`, which feeds the audio engine.
fn map_track_row_full(row: &rusqlite::Row<'_>) -> rusqlite::Result<TrackRow> {
    let mut track_row = map_track_row(row)?;
    track_row.replay_gain_track_db = row.get::<_, Option<f64>>(15)?;
    track_row.replay_gain_track_peak = row.get::<_, Option<f64>>(16)?;
    Ok(track_row)
}

fn row_to_track(row: TrackRow, is_favorite: bool) -> Track {
    Track {
        id: row.id.clone(),
        relative_path: row.relative_path,
        absolute_path: row.absolute_path,
        extension: row.extension,
        file_size: row.file_size,
        modified_ms: row.modified_ms as u128,
        title: row.title,
        artist: row.artist,
        album: row.album,
        year: row.year,
        duration_secs: row.duration_secs,
        has_lrc: row.has_lrc,
        is_favorite,
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

const MS_PER_DAY: i64 = 86_400_000;
const MAX_PLAYLIST_NAME_CHARS: usize = 200;
const MAX_SMART_RULES: usize = 50;
const MAX_SMART_RULE_VALUE_CHARS: usize = 500;
const MAX_SMART_LIMIT: i64 = 100_000;
const MAX_SMART_WITHIN_DAYS: i64 = 100 * 366;
const SMART_SORT_KEYS: [&str; 12] = [
    "title",
    "artist",
    "album",
    "genre",
    "year",
    "duration",
    "playcount",
    "play_count",
    "lastplayed",
    "last_played",
    "dateadded",
    "date_added",
];

/// Escape the SQLite `LIKE` wildcards (`%`, `_`) and the escape character
/// itself, for use with `LIKE ? ESCAPE '\'`.
fn escape_like(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// A `LIKE ... ESCAPE '\'` pattern matching `raw` literally anywhere.
fn like_contains(raw: &str) -> String {
    format!("%{}%", escape_like(raw))
}

/// Epoch ms `days` days before `now`, saturating instead of overflowing on
/// huge or hostile day counts. Negative counts are treated as zero.
fn within_days_cutoff(now: i64, days: i64) -> i64 {
    now.saturating_sub(days.max(0).saturating_mul(MS_PER_DAY))
}

/// Trimmed playlist name, or an error when it is blank or too long.
fn validate_playlist_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Playlist name cannot be empty".into());
    }
    if trimmed.chars().count() > MAX_PLAYLIST_NAME_CHARS {
        return Err(format!(
            "Playlist name is too long (max {MAX_PLAYLIST_NAME_CHARS} characters)"
        ));
    }
    Ok(trimmed.to_string())
}

/// Reject a smart playlist config the evaluator cannot honour: unknown
/// fields or operators, values that do not parse for their field, an unknown
/// sort, or a limit outside `1..=MAX_SMART_LIMIT`. Blank rule values stay
/// allowed because the editor saves incomplete rows and evaluation skips them.
fn validate_smart_playlist_config(config: &SmartPlaylistConfig) -> Result<(), String> {
    if config.rules.len() > MAX_SMART_RULES {
        return Err(format!(
            "Too many smart playlist rules (max {MAX_SMART_RULES})"
        ));
    }
    for (index, rule) in config.rules.iter().enumerate() {
        validate_smart_rule(rule).map_err(|e| format!("Rule {}: {e}", index + 1))?;
    }
    if let Some(sort_by) = &config.sort_by {
        let key = sort_by.trim().to_ascii_lowercase();
        if !key.is_empty() && !SMART_SORT_KEYS.contains(&key.as_str()) {
            return Err(format!("Unknown smart playlist sort: {sort_by:?}"));
        }
    }
    if let Some(sort_order) = &config.sort_order {
        let order = sort_order.trim();
        if !order.is_empty()
            && !order.eq_ignore_ascii_case("asc")
            && !order.eq_ignore_ascii_case("desc")
        {
            return Err(format!("Unknown smart playlist sort order: {sort_order:?}"));
        }
    }
    if let Some(limit) = config.limit {
        if !(1..=MAX_SMART_LIMIT).contains(&limit) {
            return Err(format!(
                "Smart playlist limit must be between 1 and {MAX_SMART_LIMIT}"
            ));
        }
    }
    Ok(())
}

fn validate_smart_rule(rule: &crate::models::SmartPlaylistRule) -> Result<(), String> {
    let field = rule.field.trim().to_ascii_lowercase();
    let op = rule.op.trim().to_ascii_lowercase();
    let raw = rule.value.trim();

    if rule.value.chars().count() > MAX_SMART_RULE_VALUE_CHARS {
        return Err(format!(
            "value is too long (max {MAX_SMART_RULE_VALUE_CHARS} characters)"
        ));
    }

    let ops: &[&str] = match field.as_str() {
        "title" | "artist" | "album" | "genre" => &[
            "is",
            "equals",
            "contains",
            "startswith",
            "starts_with",
            "endswith",
            "ends_with",
        ],
        "year" | "duration" | "playcount" | "play_count" => {
            &["is", "equals", "eq", "gt", "lt", "gte", "lte"]
        }
        "liked" | "haslyrics" | "has_lyrics" => &["is", "equals"],
        "lastplayed" | "last_played" => &["withindays", "within_days", "never"],
        _ => return Err(format!("unknown field {:?}", rule.field)),
    };
    if !ops.contains(&op.as_str()) {
        return Err(format!(
            "operator {:?} is not valid for {:?}",
            rule.op, rule.field
        ));
    }
    if raw.is_empty() || op == "never" {
        return Ok(());
    }

    match field.as_str() {
        "year" | "playcount" | "play_count" => raw
            .parse::<i64>()
            .map(|_| ())
            .map_err(|_| format!("{:?} expects a whole number", rule.field)),
        "duration" => match raw.parse::<f64>() {
            Ok(v) if v.is_finite() => Ok(()),
            _ => Err(format!("{:?} expects a number", rule.field)),
        },
        "liked" | "haslyrics" | "has_lyrics" => match raw.to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "false" | "0" | "no" => Ok(()),
            _ => Err(format!("{:?} expects true or false", rule.field)),
        },
        "lastplayed" | "last_played" => match raw.parse::<i64>() {
            Ok(days) if (0..=MAX_SMART_WITHIN_DAYS).contains(&days) => Ok(()),
            _ => Err(format!(
                "days must be a whole number between 0 and {MAX_SMART_WITHIN_DAYS}"
            )),
        },
        _ => Ok(()),
    }
}

/// Build the WHERE fragment and bind value for one smart playlist rule.
/// Returns `None` for an unsupported field/op or a value that does not parse
/// for the field's type, so the caller can skip it without failing the whole
/// query.
fn smart_rule_fragment(
    rule: &crate::models::SmartPlaylistRule,
) -> Option<(String, Option<rusqlite::types::Value>)> {
    use rusqlite::types::Value;

    let field = rule.field.to_ascii_lowercase();
    let op = rule.op.to_ascii_lowercase();
    let raw = rule.value.trim();

    let text_col = match field.as_str() {
        "title" => "t.title",
        "artist" => "t.artist",
        "album" => "t.album",
        "genre" => "t.genre",
        _ => "",
    };
    if !text_col.is_empty() {
        let fragment = match op.as_str() {
            "is" | "equals" => format!("{text_col} = ?"),
            "contains" | "startswith" | "starts_with" | "endswith" | "ends_with" => {
                format!("{text_col} LIKE ? ESCAPE '\\'")
            }
            _ => return None,
        };
        let pattern = match op.as_str() {
            "contains" => like_contains(raw),
            "startswith" | "starts_with" => format!("{}%", escape_like(raw)),
            "endswith" | "ends_with" => format!("%{}", escape_like(raw)),
            _ => raw.to_string(),
        };
        return Some((fragment, Some(Value::Text(pattern))));
    }

    match field.as_str() {
        "year" => {
            let v: i64 = raw.parse().ok()?;
            let frag = match op.as_str() {
                "is" | "equals" | "eq" => "t.year = ?",
                "gt" => "t.year > ?",
                "lt" => "t.year < ?",
                "gte" => "t.year >= ?",
                "lte" => "t.year <= ?",
                _ => return None,
            };
            Some((frag.to_string(), Some(Value::Integer(v))))
        }
        "duration" => {
            let v: f64 = raw.parse().ok()?;
            let frag = match op.as_str() {
                "is" | "equals" | "eq" => "t.duration_secs = ?",
                "gt" => "t.duration_secs > ?",
                "lt" => "t.duration_secs < ?",
                "gte" => "t.duration_secs >= ?",
                "lte" => "t.duration_secs <= ?",
                _ => return None,
            };
            Some((frag.to_string(), Some(Value::Real(v))))
        }
        "playcount" | "play_count" => {
            let v: i64 = raw.parse().ok()?;
            let frag = match op.as_str() {
                "is" | "equals" | "eq" => "COALESCE(s.play_count, 0) = ?",
                "gt" => "COALESCE(s.play_count, 0) > ?",
                "lt" => "COALESCE(s.play_count, 0) < ?",
                "gte" => "COALESCE(s.play_count, 0) >= ?",
                "lte" => "COALESCE(s.play_count, 0) <= ?",
                _ => return None,
            };
            Some((frag.to_string(), Some(Value::Integer(v))))
        }
        "liked" => match op.as_str() {
            "is" | "equals" => match raw.to_ascii_lowercase().as_str() {
                "true" | "1" | "yes" => Some(("f.track_id IS NOT NULL".to_string(), None)),
                "false" | "0" | "no" => Some(("f.track_id IS NULL".to_string(), None)),
                _ => None,
            },
            _ => None,
        },
        "haslyrics" | "has_lyrics" => {
            let has = "(t.has_lrc = 1 OR t.embedded_lyrics IS NOT NULL)";
            match op.as_str() {
                "is" | "equals" => match raw.to_ascii_lowercase().as_str() {
                    "true" | "1" | "yes" => Some((has.to_string(), None)),
                    "false" | "0" | "no" => Some((format!("NOT ({has})"), None)),
                    _ => None,
                },
                _ => None,
            }
        }
        "lastplayed" | "last_played" => match op.as_str() {
            "withindays" | "within_days" => {
                let days: i64 = raw.parse().ok()?;
                let cutoff = within_days_cutoff(now_ms(), days);
                Some((
                    "s.last_played_at IS NOT NULL AND s.last_played_at >= ?".to_string(),
                    Some(Value::Integer(cutoff)),
                ))
            }
            "never" => Some(("s.last_played_at IS NULL".to_string(), None)),
            _ => None,
        },
        _ => None,
    }
}

fn smart_order_by(sort_by: Option<&str>, sort_order: Option<&str>) -> String {
    let sort_dir = if sort_order
        .map(|s| s.eq_ignore_ascii_case("desc"))
        .unwrap_or(false)
    {
        "DESC"
    } else {
        "ASC"
    };
    let col = match sort_by.map(|s| s.to_ascii_lowercase()).as_deref() {
        Some("artist") => "t.artist COLLATE NOCASE",
        Some("album") => "t.album COLLATE NOCASE",
        Some("genre") => "t.genre COLLATE NOCASE",
        Some("year") => "t.year",
        Some("duration") => "t.duration_secs",
        Some("playcount") | Some("play_count") => "COALESCE(s.play_count, 0)",
        Some("lastplayed") | Some("last_played") => "s.last_played_at",
        Some("dateadded") | Some("date_added") => "t.scanned_at",
        _ => "t.title COLLATE NOCASE",
    };
    format!("{col} {sort_dir}, t.id ASC")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scanner::ScannedFile;

    #[test]
    fn upsert_and_query_track() {
        let dir = std::env::temp_dir().join(format!("brook-db-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test.db");
        let mut db = Database::open(&db_path).unwrap();

        let file = ScannedFile {
            id: "song.flac".into(),
            relative_path: "song.flac".into(),
            absolute_path: "/music/song.flac".into(),
            extension: "flac".into(),
            file_size: 1234,
            modified_ms: 1,
            has_lrc: false,
            lrc_path: None,
        };
        let meta = TrackMetadata {
            title: Some("Song".into()),
            artist: Some("Artist".into()),
            album: Some("Album".into()),
            genre: None,
            year: Some(2024),
            duration_secs: Some(180.0),
            embedded_lyrics: None,
            replay_gain_track_db: None,
            replay_gain_track_peak: None,
        };

        db.upsert_track(&file, &meta).unwrap();
        let track = db.get_track("song.flac").unwrap();
        assert_eq!(track.title.as_deref(), Some("Song"));
        assert!(!track.is_favorite);

        assert!(db.toggle_favorite("song.flac").unwrap());
        let track = db.get_track("song.flac").unwrap();
        assert!(track.is_favorite);
    }

    #[test]
    fn album_tracks_follow_path_order_and_stay_on_the_album() {
        let dir = std::env::temp_dir().join(format!("brook-db-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut db = Database::open(&dir.join("test.db")).unwrap();

        for (id, title, artist, album) in [
            ("album/2.flac", "Alpha", "Artist", "Album"),
            ("album/10.flac", "Bravo", "Artist", "Album"),
            ("other/1.flac", "Other", "Someone", "Album"),
            ("album/nope.flac", "Nope", "Artist", "Different"),
        ] {
            db.upsert_track(
                &ScannedFile {
                    id: id.into(),
                    relative_path: id.into(),
                    absolute_path: format!("/music/{id}"),
                    extension: "flac".into(),
                    file_size: 1,
                    modified_ms: 1,
                    has_lrc: false,
                    lrc_path: None,
                },
                &TrackMetadata {
                    title: Some(title.into()),
                    artist: Some(artist.into()),
                    album: Some(album.into()),
                    genre: None,
                    year: None,
                    duration_secs: None,
                    embedded_lyrics: None,
                    replay_gain_track_db: None,
                    replay_gain_track_peak: None,
                },
            )
            .unwrap();
        }

        let ids = db.album_track_ids(Some("Artist"), "Album").unwrap();
        assert_eq!(ids, vec!["album/10.flac", "album/2.flac"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resume_state_round_trips_queue_ids() {
        let dir = std::env::temp_dir().join(format!("brook-db-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::open(&dir.join("test.db")).unwrap();
        db.set_resume_state(&crate::models::ResumeState {
            track_id: Some("album/2.flac".into()),
            position_secs: 4.0,
            queue_ids: vec!["album/10.flac".into(), "album/2.flac".into()],
        })
        .unwrap();
        let saved = db.get_resume_state().unwrap().unwrap();
        assert_eq!(saved.track_id.as_deref(), Some("album/2.flac"));
        assert_eq!(saved.position_secs, 4.0);
        assert_eq!(
            saved.queue_ids,
            vec!["album/10.flac".to_string(), "album/2.flac".to_string()]
        );

        let legacy = r#"{"trackId":"album/2.flac","positionSecs":1.0}"#;
        let parsed: crate::models::ResumeState = serde_json::from_str(legacy).unwrap();
        assert!(parsed.queue_ids.is_empty());
        assert_eq!(parsed.position_secs, 1.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_lists_playlists_when_empty_and_filters_tracks() {
        let dir = std::env::temp_dir().join(format!("brook-db-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut db = Database::open(&dir.join("test.db")).unwrap();
        db.upsert_track(
            &ScannedFile {
                id: "album/2.flac".into(),
                relative_path: "album/2.flac".into(),
                absolute_path: "/music/album/2.flac".into(),
                extension: "flac".into(),
                file_size: 1,
                modified_ms: 1,
                has_lrc: false,
                lrc_path: None,
            },
            &TrackMetadata {
                title: Some("Alpha".into()),
                artist: Some("Artist".into()),
                album: Some("Album".into()),
                genre: None,
                year: None,
                duration_secs: None,
                embedded_lyrics: None,
                replay_gain_track_db: None,
                replay_gain_track_peak: None,
            },
        )
        .unwrap();
        let playlist = db.create_playlist("Morning").unwrap();

        let empty: serde_json::Value =
            serde_json::from_str(&db.search_library_json("").unwrap()).unwrap();
        assert!(empty["tracks"].as_array().unwrap().is_empty());
        assert_eq!(empty["playlists"][0]["name"], "Morning");
        assert_eq!(empty["playlists"][0]["id"], playlist.id);

        let hits: serde_json::Value =
            serde_json::from_str(&db.search_library_json("alpha").unwrap()).unwrap();
        assert_eq!(hits["tracks"][0]["id"], "album/2.flac");
        assert!(hits["playlists"].as_array().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn get_tracks_sort_by_title_uses_collate_before_direction() {
        use crate::models::TrackFilter;

        let dir = std::env::temp_dir().join(format!("brook-db-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut db = Database::open(&dir.join("test.db")).unwrap();

        let file = ScannedFile {
            id: "z.flac".into(),
            relative_path: "z.flac".into(),
            absolute_path: "/music/z.flac".into(),
            extension: "flac".into(),
            file_size: 1,
            modified_ms: 1,
            has_lrc: false,
            lrc_path: None,
        };
        db.upsert_track(
            &file,
            &TrackMetadata {
                title: Some("Zebra".into()),
                artist: None,
                album: None,
                genre: None,
                year: None,
                duration_secs: None,
                embedded_lyrics: None,
                replay_gain_track_db: None,
                replay_gain_track_peak: None,
            },
        )
        .unwrap();

        let filter = TrackFilter {
            sort_by: Some("title".into()),
            sort_order: Some("asc".into()),
            ..Default::default()
        };
        assert!(db.get_tracks(Some(&filter)).is_ok());
    }

    #[test]
    fn get_tracks_sort_by_year_does_not_use_collate() {
        use crate::models::TrackFilter;

        let dir = std::env::temp_dir().join(format!("brook-db-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test.db");
        let mut db = Database::open(&db_path).unwrap();

        for (id, year) in [("a.flac", 2020), ("b.flac", 2024)] {
            let file = ScannedFile {
                id: id.into(),
                relative_path: id.into(),
                absolute_path: format!("/music/{id}"),
                extension: "flac".into(),
                file_size: 1,
                modified_ms: 1,
                has_lrc: false,
                lrc_path: None,
            };
            let meta = TrackMetadata {
                title: Some(id.into()),
                artist: None,
                album: None,
                genre: None,
                year: Some(year),
                duration_secs: None,
                embedded_lyrics: None,
                replay_gain_track_db: None,
                replay_gain_track_peak: None,
            };
            db.upsert_track(&file, &meta).unwrap();
        }

        let filter = TrackFilter {
            sort_by: Some("year".into()),
            sort_order: Some("desc".into()),
            ..Default::default()
        };
        let tracks = db.get_tracks(Some(&filter)).unwrap();
        assert_eq!(tracks.len(), 2);
        assert_eq!(tracks[0].year, Some(2024));
    }

    #[test]
    fn smart_playlist_evaluates_rules_and_sort() {
        use crate::models::{SmartPlaylistConfig, SmartPlaylistRule};

        let dir = std::env::temp_dir().join(format!("brook-db-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("test.db");
        let mut db = Database::open(&db_path).unwrap();

        let metas = [
            ("rock1.flac", "Rock", 2020, 200.0),
            ("rock2.flac", "Rock", 2024, 180.0),
            ("jazz.flac", "Jazz", 1990, 240.0),
        ];
        for (id, genre, year, dur) in metas {
            let file = ScannedFile {
                id: id.into(),
                relative_path: id.into(),
                absolute_path: format!("/music/{id}"),
                extension: "flac".into(),
                file_size: 1,
                modified_ms: 1,
                has_lrc: false,
                lrc_path: None,
            };
            let meta = TrackMetadata {
                title: Some(id.into()),
                artist: None,
                album: None,
                genre: Some(genre.into()),
                year: Some(year),
                duration_secs: Some(dur),
                embedded_lyrics: None,
                replay_gain_track_db: None,
                replay_gain_track_peak: None,
            };
            db.upsert_track(&file, &meta).unwrap();
        }

        // genre = Rock, sorted by year desc, limited to 1.
        let config = SmartPlaylistConfig {
            rules: vec![SmartPlaylistRule {
                field: "genre".into(),
                op: "is".into(),
                value: "Rock".into(),
            }],
            sort_by: Some("year".into()),
            sort_order: Some("desc".into()),
            limit: Some(1),
        };
        let tracks = db.evaluate_smart_playlist(&config).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].id, "rock2.flac");

        // genre contains "azz" → the jazz track only.
        let config = SmartPlaylistConfig {
            rules: vec![SmartPlaylistRule {
                field: "genre".into(),
                op: "contains".into(),
                value: "azz".into(),
            }],
            ..Default::default()
        };
        let tracks = db.evaluate_smart_playlist(&config).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].id, "jazz.flac");

        // An invalid rule is skipped, not fatal: the rest still apply.
        let config = SmartPlaylistConfig {
            rules: vec![
                SmartPlaylistRule {
                    field: "year".into(),
                    op: "gt".into(),
                    value: "not-a-number".into(),
                },
                SmartPlaylistRule {
                    field: "genre".into(),
                    op: "is".into(),
                    value: "Jazz".into(),
                },
            ],
            ..Default::default()
        };
        let tracks = db.evaluate_smart_playlist(&config).unwrap();
        assert_eq!(tracks.len(), 1);
    }

    #[test]
    fn clear_listening_history_keeps_tracks_and_likes() {
        let dir = std::env::temp_dir().join(format!("brook-db-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut db = Database::open(&dir.join("test.db")).unwrap();

        let file = ScannedFile {
            id: "song.flac".into(),
            relative_path: "song.flac".into(),
            absolute_path: "/music/song.flac".into(),
            extension: "flac".into(),
            file_size: 1,
            modified_ms: 1,
            has_lrc: false,
            lrc_path: None,
        };
        db.upsert_track(
            &file,
            &TrackMetadata {
                title: Some("Song".into()),
                artist: None,
                album: None,
                genre: None,
                year: None,
                duration_secs: Some(180.0),
                embedded_lyrics: None,
                replay_gain_track_db: None,
                replay_gain_track_peak: None,
            },
        )
        .unwrap();
        db.record_play("song.flac", 40.0, 180.0).unwrap();
        db.set_resume_state(&crate::models::ResumeState {
            track_id: Some("song.flac".into()),
            position_secs: 12.0,
            queue_ids: Vec::new(),
        })
        .unwrap();
        assert!(db.toggle_favorite("song.flac").unwrap());

        db.clear_listening_history().unwrap();

        let history: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM play_history", [], |row| row.get(0))
            .unwrap();
        let stats: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM listening_stats", [], |row| row.get(0))
            .unwrap();
        assert_eq!(history, 0);
        assert_eq!(stats, 0);
        assert!(db.get_resume_state().unwrap().is_none());
        assert!(db.get_track("song.flac").unwrap().is_favorite);

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn scan_file(id: &str) -> ScannedFile {
        ScannedFile {
            id: id.into(),
            relative_path: id.into(),
            absolute_path: format!("/music/{id}"),
            extension: "flac".into(),
            file_size: 1,
            modified_ms: 1,
            has_lrc: false,
            lrc_path: None,
        }
    }

    fn open_test_db() -> Database {
        let dir = std::env::temp_dir().join(format!("brook-db-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Database::open(&dir.join("test.db")).unwrap()
    }

    fn seed_tracks(db: &mut Database, ids: &[String]) {
        db.begin_batch().unwrap();
        for id in ids {
            db.upsert_track(&scan_file(id), &TrackMetadata::default())
                .unwrap();
        }
        db.commit_batch().unwrap();
    }

    fn ids(prefix: &str, n: usize) -> Vec<String> {
        (0..n).map(|i| format!("{prefix}{i:06}.flac")).collect()
    }

    fn missing_flag(db: &Database, id: &str) -> i64 {
        db.conn
            .query_row(
                "SELECT missing FROM tracks WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn count(db: &Database, sql: &str) -> i64 {
        db.conn.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    /// Favorite, playlist entry, play history and stats for one track.
    fn attach_user_data(db: &Database, track_id: &str) {
        db.toggle_favorite(track_id).unwrap();
        let playlist = db.create_playlist("Mix").unwrap();
        db.add_to_playlist(&playlist.id, track_id).unwrap();
        db.conn
            .execute(
                "INSERT INTO play_history (track_id, played_at, duration_listened, completed)
                 VALUES (?1, 1, 30.0, 1)",
                params![track_id],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO listening_stats (track_id, play_count, total_secs, full_listens)
                 VALUES (?1, 1, 30.0, 1)",
                params![track_id],
            )
            .unwrap();
    }

    #[test]
    fn migration_adds_missing_columns_idempotently() {
        let dir = std::env::temp_dir().join(format!("brook-db-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.db");
        drop(Database::open(&path).unwrap());
        let db = Database::open(&path).unwrap();
        assert!(db.tracks_has_column("missing").unwrap());
        assert!(db.tracks_has_column("missing_since").unwrap());
    }

    #[test]
    fn unseen_played_track_is_marked_missing_without_fk_failure() {
        let mut db = open_test_db();
        let all = ids("t", 4);
        seed_tracks(&mut db, &all);
        attach_user_data(&db, &all[0]);

        let outcome = db.reconcile_seen_tracks(&all[1..], &[], false).unwrap();
        assert_eq!(outcome.refused, None);
        assert_eq!(outcome.marked_missing, 1);
        assert_eq!(missing_flag(&db, &all[0]), 1);

        // User data survives and the track is hidden from library views.
        assert_eq!(count(&db, "SELECT COUNT(*) FROM favorites"), 1);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM playlist_tracks"), 1);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM play_history"), 1);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM listening_stats"), 1);
        assert_eq!(db.get_tracks(None).unwrap().len(), 3);
        assert_eq!(db.get_tracks_count(None).unwrap(), 3);
        assert_eq!(db.get_library_facets().unwrap().track_count, 3);
        assert!(db.get_favorites().unwrap().is_empty());
        let playlist = &db.get_playlists().unwrap()[0];
        assert_eq!(playlist.track_count, 0);
        assert!(db.get_playlist_tracks(&playlist.id).unwrap().is_empty());
    }

    #[test]
    fn returning_file_restores_track_and_its_user_data() {
        let mut db = open_test_db();
        let all = ids("t", 4);
        seed_tracks(&mut db, &all);
        attach_user_data(&db, &all[0]);
        db.reconcile_seen_tracks(&all[1..], &[], false).unwrap();

        // Unchanged file comes back: the scan skips the upsert, reconcile restores it.
        let outcome = db.reconcile_seen_tracks(&all, &[], false).unwrap();
        assert_eq!(outcome.restored, 1);
        assert_eq!(missing_flag(&db, &all[0]), 0);
        assert_eq!(db.get_favorites().unwrap().len(), 1);

        // Changed file comes back through upsert, which also clears the flag.
        db.reconcile_seen_tracks(&all[1..], &[], false).unwrap();
        db.upsert_track(&scan_file(&all[0]), &TrackMetadata::default())
            .unwrap();
        assert_eq!(missing_flag(&db, &all[0]), 0);
    }

    #[test]
    fn empty_walk_refuses_to_mark_anything_missing() {
        let mut db = open_test_db();
        let all = ids("t", 3);
        seed_tracks(&mut db, &all);
        attach_user_data(&db, &all[0]);

        let outcome = db.reconcile_seen_tracks(&[], &[], false).unwrap();
        assert_eq!(outcome.refused, Some(PruneRefusal::EmptyWalk));
        assert_eq!(outcome.marked_missing, 0);
        assert_eq!(db.get_tracks_count(None).unwrap(), 3);
        assert_eq!(db.get_favorites().unwrap().len(), 1);
    }

    #[test]
    fn empty_walk_on_empty_library_is_not_an_error() {
        let mut db = open_test_db();
        let outcome = db.reconcile_seen_tracks(&[], &[], false).unwrap();
        assert_eq!(outcome.refused, None);
    }

    #[test]
    fn unreadable_prefix_protects_only_that_subtree_and_still_restores() {
        let mut db = open_test_db();
        let all = ids("t", 4);
        seed_tracks(&mut db, &all);
        db.reconcile_seen_tracks(&all[1..], &[], false).unwrap();
        assert_eq!(missing_flag(&db, &all[0]), 1);

        let outcome = db
            .reconcile_seen_tracks(&all[..2], &[all[2].clone()], false)
            .unwrap();
        assert_eq!(outcome.refused, None);
        assert_eq!(outcome.restored, 1);
        assert_eq!(missing_flag(&db, &all[0]), 0);
        assert_eq!(missing_flag(&db, &all[2]), 0);
        assert_eq!(missing_flag(&db, &all[3]), 1);
    }

    #[test]
    fn steep_drop_refuses_and_small_drop_proceeds() {
        let mut db = open_test_db();
        let all = ids("t", 20);
        seed_tracks(&mut db, &all);

        let outcome = db.reconcile_seen_tracks(&all[..9], &[], false).unwrap();
        assert_eq!(outcome.refused, Some(PruneRefusal::SteepDrop));
        assert_eq!(outcome.unseen, 11);
        assert_eq!(db.get_tracks_count(None).unwrap(), 20);

        let outcome = db.reconcile_seen_tracks(&all[..10], &[], false).unwrap();
        assert_eq!(outcome.refused, None);
        assert_eq!(outcome.marked_missing, 10);
        assert_eq!(db.get_tracks_count(None).unwrap(), 10);
    }

    #[test]
    fn prune_refusal_thresholds() {
        assert_eq!(prune_refusal(5, 5, 0, false), None);
        assert_eq!(prune_refusal(0, 3, 3, false), Some(PruneRefusal::EmptyWalk));
        assert_eq!(prune_refusal(1, 3, 2, false), None);
        assert_eq!(prune_refusal(4, 9, 5, false), None);
        assert_eq!(prune_refusal(5, 10, 5, false), None);
        assert_eq!(
            prune_refusal(4, 10, 6, false),
            Some(PruneRefusal::SteepDrop)
        );
        assert_eq!(prune_refusal(4, 10, 6, true), None);
    }

    #[test]
    fn reconcile_handles_more_ids_than_sqlite_bind_limit() {
        let mut db = open_test_db();
        let all = ids("t", 40_000);
        seed_tracks(&mut db, &all);

        let outcome = db.reconcile_seen_tracks(&all[100..], &[], false).unwrap();
        assert_eq!(outcome.seen, 39_900);
        assert_eq!(outcome.marked_missing, 100);
        assert_eq!(db.get_tracks_count(None).unwrap(), 39_900);
        assert_eq!(missing_flag(&db, &all[0]), 1);
        assert_eq!(missing_flag(&db, &all[100]), 0);
    }

    #[test]
    fn unreadable_lost_found_protects_only_tracks_under_it() {
        let mut db = open_test_db();
        seed_tracks(
            &mut db,
            &[
                "lost+found/hidden.flac".into(),
                "album/keep.flac".into(),
                "album/gone.flac".into(),
            ],
        );

        let outcome = db
            .reconcile_seen_tracks(&["album/keep.flac".into()], &["lost+found".into()], false)
            .unwrap();
        assert_eq!(outcome.refused, None);
        assert_eq!(outcome.protected, 1);
        assert_eq!(outcome.marked_missing, 1);
        assert_eq!(missing_flag(&db, "lost+found/hidden.flac"), 0);
        assert_eq!(missing_flag(&db, "album/keep.flac"), 0);
        assert_eq!(missing_flag(&db, "album/gone.flac"), 1);
    }

    #[test]
    fn unreadable_prefix_does_not_protect_sibling_with_shared_stem() {
        let mut db = open_test_db();
        seed_tracks(
            &mut db,
            &[
                "a/track.flac".into(),
                "ab/track.flac".into(),
                "keep.flac".into(),
            ],
        );

        let outcome = db
            .reconcile_seen_tracks(&["keep.flac".into()], &["a".into()], false)
            .unwrap();
        assert_eq!(outcome.refused, None);
        assert_eq!(missing_flag(&db, "a/track.flac"), 0);
        assert_eq!(missing_flag(&db, "ab/track.flac"), 1);
        assert!(!track_id_under_prefix("ab/track.flac", "a"));
        assert!(track_id_under_prefix("a/track.flac", "a"));
        assert!(track_id_under_prefix("a", "a"));
    }

    #[test]
    fn large_drop_override_marks_missing_and_keeps_user_data() {
        let mut db = open_test_db();
        let all = ids("t", 20);
        seed_tracks(&mut db, &all);
        attach_user_data(&db, &all[19]);

        let refused = db.reconcile_seen_tracks(&all[..9], &[], false).unwrap();
        assert_eq!(refused.refused, Some(PruneRefusal::SteepDrop));
        assert_eq!(missing_flag(&db, &all[19]), 0);

        let outcome = db.reconcile_seen_tracks(&all[..9], &[], true).unwrap();
        assert_eq!(outcome.refused, None);
        assert_eq!(outcome.marked_missing, 11);
        assert_eq!(missing_flag(&db, &all[19]), 1);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM favorites"), 1);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM playlist_tracks"), 1);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM play_history"), 1);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM listening_stats"), 1);
        assert!(db
            .ensure_track_available(&all[19])
            .unwrap_err()
            .contains("file unavailable"));
        db.ensure_track_available(&all[0]).unwrap();
    }

    fn temp_db() -> (std::path::PathBuf, Database) {
        let dir = std::env::temp_dir().join(format!("brook-db-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Database::open(&dir.join("test.db")).unwrap();
        (dir, db)
    }

    fn insert_track(db: &mut Database, id: &str, title: &str, artist: Option<&str>) {
        let file = ScannedFile {
            id: id.into(),
            relative_path: id.into(),
            absolute_path: format!("/music/{id}"),
            extension: "flac".into(),
            file_size: 1,
            modified_ms: 1,
            has_lrc: false,
            lrc_path: None,
        };
        let meta = TrackMetadata {
            title: Some(title.into()),
            artist: artist.map(Into::into),
            album: None,
            genre: None,
            year: None,
            duration_secs: None,
            embedded_lyrics: None,
            replay_gain_track_db: None,
            replay_gain_track_peak: None,
        };
        db.upsert_track(&file, &meta).unwrap();
    }

    #[test]
    fn escape_like_escapes_wildcards_and_backslash() {
        assert_eq!(escape_like("plain"), "plain");
        assert_eq!(escape_like("100%"), "100\\%");
        assert_eq!(escape_like("a_b"), "a\\_b");
        assert_eq!(escape_like("c:\\x"), "c:\\\\x");
        assert_eq!(like_contains("_%"), "%\\_\\%%");
    }

    #[test]
    fn track_search_treats_wildcards_literally() {
        use crate::models::TrackFilter;

        let (dir, mut db) = temp_db();
        insert_track(&mut db, "a.flac", "100% Pure", None);
        insert_track(&mut db, "b.flac", "1000 Pure", None);
        insert_track(&mut db, "c.flac", "snake_case", None);
        insert_track(&mut db, "d.flac", "snakeXcase", None);
        insert_track(&mut db, "e.flac", "back\\slash", None);

        let search = |q: &str| {
            let filter = TrackFilter {
                query: Some(q.into()),
                ..Default::default()
            };
            let ids: Vec<String> = db
                .get_tracks(Some(&filter))
                .unwrap()
                .into_iter()
                .map(|t| t.id)
                .collect();
            assert_eq!(db.get_tracks_count(Some(&filter)).unwrap(), ids.len());
            ids
        };
        assert_eq!(search("100%"), vec!["a.flac"]);
        assert_eq!(search("e_c"), vec!["c.flac"]);
        assert_eq!(search("k\\s"), vec!["e.flac"]);

        let hits: serde_json::Value =
            serde_json::from_str(&db.search_library_json("_c").unwrap()).unwrap();
        let tracks = hits["tracks"].as_array().unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0]["id"], "c.flac");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn smart_text_rules_treat_wildcards_literally() {
        use crate::models::{SmartPlaylistConfig, SmartPlaylistRule};

        let (dir, mut db) = temp_db();
        insert_track(&mut db, "a.flac", "a", Some("50% Off"));
        insert_track(&mut db, "b.flac", "b", Some("50 Cent"));
        let config = SmartPlaylistConfig {
            rules: vec![SmartPlaylistRule {
                field: "artist".into(),
                op: "startsWith".into(),
                value: "50%".into(),
            }],
            ..Default::default()
        };
        let tracks = db.evaluate_smart_playlist(&config).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].id, "a.flac");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn get_tracks_breaks_sort_ties_by_id_for_stable_pages() {
        use crate::models::TrackFilter;

        let (dir, mut db) = temp_db();
        for id in ["d.flac", "b.flac", "a.flac", "c.flac", "e.flac"] {
            insert_track(&mut db, id, "Same Title", None);
        }
        let page = |offset: i64, order: &str| {
            let filter = TrackFilter {
                sort_order: Some(order.into()),
                limit: Some(2),
                offset: Some(offset),
                ..Default::default()
            };
            db.get_tracks(Some(&filter))
                .unwrap()
                .into_iter()
                .map(|t| t.id)
                .collect::<Vec<_>>()
        };
        let mut all = Vec::new();
        for offset in [0, 2, 4] {
            all.extend(page(offset, "asc"));
        }
        assert_eq!(all, vec!["a.flac", "b.flac", "c.flac", "d.flac", "e.flac"]);
        assert_eq!(page(0, "desc"), vec!["a.flac", "b.flac"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn within_days_cutoff_saturates_instead_of_overflowing() {
        let now = 1_766_000_000_000;
        assert_eq!(within_days_cutoff(now, 1), now - MS_PER_DAY);
        assert_eq!(within_days_cutoff(now, 0), now);
        assert_eq!(within_days_cutoff(now, -5), now);
        assert_eq!(within_days_cutoff(now, i64::MAX), now - i64::MAX);
        assert_eq!(within_days_cutoff(i64::MIN, 1), i64::MIN);

        let rule = crate::models::SmartPlaylistRule {
            field: "lastPlayed".into(),
            op: "withinDays".into(),
            value: i64::MAX.to_string(),
        };
        assert!(smart_rule_fragment(&rule).is_some());
    }

    #[test]
    fn smart_playlist_validation_rejects_bad_input() {
        use crate::models::{SmartPlaylistConfig, SmartPlaylistRule};

        let rule = |field: &str, op: &str, value: &str| SmartPlaylistRule {
            field: field.into(),
            op: op.into(),
            value: value.into(),
        };
        let config = |rules: Vec<SmartPlaylistRule>| SmartPlaylistConfig {
            rules,
            ..Default::default()
        };

        assert_eq!(validate_playlist_name("  Mix  ").unwrap(), "Mix");
        assert!(validate_playlist_name("   ").is_err());
        assert!(validate_playlist_name(&"x".repeat(MAX_PLAYLIST_NAME_CHARS + 1)).is_err());

        // Everything the editor can produce is accepted, including blank rows.
        let editor = config(vec![
            rule("artist", "contains", ""),
            rule("title", "startsWith", "Intro"),
            rule("year", "gte", "1999"),
            rule("duration", "lt", "240.5"),
            rule("playCount", "eq", "3"),
            rule("liked", "is", "true"),
            rule("hasLyrics", "is", "false"),
            rule("lastPlayed", "withinDays", "30"),
            rule("lastPlayed", "never", ""),
            rule("year", "eq", ""),
        ]);
        assert!(validate_smart_playlist_config(&editor).is_ok());
        let sorted = SmartPlaylistConfig {
            sort_by: Some("playCount".into()),
            sort_order: Some("desc".into()),
            limit: Some(25),
            ..editor.clone()
        };
        assert!(validate_smart_playlist_config(&sorted).is_ok());

        for bad in [
            rule("bitrate", "is", "320"),
            rule("artist", "gt", "a"),
            rule("year", "contains", "19"),
            rule("year", "eq", "nineteen"),
            rule("duration", "gt", "NaN"),
            rule("liked", "is", "maybe"),
            rule("lastPlayed", "withinDays", "-1"),
            rule("lastPlayed", "withinDays", "9223372036854775807"),
            rule("title", "is", &"x".repeat(MAX_SMART_RULE_VALUE_CHARS + 1)),
        ] {
            assert!(
                validate_smart_playlist_config(&config(vec![bad.clone()])).is_err(),
                "accepted {bad:?}"
            );
        }

        let too_many = config(vec![rule("artist", "contains", "a"); MAX_SMART_RULES + 1]);
        assert!(validate_smart_playlist_config(&too_many).is_err());
        for (sort_by, sort_order, limit) in [
            (Some("bitrate"), None, None),
            (None, Some("sideways"), None),
            (None, None, Some(0)),
            (None, None, Some(-1)),
            (None, None, Some(MAX_SMART_LIMIT + 1)),
        ] {
            let bad = SmartPlaylistConfig {
                rules: Vec::new(),
                sort_by: sort_by.map(Into::into),
                sort_order: sort_order.map(Into::into),
                limit,
            };
            assert!(
                validate_smart_playlist_config(&bad).is_err(),
                "accepted {bad:?}"
            );
        }
    }

    #[test]
    fn update_smart_playlist_validates_and_trims_name() {
        use crate::models::{SmartPlaylistConfig, SmartPlaylistRule};

        let (dir, db) = temp_db();
        let created = db
            .create_smart_playlist("  Recent  ", &SmartPlaylistConfig::default())
            .unwrap();
        assert_eq!(created.name, "Recent");
        assert!(db
            .create_smart_playlist(" ", &SmartPlaylistConfig::default())
            .is_err());

        assert!(db
            .update_smart_playlist(&created.id, Some("  "), None)
            .is_err());
        let bad = SmartPlaylistConfig {
            rules: vec![SmartPlaylistRule {
                field: "nope".into(),
                op: "is".into(),
                value: "x".into(),
            }],
            ..Default::default()
        };
        assert!(db
            .update_smart_playlist(&created.id, None, Some(&bad))
            .is_err());
        // A rejected update leaves the stored playlist untouched.
        assert_eq!(db.get_playlist_by_id(&created.id).unwrap().name, "Recent");

        let renamed = db
            .update_smart_playlist(&created.id, Some("  Fresh  "), None)
            .unwrap();
        assert_eq!(renamed.name, "Fresh");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
