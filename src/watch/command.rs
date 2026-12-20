use std::{sync::mpsc, time::Duration};

use anyhow::{Context, Result};
use log::{debug, error, info, warn};

use crate::{
    aerospace::{Aerospace, AerospaceWindow},
    cli::CommandHandler,
    config::Config,
    stage::{lock::StageLock, repository::StageRepository, run_files::RunFiles},
    watch::{
        control::{ControlServer, Request, Response},
        guarded_file::{GuardedStageFile, Save},
        input::{Wakeup, Wakeups, forward_events},
        status::EntryStatus,
        watched_stage::{WatchedStage, WindowMove},
    },
};

const QUIET_PERIOD: Duration = Duration::from_millis(300);

pub struct WatchCommandHandler {
    pub stage: Option<String>,
}

impl CommandHandler for WatchCommandHandler {
    fn run_command(&self, config: &Config) -> Result<()> {
        let stage_name = config.resolve_stage_name(self.stage.as_deref());
        let run_files = RunFiles::for_stage(config, &config.stage_directory.join(stage_name))?;
        let lock = StageLock::try_acquire(&run_files)?;
        let (stage_file, text) = StageRepository::load_with_text(&run_files.stage)
            .context("Failed to load stage from file.")?;
        info!(
            "watching stage '{stage_name}' ({})",
            stage_file.path.display()
        );
        let aerospace = Aerospace::connect()?;

        // Subscribe first, so changes made during the restore are not missed.
        let events = aerospace
            .subscribe()
            .context("Failed to subscribe to AeroSpace events.")?;
        let (inputs, receiver) = mpsc::channel();
        let _server = ControlServer::start(&lock, &run_files.socket, inputs.clone())?;

        let mut watcher = StageWatcher::start(
            aerospace,
            WatchedStage::from(stage_file.stage),
            GuardedStageFile::new(stage_file.path, text),
        )
        .with_context(|| format!("Failed to restore stage '{stage_name}'"))?;
        let (bound, total) = watcher.bound_entries();
        info!("restored stage '{stage_name}': bound {bound}/{total} entries");

        forward_events(events, inputs);

        match watcher.run(stage_name, Wakeups::new(receiver, QUIET_PERIOD))? {
            Exit::Stopped => info!("stopped watching stage '{stage_name}' on request"),
            Exit::EventsEnded => {
                info!("stopped watching stage '{stage_name}': AeroSpace closed the event stream")
            }
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq)]
enum Exit {
    Stopped,
    EventsEnded,
}

struct StageWatcher {
    aerospace: Aerospace,
    stage: WatchedStage,
    file: GuardedStageFile,
    edited: bool,
    unsaved: bool,
}

impl StageWatcher {
    fn start(aerospace: Aerospace, stage: WatchedStage, file: GuardedStageFile) -> Result<Self> {
        let stage = restored(&aerospace, stage)?;
        Ok(Self {
            aerospace,
            stage,
            file,
            edited: false,
            unsaved: false,
        })
    }

    fn run(
        &mut self,
        stage_name: &str,
        wakeups: impl Iterator<Item = Result<Wakeup>>,
    ) -> Result<Exit> {
        for wakeup in wakeups {
            match wakeup.context("Failed to read AeroSpace events.")? {
                Wakeup::Burst => self.sync_and_report(stage_name),
                Wakeup::Control(Request::Stop, reply) => {
                    self.sync_and_report(stage_name);
                    let _ = reply.send(Response::Stopped);
                    return Ok(Exit::Stopped);
                }
                Wakeup::Control(Request::Reload, reply) => {
                    let _ = reply.send(self.reload_and_report(stage_name, None));
                }
                Wakeup::Control(Request::Replace { content }, reply) => {
                    let _ = reply.send(self.reload_and_report(stage_name, Some(content)));
                }
                Wakeup::Control(Request::Status, reply) => {
                    let entries = self.stage.entries().iter().map(EntryStatus::from);
                    let _ = reply.send(Response::Status {
                        entries: entries.collect(),
                        file_edited: self.file.is_edited(),
                    });
                }
            }
        }
        Ok(Exit::EventsEnded)
    }

    fn reload_and_report(&mut self, stage_name: &str, replacement: Option<String>) -> Response {
        match self.reload(replacement) {
            Ok(()) => {
                let (bound, total) = self.bound_entries();
                info!("reloaded stage '{stage_name}': bound {bound}/{total} entries");
                Response::Reloaded { bound, total }
            }
            Err(err) => {
                error!("Failed to reload stage '{stage_name}': {err:#}");
                Response::Error {
                    message: format!("{err:#}"),
                }
            }
        }
    }

    /// Starts over from the stage file, like a restart that keeps the lock,
    /// the control socket and the AeroSpace subscription. A replacement is
    /// written to the file only once it has been restored, so a failure keeps
    /// both the file and the running state.
    fn reload(&mut self, replacement: Option<String>) -> Result<()> {
        let path = self.file.path().to_path_buf();
        let replacing = replacement.is_some();
        let (stage, text) = match replacement {
            Some(text) => (StageRepository::parse_text(&text, &path)?, text),
            None => {
                let (stage_file, text) = StageRepository::load_with_text(&path)?;
                (stage_file.stage, text)
            }
        };
        let stage = restored(&self.aerospace, WatchedStage::from(stage))?;
        if replacing {
            StageRepository::write_text(&text, &path)?;
        }
        self.stage = stage;
        self.file = GuardedStageFile::new(path, text);
        self.edited = false;
        self.unsaved = false;
        Ok(())
    }

    fn sync_and_report(&mut self, stage_name: &str) {
        if let Err(err) = self.sync() {
            error!("Failed to sync stage '{stage_name}': {err:#}");
            eprintln!("Failed to sync stage '{stage_name}': {err:#}");
        }
    }

    fn sync(&mut self) -> Result<()> {
        let windows = self.aerospace.list_windows()?;
        let workspaces = self.aerospace.list_workspaces()?;
        let changed = self.stage.reconcile(&windows, &workspaces);

        let focused = focused_workspace(&self.aerospace, &self.stage)?;
        let moves = self.stage.bind_new_windows(&windows, focused.as_deref())?;
        for window_move in &moves {
            log_move(window_move, &windows);
        }
        self.apply(&moves)?;

        self.unsaved |= changed;
        self.notice_edit();
        if self.unsaved && self.file.save(&self.stage.to_stage())? == Save::Saved {
            self.unsaved = false;
            info!("saved {}", self.file.path().display());
        }
        let (bound, total) = self.bound_entries();
        debug!("synced: bound {bound}/{total} entries");
        Ok(())
    }

    fn notice_edit(&mut self) {
        let edited = self.file.is_edited();
        let path = self.file.path().display();
        if edited && !self.edited {
            warn!("{path} was edited; watch stops saving it until it is reloaded");
            eprintln!("{path} was edited; watch stops saving it until it is reloaded");
        } else if !edited && self.edited {
            info!("{path} matches watch again; saving resumes");
        }
        self.edited = edited;
    }

    fn bound_entries(&self) -> (usize, usize) {
        let entries = self.stage.entries();
        let bound = entries
            .iter()
            .filter(|entry| entry.binding.is_some())
            .count();
        (bound, entries.len())
    }

    /// A window that has focus keeps it while it moves.
    fn apply(&self, moves: &[WindowMove]) -> Result<()> {
        if moves.is_empty() {
            return Ok(());
        }

        let focused_window = self
            .aerospace
            .list_window_focused()
            .ok()
            .map(|window| window.window_id);
        for window_move in moves {
            if focused_window == Some(window_move.window_id) {
                self.aerospace.move_node_to_workspace_and_focus(
                    &window_move.workspace,
                    window_move.window_id,
                )?;
            } else {
                self.aerospace
                    .move_node_to_workspace(&window_move.workspace, window_move.window_id)?;
            }
        }
        Ok(())
    }
}

fn log_move(window_move: &WindowMove, windows: &[AerospaceWindow]) {
    let Some(window) = windows
        .iter()
        .find(|window| window.window_id == window_move.window_id)
    else {
        return;
    };
    info!(
        "bound {} \"{}\", moving it to workspace {}",
        window.app_name, window.window_title, window_move.workspace
    );
}

/// Restores the stage and binds the entries whose window was matched.
fn restored(aerospace: &Aerospace, mut stage: WatchedStage) -> Result<WatchedStage> {
    let focused = focused_workspace(aerospace, &stage)?;
    stage.restore(aerospace, focused.as_deref())?;
    Ok(stage)
}

fn focused_workspace(aerospace: &Aerospace, stage: &WatchedStage) -> Result<Option<String>> {
    if !stage.to_stage().references_focused() {
        return Ok(None);
    }

    let focused = aerospace
        .list_workspace_focused()
        .context("Failed to query the focused workspace.")?;
    Ok(Some(focused.workspace))
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    use super::*;
    use crate::{
        stage::UnresolvedStage,
        watch::{control::client, status::EntryState},
    };

    fn watched(toml: &str) -> WatchedStage {
        WatchedStage::from(toml::from_str::<UnresolvedStage>(toml).unwrap())
    }

    fn window(id: u32, app: &str, title: &str, workspace: &str) -> AerospaceWindow {
        AerospaceWindow::dummy()
            .with_window_id(id)
            .with_app_name(app)
            .with_window_title(title)
            .with_workspace(workspace)
    }

    fn guarded(path: &Path) -> GuardedStageFile {
        let known = fs::read_to_string(path).unwrap_or_default();
        GuardedStageFile::new(path.to_path_buf(), known)
    }

    fn temp_stage_file(name: &str, content: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("aerostage-watch-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("stage.toml");
        fs::write(&path, content).unwrap();
        path
    }

    const SAFARI_ON_1: &str = r#"# kept unless watch saves
[[workspace]]
name = "1"

[[workspace.window]]
app = "Safari"
title = "Docs"
"#;

    #[test]
    fn start_binds_entries_on_the_focused_workspace() {
        let stage = watched(
            r#"
[[workspace]]
name = "@focused"

[[workspace.window]]
app = "Slack"
"#,
        );
        let aerospace = Aerospace::mock_with_windows(vec![window(12, "Slack", "General", "4")]);

        let watcher = StageWatcher::start(aerospace, stage, guarded(Path::new(""))).unwrap();

        let binding = watcher.stage.entries()[0].binding.as_ref().unwrap();
        assert_eq!(binding.window_id, 12);
        assert_eq!(binding.workspace, "A");
    }

    #[test]
    fn sync_saves_the_stage_when_a_bound_window_moved() {
        let path = temp_stage_file("moved", SAFARI_ON_1);
        // The mock ignores moves, so the window stays on "3" after the restore.
        let aerospace = Aerospace::mock_with_windows(vec![window(10, "Safari", "Docs", "3")]);
        let mut watcher =
            StageWatcher::start(aerospace, watched(SAFARI_ON_1), guarded(&path)).unwrap();

        watcher.sync().unwrap();

        let saved = StageRepository::load_from_file(&path).unwrap().stage;
        let with_windows: Vec<_> = saved
            .workspaces
            .iter()
            .filter(|workspace| !workspace.windows.is_empty())
            .map(|workspace| workspace.name.to_string())
            .collect();
        assert_eq!(with_windows, ["3"]);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn sync_keeps_an_edit_made_while_watching() {
        let path = temp_stage_file("edited", SAFARI_ON_1);
        let aerospace = Aerospace::mock_with_windows(vec![window(10, "Safari", "Docs", "3")]);
        let mut watcher =
            StageWatcher::start(aerospace, watched(SAFARI_ON_1), guarded(&path)).unwrap();
        let edit = SAFARI_ON_1.replace("Docs", "Mail");
        fs::write(&path, &edit).unwrap();

        watcher.sync().unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), edit);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn sync_saves_changes_held_back_by_an_undone_edit() {
        let path = temp_stage_file("undone", SAFARI_ON_1);
        let aerospace = Aerospace::mock_with_windows(vec![window(10, "Safari", "Docs", "3")]);
        let mut watcher =
            StageWatcher::start(aerospace, watched(SAFARI_ON_1), guarded(&path)).unwrap();
        fs::write(&path, "# edit\n").unwrap();
        watcher.sync().unwrap();
        fs::write(&path, SAFARI_ON_1).unwrap();

        watcher.sync().unwrap();

        assert_ne!(fs::read_to_string(&path).unwrap(), SAFARI_ON_1);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    fn send(watcher: &mut StageWatcher, request: Request) -> Response {
        let (reply, replies) = mpsc::channel();
        watcher
            .run("work", [Ok(Wakeup::Control(request, reply))].into_iter())
            .unwrap();
        replies.try_recv().unwrap()
    }

    #[test]
    fn reload_applies_the_edited_stage_and_saves_again() {
        let path = temp_stage_file("reload", SAFARI_ON_1);
        // The mock ignores moves, so Safari stays on "1" whatever the stage says.
        let aerospace = Aerospace::mock_with_windows(vec![
            window(10, "Safari", "Docs", "1"),
            window(11, "Zed", "main.rs", "1"),
        ]);
        let mut watcher =
            StageWatcher::start(aerospace, watched(SAFARI_ON_1), guarded(&path)).unwrap();
        fs::write(
            &path,
            SAFARI_ON_1.replace("name = \"1\"", "name = \"2\"")
                + "\n[[workspace.window]]\napp = \"Zed\"\n",
        )
        .unwrap();

        let response = send(&mut watcher, Request::Reload);

        assert_eq!(response, Response::Reloaded { bound: 2, total: 2 });
        let workspaces: Vec<_> = watcher
            .stage
            .entries()
            .iter()
            .map(|entry| entry.binding.as_ref().unwrap().workspace.clone())
            .collect();
        assert_eq!(workspaces, ["2", "2"]);

        watcher.sync().unwrap();
        assert!(!watcher.file.is_edited());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn reload_keeps_the_running_state_when_the_file_does_not_parse() {
        let path = temp_stage_file("reload-broken", SAFARI_ON_1);
        let aerospace = Aerospace::mock_with_windows(vec![window(10, "Safari", "Docs", "1")]);
        let mut watcher =
            StageWatcher::start(aerospace, watched(SAFARI_ON_1), guarded(&path)).unwrap();
        fs::write(&path, "[[workspace").unwrap();

        let response = send(&mut watcher, Request::Reload);

        let Response::Error { message } = response else {
            panic!("expected an error, got {response:?}");
        };
        assert!(message.contains("failed to parse"), "{message}");
        assert!(watcher.stage.entries()[0].binding.is_some());
        assert!(watcher.file.is_edited());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn replace_writes_the_new_stage_and_restores_it() {
        let path = temp_stage_file("replace", SAFARI_ON_1);
        let aerospace = Aerospace::mock_with_windows(vec![
            window(10, "Safari", "Docs", "1"),
            window(11, "Zed", "main.rs", "1"),
        ]);
        let mut watcher =
            StageWatcher::start(aerospace, watched(SAFARI_ON_1), guarded(&path)).unwrap();
        let content = format!("{SAFARI_ON_1}\n[[workspace.window]]\napp = \"Zed\"\n");

        let response = send(
            &mut watcher,
            Request::Replace {
                content: content.clone(),
            },
        );

        assert_eq!(response, Response::Reloaded { bound: 2, total: 2 });
        assert_eq!(fs::read_to_string(&path).unwrap(), content);
        assert!(!watcher.file.is_edited());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn replace_with_an_invalid_stage_changes_nothing() {
        let path = temp_stage_file("replace-broken", SAFARI_ON_1);
        let aerospace = Aerospace::mock_with_windows(vec![window(10, "Safari", "Docs", "1")]);
        let mut watcher =
            StageWatcher::start(aerospace, watched(SAFARI_ON_1), guarded(&path)).unwrap();

        let response = send(
            &mut watcher,
            Request::Replace {
                content: "[[workspace".into(),
            },
        );

        assert!(matches!(response, Response::Error { .. }), "{response:?}");
        assert_eq!(fs::read_to_string(&path).unwrap(), SAFARI_ON_1);
        assert!(watcher.stage.entries()[0].binding.is_some());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn stop_saves_pending_changes_and_replies_before_exiting() {
        let path = temp_stage_file("stop", SAFARI_ON_1);
        let aerospace = Aerospace::mock_with_windows(vec![window(10, "Safari", "Docs", "3")]);
        let mut watcher =
            StageWatcher::start(aerospace, watched(SAFARI_ON_1), guarded(&path)).unwrap();
        let (reply, replies) = mpsc::channel();
        let wakeups = [Ok(Wakeup::Control(Request::Stop, reply)), Ok(Wakeup::Burst)];

        let exit = watcher.run("work", wakeups.into_iter()).unwrap();

        assert_eq!(exit, Exit::Stopped);
        assert_eq!(replies.try_recv().unwrap(), Response::Stopped);
        assert_ne!(fs::read_to_string(&path).unwrap(), SAFARI_ON_1);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn status_reports_bound_and_waiting_entries() {
        let stage = r#"
[[workspace]]
name = "1"

[[workspace.window]]
app = "Safari"

[[workspace.window]]
app = "Zed"
"#;
        let aerospace = Aerospace::mock_with_windows(vec![window(10, "Safari", "Docs", "1")]);
        let mut watcher =
            StageWatcher::start(aerospace, watched(stage), guarded(Path::new(""))).unwrap();
        let (reply, replies) = mpsc::channel();

        let exit = watcher
            .run(
                "work",
                [Ok(Wakeup::Control(Request::Status, reply))].into_iter(),
            )
            .unwrap();

        assert_eq!(exit, Exit::EventsEnded);
        let Response::Status { entries, .. } = replies.try_recv().unwrap() else {
            panic!("expected a status response");
        };
        let states: Vec<_> = entries.into_iter().map(|entry| entry.state).collect();
        assert_eq!(
            states,
            [
                EntryState::Bound {
                    window_workspace: "1".into()
                },
                EntryState::Waiting
            ]
        );
    }

    #[test]
    fn sync_leaves_the_stage_file_alone_when_nothing_changed() {
        let path = temp_stage_file("unchanged", SAFARI_ON_1);
        let aerospace = Aerospace::mock_with_windows(vec![window(10, "Safari", "Docs", "1")]);
        let mut watcher =
            StageWatcher::start(aerospace, watched(SAFARI_ON_1), guarded(&path)).unwrap();

        watcher.sync().unwrap();

        assert_eq!(fs::read_to_string(&path).unwrap(), SAFARI_ON_1);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_stop_sent_over_the_socket_ends_the_watch() {
        let dir = std::env::temp_dir().join(format!("aerostage-watch-e2e-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let config = Config {
            run_directory: dir.join("run"),
            ..Config::with_stage_dir(dir.join("stages"))
        };
        let files = RunFiles::for_stage(&config, &config.stage_directory.join("work")).unwrap();
        fs::create_dir_all(&config.stage_directory).unwrap();
        fs::write(&files.stage, SAFARI_ON_1).unwrap();
        let lock = StageLock::try_acquire(&files).unwrap();
        let aerospace = Aerospace::mock_with_windows(vec![window(10, "Safari", "Docs", "1")]);
        let mut watcher =
            StageWatcher::start(aerospace, watched(SAFARI_ON_1), guarded(&files.stage)).unwrap();
        let (inputs, receiver) = mpsc::channel();
        let _server = ControlServer::start(&lock, &files.socket, inputs).unwrap();

        let client_files = files.clone();
        let client = std::thread::spawn(move || client::send(&client_files, &Request::Stop));
        let exit = watcher
            .run("work", Wakeups::new(receiver, QUIET_PERIOD))
            .unwrap();

        assert_eq!(exit, Exit::Stopped);
        assert_eq!(client.join().unwrap().unwrap(), Response::Stopped);
        let _ = fs::remove_dir_all(dir);
    }
}
