//! Chromium Native Messaging endpoint for the petd extension.

use std::io::{self, Read, Write};

use anyhow::{Result, ensure};
use petd::{
    anim::Emotion,
    ipc::{self, Request},
};
use serde::Deserialize;
use serde_json::json;

const MAX_MESSAGE: usize = 256;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    emotion: Emotion,
}

fn read_emotion(mut input: impl Read) -> Result<Emotion> {
    let mut length = [0; 4];
    input.read_exact(&mut length)?;
    let length = u32::from_ne_bytes(length) as usize;
    ensure!((1..=MAX_MESSAGE).contains(&length), "invalid message size");
    let mut message = [0; MAX_MESSAGE];
    input.read_exact(&mut message[..length])?;
    Ok(serde_json::from_slice::<Message>(&message[..length])?.emotion)
}

fn main() -> io::Result<()> {
    // sendNativeMessage starts a process for one request. Only the validated
    // enum crosses into the daemon, and only a boolean comes back.
    let reply = match read_emotion(io::stdin().lock()) {
        Ok(emotion) => match ipc::call(&Request::BrowserEmotion { emotion }) {
            Ok(data) => json!({ "played": data.as_bool().unwrap_or(false) }),
            Err(_) => json!({ "error": "petd_unavailable" }),
        },
        Err(_) => json!({ "error": "invalid_request" }),
    };
    let reply = reply.to_string();
    let mut output = io::stdout().lock();
    output.write_all(&(reply.len() as u32).to_ne_bytes())?;
    output.write_all(reply.as_bytes())?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(body: &[u8]) -> Vec<u8> {
        let mut bytes = (body.len() as u32).to_ne_bytes().to_vec();
        bytes.extend(body);
        bytes
    }

    #[test]
    fn accepts_only_a_bounded_emotion_message() {
        let read = |body| read_emotion(&frame(body)[..]);
        assert_eq!(read(br#"{"emotion":"happiness"}"#).unwrap(), Emotion::Happiness);
        assert!(read(br#"{"emotion":"unknown"}"#).is_err());
        assert!(read(br#"{"emotion":"happiness","anim":"jumping"}"#).is_err());
        assert!(read(br#"{"cmd":"quit"}"#).is_err());
        assert!(read(&[b' '; MAX_MESSAGE + 1]).is_err());
        assert!(read_emotion(&frame(b"{}")[..5]).is_err());
    }
}
