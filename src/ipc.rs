//! The local control socket: one JSON request per connection, one JSON reply.

use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    sync::mpsc,
    thread,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    anim::{Anim, Mood},
    paths,
    reminders::Repeat,
    sessions::AgentEvent,
};

const MAX_REQUEST: u64 = 64 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Event {
        event: AgentEvent,
    },
    Say {
        text: String,
    },
    React {
        anim: Anim,
    },
    #[serde(alias = "browser_emotion")]
    BrowserMood {
        #[serde(alias = "emotion")]
        mood: Mood,
    },
    /// Settings or pets changed on disk.
    Reload,
    Show,
    Hide,
    Quit,
    Status,
    Remind {
        text: String,
        due: i64,
        repeat: Option<Repeat>,
    },
    Reminders,
    RemoveReminder {
        id: u64,
    },
}

#[derive(Debug, Serialize, Deserialize)]
struct Reply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(default)]
    data: Value,
}

/// A request waiting for the daemon to answer it.
pub struct Call {
    pub request: Request,
    reply: mpsc::Sender<Result<Value>>,
}

impl Call {
    pub fn answer(self, result: Result<Value>) {
        // The client may have hung up, which is fine.
        let _ = self.reply.send(result);
    }
}

/// Sends a request and waits for the daemon's answer.
pub fn call(request: &Request) -> Result<Value> {
    let mut stream = connect(Duration::from_secs(5)).context("petd is not running")?;
    send(&mut stream, request)?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line).context("petd did not answer")?;
    let reply: Reply = serde_json::from_str(&line).context("petd sent an invalid answer")?;
    match reply.error {
        Some(error) => bail!(error),
        None => Ok(reply.data),
    }
}

/// Delivers a request without waiting. Used by hooks, which must never hold up
/// the agent.
pub fn post(request: &Request) -> Result<()> {
    send(&mut connect(Duration::from_millis(200))?, request)
}

fn connect(timeout: Duration) -> Result<UnixStream> {
    let stream = UnixStream::connect(paths::socket())?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    Ok(stream)
}

fn send(stream: &mut UnixStream, request: &Request) -> Result<()> {
    let mut line = serde_json::to_vec(request)?;
    line.push(b'\n');
    Ok(stream.write_all(&line)?)
}

pub fn is_running() -> bool {
    UnixStream::connect(paths::socket()).is_ok()
}

/// Starts listening and forwards every request to `handler`.
pub fn serve(handler: impl Fn(Call) + Send + Sync + Clone + 'static) -> Result<()> {
    let path = paths::socket();
    if is_running() {
        bail!("petd is already running");
    }
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    // Nobody is listening, so a leftover socket is stale.
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path)
        .with_context(|| format!("cannot listen on {}", path.display()))?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;

    thread::Builder::new().name("ipc".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            let handler = handler.clone();
            thread::spawn(move || {
                // Broken clients only affect themselves.
                let _ = handle(stream, handler);
            });
        }
    })?;
    Ok(())
}

fn handle(mut stream: UnixStream, handler: impl Fn(Call)) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    let mut line = String::new();
    BufReader::new((&stream).take(MAX_REQUEST)).read_line(&mut line)?;

    let result = match serde_json::from_str::<Request>(&line) {
        Ok(request) => {
            let (reply, answer) = mpsc::channel();
            handler(Call { request, reply });
            answer
                .recv_timeout(Duration::from_secs(5))
                .unwrap_or_else(|_| Err(anyhow!("petd is shutting down or busy")))
        }
        Err(e) => Err(anyhow!("invalid request: {e}")),
    };
    let reply = match result {
        Ok(data) => Reply { error: None, data },
        Err(e) => Reply { error: Some(format!("{e:#}")), data: Value::Null },
    };
    let mut line = serde_json::to_vec(&reply)?;
    line.push(b'\n');
    Ok(stream.write_all(&line)?)
}
