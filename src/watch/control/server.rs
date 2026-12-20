use std::{
    fs, io,
    io::BufReader,
    os::unix::net::{UnixListener, UnixStream},
    path::{Path, PathBuf},
    sync::mpsc::{self, Sender},
    thread,
    time::Duration,
};

use anyhow::{Context, Result};
use log::warn;

use crate::{
    stage::lock::StageLock,
    watch::{
        control::protocol::{Request, Response, read_message, write_message},
        input::Input,
    },
};

const CLIENT_TIMEOUT: Duration = Duration::from_secs(2);

/// Listens on the stage's control socket and removes the socket file when
/// dropped.
pub struct ControlServer {
    socket: PathBuf,
}

impl ControlServer {
    /// Holding the lock makes it safe to replace a socket file that a
    /// crashed watch left behind.
    pub fn start(_lock: &StageLock, socket: &Path, inputs: Sender<Input>) -> Result<Self> {
        match fs::remove_file(socket) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                return Err(err).with_context(|| format!("Failed to remove {}", socket.display()));
            }
        }
        let listener = UnixListener::bind(socket)
            .with_context(|| format!("Failed to listen on {}", socket.display()))?;

        thread::spawn(move || {
            for stream in listener.incoming() {
                let result = stream.and_then(|stream| serve(&stream, &inputs));
                if let Err(err) = result {
                    warn!("control request failed: {err}");
                }
            }
        });

        Ok(Self {
            socket: socket.to_path_buf(),
        })
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.socket);
    }
}

fn serve(stream: &UnixStream, inputs: &Sender<Input>) -> io::Result<()> {
    stream.set_read_timeout(Some(CLIENT_TIMEOUT))?;
    stream.set_write_timeout(Some(CLIENT_TIMEOUT))?;

    let response = match read_message::<Request>(&mut BufReader::new(stream)) {
        Ok(request) => ask_loop(request, inputs),
        // `is_watched` connects and hangs up without a request.
        Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
        Err(err) => Response::Error {
            message: format!("invalid request: {err}"),
        },
    };
    write_message(&mut &*stream, &response)
}

fn ask_loop(request: Request, inputs: &Sender<Input>) -> Response {
    let (reply, replies) = mpsc::channel();
    let shutting_down = || Response::Error {
        message: "watch is shutting down".into(),
    };
    if inputs.send(Input::Control(request, reply)).is_err() {
        return shutting_down();
    }
    replies.recv().unwrap_or_else(|_| shutting_down())
}

#[cfg(test)]
mod tests {
    use std::{io::BufReader, sync::mpsc::Receiver};

    use super::*;
    use crate::{config::Config, stage::run_files::RunFiles};

    struct Fixture {
        dir: PathBuf,
        files: RunFiles,
        lock: StageLock,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("aerostage-control-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            let config = Config {
                run_directory: dir.join("run"),
                ..Config::with_stage_dir(dir.join("stages"))
            };
            let files = RunFiles::for_stage(&config, &dir.join("stages/work")).unwrap();
            let lock = StageLock::try_acquire(&files).unwrap();
            Self { dir, files, lock }
        }

        fn start(&self) -> (ControlServer, Receiver<Input>) {
            let (inputs, receiver) = mpsc::channel();
            let server = ControlServer::start(&self.lock, &self.files.socket, inputs).unwrap();
            (server, receiver)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn send_raw(socket: &Path, line: &str) -> Response {
        let mut stream = UnixStream::connect(socket).unwrap();
        io::Write::write_all(&mut stream, line.as_bytes()).unwrap();
        read_message(&mut BufReader::new(&stream)).unwrap()
    }

    #[test]
    fn a_request_reaches_the_loop_and_its_reply_reaches_the_client() {
        let fixture = Fixture::new("roundtrip");
        let (_server, receiver) = fixture.start();
        let socket = fixture.files.socket.clone();

        let client = thread::spawn(move || send_raw(&socket, "{\"command\":\"stop\"}\n"));
        let Input::Control(request, reply) = receiver.recv().unwrap() else {
            panic!("expected a control input");
        };
        reply.send(Response::Stopped).unwrap();

        assert_eq!(request, Request::Stop);
        assert_eq!(client.join().unwrap(), Response::Stopped);
    }

    #[test]
    fn an_invalid_request_gets_an_error_without_reaching_the_loop() {
        let fixture = Fixture::new("invalid");
        let (_server, receiver) = fixture.start();

        let response = send_raw(&fixture.files.socket, "{\"command\":\"dance\"}\n");

        assert!(matches!(response, Response::Error { .. }));
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn a_connection_without_a_request_gets_no_reply() {
        let fixture = Fixture::new("probe");
        let (_server, receiver) = fixture.start();

        let stream = UnixStream::connect(&fixture.files.socket).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let mut reply = String::new();
        io::Read::read_to_string(&mut &stream, &mut reply).unwrap();

        assert_eq!(reply, "");
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn a_leftover_socket_file_is_replaced() {
        let fixture = Fixture::new("leftover");
        fs::write(&fixture.files.socket, "").unwrap();

        let (_server, _receiver) = fixture.start();

        assert!(UnixStream::connect(&fixture.files.socket).is_ok());
    }

    #[test]
    fn dropping_the_server_removes_the_socket_file() {
        let fixture = Fixture::new("dropped");
        let (server, _receiver) = fixture.start();

        drop(server);

        assert!(!fixture.files.socket.exists());
    }
}
