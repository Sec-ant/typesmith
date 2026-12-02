//! Exchange Content-Length framed JSON-RPC messages with TSRS over stdio.
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};

pub(super) struct Session {
    child: Child,
    stdin: ChildStdin,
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

impl Session {
    pub(super) fn open(executable: &Path, root: &Path, uri: &str) -> Result<Self, String> {
        let mut child = Command::new(executable)
            .args(["--lsp", "-stdio"])
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("start TSRS language server: {e}"))?;
        let stdin = child.stdin.take().expect("piped server input");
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
        let mut session = Self {
            child,
            stdin,
            incoming,
            next_id: 0,
        };
        session.request("initialize", json!({
            "processId":std::process::id(),"rootUri":uri,"workspaceFolders":[{"uri":uri,"name":"project"}],
            "capabilities":{"general":{"positionEncodings":["utf-16"]},"workspace":{"workspaceEdit":{"documentChanges":true}},
            "textDocument":{"definition":{"linkSupport":true}}}
        }))?;
        session.notify("initialized", json!({}))?;
        Ok(session)
    }

    fn send(&mut self, value: Value) -> Result<(), String> {
        let bytes = serde_json::to_vec(&value).map_err(|e| e.to_string())?;
        write!(self.stdin, "Content-Length: {}\r\n\r\n", bytes.len())
            .and_then(|()| self.stdin.write_all(&bytes))
            .and_then(|()| self.stdin.flush())
            .map_err(|e| format!("write to TSRS language server: {e}"))
    }

    pub(super) fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        self.send(json!({"jsonrpc":"2.0","method":method,"params":params}))
    }

    pub(super) fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        let deadline = Instant::now() + Duration::from_secs(60);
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
                    let answer = match request {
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
                            self.send(json!({"jsonrpc":"2.0","id":value["id"],"error":{"code":-32601,"message":"unsupported client request"}}))?;
                            continue;
                        }
                    };
                    self.send(json!({"jsonrpc":"2.0","id":value["id"],"result":answer}))?;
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
