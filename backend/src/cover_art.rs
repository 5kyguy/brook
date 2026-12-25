use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use lofty::file::TaggedFileExt;
use lofty::picture::{MimeType, PictureType};
use lofty::probe::Probe;
use serde::Serialize;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumArtPayload {
    pub data: Vec<u8>,
    pub mime_type: String,
}

/// Long edge of a list thumbnail, in pixels. Lists render covers at ~40px, so
/// 96px keeps them sharp on hidpi without shipping the full image per row.
pub const THUMB_SIZE: u32 = 96;

pub fn get_cover(
    covers_dir: &Path,
    audio_path: &Path,
    track_id: &str,
) -> Result<Option<AlbumArtPayload>, String> {
    std::fs::create_dir_all(covers_dir).map_err(|e| e.to_string())?;

    if let Some(cached) = read_cached_cover(covers_dir, track_id)? {
        return Ok(Some(cached));
    }

    let Some((data, mime_type)) = extract_cover(audio_path)? else {
        return Ok(None);
    };

    let ext = ext_for_mime(&mime_type);
    let cache_path = cache_path_for(covers_dir, track_id, ext);
    write_atomic(&cache_path, &data)?;

    Ok(Some(AlbumArtPayload { data, mime_type }))
}

/// A small (96px) JPEG thumbnail for list rows. Generated from the full
/// cover on first request and cached as `<key>.thumb.jpg` beside it. The
/// player still uses [`get_cover`] for the full-resolution image.
pub fn get_cover_thumb(
    covers_dir: &Path,
    audio_path: &Path,
    track_id: &str,
) -> Result<Option<AlbumArtPayload>, String> {
    std::fs::create_dir_all(covers_dir).map_err(|e| e.to_string())?;

    let thumb_path = thumb_path_for(covers_dir, track_id);
    if let Ok(data) = std::fs::read(&thumb_path) {
        if !data.is_empty() {
            return Ok(Some(AlbumArtPayload {
                data,
                mime_type: "image/jpeg".to_string(),
            }));
        }
    }

    let Some((full, _mime)) = full_cover_bytes(covers_dir, audio_path, track_id)? else {
        return Ok(None);
    };

    let thumb = resize_to_thumb(&full)?;
    write_atomic(&thumb_path, &thumb)?;

    Ok(Some(AlbumArtPayload {
        data: thumb,
        mime_type: "image/jpeg".to_string(),
    }))
}

/// Returns the full cover bytes, reading the on-disk cache if present, or
/// extracting from `audio_path` and writing the cache if not.
fn full_cover_bytes(
    covers_dir: &Path,
    audio_path: &Path,
    track_id: &str,
) -> Result<Option<(Vec<u8>, String)>, String> {
    if let Some(cached) = read_cached_cover(covers_dir, track_id)? {
        return Ok(Some((cached.data, cached.mime_type)));
    }
    let Some((data, mime_type)) = extract_cover(audio_path)? else {
        return Ok(None);
    };
    let ext = ext_for_mime(&mime_type);
    let cache_path = cache_path_for(covers_dir, track_id, ext);
    write_atomic(&cache_path, &data)?;
    Ok(Some((data, mime_type)))
}

fn resize_to_thumb(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(bytes)
        .map_err(|e| format!("Failed to decode cover for thumb: {e}"))?;
    // `thumbnail` preserves aspect ratio and is faster than a full Lanczos
    // resize; 96px is small enough that the quality difference is invisible.
    let thumb = img.thumbnail(THUMB_SIZE, THUMB_SIZE);
    let mut out = std::io::Cursor::new(Vec::with_capacity(8 * 1024));
    thumb
        .write_to(&mut out, image::ImageFormat::Jpeg)
        .map_err(|e| format!("Failed to encode thumb: {e}"))?;
    Ok(out.into_inner())
}

fn read_cached_cover(covers_dir: &Path, track_id: &str) -> Result<Option<AlbumArtPayload>, String> {
    let Some(path) = cached_cover_path(covers_dir, track_id) else {
        return Ok(None);
    };
    let data = std::fs::read(&path).map_err(|e| e.to_string())?;
    if data.is_empty() {
        return Ok(None);
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("jpg");
    let mime_type = sniff_image_mime(&data)
        .map(str::to_string)
        .unwrap_or_else(|| mime_for_ext(ext));
    Ok(Some(AlbumArtPayload { data, mime_type }))
}

/// Extensions a full cover can be cached under, one per supported MIME type.
const CACHE_EXTS: [&str; 6] = ["jpg", "png", "gif", "webp", "bmp", "tiff"];

/// Path of the cached full cover for `track_id`, if one has been written.
/// Shared with MPRIS so its `artUrl` sees every extension the cache writes.
pub fn cached_cover_path(covers_dir: &Path, track_id: &str) -> Option<PathBuf> {
    CACHE_EXTS
        .iter()
        .map(|ext| cache_path_for(covers_dir, track_id, ext))
        .find(|path| path.is_file())
}

fn cache_path_for(covers_dir: &Path, track_id: &str, ext: &str) -> PathBuf {
    covers_dir.join(format!("{}.{}", cache_key(track_id), ext))
}

fn thumb_path_for(covers_dir: &Path, track_id: &str) -> PathBuf {
    covers_dir.join(format!("{}.thumb.jpg", cache_key(track_id)))
}

/// SHA-256 hex digest of the track id. Track ids are relative paths, so a
/// plain character substitution let distinct ids (`a/b` vs `a__b`) share a
/// cache file and let long paths exceed the file name limit.
fn cache_key(track_id: &str) -> String {
    let digest = Sha256::digest(track_id.as_bytes());
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// Write `data` to a unique temp file beside `path`, then rename it into
/// place, so a concurrent reader or a crash never sees a half-written cover.
fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = path
        .parent()
        .ok_or_else(|| format!("No parent directory for {}", path.display()))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = dir.join(format!(
        ".{name}.{}.{nanos}.{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut file| {
            file.write_all(data)?;
            file.flush()
        })
        .and_then(|()| std::fs::rename(&tmp, path));
    if let Err(error) = result {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Failed to write {}: {error}", path.display()));
    }
    Ok(())
}

fn extract_cover(path: &Path) -> Result<Option<(Vec<u8>, String)>, String> {
    let tagged = Probe::open(path)
        .map_err(|e| format!("Failed to open {}: {e}", path.display()))?
        .read()
        .map_err(|e| format!("Failed to read tags from {}: {e}", path.display()))?;

    let tag = tagged.primary_tag().or_else(|| tagged.first_tag());
    let Some(tag) = tag else {
        return Ok(None);
    };

    let picture = tag
        .get_picture_type(PictureType::CoverFront)
        .or_else(|| tag.pictures().first());

    let Some(picture) = picture else {
        return Ok(None);
    };

    let data = picture.data().to_vec();
    if data.is_empty() {
        return Ok(None);
    }

    // Tags often mislabel the picture (or omit the MIME), so trust the bytes
    // first and fall back to the tag only for formats we cannot sniff.
    let mime_type = sniff_image_mime(&data)
        .map(str::to_string)
        .or_else(|| picture.mime_type().map(mime_type_string))
        .unwrap_or_else(|| "image/jpeg".to_string());
    Ok(Some((data, mime_type)))
}

fn mime_type_string(mime: &MimeType) -> String {
    match mime {
        MimeType::Jpeg => "image/jpeg".to_string(),
        MimeType::Png => "image/png".to_string(),
        MimeType::Gif => "image/gif".to_string(),
        MimeType::Tiff => "image/tiff".to_string(),
        MimeType::Bmp => "image/bmp".to_string(),
        MimeType::Unknown(s) if !s.is_empty() => normalize_mime(s),
        _ => "image/jpeg".to_string(),
    }
}

/// Lower-case a tag MIME and fold the common non-standard aliases.
fn normalize_mime(mime: &str) -> String {
    let lower = mime.trim().to_ascii_lowercase();
    match lower.as_str() {
        "image/jpg" | "image/pjpeg" => "image/jpeg".to_string(),
        "image/x-png" => "image/png".to_string(),
        "image/x-ms-bmp" | "image/x-bmp" => "image/bmp".to_string(),
        _ => lower,
    }
}

/// Detect the image format from its magic bytes.
fn sniff_image_mime(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        Some("image/webp")
    } else if data.starts_with(b"BM") {
        Some("image/bmp")
    } else if data.starts_with(b"II*\0") || data.starts_with(b"MM\0*") {
        Some("image/tiff")
    } else {
        None
    }
}

fn ext_for_mime(mime: &str) -> &'static str {
    match normalize_mime(mime).as_str() {
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "image/bmp" => "bmp",
        "image/tiff" => "tiff",
        _ => "jpg",
    }
}

fn mime_for_ext(ext: &str) -> String {
    match ext {
        "png" => "image/png".to_string(),
        "gif" => "image/gif".to_string(),
        "webp" => "image/webp".to_string(),
        "bmp" => "image/bmp".to_string(),
        "tiff" => "image/tiff".to_string(),
        _ => "image/jpeg".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "brook-cover-test-{name}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn cache_key_is_sha256_hex() {
        assert_eq!(
            cache_key(""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            cache_key("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn cache_key_does_not_collide_on_separator_lookalikes() {
        assert_ne!(cache_key("a/b.flac"), cache_key("a__b.flac"));
        let long = "x/".repeat(400);
        assert_eq!(cache_key(&long).len(), 64);
    }

    #[test]
    fn sniffs_image_formats_from_magic_bytes() {
        assert_eq!(
            sniff_image_mime(&[0xFF, 0xD8, 0xFF, 0xE0]),
            Some("image/jpeg")
        );
        assert_eq!(
            sniff_image_mime(b"\x89PNG\r\n\x1a\n...."),
            Some("image/png")
        );
        assert_eq!(sniff_image_mime(b"GIF89a...."), Some("image/gif"));
        assert_eq!(sniff_image_mime(b"GIF87a...."), Some("image/gif"));
        assert_eq!(
            sniff_image_mime(b"RIFF\0\0\0\0WEBPVP8 "),
            Some("image/webp")
        );
        assert_eq!(sniff_image_mime(b"BM......"), Some("image/bmp"));
        assert_eq!(sniff_image_mime(b"II*\0...."), Some("image/tiff"));
        assert_eq!(sniff_image_mime(b"not an image"), None);
        assert_eq!(sniff_image_mime(b"RIFF\0\0\0\0WAVE"), None);
    }

    #[test]
    fn maps_mime_to_extension_and_back() {
        for (mime, ext) in [
            ("image/jpeg", "jpg"),
            ("image/png", "png"),
            ("image/gif", "gif"),
            ("image/webp", "webp"),
            ("image/bmp", "bmp"),
            ("image/tiff", "tiff"),
        ] {
            assert_eq!(ext_for_mime(mime), ext);
            assert_eq!(mime_for_ext(ext), mime);
            assert!(CACHE_EXTS.contains(&ext));
        }
        assert_eq!(ext_for_mime("IMAGE/JPG"), "jpg");
        assert_eq!(ext_for_mime("image/x-png"), "png");
        assert_eq!(ext_for_mime("application/octet-stream"), "jpg");
    }

    #[test]
    fn gif_cover_is_found_again_after_caching() {
        let dir = temp_dir("gif");
        let gif = b"GIF89a\x01\x00\x01\x00".to_vec();
        let path = cache_path_for(&dir, "Artist/song.mp3", ext_for_mime("image/gif"));
        write_atomic(&path, &gif).unwrap();

        assert_eq!(cached_cover_path(&dir, "Artist/song.mp3"), Some(path));
        let cached = read_cached_cover(&dir, "Artist/song.mp3").unwrap().unwrap();
        assert_eq!(cached.mime_type, "image/gif");
        assert_eq!(cached.data, gif);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_atomic_replaces_file_and_leaves_no_temp_files() {
        let dir = temp_dir("atomic");
        let path = dir.join("cover.jpg");
        write_atomic(&path, b"first").unwrap();
        write_atomic(&path, b"second").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"second");
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["cover.jpg".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_atomic_cleans_up_temp_file_on_failure() {
        let dir = temp_dir("atomic-fail");
        // Renaming a file onto an existing directory fails after the temp
        // file was written, which must not leave the temp file behind.
        let target = dir.join("cover.jpg");
        std::fs::create_dir_all(target.join("child")).unwrap();
        assert!(write_atomic(&target, b"data").is_err());
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["cover.jpg".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
