use crate::{editor, library};
use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

pub struct PreparedClip {
    path: PathBuf,
    directory: Option<PathBuf>,
    mix_revision: Option<u64>,
    retain: bool,
}

impl PreparedClip {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn prepare(input: &Path) -> Result<Self, String> {
        let Some(revision) = editor::saved_mix_revision(input)? else {
            return Ok(Self {
                path: input.to_owned(),
                directory: None,
                mix_revision: None,
                retain: false,
            });
        };
        let cached = clipboard_path(input, revision)?;
        if cached
            .symlink_metadata()
            .is_ok_and(|metadata| metadata.is_file() && metadata.len() > 0)
        {
            if editor::saved_mix_revision(input)? != Some(revision) {
                return Err("The audio mix changed during preparation. Try again.".into());
            }
            return Ok(Self {
                path: cached,
                directory: None,
                mix_revision: Some(revision),
                retain: false,
            });
        }
        let root = library::app_data_dir().join("transfer-renders");
        let size = input
            .metadata()
            .map_err(|_| "Could not read the selected video.".to_owned())?
            .len();
        library::require_free_space(
            &root,
            size.saturating_mul(2).saturating_add(128 * 1024 * 1024),
        )?;
        fs::create_dir_all(&root)
            .map_err(|_| "Could not create the video preparation folder.".to_owned())?;
        let directory = root.join(format!("mix-{}", library::unique_suffix()));
        fs::create_dir(&directory)
            .map_err(|_| "Could not prepare a temporary mixed video.".to_owned())?;
        match editor::render_saved_mix(input, &directory) {
            Ok(Some(path)) => {
                let prepared = Self {
                    path,
                    directory: Some(directory),
                    mix_revision: Some(revision),
                    retain: false,
                };
                if editor::saved_mix_revision(input)? != Some(revision) {
                    return Err("The audio mix changed during preparation. Try again.".into());
                }
                Ok(prepared)
            }
            Ok(None) => {
                let _ = fs::remove_dir(&directory);
                Err("The saved audio mix no longer matches this video. Reopen it and save the mix again.".into())
            }
            Err(error) => {
                let _ = fs::remove_dir(&directory);
                Err(error)
            }
        }
    }

    pub fn prepare_clipboard(input: &Path) -> Result<Self, String> {
        let mut prepared = Self::prepare(input)?;
        let Some(revision) = prepared.mix_revision else {
            return Ok(prepared);
        };
        if editor::saved_mix_revision(input)? != Some(revision) {
            return Err("The audio mix changed during preparation. Try again.".into());
        }
        let cached = clipboard_path(input, revision)?;
        prepared.cache_for_clipboard(cached)?;
        Ok(prepared)
    }

    fn owns_temporary_render(&self) -> bool {
        self.directory.as_ref().is_some_and(|directory| {
            self.path.parent() == Some(directory.as_path())
                && directory.parent()
                    == Some(library::app_data_dir().join("transfer-renders").as_path())
        })
    }

    fn cache_for_clipboard(&mut self, cached: PathBuf) -> Result<(), String> {
        if self.path != cached {
            if !self.owns_temporary_render() {
                return Err(
                    "Only a prepared audio render can be moved to the clipboard cache.".into(),
                );
            }
            let parent = cached
                .parent()
                .ok_or_else(|| "Invalid video cache folder.".to_owned())?;
            fs::create_dir_all(parent)
                .map_err(|_| "Could not create the clipboard video folder.".to_owned())?;
            fs::rename(&self.path, &cached)
                .map_err(|_| "Could not preserve the mixed video for the clipboard.".to_owned())?;
            if let Some(directory) = self.directory.take() {
                let _ = fs::remove_dir(directory);
            }
            self.path = cached;
        }
        self.retain = true;
        Ok(())
    }
}

fn clipboard_path(input: &Path, revision: u64) -> Result<PathBuf, String> {
    let path = input
        .canonicalize()
        .map_err(|_| "Could not identify the selected video.".to_owned())?;
    let metadata = path
        .metadata()
        .map_err(|_| "Could not read the selected video.".to_owned())?;
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    metadata.len().hash(&mut hasher);
    metadata.modified().ok().hash(&mut hasher);
    revision.hash(&mut hasher);
    Ok(library::app_data_dir()
        .join("clipboard-videos")
        .join(format!("mix-{:016x}.mp4", hasher.finish())))
}

impl Drop for PreparedClip {
    fn drop(&mut self) {
        if !self.retain
            && self.owns_temporary_render()
            && let Some(directory) = &self.directory
        {
            let _ = fs::remove_file(&self.path);
            let _ = fs::remove_dir(directory);
        }
    }
}
