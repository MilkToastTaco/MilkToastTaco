//! Rust side of the MTT Python <-> Rust bridge (JSON Lines over stdio).
//!
//! The launcher spawns the Python backend (`game/core/bridge.py`) as a child
//! process and talks to the whole Python backend (command registry + event
//! bus) through it — no PyO3, no embedding, just stdin/stdout JSON lines.
//!
//! ```text
//! let mut backend = BackendBridge::spawn(
//!     "python", &root.join("game/core/bridge.py"), &root,
//! ).expect("spawn python backend");
//! let pong = backend.ping().expect("ping backend");
//! assert_eq!(pong["backend"], "mtt-python");
//! backend.shutdown();
//! ```
//!
//! Protocol (v1): requests carry an incrementing `id` and get exactly one
//! response frame with the same `id`. Bus events arrive as async frames
//! (`{"type": "event", ...}`) and are queued for [`BackendBridge::poll_events`].
//! Malformed-input notices (`{"type": "error", ...}`) are surfaced as events
//! on topic `bridge.protocol_error`.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;

/// Wire protocol version we speak. The backend reports its own version in
/// the `ready` frame; spawn fails when they disagree.
pub const BRIDGE_VERSION: u64 = 1;

/// How long `request` waits for a response before giving up.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// How long `spawn` waits for the backend's `ready` frame (cold Python
/// imports + command autodiscovery can take a while on slow disks).
pub const READY_TIMEOUT: Duration = Duration::from_secs(90);

/// One forwarded bus event from the Python backend.
#[derive(Clone, Debug)]
pub struct BridgeEvent {
    /// Bus event id (NOT a request id — event frames never match requests).
    pub id: u64,
    pub topic: String,
    pub payload: Value,
    pub source: String,
    pub timestamp: String,
}

/// Everything that can go wrong on this side of the pipe.
#[derive(Debug)]
pub enum BridgeError {
    /// Spawning / writing / waiting on the child failed.
    Io(std::io::Error),
    /// A frame wasn't valid JSON (shouldn't happen — the backend guards stdout).
    Json(serde_json::Error),
    /// No response within the timeout (backend stuck or killed).
    Timeout { id: u64, op: String },
    /// Backend answered with `{"status": "error", ...}`.
    Backend(String),
    /// Backend's ready frame missing, malformed, or version-mismatched.
    NoReady(String),
    /// Child is gone and the pipe is closed.
    Disconnected,
}

impl std::fmt::Display for BridgeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BridgeError::Io(e) => write!(f, "bridge IO: {e}"),
            BridgeError::Json(e) => write!(f, "bridge JSON: {e}"),
            BridgeError::Timeout { id, op } => {
                write!(f, "bridge timeout waiting for response to {op} (id {id})")
            }
            BridgeError::Backend(msg) => write!(f, "backend error: {msg}"),
            BridgeError::NoReady(msg) => write!(f, "backend not ready: {msg}"),
            BridgeError::Disconnected => write!(f, "backend disconnected"),
        }
    }
}

impl std::error::Error for BridgeError {}

type PendingMap = Arc<Mutex<HashMap<u64, mpsc::Sender<Value>>>>;

/// A live connection to one Python backend child process.
pub struct BackendBridge {
    child: Option<Child>,
    stdin: Mutex<ChildStdin>,
    next_id: Mutex<u64>,
    pending: PendingMap,
    events_rx: mpsc::Receiver<BridgeEvent>,
}

impl BackendBridge {
    /// Spawn `python_exe script` with `work_dir` as cwd and wait for `ready`.
    ///
    /// `python_exe` is e.g. `"python"` (or an absolute interpreter path);
    /// `script` is the path to `game/core/bridge.py`; `work_dir` should be
    /// the project root so relative data/saves paths resolve.
    pub fn spawn(python_exe: &str, script: &Path, work_dir: &Path) -> Result<Self, BridgeError> {
        Self::spawn_with_timeout(python_exe, script, work_dir, READY_TIMEOUT)
    }

    /// [`BackendBridge::spawn`] with an explicit ready timeout (useful for tests).
    pub fn spawn_with_timeout(
        python_exe: &str,
        script: &Path,
        work_dir: &Path,
        ready_timeout: Duration,
    ) -> Result<Self, BridgeError> {
        let mut child = Command::new(python_exe)
            .arg(script)
            .current_dir(work_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit()) // backend logs go to stderr, never the protocol pipe
            .spawn()
            .map_err(BridgeError::Io)?;

        let stdin = child.stdin.take().ok_or(BridgeError::Disconnected)?;
        let stdout = child.stdout.take().ok_or(BridgeError::Disconnected)?;

        let pending: PendingMap = Arc::new(Mutex::new(HashMap::new()));
        let (events_tx, events_rx) = mpsc::channel::<BridgeEvent>();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<u64, String>>();

        // Single reader thread owns stdout for the life of the child.
        let reader_pending = Arc::clone(&pending);
        std::thread::spawn(move || {
            reader_loop(stdout, reader_pending, events_tx, ready_tx);
        });

        // The backend's first frame must be `ready` (no request id).
        match ready_rx.recv_timeout(ready_timeout) {
            Ok(Ok(version)) if version == BRIDGE_VERSION => {}
            Ok(Ok(version)) => {
                let _ = child.kill();
                return Err(BridgeError::NoReady(format!(
                    "backend version {version} != bridge version {BRIDGE_VERSION}"
                )));
            }
            Ok(Err(msg)) => {
                let _ = child.kill();
                return Err(BridgeError::NoReady(msg));
            }
            Err(_) => {
                let _ = child.kill();
                return Err(BridgeError::NoReady(format!(
                    "no ready frame within {}s",
                    ready_timeout.as_secs()
                )));
            }
        }

        Ok(Self {
            child: Some(child),
            stdin: Mutex::new(stdin),
            next_id: Mutex::new(1),
            pending,
            events_rx,
        })
    }

    /// Send one raw request. `extra` fields are merged into the frame
    /// alongside `id` + `op`. Returns the full response frame.
    pub fn request(&self, op: &str, extra: Value, timeout: Duration) -> Result<Value, BridgeError> {
        let id = {
            let mut guard = self.next_id.lock().expect("next_id poisoned");
            let id = *guard;
            *guard += 1;
            id
        };
        let mut frame = serde_json::Map::new();
        frame.insert("id".into(), Value::from(id));
        frame.insert("op".into(), Value::from(op.to_string()));
        if let Value::Object(extra) = extra {
            for (k, v) in extra {
                frame.insert(k, v);
            }
        }
        let (tx, rx) = mpsc::channel::<Value>();
        {
            let mut pending = self.pending.lock().expect("pending poisoned");
            pending.insert(id, tx);
        }
        let line = Value::Object(frame).to_string() + "\n";
        let write_ok = {
            let mut stdin = self.stdin.lock().expect("stdin poisoned");
            stdin
                .write_all(line.as_bytes())
                .and_then(|_| stdin.flush())
                .is_ok()
        };
        if !write_ok {
            self.pending.lock().expect("pending poisoned").remove(&id);
            return Err(BridgeError::Disconnected);
        }
        match rx.recv_timeout(timeout) {
            Ok(resp) => Ok(resp),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                self.pending.lock().expect("pending poisoned").remove(&id);
                Err(BridgeError::Timeout {
                    id,
                    op: op.to_string(),
                })
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(BridgeError::Disconnected),
        }
    }

    /// Unpack a response frame: `status == success` -> `result`, else error.
    fn unwrap_result(resp: Value) -> Result<Value, BridgeError> {
        let status = resp.get("status").and_then(Value::as_str).unwrap_or("");
        if status == "success" {
            Ok(resp.get("result").cloned().unwrap_or(Value::Null))
        } else {
            Err(BridgeError::Backend(
                resp.get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown backend error")
                    .to_string(),
            ))
        }
    }

    /// `{"op": "ping"}` -> `{"backend": "mtt-python", "version": 1}`.
    pub fn ping(&self) -> Result<Value, BridgeError> {
        let resp = self.request("ping", Value::Null, DEFAULT_TIMEOUT)?;
        Self::unwrap_result(resp)
    }

    /// List registered backend commands (optionally filtered by category).
    pub fn list_commands(&self, category: Option<&str>) -> Result<Value, BridgeError> {
        let mut extra = serde_json::Map::new();
        if let Some(cat) = category {
            extra.insert("category".into(), Value::from(cat));
        }
        let resp = self.request("list", Value::Object(extra), DEFAULT_TIMEOUT)?;
        Self::unwrap_result(resp)
    }

    /// Run a backend command: `call("player.move", json!({...}))`.
    pub fn call(&self, command: &str, args: Value) -> Result<Value, BridgeError> {
        let mut extra = serde_json::Map::new();
        extra.insert("command".into(), Value::from(command));
        extra.insert("args".into(), args);
        let resp = self.request("call", Value::Object(extra), DEFAULT_TIMEOUT)?;
        Self::unwrap_result(resp)
    }

    /// Emit a bus event on the backend (forwarded to Python subscribers and,
    /// via the bridge subscription, back to us if our patterns match).
    pub fn emit(&self, topic: &str, payload: Value) -> Result<Value, BridgeError> {
        let mut extra = serde_json::Map::new();
        extra.insert("topic".into(), Value::from(topic));
        extra.insert("payload".into(), payload);
        let resp = self.request("emit", Value::Object(extra), DEFAULT_TIMEOUT)?;
        Self::unwrap_result(resp)
    }

    /// Add a bus pattern to the forwarded set. Returns the full set.
    pub fn subscribe(&self, pattern: &str) -> Result<Vec<String>, BridgeError> {
        let mut extra = serde_json::Map::new();
        extra.insert("pattern".into(), Value::from(pattern));
        let resp = self.request("subscribe", Value::Object(extra), DEFAULT_TIMEOUT)?;
        Ok(patterns_from(&Self::unwrap_result(resp)?))
    }

    /// Remove a bus pattern from the forwarded set. Returns the full set.
    pub fn unsubscribe(&self, pattern: &str) -> Result<Vec<String>, BridgeError> {
        let mut extra = serde_json::Map::new();
        extra.insert("pattern".into(), Value::from(pattern));
        let resp = self.request("unsubscribe", Value::Object(extra), DEFAULT_TIMEOUT)?;
        Ok(patterns_from(&Self::unwrap_result(resp)?))
    }

    /// Query recent backend bus events without subscribing.
    pub fn history(&self, pattern: &str, limit: u32) -> Result<Value, BridgeError> {
        let mut extra = serde_json::Map::new();
        extra.insert("pattern".into(), Value::from(pattern));
        extra.insert("limit".into(), Value::from(limit));
        let resp = self.request("history", Value::Object(extra), DEFAULT_TIMEOUT)?;
        Self::unwrap_result(resp)
    }

    /// Drain queued backend events (non-blocking). Poll this every frame.
    pub fn poll_events(&self) -> Vec<BridgeEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.events_rx.try_recv() {
            out.push(ev);
        }
        out
    }

    /// Wait up to `timeout` for an event on `topic`, discarding the rest.
    /// Returns None on timeout (handy for tests; games should use poll_events).
    pub fn wait_for_event(&self, topic: &str, timeout: Duration) -> Option<BridgeEvent> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = match deadline.checked_duration_since(Instant::now()) {
                Some(left) => left,
                None => return None,
            };
            match self
                .events_rx
                .recv_timeout(remaining.min(Duration::from_millis(200)))
            {
                Ok(ev) if ev.topic == topic => return Some(ev),
                Ok(_) => continue, // different topic: drop, keep waiting
                Err(_) => continue,
            }
        }
    }

    /// True while the child process is still running.
    pub fn is_alive(&mut self) -> bool {
        match self.child.as_mut().and_then(|c| c.try_wait().ok()) {
            Some(None) => true,     // still running
            Some(Some(_)) => false, // exited
            None => false,
        }
    }

    /// Ask the backend to exit cleanly, then reap it (kills on timeout).
    pub fn shutdown(mut self) {
        let _ = self.request("shutdown", Value::Null, Duration::from_secs(10));
        if let Some(mut child) = self.child.take() {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                match child.try_wait() {
                    Ok(Some(_)) => break,
                    Ok(None) if Instant::now() < deadline => {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    _ => {
                        let _ = child.kill();
                        let _ = child.wait();
                        break;
                    }
                }
            }
        }
        // `self.child` is None now, so Drop has nothing to kill.
    }
}

/// Kill the child if it's still running (e.g. after a failed test).
impl Drop for BackendBridge {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn patterns_from(result: &Value) -> Vec<String> {
    result
        .get("patterns")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

/// Owns the child's stdout: routes response frames to their requester by id,
/// pushes event frames to the event queue, completes the ready handshake.
fn reader_loop(
    stdout: std::process::ChildStdout,
    pending: PendingMap,
    events_tx: mpsc::Sender<BridgeEvent>,
    ready_tx: mpsc::Sender<Result<u64, String>>,
) {
    let mut ready_sent = false;
    let finish_ready = |result: Result<u64, String>, sent: &mut bool| {
        if !*sent {
            *sent = true;
            let _ = ready_tx.send(result);
        }
    };

    let reader = BufReader::new(stdout);
    for line in reader.lines() {
        let line = match line {
            Ok(line) => line,
            Err(_) => break, // pipe closed
        };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let frame: Value = match serde_json::from_str(line) {
            Ok(frame) => frame,
            Err(_) => continue, // backend guards stdout; never happens, never fatal
        };

        // Response frame: numeric id + status -> route to the requester.
        if frame.get("id").and_then(Value::as_u64).is_some()
            && frame.get("status").and_then(Value::as_str).is_some()
        {
            let id = frame.get("id").and_then(Value::as_u64).unwrap_or(u64::MAX);
            let tx = pending.lock().expect("pending poisoned").remove(&id);
            if let Some(tx) = tx {
                let _ = tx.send(frame);
            }
            continue;
        }

        let frame_type = frame.get("type").and_then(Value::as_str).unwrap_or("");
        match frame_type {
            "ready" => {
                let version = frame.get("version").and_then(Value::as_u64).unwrap_or(0);
                let backend = frame.get("backend").and_then(Value::as_str).unwrap_or("");
                if backend == "mtt-python" {
                    finish_ready(Ok(version), &mut ready_sent);
                } else {
                    finish_ready(
                        Err(format!("unexpected backend '{backend}'")),
                        &mut ready_sent,
                    );
                }
            }
            "event" => {
                let ev = BridgeEvent {
                    id: frame.get("id").and_then(Value::as_u64).unwrap_or(0),
                    topic: frame
                        .get("topic")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    payload: frame.get("payload").cloned().unwrap_or(Value::Null),
                    source: frame
                        .get("source")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                    timestamp: frame
                        .get("timestamp")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string(),
                };
                if events_tx.send(ev).is_err() {
                    break; // receiver gone, nobody's listening
                }
            }
            "error" => {
                // Async protocol notice (e.g. malformed input): surface as an event.
                let msg = frame
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown protocol error");
                let ev = BridgeEvent {
                    id: 0,
                    topic: "bridge.protocol_error".into(),
                    payload: Value::from(msg),
                    source: "bridge".into(),
                    timestamp: String::new(),
                };
                if events_tx.send(ev).is_err() {
                    break;
                }
            }
            _ => continue, // unknown frame: ignore, stay alive
        }
    }

    // Pipe closed: complete the handshake if boot failed, wake all waiters.
    finish_ready(
        Err("backend stdout closed before ready".into()),
        &mut ready_sent,
    );
    pending.lock().expect("pending poisoned").clear(); // drops senders -> waiters see Disconnected
}

#[cfg(test)]
fn workspace_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("launcher/ must sit in the workspace root")
        .to_path_buf()
}

#[cfg(test)]
fn test_python() -> String {
    std::env::var("MTT_TEST_PYTHON").unwrap_or_else(|_| "python".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn spawn_test_backend() -> BackendBridge {
        let root = workspace_root();
        BackendBridge::spawn(&test_python(), &root.join("game/core/bridge.py"), &root)
            .expect("spawn python backend (set MTT_TEST_PYTHON to override interpreter)")
    }

    #[test]
    fn ping_and_list() {
        let backend = spawn_test_backend();
        let pong = backend.ping().expect("ping");
        assert_eq!(pong["backend"], Value::from("mtt-python"));
        assert_eq!(pong["version"], Value::from(BRIDGE_VERSION));

        let cmds = backend.list_commands(None).expect("list");
        let names: Vec<&str> = cmds["commands"]
            .as_array()
            .expect("commands array")
            .iter()
            .filter_map(|c| c.get("name").and_then(Value::as_str))
            .collect();
        assert!(names.contains(&"bus.topics"), "commands: {names:?}");
        backend.shutdown();
    }

    #[test]
    fn call_roundtrip_and_unknown_command() {
        let backend = spawn_test_backend();
        let topics = backend.call("bus.topics", json!({})).expect("bus.topics");
        assert!(topics.get("subscriptions").is_some());

        let err = backend
            .call("nope.nope", json!({}))
            .expect_err("unknown command");
        assert!(matches!(err, BridgeError::Backend(_)), "{err:?}");
        backend.shutdown();
    }

    #[test]
    fn emit_subscribe_event_flow() {
        let backend = spawn_test_backend();
        let patterns = backend.subscribe("bridgetest.**").expect("subscribe");
        assert!(patterns.contains(&"bridgetest.**".to_string()));

        backend
            .emit("bridgetest.hello", json!({"n": 42}))
            .expect("emit");
        let ev = backend
            .wait_for_event("bridgetest.hello", Duration::from_secs(15))
            .expect("forwarded event");
        assert_eq!(ev.payload["n"], json!(42));

        // Narrow the filter: noise must no longer arrive, history still works.
        backend.unsubscribe("**").expect("unsubscribe");
        let hist = backend.history("bridgetest.hello", 5).expect("history");
        let found = hist["events"]
            .as_array()
            .map(|arr| arr.iter().any(|e| e["topic"] == "bridgetest.hello"))
            .unwrap_or(false);
        assert!(found, "{hist}");
        backend.shutdown();
    }
}
