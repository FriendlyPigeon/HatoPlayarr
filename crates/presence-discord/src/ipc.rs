//! The connection to the Discord app: a socket (a named pipe on Windows) that carries JSON
//! messages, each after a kind and a length. No login is involved.
//!
//! See <https://docs.discord.com/developers/topics/rpc>.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadHalf, WriteHalf};
use tokio::time::timeout;

/// Several Discord apps at once (stable, beta) take a number each.
const SLOTS: u32 = 10;
/// Far more than any answer; anything bigger isn't Discord.
const LONGEST_MESSAGE: usize = 1 << 20;
const HEADER: usize = 8;

const HANDSHAKE: u32 = 0;
const MESSAGE: u32 = 1;
const CLOSE: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

#[derive(Debug, PartialEq)]
pub enum ConnectError {
    NotFound,
    Refused(String),
}

/// Something Discord sent on its own or in answer.
#[derive(Debug, PartialEq)]
pub enum Incoming {
    Message(Value),
    Ping(Value),
    /// Discord hangs up, and may say why.
    Close(Option<String>),
}

pub struct Connection {
    reader: ReadHalf<Box<dyn Stream>>,
    writer: WriteHalf<Box<dyn Stream>>,
    /// Received, but not a whole message yet.
    received: Vec<u8>,
    /// How long Discord may take to answer or to accept a message.
    patience: Duration,
}

impl Connection {
    /// The first Discord app that lets us in.
    pub async fn open(
        addresses: &[PathBuf],
        application_id: &str,
        patience: Duration,
    ) -> Result<Self, ConnectError> {
        let mut result = Err(ConnectError::NotFound);
        for address in addresses {
            let Ok(Ok(stream)) = timeout(patience, open(address)).await else {
                continue;
            };
            match Self::greet(stream, application_id, patience).await {
                Ok(connection) => return Ok(connection),
                Err(error) => {
                    tracing::debug!(?address, ?error, "not let in");
                    if matches!(error, ConnectError::Refused(_)) {
                        result = Err(error);
                    }
                }
            }
        }
        result
    }

    async fn greet(
        stream: Box<dyn Stream>,
        application_id: &str,
        patience: Duration,
    ) -> Result<Self, ConnectError> {
        let (reader, writer) = tokio::io::split(stream);
        let mut connection = Self {
            reader,
            writer,
            received: Vec::new(),
            patience,
        };
        let hello = json!({ "v": 1, "client_id": application_id });
        connection
            .write(HANDSHAKE, &hello)
            .await
            .map_err(|_| ConnectError::NotFound)?;
        let refused = |reason: Option<String>| {
            ConnectError::Refused(reason.unwrap_or_else(|| "no reason given".into()))
        };
        match timeout(patience, connection.next()).await {
            Ok(Ok(Incoming::Message(message))) if message["evt"] == "ERROR" => {
                Err(refused(reason(&message["data"])))
            }
            Ok(Ok(Incoming::Close(reason))) => Err(refused(reason)),
            Ok(Ok(_)) => Ok(connection),
            Ok(Err(_)) | Err(_) => Err(ConnectError::NotFound),
        }
    }

    pub async fn send(&mut self, message: &Value) -> io::Result<()> {
        self.write(MESSAGE, message).await
    }

    pub async fn pong(&mut self, ping: &Value) -> io::Result<()> {
        self.write(PONG, ping).await
    }

    async fn write(&mut self, kind: u32, message: &Value) -> io::Result<()> {
        let frame = encode(kind, message);
        timeout(self.patience, async {
            self.writer.write_all(&frame).await?;
            self.writer.flush().await
        })
        .await?
    }

    /// Waits for the next message. Nothing is lost if this is dropped before it's done.
    pub async fn next(&mut self) -> io::Result<Incoming> {
        loop {
            if let Some(incoming) = decode(&mut self.received)? {
                return Ok(incoming);
            }
            if self.reader.read_buf(&mut self.received).await? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
    }
}

fn encode(kind: u32, message: &Value) -> Vec<u8> {
    let message = message.to_string();
    let length = u32::try_from(message.len()).expect("activities are short");
    let mut frame = Vec::with_capacity(HEADER + message.len());
    frame.extend(kind.to_le_bytes());
    frame.extend(length.to_le_bytes());
    frame.extend(message.as_bytes());
    frame
}

/// Takes one message off the front, once all of it is there.
fn decode(received: &mut Vec<u8>) -> io::Result<Option<Incoming>> {
    let number = |at: usize| {
        let bytes = received.get(at..at + 4)?;
        Some(u32::from_le_bytes(bytes.try_into().ok()?))
    };
    let (Some(kind), Some(length)) = (number(0), number(4)) else {
        return Ok(None);
    };
    let length = length as usize;
    if length > LONGEST_MESSAGE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if received.len() < HEADER + length {
        return Ok(None);
    }
    let frame: Vec<u8> = received.drain(..HEADER + length).collect();
    let message: Value = serde_json::from_slice(&frame[HEADER..]).unwrap_or_default();
    Ok(Some(match kind {
        PING => Incoming::Ping(message),
        CLOSE => Incoming::Close(reason(&message)),
        _ => Incoming::Message(message),
    }))
}

fn reason(message: &Value) -> Option<String> {
    message["message"].as_str().map(str::to_owned)
}

#[cfg(unix)]
async fn open(address: &Path) -> io::Result<Box<dyn Stream>> {
    let stream = tokio::net::UnixStream::connect(address).await?;
    Ok(Box::new(stream))
}

#[cfg(windows)]
async fn open(address: &Path) -> io::Result<Box<dyn Stream>> {
    let pipe = tokio::net::windows::named_pipe::ClientOptions::new().open(address)?;
    Ok(Box::new(pipe))
}

/// Where Discord apps listen, most likely first.
#[cfg(unix)]
pub fn addresses() -> Vec<PathBuf> {
    // The same order Discord itself goes by.
    let folder = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .find(|folder| folder.is_absolute())
        .unwrap_or_else(|| "/tmp".into());
    // Flatpak and Snap give each app a folder of its own.
    [
        "",
        "app/com.discordapp.Discord",
        "app/com.discordapp.DiscordCanary",
        "app/dev.vencord.Vesktop",
        ".flatpak/com.discordapp.Discord/xdg-run",
        ".flatpak/com.discordapp.DiscordCanary/xdg-run",
        ".flatpak/dev.vencord.Vesktop/xdg-run",
        "snap.discord",
        "snap.discord-canary",
    ]
    .into_iter()
    .flat_map(|app| {
        let folder = folder.join(app);
        (0..SLOTS).map(move |slot| folder.join(format!("discord-ipc-{slot}")))
    })
    .collect()
}

#[cfg(windows)]
pub fn addresses() -> Vec<PathBuf> {
    (0..SLOTS)
        .map(|slot| format!(r"\\.\pipe\discord-ipc-{slot}").into())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_arrive_whole_however_they_are_cut() {
        let mut bytes = encode(MESSAGE, &json!({ "a": "ü" }));
        bytes.extend(encode(PING, &json!({ "b": 2 })));
        bytes.extend(encode(CLOSE, &json!({ "code": 4000, "message": "Bye" })));
        let mut received = Vec::new();
        let mut messages = Vec::new();
        for byte in bytes {
            received.push(byte);
            messages.extend(decode(&mut received).unwrap());
        }
        assert_eq!(
            messages,
            [
                Incoming::Message(json!({ "a": "ü" })),
                Incoming::Ping(json!({ "b": 2 })),
                Incoming::Close(Some("Bye".into())),
            ]
        );
        assert!(received.is_empty());
    }

    #[test]
    fn nonsense_lengths_are_an_error() {
        let mut received = vec![1, 0, 0, 0, 255, 255, 255, 255];
        assert!(decode(&mut received).is_err());
    }
}
