//! Editing a post from the apps: replacing a picture post's image with a
//! better copy (an upscale made on the phone). The file is checked here
//! (picture magic bytes, size) before anything is sent, then streamed from
//! disk to `POST /api/media/{id}/replace`; the server keeps the post's
//! title, likes, comments and links and rebuilds its thumbnails.

use crate::{CoreError, NyxCore, transport::FormFile};
use std::collections::HashMap;

/// Largest picture the apps send (Cloudflare's tunnel refuses bigger requests).
pub const MAX_REPLACE_BYTES: u64 = 95 * 1024 * 1024;

/// The picture type of a file's first bytes, as (mime, extension).
pub fn picture_type(head: &[u8]) -> Option<(&'static str, &'static str)> {
    if head.len() >= 12 && &head[..4] == b"RIFF" && &head[8..12] == b"WEBP" {
        return Some(("image/webp", "webp"));
    }
    if head.len() >= 12 && &head[4..8] == b"ftyp" {
        let brand = &head[8..12];
        if brand == b"avif" || brand == b"avis" {
            return Some(("image/avif", "avif"));
        }
        return None;
    }
    if head.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(("image/jpeg", "jpg"));
    }
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(("image/png", "png"));
    }
    if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        return Some(("image/gif", "gif"));
    }
    if head.starts_with(b"BM") && head.len() >= 14 {
        return Some(("image/bmp", "bmp"));
    }
    None
}

/// Why a picked file can't replace a picture, if it can't.
pub fn replace_problem(head: &[u8], size: u64) -> Option<String> {
    if size == 0 {
        return Some("That file is empty.".into());
    }
    if size > MAX_REPLACE_BYTES {
        return Some(format!("Pictures must be under {} MB.", MAX_REPLACE_BYTES / (1024 * 1024)));
    }
    if picture_type(head).is_none() {
        return Some("Pick a JPEG, PNG, WebP, GIF, AVIF or BMP picture.".into());
    }
    None
}

#[uniffi::export]
impl NyxCore {
    /// Replaces picture post `media_id`'s image with the file at
    /// `file_path`. Returns the server's reply (`{"media": …}`) for the
    /// app to decode; the media caches are cleared.
    pub async fn replace_media_image(&self, media_id: i64, file_path: String) -> Result<Vec<u8>, CoreError> {
        let (head, size) = {
            use std::io::Read;
            let mut f = std::fs::File::open(&file_path).map_err(|e| CoreError::Network { message: format!("Couldn't open the picture: {e}") })?;
            let size = f.metadata().map(|m| m.len()).unwrap_or(0);
            let mut buf = vec![0u8; 32];
            let n = f.read(&mut buf).unwrap_or(0);
            buf.truncate(n);
            (buf, size)
        };
        if let Some(problem) = replace_problem(&head, size) {
            return Err(CoreError::Server { status_code: 400, message: problem });
        }
        let (mime, ext) = picture_type(&head).unwrap_or(("image/jpeg", "jpg"));
        let file = FormFile { field_name: "file".into(), file_name: format!("replacement.{ext}"), mime_type: mime.into(), path: Some(file_path), data: None };
        let out = self.upload(format!("/api/media/{media_id}/replace"), HashMap::new(), file).await?;
        self.clear_cache("/api/media".into());
        self.clear_cache("/api/me/media".into());
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn knows_pictures_by_their_bytes() {
        assert_eq!(picture_type(b"\x89PNG\r\n\x1a\n0000").map(|t| t.0), Some("image/png"));
        assert_eq!(picture_type(&[0xFF, 0xD8, 0xFF, 0xE0]).map(|t| t.0), Some("image/jpeg"));
        assert_eq!(picture_type(b"RIFF\0\0\0\0WEBPVP8 ").map(|t| t.0), Some("image/webp"));
        assert_eq!(picture_type(b"\0\0\0\x1cftypavif").map(|t| t.0), Some("image/avif"));
        assert_eq!(picture_type(b"\0\0\0\x1cftypheic"), None);
        assert_eq!(picture_type(b"\0\0\0\x18ftypmp42"), None);
        assert_eq!(picture_type(b"hello"), None);
    }

    #[test]
    fn refuses_empty_huge_and_non_pictures() {
        let png = b"\x89PNG\r\n\x1a\n0000";
        assert!(replace_problem(png, 1000).is_none());
        assert!(replace_problem(png, 0).is_some());
        assert!(replace_problem(png, MAX_REPLACE_BYTES + 1).is_some());
        assert!(replace_problem(b"not a picture", 1000).is_some());
    }
}
