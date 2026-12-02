//! Exchange Content-Length framed JSON-RPC messages with TSRS over stdio.
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(60);

struct WriteRequest {
    frame: Vec<u8>,
    done: mpsc::Sender<Result<(), String>>,
}

pub(super) struct Session {
    child: Child,
    writes: mpsc::Sender<WriteRequest>,
    incoming: Receiver<Result<Value, String>>,
    next_id: u32,
}

fn read_message(stream: &mut impl BufRead) -> Result<Value, String> {
    let mut length = None;
    loop {
        let mut line = String::new();
        if stream.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
            return Err("TSRS language server closed its output".into());
        }
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("Content-Length")
        {
            length = Some(value.trim().parse::<u64>().map_err(|e| e.to_string())?);
        }
    }
    let length = length.ok_or("TSRS LSP response has no Content-Length")?;
    let mut body = Vec::new();
    stream
        .take(length)
        .read_to_end(&mut body)
        .map_err(|e| e.to_string())?;
    if body.len() as u64 != length {
        return Err("incomplete TSRS LSP response".into());
    }
    serde_json::from_slice(&body).map_err(|e| format!("invalid TSRS LSP response: {e}"))
}

fn writer(child: &mut Child) -> mpsc::Sender<WriteRequest> {
    let mut stdin = child.stdin.take().expect("piped server input");
    let (writes, frames) = mpsc::channel::<WriteRequest>();
    std::thread::spawn(move || {
        for frame in frames {
            let result = stdin
                .write_all(&frame.frame)
                .and_then(|()| stdin.flush())
                .map_err(|e| format!("write to TSRS language server: {e}"));
            let failed = result.is_err();
            if frame.done.send(result).is_err() || failed {
                break;
            }
        }
    });
    writes
}

impl Session {
    pub(super) fn open(executable: &Path, root: &Path, uri: &str) -> Result<Self, String> {
        let mut session = Self::start(
            Command::new(executable)
                .args(["--lsp", "-stdio"])
                .current_dir(root),
        )?;
        session.request("initialize", json!({
            "processId":std::process::id(),"rootUri":uri,"workspaceFolders":[{"uri":uri,"name":"project"}],
            "capabilities":{"general":{"positionEncodings":["utf-16"]},"workspace":{"workspaceEdit":{"documentChanges":true}},
            "textDocument":{"definition":{"linkSupport":true}}}
        }))?;
        session.notify("initialized", json!({}))?;
        Ok(session)
    }

    pub(super) fn start(command: &mut Command) -> Result<Self, String> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("start TSRS language server: {e}"))?;
        let writes = writer(&mut child);
        let mut stdout = BufReader::new(child.stdout.take().expect("piped server output"));
        let (sender, incoming) = mpsc::sync_channel(8);
        std::thread::spawn(move || {
            loop {
                let next = read_message(&mut stdout);
                let done = next.is_err();
                if sender.send(next).is_err() || done {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            writes,
            incoming,
            next_id: 0,
        })
    }

    fn send(&mut self, value: Value, deadline: Instant) -> Result<(), String> {
        let bytes = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
        let mut frame = format!("Content-Length: {}\r\n\r\n", bytes.len()).into_bytes();
        frame.extend_from_slice(&bytes);
        let (done, result) = mpsc::channel();
        self.writes
            .send(WriteRequest { frame, done })
            .map_err(|_| "TSRS input closed")?;
        result
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|e| format!("waiting for TSRS to read its input: {e}"))?
    }

    pub(super) fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        self.send(
            json!({"jsonrpc":"2.0","method":method,"params":params}),
            Instant::now() + TIMEOUT,
        )
    }

    pub(super) fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.request_with(method, params, |_, _| None)
    }

    pub(super) fn request_with(
        &mut self,
        method: &str,
        params: Value,
        mut callback: impl FnMut(&str, &Value) -> Option<Value>,
    ) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        let deadline = Instant::now() + TIMEOUT;
        self.send(
            json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}),
            deadline,
        )?;
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(|| format!("timed out waiting for TSRS {method}"))?;
            let value = self
                .incoming
                .recv_timeout(remaining)
                .map_err(|e| format!("waiting for TSRS {method}: {e}"))??;
            if let Some(request) = value["method"].as_str() {
                if !value["id"].is_null() {
                    let answer = if let Some(answer) = callback(request, &value["params"]) {
                        answer
                    } else {
                        match request {
                            "workspace/configuration" => {
                                json!(vec![
                                    json!({});
                                    value["params"]["items"].as_array().map_or(0, Vec::len)
                                ])
                            }
                            "client/registerCapability"
                            | "client/unregisterCapability"
                            | "window/workDoneProgress/create" => Value::Null,
                            _ => {
                                self.send(json!({"jsonrpc":"2.0","id":value["id"],"error":{"code":-32601,"message":"unsupported client request"}}),deadline)?;
                                continue;
                            }
                        }
                    };
                    self.send(
                        json!({"jsonrpc":"2.0","id":value["id"],"result":answer}),
                        deadline,
                    )?;
                }
            } else if value["id"].as_u64() == Some(id.into()) {
                if let Some(error) = value.get("error") {
                    return Err(format!("TSRS {method}: {error}"));
                }
                return value
                    .get("result")
                    .cloned()
                    .ok_or_else(|| "TSRS response has no result".into());
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // No workspace edits are sent to the server's filesystem. Close even
        // after a protocol failure or timeout so the process cannot outlive the checkout.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn stalled_input_obeys_the_deadline_and_the_child_is_reaped() {
        let mut child = Command::new("sleep")
            .arg("8")
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id();
        let writes = writer(&mut child);
        let (_, incoming) = mpsc::channel();
        let mut session = Session {
            child,
            writes,
            incoming,
            next_id: 0,
        };
        let start = Instant::now();
        let result = session.send(
            json!("x".repeat(2 * 1024 * 1024)),
            start + Duration::from_millis(150),
        );
        assert!(result.unwrap_err().contains("waiting for TSRS to read"));
        drop(session);
        assert!(start.elapsed() < Duration::from_secs(5));
        assert!(
            !Command::new("kill")
                .args(["-0", &pid.to_string()])
                .output()
                .unwrap()
                .status
                .success()
        );
    }
}
