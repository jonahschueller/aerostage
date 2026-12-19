use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io,
    path::PathBuf,
};

use thiserror::Error;

use crate::stage::run_files::RunFiles;

#[derive(Error, Debug)]
pub enum StageLockError {
    #[error("stage '{}' is locked by a running `aerostage watch`", path.display())]
    Busy { path: PathBuf },
    #[error("failed to lock stage '{}'", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// Held while a process may write a stage file. The OS releases it when the
/// process exits, so a crashed watcher never leaves a stale lock.
#[derive(Debug)]
pub struct StageLock {
    _file: File,
}

impl StageLock {
    pub fn try_acquire(files: &RunFiles) -> Result<Self, StageLockError> {
        let io_error = |source| StageLockError::Io {
            path: files.stage.clone(),
            source,
        };

        // Saving renames a new file over the stage file, so locking the stage
        // file itself would lock an inode that the next save replaces.
        if let Some(parent) = files.lock.parent() {
            fs::create_dir_all(parent).map_err(io_error)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&files.lock)
            .map_err(io_error)?;

        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(TryLockError::WouldBlock) => Err(StageLockError::Busy {
                path: files.stage.clone(),
            }),
            Err(TryLockError::Error(source)) => Err(io_error(source)),
        }
    }

    /// Takes the lock for a moment when it is free, so a watch starting at
    /// that instant fails as if another watch held it.
    pub fn is_held(files: &RunFiles) -> io::Result<bool> {
        let file = match File::open(&files.lock) {
            Ok(file) => file,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(err) => return Err(err),
        };
        match file.try_lock() {
            Ok(()) => Ok(false),
            Err(TryLockError::WouldBlock) => Ok(true),
            Err(TryLockError::Error(source)) => Err(source),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::config::Config;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("aerostage-lock-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn files(dir: &Path, stage: &str) -> RunFiles {
        let config = Config {
            run_directory: dir.join("run"),
            ..Config::with_stage_dir(dir.join("stages"))
        };
        RunFiles::for_stage(&config, &dir.join("stages").join(stage)).unwrap()
    }

    #[test]
    fn a_held_lock_blocks_a_second_acquire() {
        let dir = temp_dir("held");

        let _lock = StageLock::try_acquire(&files(&dir, "work")).unwrap();
        let error = StageLock::try_acquire(&files(&dir, "work.toml")).unwrap_err();

        assert!(matches!(error, StageLockError::Busy { .. }));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn dropping_the_lock_releases_it() {
        let dir = temp_dir("dropped");

        drop(StageLock::try_acquire(&files(&dir, "work")).unwrap());

        assert!(StageLock::try_acquire(&files(&dir, "work")).is_ok());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn stages_are_locked_independently() {
        let dir = temp_dir("independent");

        let _work = StageLock::try_acquire(&files(&dir, "work")).unwrap();

        assert!(StageLock::try_acquire(&files(&dir, "home")).is_ok());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn is_held_reports_whether_a_lock_is_taken() {
        let dir = temp_dir("is-held");
        let files = files(&dir, "work");

        assert!(!StageLock::is_held(&files).unwrap());
        let lock = StageLock::try_acquire(&files).unwrap();
        assert!(StageLock::is_held(&files).unwrap());
        drop(lock);
        assert!(!StageLock::is_held(&files).unwrap());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn the_lock_lives_in_the_run_directory() {
        let dir = temp_dir("run-dir");

        let _lock = StageLock::try_acquire(&files(&dir, "nested/work")).unwrap();

        assert!(dir.join("run/nested/work.toml.lock").exists());
        assert!(!dir.join("stages/nested/work.toml.lock").exists());
        let _ = fs::remove_dir_all(dir);
    }
}
