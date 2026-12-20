use std::{
    io::{self, BufReader},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};

use thiserror::Error;

use crate::{
    stage::{lock::StageLock, run_files::RunFiles},
    watch::control::protocol::{Request, Response, read_message, write_message},
};

// Longer than the server's, because a stop syncs before it replies.
const TIMEOUT: Duration = Duration::from_secs(5);
// A reload replies only after a full restore.
const RELOAD_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Error, Debug)]
pub enum ControlError {
    #[error("stage '{}' is not watched", path.display())]
    NotWatched { path: PathBuf },
    #[error("the watch for stage '{}' is not responding", path.display())]
    NotResponding {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("failed to talk to the watch for stage '{}'", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

/// Asks the socket alone: a crashed watch's leftover socket refuses the
/// connection, and probing the lock could make a starting watch fail.
pub fn is_watched(files: &RunFiles) -> bool {
    UnixStream::connect(&files.socket).is_ok()
}

pub fn send(files: &RunFiles, request: &Request) -> Result<Response, ControlError> {
    let path = || files.stage.clone();
    let io_error = |source: io::Error| match source.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => ControlError::NotResponding {
            path: path(),
            source,
        },
        _ => ControlError::Io {
            path: path(),
            source,
        },
    };

    let stream = match UnixStream::connect(&files.socket) {
        Ok(stream) => stream,
        Err(source) => {
            return Err(match StageLock::is_held(files) {
                Ok(true) => ControlError::NotResponding {
                    path: path(),
                    source,
                },
                Ok(false) => ControlError::NotWatched { path: path() },
                Err(source) => io_error(source),
            });
        }
    };
    let read_timeout = match request {
        Request::Reload | Request::Replace { .. } => RELOAD_TIMEOUT,
        Request::Stop | Request::Status => TIMEOUT,
    };
    stream
        .set_read_timeout(Some(read_timeout))
        .map_err(io_error)?;
    stream.set_write_timeout(Some(TIMEOUT)).map_err(io_error)?;

    write_message(&mut &stream, request).map_err(io_error)?;
    read_message(&mut BufReader::new(&stream)).map_err(io_error)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::config::Config;

    fn files(name: &str) -> (PathBuf, RunFiles) {
        let dir =
            std::env::temp_dir().join(format!("aerostage-client-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let config = Config {
            run_directory: dir.join("run"),
            ..Config::with_stage_dir(dir.join("stages"))
        };
        let files = RunFiles::for_stage(&config, &dir.join("stages/work")).unwrap();
        (dir, files)
    }

    #[test]
    fn a_stage_without_a_watch_is_not_watched() {
        let (dir, files) = files("unwatched");

        let error = send(&files, &Request::Stop).unwrap_err();

        assert!(matches!(error, ControlError::NotWatched { .. }));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_stage_is_watched_while_its_socket_listens() {
        let (dir, files) = files("listening");
        fs::create_dir_all(files.socket.parent().unwrap()).unwrap();

        let listener = std::os::unix::net::UnixListener::bind(&files.socket).unwrap();
        assert!(is_watched(&files));

        drop(listener);
        assert!(!is_watched(&files), "a leftover socket file is not a watch");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_stage_without_a_socket_is_not_watched() {
        let (dir, files) = files("no-socket");

        assert!(!is_watched(&files));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_locked_stage_without_a_socket_is_not_responding() {
        let (dir, files) = files("unresponsive");
        let _lock = StageLock::try_acquire(&files).unwrap();

        let error = send(&files, &Request::Stop).unwrap_err();

        assert!(matches!(error, ControlError::NotResponding { .. }));
        let _ = fs::remove_dir_all(dir);
    }
}
