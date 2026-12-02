//! Exchange Content-Length framed JSON-RPC messages with TSRS over stdio.
use command_group::{CommandGroup, GroupChild};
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
    child: GroupChild,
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
        let mut group = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .group();
        #[cfg(windows)]
        group.kill_on_drop(true);
        let mut child = group
            .spawn()
            .map_err(|e| format!("start TSRS language server: {e}"))?;
        let writes = writer(child.inner());
        let mut stdout = BufReader::new(child.inner().stdout.take().expect("piped server output"));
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
        // Compiler launchers may pass these pipes to a child in the process group or job.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn stalled_input_obeys_the_deadline_and_the_child_is_reaped() {
        let mut session = Session::start(Command::new("sleep").arg("8")).unwrap();
        let pid = session.child.id();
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
    #[test]
    fn dropping_a_wrapper_also_closes_its_childs_protocol_pipe() {
        #[cfg(unix)]
        let mut session = Session::start(Command::new("sh").args([
            "-c",
            "(printf 'Content-Length: 2\\r\\n\\r\\n{}'; exec sleep 20) &",
        ]))
        .unwrap();
        #[cfg(windows)]
        let dir = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let mut session = {
            std::fs::write(
                dir.path().join("wrapper.cmd"),
                concat!("@echo off\r\n",
                    "start \"\" /B powershell.exe -NoLogo -NoProfile -NonInteractive -Command \"",
                    "$out=[Console]::OpenStandardOutput(); ",
                    "$bytes=[Text.Encoding]::ASCII.GetBytes('Content-Length: 2'+[char]13+[char]10+[char]13+[char]10+'{}'); ",
                    "$out.Write($bytes,0,$bytes.Length); $out.Flush(); Start-Sleep -Seconds 20\"\r\n"),
            )
            .unwrap();
            Session::start(
                Command::new("cmd.exe")
                    .args(["/D", "/C", "wrapper.cmd"])
                    .current_dir(dir.path()),
            )
            .unwrap()
        };
        assert_eq!(
            session
                .incoming
                .recv_timeout(Duration::from_secs(15))
                .unwrap()
                .unwrap(),
            json!({})
        );
        assert!(session.child.inner().wait().unwrap().success());
        assert!(matches!(
            session.incoming.try_recv(),
            Err(mpsc::TryRecvError::Empty)
        ));
        let (_, replacement) = mpsc::channel();
        let pipe = std::mem::replace(&mut session.incoming, replacement);
        drop(session);
        let closed = pipe
            .recv_timeout(Duration::from_secs(3))
            .expect("the wrapper child kept stdout open");
        assert!(closed.unwrap_err().contains("closed its output"));
    }
}
