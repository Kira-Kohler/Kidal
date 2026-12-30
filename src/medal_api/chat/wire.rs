use super::super::{random_identifier, validate_id};
use serde_json::{Value, json};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};
use tungstenite::{Message, WebSocket, protocol::WebSocketConfig, stream::MaybeTlsStream};
use url::Url;

const HOST: &str = "chat-api.medal.tv";
const FAILED: &str = "Could not connect to Medal chat.";
const CLOSED: &str = "Medal chat disconnected.";
const NS: &str = "/chat/echo,";

pub(super) enum Packet {
    Push([u8; 3], Value),
    Reply(String, Value),
}

pub(super) struct Socket {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    last_seen: Instant,
}

impl Socket {
    pub fn connect(user: &str, key: &str) -> Result<Self, String> {
        validate_id(user)?;
        if key.is_empty() {
            return Err(FAILED.into());
        }
        let mut url = Url::parse(&format!("wss://{HOST}/chat/echo/")).map_err(|_| FAILED)?;
        url.query_pairs_mut().extend_pairs([
            ("v", "2.0.0"),
            ("user", user),
            ("key", key),
            ("fuid", &random_identifier()?),
            ("platform", "web"),
            ("features", "fake-members"),
            ("EIO", "4"),
            ("transport", "websocket"),
        ]);
        let timeout = Duration::from_secs(6);
        let stream = (HOST, 443)
            .to_socket_addrs()
            .map_err(|_| FAILED)?
            .find_map(|addr| TcpStream::connect_timeout(&addr, timeout).ok())
            .ok_or(FAILED)?;
        stream.set_read_timeout(Some(timeout)).map_err(|_| FAILED)?;
        stream
            .set_write_timeout(Some(timeout))
            .map_err(|_| FAILED)?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(8 * 1024 * 1024))
            .max_frame_size(Some(8 * 1024 * 1024));
        let (mut ws, _) =
            tungstenite::client_tls_with_config(url.as_str(), stream, Some(config), None)
                .map_err(|_| FAILED)?;
        let MaybeTlsStream::Rustls(tls) = ws.get_mut() else {
            return Err(FAILED.into());
        };
        tls.sock
            .set_read_timeout(Some(Duration::from_millis(140)))
            .map_err(|_| FAILED)?;
        Ok(Self {
            ws,
            last_seen: Instant::now(),
        })
    }

    fn send(&mut self, data: String) -> Result<(), String> {
        self.ws
            .send(Message::Text(data.into()))
            .map_err(|_| CLOSED.into())
    }

    pub fn call(&mut self, sub: u8, action: u8, body: Value) -> Result<String, String> {
        let id = random_identifier()?;
        let event = json!(["call", format!("RPC({id})1:{sub}:{action}:{body}")]);
        self.send(format!("42{NS}{event}"))?;
        Ok(id)
    }

    pub fn next(&mut self) -> Result<Option<Packet>, String> {
        if self.last_seen.elapsed() > Duration::from_secs(65) {
            return Err(CLOSED.into());
        }
        let msg = match self.ws.read() {
            Ok(msg) => msg,
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(None);
            }
            Err(_) => return Err(CLOSED.into()),
        };
        self.last_seen = Instant::now();
        match msg {
            Message::Text(frame) if frame.starts_with('0') => self.send(format!("40{NS}"))?,
            Message::Text(frame) if frame.starts_with('2') => {
                self.send(format!("3{}", &frame[1..]))?
            }
            Message::Text(frame) if frame.starts_with("42") => return Ok(parse(&frame)),
            Message::Text(frame)
                if frame.starts_with("44") || frame.starts_with("41") || frame.starts_with('1') =>
            {
                return Err(CLOSED.into());
            }
            Message::Close(_) => return Err(CLOSED.into()),
            _ => {}
        }
        Ok(None)
    }
}

fn parse(frame: &str) -> Option<Packet> {
    let event: Value = serde_json::from_str(frame.strip_prefix("42")?.strip_prefix(NS)?).ok()?;
    if event[0] != "call" {
        return None;
    }
    let call = event[1].as_str()?;
    if let Some(reply) = call.strip_prefix("RPC(") {
        let (id, body) = reply.split_once(')')?;
        return Some(Packet::Reply(id.into(), serde_json::from_str(body).ok()?));
    }
    let mut parts = call.splitn(4, ':');
    let code = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    Some(Packet::Push(
        code,
        serde_json::from_str(parts.next()?).ok()?,
    ))
}
