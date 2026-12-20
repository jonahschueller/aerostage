use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::Result;

use crate::stage::{UnresolvedStage, repository::StageRepository};

/// The stage file as watch last read or wrote it. Anything else on disk is
/// an edit that watch must not overwrite.
pub struct GuardedStageFile {
    path: PathBuf,
    known: String,
}

#[derive(Debug, PartialEq)]
pub enum Save {
    Saved,
    Edited,
}

impl GuardedStageFile {
    pub fn new(path: PathBuf, known: String) -> Self {
        Self { path, known }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A file that can't be read counts as edited, so watch never recreates
    /// a stage file that was deleted or moved away.
    pub fn is_edited(&self) -> bool {
        !fs::read_to_string(&self.path).is_ok_and(|on_disk| on_disk == self.known)
    }

    pub fn save(&mut self, stage: &UnresolvedStage) -> Result<Save> {
        if self.is_edited() {
            return Ok(Save::Edited);
        }
        let content = stage.to_toml()?;
        StageRepository::write_text(&content, &self.path)?;
        self.known = content;
        Ok(Save::Saved)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAGE: &str = r#"[[workspace]]
name = "1"

[[workspace.window]]
app = "Safari"
"#;

    struct Fixture {
        dir: PathBuf,
        path: PathBuf,
    }

    impl Fixture {
        fn new(name: &str, content: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("aerostage-guarded-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let path = dir.join("work.toml");
            fs::write(&path, content).unwrap();
            Self { dir, path }
        }

        fn guarded(&self, known: &str) -> GuardedStageFile {
            GuardedStageFile::new(self.path.clone(), known.to_string())
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn stage_on(workspace: &str) -> UnresolvedStage {
        toml::from_str(&STAGE.replace("\"1\"", &format!("\"{workspace}\""))).unwrap()
    }

    #[test]
    fn saves_while_the_file_holds_what_watch_wrote_last() {
        let fixture = Fixture::new("saves", STAGE);
        let mut file = fixture.guarded(STAGE);

        assert_eq!(file.save(&stage_on("2")).unwrap(), Save::Saved);
        assert_eq!(file.save(&stage_on("3")).unwrap(), Save::Saved);

        let on_disk = fs::read_to_string(&fixture.path).unwrap();
        assert_eq!(on_disk, stage_on("3").to_toml().unwrap());
    }

    #[test]
    fn leaves_an_edited_file_alone() {
        let fixture = Fixture::new("edited", STAGE);
        let mut file = fixture.guarded(STAGE);
        let edit = STAGE.replace("Safari", "Zed");
        fs::write(&fixture.path, &edit).unwrap();

        assert!(file.is_edited());
        assert_eq!(file.save(&stage_on("2")).unwrap(), Save::Edited);
        assert_eq!(fs::read_to_string(&fixture.path).unwrap(), edit);
    }

    #[test]
    fn saves_again_once_an_edit_is_undone() {
        let fixture = Fixture::new("undone", STAGE);
        let mut file = fixture.guarded(STAGE);
        fs::write(&fixture.path, "# edit\n").unwrap();
        fs::write(&fixture.path, STAGE).unwrap();

        assert_eq!(file.save(&stage_on("2")).unwrap(), Save::Saved);
    }

    #[test]
    fn does_not_recreate_a_deleted_file() {
        let fixture = Fixture::new("deleted", STAGE);
        let mut file = fixture.guarded(STAGE);
        fs::remove_file(&fixture.path).unwrap();

        assert_eq!(file.save(&stage_on("2")).unwrap(), Save::Edited);
        assert!(!fixture.path.exists());
    }
}
