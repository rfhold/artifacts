mod engine;
mod worker;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::{
    io::{self, BufRead, Read, Write},
    sync::mpsc::{self, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

const DEADLINE: Duration = Duration::from_secs(5);
const MAX_REQUEST: usize = 1024 * 1024;
const MAX_PAYLOAD: usize = 256 * 1024;
const MAX_SOURCE: usize = 512 * 1024;

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Request {
    Invoke { source: String, input: Value },
    Validate { source: String, validate: bool },
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Reply {
    Result(Value),
    Error(String),
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Call {
    call: String,
    args: Vec<Value>,
}

impl Call {
    fn valid(&self) -> bool {
        let name = |s: &Value| s.as_str().is_some_and(|s| !s.is_empty() && s.len() <= 256);
        match (self.call.as_str(), self.args.as_slice()) {
            ("store.get", [alias, id]) => name(alias) && name(id),
            ("store.listObjects", [alias, options]) => name(alias) && options.is_object(),
            ("store.readObject", [alias, options]) => {
                name(alias) && options["key"].as_str().is_some_and(|key| !key.is_empty())
            }
            ("store.find" | "store.create" | "store.update" | "store.delete", [alias, value]) => {
                name(alias) && value.is_object()
            }
            ("events.emit", [event, _]) => name(event),
            ("mcp.callTool", [alias, params]) => name(alias) && name(&params["name"]),
            ("intents.create", [def]) => def.is_object(),
            _ => false,
        }
    }
}

#[derive(Serialize)]
#[serde(untagged)]
enum Frame {
    Call(Call),
    Final(Reply),
}

fn read<T: DeserializeOwned>(max: usize) -> Option<T> {
    let mut line = Vec::new();
    io::stdin()
        .lock()
        .take(max as u64 + 1)
        .read_until(b'\n', &mut line)
        .ok()?;
    if line.pop()? != b'\n' {
        return None;
    }
    serde_json::from_slice(&line).ok()
}

fn serve(tx: mpsc::SyncSender<Frame>) -> Reply {
    let (source, input, validate) = match read(MAX_REQUEST) {
        Some(Request::Invoke { source, input }) => (source, input.to_string(), false),
        Some(Request::Validate {
            source,
            validate: true,
        }) => (source, String::new(), true),
        _ => return Reply::Error("invalid request".into()),
    };
    if source.len() > MAX_SOURCE || input.len() > MAX_PAYLOAD {
        return Reply::Error("request exceeds limit".into());
    }
    match worker::run(source, input, validate, tx) {
        Ok(value) => Reply::Result(value),
        Err(_) => Reply::Error("handler failed or exceeded limits".into()),
    }
}

fn main() -> io::Result<()> {
    let deadline = Instant::now() + DEADLINE;
    let (tx, rx) = mpsc::sync_channel(0);
    thread::spawn(move || {
        let reply = serve(tx.clone());
        let _ = tx.send(Frame::Final(reply));
    });
    let mut out = io::stdout().lock();
    loop {
        let frame = match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(frame) if Instant::now() < deadline => frame,
            Err(RecvTimeoutError::Disconnected) => {
                Frame::Final(Reply::Error("worker failed".into()))
            }
            _ => Frame::Final(Reply::Error("deadline exceeded".into())),
        };
        serde_json::to_writer(&mut out, &frame)?;
        out.write_all(b"\n")?;
        out.flush()?;
        if matches!(frame, Frame::Final(_)) {
            return Ok(());
        }
    }
}
