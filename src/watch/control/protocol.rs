use std::io::{self, BufRead, Write};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::watch::status::EntryStatus;

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case")]
pub enum Request {
    Stop,
    Status,
    Reload,
    Replace { content: String },
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum Response {
    Stopped,
    Reloaded {
        bound: usize,
        total: usize,
    },
    Status {
        entries: Vec<EntryStatus>,
        #[serde(default)]
        file_edited: bool,
    },
    Error {
        message: String,
    },
}

pub fn write_message<T: Serialize>(writer: &mut impl Write, message: &T) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    writer.write_all(&line)
}

pub fn read_message<T: DeserializeOwned>(reader: &mut impl BufRead) -> io::Result<T> {
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(serde_json::from_str(&line)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire<T: Serialize>(message: &T) -> String {
        let mut buffer = Vec::new();
        write_message(&mut buffer, message).unwrap();
        String::from_utf8(buffer).unwrap()
    }

    #[test]
    fn messages_are_one_json_object_per_line() {
        assert_eq!(wire(&Request::Stop), "{\"command\":\"stop\"}\n");
        assert_eq!(wire(&Response::Stopped), "{\"result\":\"stopped\"}\n");
        assert_eq!(
            wire(&Response::Status {
                entries: vec![],
                file_edited: false
            }),
            "{\"result\":\"status\",\"entries\":[],\"file_edited\":false}\n"
        );
        assert_eq!(
            wire(&Response::Error {
                message: "nope".into()
            }),
            "{\"result\":\"error\",\"message\":\"nope\"}\n"
        );
    }

    #[test]
    fn a_message_reads_back_as_written() {
        let line = wire(&Response::Error {
            message: "nope".into(),
        });

        let response: Response = read_message(&mut line.as_bytes()).unwrap();

        assert_eq!(
            response,
            Response::Error {
                message: "nope".into()
            }
        );
    }

    #[test]
    fn unknown_fields_are_ignored() {
        let request: Request =
            read_message(&mut "{\"command\":\"stop\",\"all\":true}\n".as_bytes()).unwrap();

        assert_eq!(request, Request::Stop);
    }

    #[test]
    fn a_status_from_a_watch_without_file_edited_reads_as_unedited() {
        let response: Response =
            read_message(&mut "{\"result\":\"status\",\"entries\":[]}\n".as_bytes()).unwrap();

        assert_eq!(
            response,
            Response::Status {
                entries: vec![],
                file_edited: false
            }
        );
    }

    #[test]
    fn an_unknown_command_is_an_error() {
        let error =
            read_message::<Request>(&mut "{\"command\":\"dance\"}\n".as_bytes()).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn a_closed_connection_is_an_unexpected_eof() {
        let error = read_message::<Request>(&mut "".as_bytes()).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    }
}
