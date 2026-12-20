use std::path::PathBuf;

use anyhow::Result;
use clap::{Args, Parser, Subcommand};

use crate::{
    capture::CaptureCommandHandler,
    config::Config,
    restore::RestoreCommandHandler,
    stage::commands::{StageListCommandHandler, StageShowCommandHandler},
    watch::{ReloadCommandHandler, StatusCommandHandler, StopCommandHandler, WatchCommandHandler},
};

pub trait CommandHandler {
    fn run_command(&self, config: &Config) -> Result<()>;
}

#[derive(Parser)]
#[command(
    name = "aerostage",
    version = concat!(env!("CARGO_PKG_VERSION"), " (", env!("AEROSTAGE_GIT_SHA"), ")")
)]
#[command(about = "Captures and restores aerospace workspace states", long_about = None)]
pub struct Cli {
    #[arg(long)]
    pub config: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Args, Debug)]
pub struct CaptureArgs {
    pub output: Option<String>,

    #[arg(long)]
    pub workspaces: Option<String>,
    #[arg(long)]
    pub default_workspace: Option<String>,
    #[arg(long)]
    pub name: Option<String>,

    #[arg(long, action = clap::ArgAction::SetTrue, conflicts_with = "output")]
    pub stdout: bool,

    /// Capture a watched stage too, and reload its watch.
    #[arg(long, action = clap::ArgAction::SetTrue, conflicts_with = "stdout")]
    pub reload: bool,
}

#[derive(Args, Debug)]
pub struct RestoreArgs {
    pub stage: Option<String>,
    #[arg(long)]
    pub from_workspaces: Option<String>,
}

// `aerostage watch [stage]` keeps working as the short form of `watch start`,
// so a subcommand name wins over a stage of the same name.
#[derive(Args, Debug)]
#[command(args_conflicts_with_subcommands = true)]
pub struct WatchArgs {
    #[command(subcommand)]
    pub command: Option<WatchCommand>,
    pub stage: Option<String>,
}

#[derive(Subcommand, Debug)]
pub enum WatchCommand {
    Start(WatchStageArgs),
    Stop(WatchStageArgs),
    Status(WatchStatusArgs),
    Reload(WatchStageArgs),
}

#[derive(Args, Debug)]
pub struct WatchStageArgs {
    pub stage: Option<String>,
}

#[derive(Args, Debug)]
pub struct WatchStatusArgs {
    pub stage: Option<String>,
    #[arg(long, action = clap::ArgAction::SetTrue)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct ListArgs {
    #[arg(long, action = clap::ArgAction::SetTrue)]
    pub json: bool,
}

#[derive(Args, Debug)]
pub struct ShowArgs {
    pub stage: Option<String>,
}

impl From<RestoreArgs> for RestoreCommandHandler {
    fn from(args: RestoreArgs) -> Self {
        RestoreCommandHandler {
            stage: args.stage,
            from_workspaces: args.from_workspaces,
        }
    }
}

impl WatchArgs {
    fn into_handler(self) -> Box<dyn CommandHandler> {
        match self.command {
            None => Box::new(WatchCommandHandler { stage: self.stage }),
            Some(WatchCommand::Start(args)) => Box::new(WatchCommandHandler { stage: args.stage }),
            Some(WatchCommand::Stop(args)) => Box::new(StopCommandHandler { stage: args.stage }),
            Some(WatchCommand::Status(args)) => Box::new(StatusCommandHandler {
                stage: args.stage,
                json_output: args.json,
            }),
            Some(WatchCommand::Reload(args)) => {
                Box::new(ReloadCommandHandler { stage: args.stage })
            }
        }
    }
}

impl From<CaptureArgs> for CaptureCommandHandler {
    fn from(args: CaptureArgs) -> Self {
        CaptureCommandHandler {
            output: args.output,
            name: args.name,
            workspaces: args.workspaces,
            default_workspace: args.default_workspace,
            stdout_output: args.stdout,
            reload: args.reload,
        }
    }
}

impl From<ListArgs> for StageListCommandHandler {
    fn from(value: ListArgs) -> Self {
        StageListCommandHandler {
            json_output: value.json,
        }
    }
}

impl From<ShowArgs> for StageShowCommandHandler {
    fn from(value: ShowArgs) -> Self {
        StageShowCommandHandler {
            stage_path: value.stage,
        }
    }
}

#[derive(Subcommand)]
pub enum Commands {
    Capture(CaptureArgs),
    Restore(RestoreArgs),
    Watch(WatchArgs),
    List(ListArgs),
    Show(ShowArgs),
}

impl Commands {
    pub fn name(&self) -> &'static str {
        match self {
            Self::Capture(_) => "capture",
            Self::Restore(_) => "restore",
            Self::Watch(WatchArgs {
                command: Some(WatchCommand::Stop(_)),
                ..
            }) => "watch stop",
            Self::Watch(WatchArgs {
                command: Some(WatchCommand::Status(_)),
                ..
            }) => "watch status",
            Self::Watch(WatchArgs {
                command: Some(WatchCommand::Reload(_)),
                ..
            }) => "watch reload",
            Self::Watch(_) => "watch",
            Self::List(_) => "list",
            Self::Show(_) => "show",
        }
    }

    fn create_handler(self) -> Box<dyn CommandHandler> {
        match self {
            Self::Capture(capture_args) => Box::new(CaptureCommandHandler::from(capture_args)),
            Self::Restore(restore_args) => Box::new(RestoreCommandHandler::from(restore_args)),
            Self::Watch(watch_args) => watch_args.into_handler(),
            Self::List(list_args) => Box::new(StageListCommandHandler::from(list_args)),
            Self::Show(show_args) => Box::new(StageShowCommandHandler::from(show_args)),
        }
    }
}

pub fn execute_command(command: Commands, config: &Config) -> Result<()> {
    command.create_handler().run_command(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn capture_parses_explicit_name_separately_from_output() {
        let cli = Cli::try_parse_from(["aerostage", "capture", "work", "--name", "focus"]).unwrap();

        match cli.command {
            Commands::Capture(args) => {
                assert_eq!(args.output.as_deref(), Some("work"));
                assert_eq!(args.name.as_deref(), Some("focus"));
            }
            _ => panic!("expected capture command"),
        }
    }

    #[test]
    fn capture_stdout_parses_without_a_filename() {
        let cli = Cli::try_parse_from(["aerostage", "capture", "--stdout"]).unwrap();

        match cli.command {
            Commands::Capture(args) => {
                assert!(args.stdout);
                assert!(args.output.is_none());
            }
            _ => panic!("expected capture command"),
        }
    }

    #[test]
    fn capture_stdout_conflicts_with_a_filename() {
        let Err(error) = Cli::try_parse_from(["aerostage", "capture", "work", "--stdout"]) else {
            panic!("expected stdout to conflict with a filename");
        };

        assert!(error.to_string().contains("cannot be used"));
    }

    #[test]
    fn capture_reload_conflicts_with_stdout() {
        assert!(Cli::try_parse_from(["aerostage", "capture", "--stdout", "--reload"]).is_err());

        match Cli::try_parse_from(["aerostage", "capture", "work", "--reload"])
            .unwrap()
            .command
        {
            Commands::Capture(args) => assert!(args.reload),
            _ => panic!("expected capture command"),
        }
    }

    #[test]
    fn restore_and_show_stage_arguments_are_optional() {
        let restore = Cli::try_parse_from(["aerostage", "restore"]).unwrap();
        match restore.command {
            Commands::Restore(args) => assert!(args.stage.is_none()),
            _ => panic!("expected restore command"),
        }

        let show = Cli::try_parse_from(["aerostage", "show"]).unwrap();
        match show.command {
            Commands::Show(args) => assert!(args.stage.is_none()),
            _ => panic!("expected show command"),
        }
    }

    fn watch_args(args: &[&str]) -> WatchArgs {
        let cli = Cli::try_parse_from(["aerostage", "watch"].iter().chain(args)).unwrap();
        match cli.command {
            Commands::Watch(args) => args,
            _ => panic!("expected watch command"),
        }
    }

    #[test]
    fn bare_watch_starts_a_watch_with_an_optional_stage() {
        let args = watch_args(&[]);
        assert!(args.command.is_none());
        assert!(args.stage.is_none());

        let args = watch_args(&["work"]);
        assert!(args.command.is_none());
        assert_eq!(args.stage.as_deref(), Some("work"));
    }

    #[test]
    fn watch_start_and_stop_take_an_optional_stage() {
        match watch_args(&["start"]).command {
            Some(WatchCommand::Start(args)) => assert!(args.stage.is_none()),
            other => panic!("expected watch start, got {other:?}"),
        }
        match watch_args(&["stop", "work"]).command {
            Some(WatchCommand::Stop(args)) => assert_eq!(args.stage.as_deref(), Some("work")),
            other => panic!("expected watch stop, got {other:?}"),
        }
    }

    #[test]
    fn watch_status_takes_an_optional_stage_and_json() {
        match watch_args(&["status"]).command {
            Some(WatchCommand::Status(args)) => {
                assert!(args.stage.is_none());
                assert!(!args.json);
            }
            other => panic!("expected watch status, got {other:?}"),
        }
        match watch_args(&["status", "work", "--json"]).command {
            Some(WatchCommand::Status(args)) => {
                assert_eq!(args.stage.as_deref(), Some("work"));
                assert!(args.json);
            }
            other => panic!("expected watch status, got {other:?}"),
        }
    }

    #[test]
    fn watch_reload_takes_an_optional_stage() {
        match watch_args(&["reload"]).command {
            Some(WatchCommand::Reload(args)) => assert!(args.stage.is_none()),
            other => panic!("expected watch reload, got {other:?}"),
        }
        match watch_args(&["reload", "work"]).command {
            Some(WatchCommand::Reload(args)) => assert_eq!(args.stage.as_deref(), Some("work")),
            other => panic!("expected watch reload, got {other:?}"),
        }
    }

    #[test]
    fn watch_start_reaches_a_stage_named_like_a_subcommand() {
        match watch_args(&["start", "stop"]).command {
            Some(WatchCommand::Start(args)) => assert_eq!(args.stage.as_deref(), Some("stop")),
            other => panic!("expected watch start, got {other:?}"),
        }
    }

    #[test]
    fn stop_is_not_a_top_level_command() {
        assert!(Cli::try_parse_from(["aerostage", "stop"]).is_err());
    }

    #[test]
    fn restore_accepts_focused_in_from_workspaces() {
        let cli = Cli::try_parse_from([
            "aerostage",
            "restore",
            "work",
            "--from-workspaces",
            "@focused,2",
        ])
        .unwrap();

        match cli.command {
            Commands::Restore(args) => {
                assert_eq!(args.from_workspaces.as_deref(), Some("@focused,2"));
            }
            _ => panic!("expected restore command"),
        }
    }
}
