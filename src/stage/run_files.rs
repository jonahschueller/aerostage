use std::path::{Component, Path, PathBuf};

use crate::{
    config::Config,
    stage::repository::{StageRepositoryError, normalize_stage_filepath},
};

/// Files that exist only while a watch runs. They mirror the stage tree in
/// the run directory, so `stages/work/laptop.toml` gets
/// `run/work/laptop.toml.lock`.
#[derive(Debug, Clone, PartialEq)]
pub struct RunFiles {
    pub stage: PathBuf,
    pub lock: PathBuf,
    pub socket: PathBuf,
}

impl RunFiles {
    pub fn for_stage(config: &Config, stage_path: &Path) -> Result<Self, StageRepositoryError> {
        let stage = normalize_stage_filepath(stage_path)?;
        // A stage outside the stage directory has no place in the mirrored
        // tree, so its files stay next to it.
        let base = match relative_to(&config.stage_directory, &stage) {
            Some(relative) => config.run_directory.join(relative),
            None => stage.clone(),
        };

        Ok(Self {
            lock: base.with_extension("toml.lock"),
            socket: base.with_extension("toml.sock"),
            stage,
        })
    }
}

fn relative_to(dir: &Path, path: &Path) -> Option<PathBuf> {
    let relative = path.strip_prefix(dir).ok()?;
    relative
        .components()
        .all(|component| matches!(component, Component::Normal(_)))
        .then(|| relative.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> Config {
        Config {
            run_directory: PathBuf::from("/run"),
            ..Config::with_stage_dir(PathBuf::from("/stages"))
        }
    }

    #[test]
    fn files_mirror_the_stage_tree_in_the_run_directory() {
        let files = RunFiles::for_stage(&config(), Path::new("/stages/work/laptop")).unwrap();

        assert_eq!(files.stage, PathBuf::from("/stages/work/laptop.toml"));
        assert_eq!(files.lock, PathBuf::from("/run/work/laptop.toml.lock"));
        assert_eq!(files.socket, PathBuf::from("/run/work/laptop.toml.sock"));
    }

    #[test]
    fn files_of_a_stage_outside_the_stage_directory_stay_next_to_it() {
        let files = RunFiles::for_stage(&config(), Path::new("/elsewhere/work.toml")).unwrap();

        assert_eq!(files.lock, PathBuf::from("/elsewhere/work.toml.lock"));
    }

    #[test]
    fn a_path_that_climbs_out_of_the_stage_directory_is_outside_it() {
        let files = RunFiles::for_stage(&config(), Path::new("/stages/../work.toml")).unwrap();

        assert_eq!(files.lock, PathBuf::from("/stages/../work.toml.lock"));
    }
}
