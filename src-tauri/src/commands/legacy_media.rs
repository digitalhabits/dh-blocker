//! Older desktop builds copied custom start-screen media beside the data file.
//! Never traverse paths from saved schedules or the WebView, or touch shared imports.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use tauri::AppHandle;

fn media_files(data: &Path) -> io::Result<Vec<PathBuf>> {
    if !data.is_absolute() {
        return Err(io::Error::other("Cannot locate the user data directory"));
    }
    let root = data.with_file_name("overlay-assets");
    let mut files = Vec::new();
    match root.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(files),
        Err(e) => return Err(e),
        Ok(meta) if !meta.is_dir() => return Ok(files),
        Ok(_) => {}
    }
    // The old writer used overlay-assets/<id>/<asset>.<extension>. Leave
    // unrelated files and links alone, even inside this dedicated directory.
    for entry in fs::read_dir(root)? {
        let folder = entry?;
        if !folder.file_type()?.is_dir() {
            continue;
        }
        for item in fs::read_dir(folder.path())? {
            let item = item?;
            let path = item.path();
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default();
            if item.file_type()?.is_file()
                && matches!(
                    ext,
                    "png"
                        | "jpg"
                        | "jpeg"
                        | "gif"
                        | "webp"
                        | "webm"
                        | "ogg"
                        | "wav"
                        | "mp4"
                        | "m4a"
                )
            {
                files.push(path);
            }
        }
    }
    Ok(files)
}

fn delete_media(data: &Path) -> io::Result<()> {
    for path in media_files(data)? {
        fs::remove_file(path)?;
    }
    Ok(())
}

#[tauri::command]
pub async fn has_legacy_media(app: AppHandle) -> Result<bool, String> {
    media_files(&super::data::get_data_path(&app))
        .map(|files| !files.is_empty())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn delete_legacy_media(app: AppHandle) -> Result<(), String> {
    delete_media(&super::data::get_data_path(&app)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_removes_the_current_users_copied_media() {
        let dir = std::env::temp_dir().join(format!(
            "legacy-media-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let data = dir.join("redd-block-data.json");
        assert!(media_files(&data).unwrap().is_empty());
        let assets = dir.join("overlay-assets");
        let folder = assets.join("space");
        fs::create_dir_all(&folder).unwrap();
        let other = dir.join("original.png");
        for file in [
            &data,
            &other,
            &folder.join("note.txt"),
            &folder.join("voice.m4a"),
            &folder.join("photo.png"),
        ] {
            fs::write(file, b"preserve").unwrap();
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&dir, assets.join("linked")).unwrap();
        assert_eq!(media_files(&data).unwrap().len(), 2);
        delete_media(&data).unwrap();
        assert!(!folder.join("photo.png").exists() && !folder.join("voice.m4a").exists());
        assert!(media_files(&data).unwrap().is_empty());
        delete_media(&data).unwrap();
        for file in [data, other, folder.join("note.txt")] {
            assert_eq!(fs::read(file).unwrap(), b"preserve");
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
