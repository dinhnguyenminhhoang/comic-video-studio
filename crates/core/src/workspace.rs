use anyhow::{Context, Result, bail};
use sha2::{Digest, Sha256};
use std::fs::{self, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Only delete `*.tmp` files untouched for at least this long so active writes cannot be swept.
const STALE_TMP_MIN_AGE: Duration = Duration::from_secs(15 * 60);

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
        Ok(base.join("ComicVideoStudio"))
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
        file.try_lock().map_err(|e| anyhow::anyhow!("Không thể khóa thư viện: {e}. Chỉ mở một cửa sổ Comic Video Studio dùng thư viện này; hãy đóng bản đã cài hoặc bản chạy thử còn lại."))?;
        Ok(file)
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    pub fn locks_dir(&self) -> PathBuf {
        self.root.join("locks")
    }

    pub fn chapter_locks_dir(&self) -> PathBuf {
        self.locks_dir().join("chapters")
    }

    fn agent_processes_lock_path(&self) -> PathBuf {
        self.locks_dir().join("agent_processes.lock")
    }

    /// Shared lock held by every active mutating `pipeline-cli` process so the GUI app never
    /// mistakes live CLI jobs, runs, or `.tmp` files for crashed leftovers on startup.
    pub fn acquire_agent_process_lock(&self) -> Result<std::fs::File> {
        fs::create_dir_all(self.locks_dir())?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.agent_processes_lock_path())
            .context("Không mở được khóa tiến trình Agent CLI.")?;
        file.try_lock_shared()
            .map_err(|e| anyhow::anyhow!("Không thể ghi nhận khóa tiến trình Agent CLI: {e}"))?;
        Ok(file)
    }

    /// Returns `true` while at least one `pipeline-cli` process currently holds a shared lock.
    pub fn has_active_agent_process(&self) -> bool {
        let path = self.agent_processes_lock_path();
        let file = match OpenOptions::new().read(true).write(true).open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return false,
            Err(_) => return true,
        };
        match file.try_lock() {
            Ok(()) => {
                let _ = file.unlock();
                false
            }
            Err(TryLockError::WouldBlock) => true,
            Err(_) => true,
        }
    }

    fn chapter_lock_path(&self, chapter_id: &str) -> PathBuf {
        self.chapter_locks_dir()
            .join(format!("{}.lock", safe_lock_key(chapter_id)))
    }

    /// Cross-process exclusive lock for a single chapter, preventing GUI and CLI from modifying
    /// the same chapter concurrently while allowing different chapters to run in parallel.
    pub fn try_acquire_chapter_lock(&self, chapter_id: &str) -> Result<std::fs::File> {
        fs::create_dir_all(self.chapter_locks_dir())?;
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.chapter_lock_path(chapter_id))
            .context("Không mở được khóa chương.")?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(TryLockError::WouldBlock) => {
                bail!("Chương này đang được xử lý ở tiến trình khác (App hoặc Chat CLI). Vui lòng chờ tác vụ hiện tại hoàn tất.")
            }
            Err(TryLockError::Error(e)) => {
                Err(anyhow::anyhow!("Không thể khóa chương {chapter_id}: {e}"))
            }
        }
    }

    /// Returns `true` when another process currently holds the exclusive lock for `chapter_id`.
    pub fn is_chapter_locked_cross_process(&self, chapter_id: &str) -> bool {
        let path = self.chapter_lock_path(chapter_id);
        let file = match OpenOptions::new().read(true).write(true).open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return false,
            Err(_) => return true,
        };
        match file.try_lock() {
            Ok(()) => {
                let _ = file.unlock();
                false
            }
            Err(TryLockError::WouldBlock) => true,
            Err(_) => true,
        }
    }

    /// Cancellable cross-process exclusive lock for shared workstation hardware (`ffmpeg`, `gpu`).
    pub async fn acquire_hardware_lock(&self, name: &str) -> Result<std::fs::File> {
        fs::create_dir_all(self.locks_dir())?;
        let path = self.locks_dir().join(format!("{}.lock", safe_lock_key(name)));
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .with_context(|| format!("Không mở được khóa tài nguyên {name}."))?;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(file),
                Err(TryLockError::WouldBlock) => {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
                Err(TryLockError::Error(e)) => {
                    return Err(anyhow::anyhow!("Lỗi khóa tài nguyên {name}: {e}"));
                }
            }
        }
    }

    pub fn cache_dir(&self) -> PathBuf {
        self.root.join("cache")
    }

    /// Speech workers may use the GPU together; image work still needs its exclusive lock.
    pub async fn acquire_shared_hardware_lock(&self, name: &str) -> Result<std::fs::File> {
        fs::create_dir_all(self.locks_dir())?;
        let path = self.locks_dir().join(format!("{}.lock", safe_lock_key(name)));
        let file = OpenOptions::new().create(true).truncate(false).read(true).write(true).open(&path)?;
        loop {
            match file.try_lock_shared() {
                Ok(()) => return Ok(file),
                Err(TryLockError::WouldBlock) => tokio::time::sleep(Duration::from_millis(250)).await,
                Err(TryLockError::Error(error)) => return Err(error.into()),
            }
        }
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
        fs::create_dir_all(self.locks_dir())?;
        fs::create_dir_all(self.chapter_locks_dir())?;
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
    /// Skips entirely while an Agent CLI process is active and preserves recently touched files.
    pub fn cleanup_stale_tmp_files(&self) -> Result<usize> {
        let mut removed = 0usize;
        if !self.root.exists() || self.has_active_agent_process() {
            return Ok(0);
        }
        cleanup_tmp_recursive(&self.root, &self.locks_dir(), &mut removed)?;
        Ok(removed)
    }
}

fn safe_lock_key(id: &str) -> String {
    let trimmed = id.trim();
    if !trimmed.is_empty()
        && trimmed.len() <= 96
        && trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        trimmed.to_string()
    } else {
        sha256_hex(id.as_bytes())
    }
}

fn cleanup_tmp_recursive(dir: &Path, locks_dir: &Path, removed: &mut usize) -> Result<()> {
    let now = SystemTime::now();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path == locks_dir {
            continue;
        }
        if path.is_dir() {
            cleanup_tmp_recursive(&path, locks_dir, removed)?;
        } else if path.extension().and_then(|e| e.to_str()) == Some("tmp") {
            let is_old = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|mtime| now.duration_since(mtime).ok())
                .is_some_and(|age| age >= STALE_TMP_MIN_AGE);
            if is_old && fs::remove_file(&path).is_ok() {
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
