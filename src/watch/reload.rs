use anyhow::{Result, bail};

use crate::{
    cli::CommandHandler,
    config::Config,
    stage::run_files::RunFiles,
    watch::control::{
        Request, Response,
        client::{self, ControlError},
    },
};

pub struct ReloadCommandHandler {
    pub stage: Option<String>,
}

impl CommandHandler for ReloadCommandHandler {
    fn run_command(&self, config: &Config) -> Result<()> {
        let stage_name = config.resolve_stage_name(self.stage.as_deref());
        let files = RunFiles::for_stage(config, &config.stage_directory.join(stage_name))?;

        match reload(&files)? {
            Some((bound, total)) => {
                println!("Reloaded stage '{stage_name}': {bound} of {total} entries bound.")
            }
            None => eprintln!("Stage '{stage_name}' is not watched."),
        }
        Ok(())
    }
}

/// Hands a captured stage to the watch that holds it, which saves and
/// reloads it. Returns `None` if no watch runs for the stage.
pub fn replace_stage(files: &RunFiles, content: String) -> Result<Option<(usize, usize)>> {
    send(files, &Request::Replace { content })
}

fn reload(files: &RunFiles) -> Result<Option<(usize, usize)>> {
    send(files, &Request::Reload)
}

fn send(files: &RunFiles, request: &Request) -> Result<Option<(usize, usize)>> {
    match client::send(files, request) {
        Ok(Response::Reloaded { bound, total }) => Ok(Some((bound, total))),
        Ok(Response::Error { message }) => bail!("the watch could not reload: {message}"),
        Ok(other) => bail!("unexpected reply to reload: {other:?}"),
        Err(ControlError::NotWatched { .. }) => Ok(None),
        Err(err) => Err(err.into()),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn reloading_an_unwatched_stage_is_not_an_error() {
        let dir = std::env::temp_dir().join(format!("aerostage-reload-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let config = Config {
            run_directory: dir.join("run"),
            ..Config::with_stage_dir(dir.join("stages"))
        };
        let files = RunFiles::for_stage(&config, &dir.join("stages/work")).unwrap();

        assert!(reload(&files).unwrap().is_none());
        let _ = fs::remove_dir_all(dir);
    }
}
