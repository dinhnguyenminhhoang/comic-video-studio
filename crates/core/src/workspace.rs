use anyhow::{Context, Result};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

/// Manages the on-disk project workspace directory layout.
///
/// Layout:
/// `<root>/library.db`
/// `<root>/series/<series-slug>/chapters/<chapter-num>/{source,pages,clean,masks,ai,audio,render/parts}`
/// `<root>/logs/`
/// `<root>/cache/`
#[derive(Debug, Clone)]
pub struct Workspace {
    root: PathBuf,
}

impl Workspace {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn default_root() -> Result<PathBuf> {
        let base = dirs::document_dir()
            .or_else(dirs::home_dir)
            .context("Could not determine user Documents or Home directory")?;
        Ok(base.join("ComicVideoStudio-EN"))
    }

    pub fn default_models_dir() -> Result<PathBuf> {
        let base = dirs::data_local_dir()
            .context("Could not determine local application data directory")?;
        Ok(base.join("ComicVideoStudio").join("models"))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn db_path(&self) -> PathBuf {
        self.root.join("library.db")
    }

    /// A process must own this lock before recovering jobs or starting a queue. Separate
    /// installed/dev windows share the same library; one must never recover another's jobs.
    pub fn acquire_application_lock(&self) -> Result<std::fs::File> {
        self.ensure_initialized()?;
        let file = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true)
            .open(self.root.join("application.lock"))
            .context("Không mở được khóa thư viện.")?;
        file.try_lock().map_err(|e| anyhow::anyhow!("Không thể khóa thư viện: {e}. Chỉ mở một cửa sổ Comic Video Studio EN dùng thư viện này; hãy đóng bản đã cài hoặc bản chạy thử còn lại."))?;
        Ok(file)
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.root.join("cache")
    }

    pub fn chapter_dir(&self, series_slug: &str, chapter_slug: &str) -> PathBuf {
        self.root
            .join("series")
            .join(series_slug)
            .join("chapters")
            .join(chapter_slug)
    }

    pub fn ensure_initialized(&self) -> Result<()> {
        fs::create_dir_all(&self.root)?;
        fs::create_dir_all(self.root.join("series"))?;
        fs::create_dir_all(self.logs_dir())?;
        fs::create_dir_all(self.cache_dir())?;
        Ok(())
    }

    pub fn ensure_chapter_dirs(&self, series_slug: &str, chapter_slug: &str) -> Result<PathBuf> {
        let base = self.chapter_dir(series_slug, chapter_slug);
        for sub in [
            "source",
            "pages",
            "clean",
            "masks",
            "ai",
            "audio",
            "render/parts",
        ] {
            fs::create_dir_all(base.join(sub))?;
        }
        Ok(base)
    }

    /// Sweeps leftover `*.tmp` files from an unexpected shutdown (Plan Section 5).
    pub fn cleanup_stale_tmp_files(&self) -> Result<usize> {
        let mut removed = 0usize;
        if !self.root.exists() {
            return Ok(0);
        }
        cleanup_tmp_recursive(&self.root, &mut removed)?;
        Ok(removed)
    }
}

fn cleanup_tmp_recursive(dir: &Path, removed: &mut usize) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            cleanup_tmp_recursive(&path, removed)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("tmp") {
            if fs::remove_file(&path).is_ok() {
                *removed += 1;
            }
        }
    }
    Ok(())
}

/// Writes a unique sibling temporary file and atomically renames it to `<path>`.
/// Prevents partially written artifacts if the app crashes mid-write.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp_path = path.with_extension(format!(
        "{}.{}.tmp",
        path.extension()
            .and_then(|e| e.to_str())
            .unwrap_or("part"),
        uuid::Uuid::new_v4()
    ));
    fs::write(&tmp_path, bytes)?;
    if let Err(error) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(error.into());
    }
    Ok(())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_write_and_tmp_cleanup_work() {
        let tmp_dir = std::env::temp_dir().join(format!("cvs_test_{}", uuid::Uuid::new_v4()));
        let ws = Workspace::new(&tmp_dir);
        ws.ensure_initialized().unwrap();

        let target = tmp_dir.join("sample.json");
        write_atomic(&target, br#"{"ok":true}"#).expect("write_atomic should succeed");
        assert_eq!(fs::read_to_string(&target).unwrap(), r#"{"ok":true}"#);
        assert!(!tmp_dir.join("sample.json.tmp").exists());

        let stale = tmp_dir.join("cache").join("orphan.png.tmp");
        fs::write(&stale, b"partial").unwrap();
        let removed = ws.cleanup_stale_tmp_files().unwrap();
        assert_eq!(removed, 1);
        assert!(!stale.exists());

        let _ = fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn sha256_matches_known_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
