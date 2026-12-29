//! A small obs-websocket 5 client: connects (and reconnects), authenticates, sends requests
//! and passes events on. Protocol: https://github.com/obsproject/obs-websocket/blob/master/docs/generated/protocol.md

use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

/// Events the client subscribes to: General, Config (scene collections), Scenes, Inputs and
/// Outputs. (Not the high-volume ones such as audio meters.)
const SUBSCRIPTIONS: u32 = (1 << 0) | (1 << 1) | (1 << 2) | (1 << 3) | (1 << 6);
const RETRY: Duration = Duration::from_secs(3);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum Event {
    Connected { websocket_version: String },
    Disconnected { reason: String },
    /// An OBS event: its type (e.g. `CurrentProgramSceneChanged`) and data.
    Obs { kind: String, data: Json },
}

struct Request {
    kind: String,
    data: Json,
    reply: oneshot::Sender<Result<Json, String>>,
}

/// A handle for sending requests. The connection closes when every handle is dropped.
#[derive(Clone)]
pub struct Obs {
    tx: mpsc::UnboundedSender<Request>,
    connected: Arc<AtomicBool>,
}

impl Obs {
    pub fn start(url: String, password: Option<String>, events: mpsc::UnboundedSender<Event>) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let connected = Arc::new(AtomicBool::new(false));
        tokio::spawn(run(url, password, rx, events, connected.clone()));
        Obs { tx, connected }
    }

    /// Send a request (e.g. `GetSceneList`) and wait for its response data.
    pub async fn request(&self, kind: &str, data: Json) -> Result<Json, String> {
        // Answer at once rather than waiting for a connection attempt.
        if !self.connected.load(Ordering::Relaxed) {
            return Err("OBS isn't connected".into());
        }
        let (reply, rx) = oneshot::channel();
        self.tx.send(Request { kind: kind.into(), data, reply }).map_err(|_| "stopped".to_string())?;
        match tokio::time::timeout(REQUEST_TIMEOUT, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err("the connection to OBS closed".into()),
            Err(_) => Err(format!("OBS didn't answer {kind} in time")),
        }
    }
}

async fn run(
    url: String,
    password: Option<String>,
    mut requests: mpsc::UnboundedReceiver<Request>,
    events: mpsc::UnboundedSender<Event>,
    connected: Arc<AtomicBool>,
) {
    loop {
        let result = session(&url, password.as_deref(), &mut requests, &events, &connected).await;
        connected.store(false, Ordering::Relaxed);
        let reason = match result {
            Ok(()) => return, // every handle dropped
            Err(reason) => reason,
        };
        if events.send(Event::Disconnected { reason }).is_err() {
            return;
        }
        // Wait before trying again, failing requests meanwhile.
        let wait = tokio::time::sleep(RETRY);
        tokio::pin!(wait);
        loop {
            tokio::select! {
                _ = &mut wait => break,
                r = requests.recv() => match r {
                    Some(r) => { let _ = r.reply.send(Err("OBS isn't connected".into())); }
                    None => return,
                },
            }
        }
    }
}

/// One connection, until it drops (`Err` with why) or every handle is dropped (`Ok`).
async fn session(
    url: &str,
    password: Option<&str>,
    requests: &mut mpsc::UnboundedReceiver<Request>,
    events: &mpsc::UnboundedSender<Event>,
    connected: &AtomicBool,
) -> Result<(), String> {
    let connect = tokio::time::timeout(Duration::from_secs(5), tokio_tungstenite::connect_async(url));
    let (ws, _) = match connect.await {
        Ok(Ok(c)) => c,
        Ok(Err(_)) => return Err(format!("Can't reach OBS at {url}. Is OBS running, with its WebSocket server on?")),
        Err(_) => return Err(format!("Can't reach OBS at {url} (timed out)")),
    };
    let (mut sink, mut stream) = ws.split();

    // Hello (op 0), then Identify (op 1), then Identified (op 2).
    let hello = next_message(&mut stream).await?;
    if hello["op"] != 0 {
        return Err("OBS didn't greet as expected; is that an obs-websocket 5 server?".into());
    }
    let mut identify = json!({ "rpcVersion": 1, "eventSubscriptions": SUBSCRIPTIONS });
    if let Some(auth) = hello["d"].get("authentication") {
        let Some(password) = password.filter(|p| !p.is_empty()) else {
            return Err("OBS wants a password: set it in Lighthouse's OBS settings".into());
        };
        let challenge = auth["challenge"].as_str().unwrap_or_default();
        let salt = auth["salt"].as_str().unwrap_or_default();
        identify["authentication"] = json!(authentication(password, salt, challenge));
    }
    send(&mut sink, json!({ "op": 1, "d": identify })).await?;
    let identified = next_message(&mut stream).await?;
    if identified["op"] != 2 {
        return Err("OBS didn't accept the connection".into());
    }
    let version = hello["d"]["obsWebSocketVersion"].as_str().unwrap_or("5").to_string();
    connected.store(true, Ordering::Relaxed);
    events.send(Event::Connected { websocket_version: version }).map_err(|_| "stopped")?;

    let mut pending: HashMap<String, oneshot::Sender<Result<Json, String>>> = HashMap::new();
    let mut next_id: u64 = 1;
    loop {
        tokio::select! {
            msg = stream.next() => {
                let v = match msg {
                    Some(Ok(Message::Text(t))) => match serde_json::from_str::<Json>(t.as_str()) {
                        Ok(v) => v,
                        Err(_) => continue,
                    },
                    Some(Ok(Message::Close(frame))) => return Err(close_reason(frame.map(|f| (u16::from(f.code), f.reason.to_string())))),
                    Some(Ok(_)) => continue, // pings are answered by the library
                    Some(Err(e)) => return Err(format!("Lost the connection to OBS ({e})")),
                    None => return Err("OBS closed the connection".into()),
                };
                match v["op"].as_u64() {
                    Some(5) => {
                        let kind = v["d"]["eventType"].as_str().unwrap_or_default().to_string();
                        let data = v["d"].get("eventData").cloned().unwrap_or(Json::Null);
                        let _ = events.send(Event::Obs { kind, data });
                    }
                    Some(7) => {
                        let d = &v["d"];
                        let Some(reply) = d["requestId"].as_str().and_then(|id| pending.remove(id)) else { continue };
                        let status = &d["requestStatus"];
                        let result = if status["result"].as_bool() == Some(true) {
                            Ok(d.get("responseData").cloned().unwrap_or(json!({})))
                        } else {
                            Err(status["comment"].as_str().map(String::from).unwrap_or_else(|| format!("OBS error {}", status["code"])))
                        };
                        let _ = reply.send(result);
                    }
                    _ => {}
                }
            }
            r = requests.recv() => {
                let Some(r) = r else {
                    let _ = sink.close().await;
                    return Ok(());
                };
                let id = next_id.to_string();
                next_id += 1;
                let msg = json!({ "op": 6, "d": { "requestType": r.kind, "requestId": id, "requestData": r.data } });
                if let Err(e) = send(&mut sink, msg).await {
                    let _ = r.reply.send(Err(e.clone()));
                    return Err(e);
                }
                pending.insert(id, r.reply);
            }
        }
    }
}

/// obs-websocket's challenge-response: base64(sha256(base64(sha256(password + salt)) + challenge)).
fn authentication(password: &str, salt: &str, challenge: &str) -> String {
    let secret = B64.encode(Sha256::digest(format!("{password}{salt}").as_bytes()));
    B64.encode(Sha256::digest(format!("{secret}{challenge}").as_bytes()))
}

fn close_reason(frame: Option<(u16, String)>) -> String {
    match frame {
        Some((4009, _)) => "Wrong OBS WebSocket password".into(),
        Some((4010, _)) => "This OBS is too old or too new (unsupported obs-websocket version)".into(),
        Some((_, reason)) if !reason.is_empty() => format!("OBS closed the connection: {reason}"),
        _ => "OBS closed the connection".into(),
    }
}

async fn next_message<S>(stream: &mut S) -> Result<Json, String>
where
    S: futures_util::Stream<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
{
    let wait = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            match stream.next().await {
                Some(Ok(Message::Text(t))) => return serde_json::from_str::<Json>(t.as_str()).map_err(|e| e.to_string()),
                Some(Ok(Message::Close(frame))) => return Err(close_reason(frame.map(|f| (u16::from(f.code), f.reason.to_string())))),
                Some(Ok(_)) => continue,
                Some(Err(e)) => return Err(format!("Lost the connection to OBS ({e})")),
                None => return Err("OBS closed the connection".into()),
            }
        }
    });
    wait.await.unwrap_or_else(|_| Err("OBS didn't answer in time".into()))
}

async fn send<S>(sink: &mut S, v: Json) -> Result<(), String>
where
    S: futures_util::Sink<Message, Error = tokio_tungstenite::tungstenite::Error> + Unpin,
{
    sink.send(Message::text(v.to_string())).await.map_err(|e| format!("Lost the connection to OBS ({e})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checked against an independent implementation (Python's hashlib and base64).
    #[test]
    fn authentication_matches_the_protocol() {
        let salt = "lZFUl4bVzRiuvXEpZ+jvXdtdUrt8WG8cgS8TOCbIUg0=";
        let challenge = "+IxH4CnCiqpX1rM9scsNynZzbOe4KhDeYcTNS3PDaeY=";
        assert_eq!(authentication("supersecretpassword", salt, challenge), "26d9cvRmEaA2EG1KTT6L7FBoXbrqwomlObBfrjHIQRM=");
    }

    #[test]
    fn explains_close_codes() {
        assert_eq!(close_reason(Some((4009, String::new()))), "Wrong OBS WebSocket password");
        assert_eq!(close_reason(None), "OBS closed the connection");
    }
}
