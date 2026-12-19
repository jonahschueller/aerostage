use std::{
    thread,
    time::{Duration, Instant},
};

use anyhow::{Result, bail};
use log::info;

use crate::{
    cli::CommandHandler,
    config::Config,
    stage::{lock::StageLock, run_files::RunFiles},
    watch::control::{
        Request, Response,
        client::{self, ControlError},
    },
};

// The watch replies before its process ends, and its lock goes with the process.
const EXIT_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_millis(20);

pub struct StopCommandHandler {
    pub stage: Option<String>,
}

impl CommandHandler for StopCommandHandler {
    fn run_command(&self, config: &Config) -> Result<()> {
        let stage_name = config.resolve_stage_name(self.stage.as_deref());
        let files = RunFiles::for_stage(config, &config.stage_directory.join(stage_name))?;

        if stop(&files)? == Outcome::NotWatched {
            eprintln!("Stage '{stage_name}' is not watched.");
        } else {
            info!("stopped the watch for stage '{stage_name}'");
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq)]
enum Outcome {
    Stopped,
    NotWatched,
}

fn stop(files: &RunFiles) -> Result<Outcome> {
    match client::send(files, &Request::Stop) {
        Ok(Response::Stopped) => {
            wait_for_exit(files, EXIT_TIMEOUT)?;
            Ok(Outcome::Stopped)
        }
        Ok(Response::Error { message }) => bail!("the watch refused to stop: {message}"),
        Err(ControlError::NotWatched { .. }) => Ok(Outcome::NotWatched),
        Ok(other) => bail!("unexpected reply to stop: {other:?}"),
        Err(err) => Err(err.into()),
    }
}

fn wait_for_exit(files: &RunFiles, timeout: Duration) -> Result<()> {
    let deadline = Instant::now() + timeout;
    while StageLock::is_held(files)? {
        if Instant::now() >= deadline {
            bail!(
                "the watch for stage '{}' replied but did not exit",
                files.stage.display()
            );
        }
        thread::sleep(POLL_INTERVAL);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use super::*;

    fn files(name: &str) -> (PathBuf, RunFiles) {
        let dir =
            std::env::temp_dir().join(format!("aerostage-stop-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let config = Config {
            run_directory: dir.join("run"),
            ..Config::with_stage_dir(dir.join("stages"))
        };
        let files = RunFiles::for_stage(&config, &dir.join("stages/work")).unwrap();
        (dir, files)
    }

    #[test]
    fn stopping_an_unwatched_stage_is_not_an_error() {
        let (dir, files) = files("unwatched");

        assert_eq!(stop(&files).unwrap(), Outcome::NotWatched);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn waiting_ends_when_the_watch_releases_its_lock() {
        let (dir, files) = files("released");
        let lock = StageLock::try_acquire(&files).unwrap();
        let exiting = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            drop(lock);
        });

        wait_for_exit(&files, Duration::from_secs(5)).unwrap();

        assert!(!StageLock::is_held(&files).unwrap());
        exiting.join().unwrap();
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn waiting_gives_up_when_the_watch_keeps_its_lock() {
        let (dir, files) = files("kept");
        let _lock = StageLock::try_acquire(&files).unwrap();

        let error = wait_for_exit(&files, Duration::from_millis(50)).unwrap_err();

        assert!(error.to_string().contains("did not exit"));
        let _ = fs::remove_dir_all(dir);
    }
}
