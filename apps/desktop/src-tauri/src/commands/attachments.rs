//! Received attachments (docs/DAILY_DRIVER_PLAN.md §4): the two reads go
//! through the dispatcher like every other read; Open, Quick Look, Save and
//! the thumbnail are shell work because they touch the desktop, not Riddle.
//!
//! Every file command takes a `path` the frontend got back from
//! `fetch_attachment` and refuses anything that does not resolve (symlinks
//! followed) to a file under the attachment cache. The webview is the least
//! trusted part of the app: a sanitiser slip must not turn into "open or
//! copy any file on this Mac". None of this is an Action: nothing changes
//! in Riddle or at Gmail, and Activity never records what was opened.

use crate::state::AppState;
use base64::Engine;
use riddle_errors::{Result, RiddleError};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use tauri::State;
use tauri_plugin_opener::OpenerExt;

#[tauri::command]
pub async fn fetch_attachment(
    state: State<'_, AppState>,
    dig_id: String,
    message_id: String,
    attachment_id: String,
) -> Result<Value> {
    super::more::route(
        &state,
        "fetch_attachment",
        json!({ "digId": dig_id, "messageId": message_id, "attachmentId": attachment_id }),
    )
    .await
}

#[tauri::command]
pub async fn inline_images(
    state: State<'_, AppState>,
    dig_id: String,
    message_id: String,
) -> Result<Value> {
    super::more::route(
        &state,
        "inline_images",
        json!({ "digId": dig_id, "messageId": message_id }),
    )
    .await
}

/// The file a `path` names, provided it is a real file under the attachment
/// cache. Both sides are canonicalised so a symlink planted in the cache, or
/// a `..` in the request, cannot point outside it.
fn cached_file(state: &AppState, path: &str) -> Result<PathBuf> {
    let requested = Path::new(path);
    if !requested.is_absolute() {
        return Err(RiddleError::invalid("attachment path must be absolute"));
    }
    let outside = || RiddleError::invalid("path is not a cached attachment");
    let root = state
        .app
        .attachment_cache_dir()
        .canonicalize()
        .map_err(|_| outside())?;
    let real = requested
        .canonicalize()
        .map_err(|_| RiddleError::not_found("attachment file"))?;
    if !real.starts_with(&root) || !real.is_file() {
        return Err(outside());
    }
    Ok(real)
}

fn absolute_dir(dir: &str) -> Result<PathBuf> {
    let p = PathBuf::from(dir);
    if !p.is_absolute() || !p.is_dir() {
        return Err(RiddleError::invalid(
            "destination must be an existing folder",
        ));
    }
    Ok(p)
}

/// `name` in `dir`, or `name (2)`, `name (3)`… when that is taken: Save all
/// never replaces a file the user did not name.
fn unique_target(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    (2..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .expect("an unbounded range always yields a free name")
}

/// Open with the default app. Kept in Rust (rather than the opener plugin's
/// `openPath` from the webview) so the cache-directory check above is the
/// one gate: a capability scope would have to spell the profile-specific
/// cache path, and `RIDDLE_DATA_DIR` moves it.
#[tauri::command]
pub async fn open_attachment(state: State<'_, AppState>, path: String) -> Result<()> {
    let file = cached_file(&state, &path)?;
    state
        .handle
        .opener()
        .open_path(file.to_string_lossy().into_owned(), None::<&str>)
        .map_err(|e| RiddleError::internal(format!("could not open the attachment: {e}")))
}

/// Show the cached file in the Finder (or the platform's file manager).
#[tauri::command]
pub async fn reveal_attachment(state: State<'_, AppState>, path: String) -> Result<()> {
    let file = cached_file(&state, &path)?;
    state
        .handle
        .opener()
        .reveal_item_in_dir(&file)
        .map_err(|e| RiddleError::internal(format!("could not reveal the attachment: {e}")))
}

/// Quick Look: `qlmanage -p`, detached, so the preview outlives the call
/// and never holds the IPC thread. macOS only; the button is absent
/// elsewhere.
#[tauri::command]
pub async fn quick_look(state: State<'_, AppState>, path: String) -> Result<()> {
    let file = cached_file(&state, &path)?;
    #[cfg(target_os = "macos")]
    {
        use std::process::{Command, Stdio};
        Command::new("qlmanage")
            .arg("-p")
            .arg(&file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| RiddleError::internal(format!("Quick Look did not start: {e}")))?;
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = file;
        Err(RiddleError::invalid("Quick Look is macOS only"))
    }
}

/// Copy one cached attachment to `to`, a path the user chose in the save
/// dialog (which already asked before replacing a file). Returns `to`.
#[tauri::command]
pub async fn save_attachment(
    state: State<'_, AppState>,
    path: String,
    to: String,
) -> Result<String> {
    let file = cached_file(&state, &path)?;
    let target = PathBuf::from(&to);
    if !target.is_absolute() {
        return Err(RiddleError::invalid("destination must be an absolute path"));
    }
    std::fs::copy(&file, &target)
        .map_err(|e| RiddleError::internal(format!("could not save the attachment: {e}")))?;
    Ok(to)
}

#[derive(Debug, Deserialize)]
pub struct SaveItem {
    pub path: String,
    /// The name the message gave the attachment; sanitised before use.
    pub filename: String,
}

/// Save all: every item into `dir`, a folder the user chose, under its own
/// (sanitised) name, suffixed when a file of that name is already there.
/// Returns the paths written.
#[tauri::command]
pub async fn save_attachments(
    state: State<'_, AppState>,
    items: Vec<SaveItem>,
    dir: String,
) -> Result<Vec<String>> {
    let dir = absolute_dir(&dir)?;
    let mut written = Vec::with_capacity(items.len());
    for item in items {
        let file = cached_file(&state, &item.path)?;
        let target = unique_target(
            &dir,
            &riddle_app::attachments::safe_filename(&item.filename),
        );
        std::fs::copy(&file, &target)
            .map_err(|e| RiddleError::internal(format!("could not save an attachment: {e}")))?;
        written.push(target.to_string_lossy().into_owned());
    }
    Ok(written)
}

/// Raster image types a chip may show as a thumbnail; SVG is left out (it
/// is a document, not a picture, and the sender wrote it).
const THUMBNAIL_TYPES: &[&str] = &[
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/bmp",
];

/// A cached image as a `data:` URI for the chip's thumbnail, the same way
/// inline images reach the body. Only raster types, only up to the inline
/// size cap; anything else is an icon.
#[tauri::command]
pub async fn attachment_preview(
    state: State<'_, AppState>,
    path: String,
    mime_type: String,
) -> Result<String> {
    let file = cached_file(&state, &path)?;
    let mime = mime_type.to_ascii_lowercase();
    if !THUMBNAIL_TYPES.contains(&mime.as_str()) {
        return Err(RiddleError::invalid("not an image type a chip previews"));
    }
    let len = std::fs::metadata(&file)?.len();
    if len > riddle_app::attachments::INLINE_MAX_BYTES {
        return Err(RiddleError::invalid("image too large to preview"));
    }
    let bytes = std::fs::read(&file)?;
    Ok(format!(
        "data:{mime};base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    ))
}

#[cfg(test)]
mod tests {
    use super::unique_target;

    #[test]
    fn a_taken_name_gets_a_counter_before_its_extension() {
        let dir = std::env::temp_dir().join(format!("riddle-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("invoice.pdf"), b"x").unwrap();
        std::fs::write(dir.join("invoice (2).pdf"), b"x").unwrap();
        assert_eq!(
            unique_target(&dir, "invoice.pdf"),
            dir.join("invoice (3).pdf")
        );
        assert_eq!(unique_target(&dir, "notes"), dir.join("notes"));
        std::fs::write(dir.join("notes"), b"x").unwrap();
        assert_eq!(unique_target(&dir, "notes"), dir.join("notes (2)"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
