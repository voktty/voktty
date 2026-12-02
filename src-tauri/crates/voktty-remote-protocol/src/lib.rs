use std::io::{self, Read, Write};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const PROTOCOL_VERSION: u16 = 2;
pub const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;
pub const METHOD_HANDSHAKE: &str = "handshake";
pub const METHOD_LIST_DIR: &str = "fs.readDir";
pub const METHOD_READ_FILE: &str = "fs.readFile";
pub const METHOD_READ_FILE_PREVIEW: &str = "fs.readFilePreview";
pub const METHOD_COUNT_TEXT_LINES: &str = "fs.countTextLines";
pub const METHOD_READ_BINARY_FILE: &str = "fs.readBinaryFile";
pub const METHOD_WRITE_FILE: &str = "fs.writeFile";
pub const METHOD_STAT: &str = "fs.stat";
pub const METHOD_CANONICALIZE: &str = "fs.canonicalize";
pub const METHOD_CREATE_FILE: &str = "fs.createFile";
pub const METHOD_CREATE_DIR: &str = "fs.createDir";
pub const METHOD_RENAME: &str = "fs.rename";
pub const METHOD_COPY: &str = "fs.copy";
pub const METHOD_DELETE: &str = "fs.delete";
pub const METHOD_GREP: &str = "fs.grep";
pub const METHOD_GREP_INDEPENDENT: &str = "fs.grepIndependent";
pub const METHOD_GLOB: &str = "fs.glob";
pub const METHOD_SEARCH_NAMES: &str = "fs.searchNames";
pub const METHOD_GREP_CANCEL: &str = "fs.grepCancel";
pub const METHOD_REPLACE_PREVIEW: &str = "fs.replacePreview";
pub const METHOD_REPLACE_APPLY: &str = "fs.replaceApply";
pub const METHOD_WORKSPACE_EDIT_PREVIEW: &str = "fs.workspaceEditPreview";
pub const METHOD_WORKSPACE_EDIT_APPLY: &str = "fs.workspaceEditApply";
pub const METHOD_WATCH_ADD: &str = "fs.watchAdd";
pub const METHOD_WATCH_REMOVE: &str = "fs.watchRemove";
pub const METHOD_WATCH_TREE_ADD: &str = "fs.watchTreeAdd";
pub const METHOD_WATCH_TREE_REMOVE: &str = "fs.watchTreeRemove";
pub const METHOD_PTY_OPEN: &str = "pty.open";
pub const METHOD_PTY_RESIZE: &str = "pty.resize";
pub const METHOD_PTY_CLOSE: &str = "pty.close";
pub const METHOD_PTY_GET_CWD: &str = "pty.getCwd";
pub const METHOD_PTY_GET_ACTIVITY: &str = "pty.getActivity";
pub const METHOD_GIT_EXEC: &str = "git.exec";
pub const METHOD_GIT_EXEC_WORKSPACE: &str = "git.execWorkspace";
pub const METHOD_GIT_EXEC_WORKSPACE_INPUT: &str = "git.execWorkspaceInput";
pub const METHOD_OPENCODE_SERVICE: &str = "opencode.service";
pub const METHOD_PROC_SPAWN: &str = "proc.spawn";
pub const METHOD_PROC_ATTACH: &str = "proc.attach";
pub const METHOD_PROC_DETACH: &str = "proc.detach";
pub const METHOD_PROC_KILL: &str = "proc.kill";
pub const METHOD_PROC_CLOSE: &str = "proc.close";
pub const METHOD_PROC_LIST: &str = "proc.list";
pub const METHOD_AGENT_PROBE: &str = "agent.probe";
pub const METHOD_OCU_PROBE: &str = "ocu.probe";
pub const METHOD_MEMORY_MANAGE: &str = "memory.manage";
pub const METHOD_MEMORY_DETECT_INPUTS: &str = "memory.detectInputs";
pub const METHOD_AGENT_FEED_POLL: &str = "agentFeed.poll";
pub const REMOTE_SHELL_INTEGRATION_VERSION: &str = "3";

/// Agent CLIs that `proc.spawn` may start. The helper never runs arbitrary
/// commands: a request names one of these binaries and nothing else.
pub const REMOTE_AGENT_COMMANDS: &[&str] = &[
    "codex",
    "claude",
    "opencode",
    "gemini",
    "cursor-agent",
    "grok",
    "pi",
    "omp",
    "fx",
    "hermes",
];

/// Output stream tags carried by `ProcOutput` frames and the process log.
pub const PROC_STREAM_STDOUT: u8 = 1;
pub const PROC_STREAM_STDERR: u8 = 2;
/// `ProcExit::code` when the process ended without an exit code (signal).
pub const PROC_NO_EXIT_CODE: i32 = i32::MIN;

const FRAME_REQUEST: u8 = 1;
const FRAME_RESPONSE: u8 = 2;
const FRAME_PTY_INPUT: u8 = 3;
const FRAME_PTY_OUTPUT: u8 = 4;
const FRAME_PTY_EXIT: u8 = 5;
const FRAME_FS_CHANGED: u8 = 6;
const FRAME_PROC_INPUT: u8 = 7;
const FRAME_PROC_OUTPUT: u8 = 8;
const FRAME_PROC_EXIT: u8 = 9;

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RemoteRequest {
    pub protocol: u16,
    pub id: String,
    pub method: String,
    #[serde(default = "empty_object")]
    pub params: Value,
}

impl RemoteRequest {
    pub fn response_timeout(&self) -> Duration {
        if self.method == "exec.run" {
            return Duration::from_secs(130);
        }
        if self.method == METHOD_PTY_GET_ACTIVITY {
            return Duration::from_secs(2);
        }
        let is_git_exec = matches!(
            self.method.as_str(),
            METHOD_GIT_EXEC | METHOD_GIT_EXEC_WORKSPACE | METHOD_GIT_EXEC_WORKSPACE_INPUT
        );
        if !is_git_exec {
            return Duration::from_secs(60);
        }
        let command_timeout_secs = self
            .params
            .get("timeoutSecs")
            .and_then(Value::as_u64)
            .unwrap_or(30)
            .clamp(1, 300);
        Duration::from_secs(command_timeout_secs.saturating_add(10))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Frame {
    Request(RemoteRequest),
    Response(RemoteResponse),
    PtyInput {
        pty_id: u64,
        data: Vec<u8>,
    },
    PtyOutput {
        pty_id: u64,
        data: Vec<u8>,
    },
    PtyExit {
        pty_id: u64,
        code: i32,
    },
    FsChanged(RemoteFsChanged),
    /// Bytes for a persistent process stdin, addressed by attachment.
    ProcInput {
        attach_id: u64,
        data: Vec<u8>,
    },
    /// A chunk of process output. `next_offset` is the log position after the
    /// chunk; a client that reattaches passes the last one it applied.
    ProcOutput {
        attach_id: u64,
        stream: u8,
        next_offset: u64,
        data: Vec<u8>,
    },
    /// The process ended. `reason` is empty for an ordinary exit and names the
    /// cause otherwise (for example `command_not_found` or `log_limit`).
    ProcExit {
        attach_id: u64,
        code: i32,
        signal: i32,
        next_offset: u64,
        reason: String,
    },
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RemoteFsChanged {
    pub paths: Vec<String>,
}

pub fn write_frame(writer: &mut impl Write, frame: &Frame) -> io::Result<()> {
    let (kind, payload) = match frame {
        Frame::Request(request) => (FRAME_REQUEST, json_payload(request)?),
        Frame::Response(response) => (FRAME_RESPONSE, json_payload(response)?),
        Frame::PtyInput { pty_id, data } => (FRAME_PTY_INPUT, pty_payload(*pty_id, data)),
        Frame::PtyOutput { pty_id, data } => (FRAME_PTY_OUTPUT, pty_payload(*pty_id, data)),
        Frame::PtyExit { pty_id, code } => {
            let mut payload = Vec::with_capacity(12);
            payload.extend_from_slice(&pty_id.to_be_bytes());
            payload.extend_from_slice(&code.to_be_bytes());
            (FRAME_PTY_EXIT, payload)
        }
        Frame::FsChanged(changed) => (FRAME_FS_CHANGED, json_payload(changed)?),
        Frame::ProcInput { attach_id, data } => (FRAME_PROC_INPUT, pty_payload(*attach_id, data)),
        Frame::ProcOutput {
            attach_id,
            stream,
            next_offset,
            data,
        } => {
            let mut payload = Vec::with_capacity(17 + data.len());
            payload.extend_from_slice(&attach_id.to_be_bytes());
            payload.push(*stream);
            payload.extend_from_slice(&next_offset.to_be_bytes());
            payload.extend_from_slice(data);
            (FRAME_PROC_OUTPUT, payload)
        }
        Frame::ProcExit {
            attach_id,
            code,
            signal,
            next_offset,
            reason,
        } => {
            let reason = truncate_reason(reason);
            let mut payload = Vec::with_capacity(24 + reason.len());
            payload.extend_from_slice(&attach_id.to_be_bytes());
            payload.extend_from_slice(&code.to_be_bytes());
            payload.extend_from_slice(&signal.to_be_bytes());
            payload.extend_from_slice(&next_offset.to_be_bytes());
            payload.extend_from_slice(reason.as_bytes());
            (FRAME_PROC_EXIT, payload)
        }
    };
    let frame_len = payload
        .len()
        .checked_add(1)
        .ok_or_else(|| invalid_data("frame length overflow"))?;
    if frame_len > MAX_FRAME_BYTES {
        return Err(invalid_data("frame exceeds maximum size"));
    }
    let frame_len = u32::try_from(frame_len).map_err(|_| invalid_data("frame is too large"))?;
    writer.write_all(&frame_len.to_be_bytes())?;
    writer.write_all(&[kind])?;
    writer.write_all(&payload)
}

pub fn read_frame(reader: &mut impl Read) -> io::Result<Option<Frame>> {
    let mut length = [0u8; 4];
    match reader.read(&mut length[..1])? {
        0 => return Ok(None),
        1 => reader.read_exact(&mut length[1..])?,
        _ => unreachable!(),
    }
    let frame_len = u32::from_be_bytes(length) as usize;
    if frame_len == 0 || frame_len > MAX_FRAME_BYTES {
        return Err(invalid_data("invalid frame length"));
    }
    let mut body = vec![0u8; frame_len];
    reader.read_exact(&mut body)?;
    let (&kind, payload) = body
        .split_first()
        .ok_or_else(|| invalid_data("frame has no type"))?;
    let frame = match kind {
        FRAME_REQUEST => Frame::Request(parse_json(payload)?),
        FRAME_RESPONSE => Frame::Response(parse_json(payload)?),
        FRAME_PTY_INPUT => {
            let (pty_id, data) = parse_pty_payload(payload)?;
            Frame::PtyInput { pty_id, data }
        }
        FRAME_PTY_OUTPUT => {
            let (pty_id, data) = parse_pty_payload(payload)?;
            Frame::PtyOutput { pty_id, data }
        }
        FRAME_PTY_EXIT => {
            if payload.len() != 12 {
                return Err(invalid_data("invalid PTY exit payload"));
            }
            let pty_id = u64::from_be_bytes(payload[..8].try_into().expect("checked length"));
            let code = i32::from_be_bytes(payload[8..].try_into().expect("checked length"));
            Frame::PtyExit { pty_id, code }
        }
        FRAME_FS_CHANGED => Frame::FsChanged(parse_json(payload)?),
        FRAME_PROC_INPUT => {
            let (attach_id, data) = parse_pty_payload(payload)?;
            Frame::ProcInput { attach_id, data }
        }
        FRAME_PROC_OUTPUT => {
            if payload.len() < 17 {
                return Err(invalid_data("invalid process output payload"));
            }
            Frame::ProcOutput {
                attach_id: u64::from_be_bytes(payload[..8].try_into().expect("checked length")),
                stream: payload[8],
                next_offset: u64::from_be_bytes(payload[9..17].try_into().expect("checked length")),
                data: payload[17..].to_vec(),
            }
        }
        FRAME_PROC_EXIT => {
            if payload.len() < 24 || payload.len() > 24 + MAX_EXIT_REASON_BYTES {
                return Err(invalid_data("invalid process exit payload"));
            }
            Frame::ProcExit {
                attach_id: u64::from_be_bytes(payload[..8].try_into().expect("checked length")),
                code: i32::from_be_bytes(payload[8..12].try_into().expect("checked length")),
                signal: i32::from_be_bytes(payload[12..16].try_into().expect("checked length")),
                next_offset: u64::from_be_bytes(
                    payload[16..24].try_into().expect("checked length"),
                ),
                reason: String::from_utf8_lossy(&payload[24..]).into_owned(),
            }
        }
        _ => return Err(invalid_data("unknown frame type")),
    };
    Ok(Some(frame))
}

const MAX_EXIT_REASON_BYTES: usize = 256;

fn truncate_reason(reason: &str) -> &str {
    if reason.len() <= MAX_EXIT_REASON_BYTES {
        return reason;
    }
    let mut end = MAX_EXIT_REASON_BYTES;
    while !reason.is_char_boundary(end) {
        end -= 1;
    }
    &reason[..end]
}

fn json_payload(value: &impl Serialize) -> io::Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|error| invalid_data(error.to_string()))
}

fn parse_json<T: for<'de> Deserialize<'de>>(payload: &[u8]) -> io::Result<T> {
    serde_json::from_slice(payload).map_err(|error| invalid_data(error.to_string()))
}

fn pty_payload(pty_id: u64, data: &[u8]) -> Vec<u8> {
    let mut payload = Vec::with_capacity(8 + data.len());
    payload.extend_from_slice(&pty_id.to_be_bytes());
    payload.extend_from_slice(data);
    payload
}

fn parse_pty_payload(payload: &[u8]) -> io::Result<(u64, Vec<u8>)> {
    if payload.len() < 8 {
        return Err(invalid_data("invalid PTY data payload"));
    }
    let pty_id = u64::from_be_bytes(payload[..8].try_into().expect("checked length"));
    Ok((pty_id, payload[8..].to_vec()))
}

fn invalid_data(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RemoteError {
    pub code: String,
    pub message: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RemoteResponse {
    pub protocol: u16,
    pub id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<RemoteError>,
}

impl RemoteResponse {
    pub fn success(id: impl Into<String>, result: Value) -> Self {
        Self {
            protocol: PROTOCOL_VERSION,
            id: id.into(),
            ok: true,
            result: Some(result),
            error: None,
        }
    }

    pub fn failure(id: impl Into<String>, code: &str, message: impl Into<String>) -> Self {
        Self {
            protocol: PROTOCOL_VERSION,
            id: id.into(),
            ok: false,
            result: None,
            error: Some(RemoteError {
                code: code.to_string(),
                message: message.into(),
            }),
        }
    }
}

fn empty_object() -> Value {
    json!({})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, ErrorKind};

    #[test]
    fn request_defaults_params_to_an_object() {
        let request: RemoteRequest =
            serde_json::from_str(r#"{"protocol":2,"id":"1","method":"handshake"}"#)
                .expect("request should deserialize");

        assert_eq!(request.params, json!({}));
    }

    #[test]
    fn git_request_response_timeout_tracks_the_bounded_command_timeout() {
        let request = RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "git-request".to_string(),
            method: METHOD_GIT_EXEC_WORKSPACE.to_string(),
            params: json!({ "timeoutSecs": 120 }),
        };
        assert_eq!(request.response_timeout(), Duration::from_secs(130));

        let maximum = RemoteRequest {
            params: json!({ "timeoutSecs": 999 }),
            ..request.clone()
        };
        assert_eq!(maximum.response_timeout(), Duration::from_secs(310));

        let default = RemoteRequest {
            params: json!({}),
            ..request
        };
        assert_eq!(default.response_timeout(), Duration::from_secs(40));
    }

    #[test]
    fn non_git_request_response_timeout_keeps_the_standard_limit() {
        let request = RemoteRequest {
            protocol: PROTOCOL_VERSION,
            id: "pty-request".to_string(),
            method: METHOD_PTY_OPEN.to_string(),
            params: json!({ "timeoutSecs": 300 }),
        };
        assert_eq!(request.response_timeout(), Duration::from_secs(60));
        let activity = RemoteRequest {
            method: METHOD_PTY_GET_ACTIVITY.to_string(),
            ..request
        };
        assert_eq!(activity.response_timeout(), Duration::from_secs(2));
    }

    #[test]
    fn responses_keep_success_and_failure_disjoint() {
        let success = RemoteResponse::success("1", json!({ "ready": true }));
        assert!(success.ok);
        assert!(success.error.is_none());

        let failure = RemoteResponse::failure("2", "invalid_request", "bad request");
        assert!(!failure.ok);
        assert!(failure.result.is_none());
        assert_eq!(failure.error.expect("error").code, "invalid_request");
    }

    #[test]
    fn framed_messages_round_trip_json_and_raw_pty_bytes() {
        let frames = [
            Frame::Request(RemoteRequest {
                protocol: PROTOCOL_VERSION,
                id: "request-1".to_string(),
                method: METHOD_HANDSHAKE.to_string(),
                params: json!({ "workspaceRoot": "/srv/app" }),
            }),
            Frame::Response(RemoteResponse::success(
                "request-1",
                json!({ "ready": true }),
            )),
            Frame::PtyInput {
                pty_id: 42,
                data: vec![0, 1, 2, 255],
            },
            Frame::PtyOutput {
                pty_id: 42,
                data: b"hello\r\n".to_vec(),
            },
            Frame::PtyExit {
                pty_id: 42,
                code: 130,
            },
            Frame::FsChanged(RemoteFsChanged {
                paths: vec!["/srv/app/src/main.rs".to_string()],
            }),
            Frame::ProcInput {
                attach_id: 7,
                data: b"{\"id\":1}\n".to_vec(),
            },
            Frame::ProcOutput {
                attach_id: 7,
                stream: PROC_STREAM_STDERR,
                next_offset: 1 << 40,
                data: vec![0, 255, 10],
            },
            Frame::ProcExit {
                attach_id: 7,
                code: PROC_NO_EXIT_CODE,
                signal: 9,
                next_offset: 4096,
                reason: "log_limit".to_string(),
            },
            Frame::ProcExit {
                attach_id: 8,
                code: 0,
                signal: 0,
                next_offset: 0,
                reason: String::new(),
            },
        ];

        let mut encoded = Vec::new();
        for frame in &frames {
            write_frame(&mut encoded, frame).expect("frame should encode");
        }

        let mut cursor = Cursor::new(encoded);
        for expected in frames {
            assert_eq!(
                read_frame(&mut cursor).expect("frame should decode"),
                Some(expected)
            );
        }
        assert_eq!(read_frame(&mut cursor).expect("clean eof"), None);
    }

    #[test]
    fn framed_messages_reject_unknown_types_and_oversized_payloads() {
        let mut unknown = Cursor::new([0, 0, 0, 1, 255]);
        assert_eq!(
            read_frame(&mut unknown)
                .expect_err("unknown frame must fail")
                .kind(),
            ErrorKind::InvalidData
        );

        let length = (MAX_FRAME_BYTES as u32 + 1).to_be_bytes();
        let mut oversized = Cursor::new(length);
        assert_eq!(
            read_frame(&mut oversized)
                .expect_err("oversized frame must fail")
                .kind(),
            ErrorKind::InvalidData
        );
    }

    #[test]
    fn process_frames_reject_malformed_payloads() {
        for (kind, length) in [
            (FRAME_PROC_INPUT, 3usize),
            (FRAME_PROC_OUTPUT, 16),
            (FRAME_PROC_EXIT, 23),
        ] {
            let mut bytes = ((length + 1) as u32).to_be_bytes().to_vec();
            bytes.push(kind);
            bytes.extend(vec![0u8; length]);
            assert_eq!(
                read_frame(&mut Cursor::new(bytes))
                    .expect_err("short process payload must fail")
                    .kind(),
                ErrorKind::InvalidData
            );
        }
    }

    #[test]
    fn long_exit_reasons_are_cut_on_a_character_boundary() {
        let reason = "é".repeat(400);
        let mut encoded = Vec::new();
        write_frame(
            &mut encoded,
            &Frame::ProcExit {
                attach_id: 1,
                code: 1,
                signal: 0,
                next_offset: 0,
                reason,
            },
        )
        .expect("frame should encode");
        let Some(Frame::ProcExit { reason, .. }) =
            read_frame(&mut Cursor::new(encoded)).expect("frame should decode")
        else {
            panic!("expected a process exit frame");
        };
        assert!(reason.len() <= MAX_EXIT_REASON_BYTES);
        assert!(reason.chars().all(|c| c == 'é'));
    }

    #[test]
    fn agent_commands_are_bare_names() {
        for name in REMOTE_AGENT_COMMANDS {
            assert!(!name.is_empty());
            assert!(name
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte == b'-'));
        }
    }

    #[test]
    fn framed_messages_reject_truncated_payloads() {
        let mut truncated = Cursor::new([0, 0, 0, 4, 3, 0]);
        assert_eq!(
            read_frame(&mut truncated)
                .expect_err("truncated frame must fail")
                .kind(),
            ErrorKind::UnexpectedEof
        );
    }
}
