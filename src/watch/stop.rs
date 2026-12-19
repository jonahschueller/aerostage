use anyhow::{Result, bail};
use log::info;

use crate::{
    cli::CommandHandler,
    config::Config,
    stage::run_files::RunFiles,
    watch::control::{
        Request, Response,
        client::{self, ControlError},
    },
};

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
        Ok(Response::Stopped) => Ok(Outcome::Stopped),
        Ok(Response::Error { message }) => bail!("the watch refused to stop: {message}"),
        Err(ControlError::NotWatched { .. }) => Ok(Outcome::NotWatched),
        Err(err) => Err(err.into()),
    }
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
}
