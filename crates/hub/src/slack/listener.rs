//! Hears what is pressed in Slack, over a connection that is opened from here (Slack's Socket Mode).
use super::News;
use super::api::{Api, Trouble};
use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::Duration;
use tungstenite::http::Uri;
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Error, Message, WebSocket};

type Line = WebSocket<MaybeTlsStream<TcpStream>>;

const TIME_TO_CONNECT: Duration = Duration::from_secs(10);
/// Slack is heard from more often than this. After two of these without a word the connection counts as dead, as it is
/// when the computer has slept.
const SILENCE: Duration = Duration::from_secs(60);
const PAUSE: Duration = Duration::from_secs(5);
const LONGEST_PAUSE: Duration = Duration::from_secs(5 * 60);

/// Ends the connection when dropped, at the latest after the next silence.
pub struct Listener(Arc<AtomicBool>);

impl Listener {
    pub fn start(api: Api, key: &str, number: u64, news: Sender<News>) -> Self {
        let wanted = Arc::new(AtomicBool::new(true));
        let (still, key) = (wanted.clone(), key.to_string());
        std::thread::spawn(move || {
            let mut pause = PAUSE;
            while still.load(Ordering::Relaxed) {
                match listen(&api, &key, &still, number, &news) {
                    // Slack ends each connection after some hours, and a new one is opened at once.
                    Ok(()) => pause = PAUSE,
                    Err(t) => {
                        if news.send(News::Line(number, Err(t.text))).is_err() {
                            return;
                        }
                        std::thread::sleep(pause);
                        pause = (pause * 2).min(LONGEST_PAUSE);
                    }
                }
            }
        });
        Listener(wanted)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Relaxed);
    }
}

/// Until Slack wants a new connection.
fn listen(
    api: &Api,
    key: &str,
    still: &AtomicBool,
    number: u64,
    news: &Sender<News>,
) -> Result<(), Trouble> {
    let answer = api.post("apps.connections.open", key, &json!({}))?;
    let address = answer["url"].as_str().unwrap_or_default();
    let lost = |_| Trouble::from("The connection for answers from Slack could not be made.");
    let mut line = connect(address).map_err(lost)?;
    let (mut silent, mut greeted) = (false, false);
    while still.load(Ordering::Relaxed) {
        let text = match line.read() {
            Ok(Message::Text(text)) => text,
            Ok(Message::Close(_)) => return end(greeted),
            Ok(_) => {
                silent = false;
                continue;
            }
            Err(Error::Io(e)) if is_silence(&e) && !silent => {
                silent = true;
                if line.send(Message::Ping(Default::default())).is_err() {
                    return end(greeted);
                }
                continue;
            }
            Err(_) => return end(greeted),
        };
        silent = false;
        let said: Value = serde_json::from_str(&text).unwrap_or_default();
        match said["type"].as_str() {
            Some("hello") => {
                greeted = true;
                let _ = news.send(News::Line(number, Ok(())));
            }
            Some("disconnect") if said["reason"] == "link_disabled" => {
                return Err("Turn on Socket Mode in the Slack app's settings.".into());
            }
            Some("disconnect") => return end(greeted),
            _ => {}
        }
        if let Some(id) = said["envelope_id"].as_str() {
            // Slack sends it again otherwise.
            let heard = json!({"envelope_id":id}).to_string();
            let heard = line.send(Message::text(heard));
            if said["type"] == "interactive" {
                let _ = news.send(News::Pressed(said["payload"].clone()));
            }
            if heard.is_err() {
                return end(greeted);
            }
        }
    }
    let _ = line.close(None);
    Ok(())
}

/// One that ends before it has begun would be tried again without a pause.
fn end(greeted: bool) -> Result<(), Trouble> {
    match greeted {
        true => Ok(()),
        false => Err("Slack ended the connection for answers.".into()),
    }
}

fn is_silence(e: &io::Error) -> bool {
    // The first on Linux, the second on Windows.
    matches!(
        e.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}

fn connect(address: &str) -> io::Result<Line> {
    let bad = || io::Error::from(io::ErrorKind::InvalidInput);
    let uri: Uri = address.parse().map_err(|_| bad())?;
    let host = uri.host().ok_or_else(bad)?;
    let safe = uri.scheme_str() == Some("wss");
    let port = uri.port_u16().unwrap_or(if safe { 443 } else { 80 });
    let proxy = ureq::Proxy::try_from_env().filter(|p| safe && !p.is_no_proxy(&uri));
    let stream = match proxy {
        Some(p) => through(reach(p.host(), p.port())?, host, port)?,
        None => reach(host, port)?,
    };
    let (line, _) = tungstenite::client_tls(address, stream).map_err(io::Error::other)?;
    Ok(line)
}

fn reach(host: &str, port: u16) -> io::Result<TcpStream> {
    let mut last = io::ErrorKind::NotFound.into();
    for to in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&to, TIME_TO_CONNECT) {
            Ok(s) => {
                s.set_read_timeout(Some(SILENCE))?;
                s.set_write_timeout(Some(TIME_TO_CONNECT))?;
                s.set_nodelay(true)?;
                return Ok(s);
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Have a proxy pass on what is sent, as a company's network may need.
fn through(mut stream: TcpStream, host: &str, port: u16) -> io::Result<TcpStream> {
    write!(
        stream,
        "CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n\r\n"
    )?;
    let (mut answer, mut one) = (vec![], [0]);
    // Not a byte more, since what follows is encrypted.
    while !answer.ends_with(b"\r\n\r\n") && answer.len() < 8000 {
        stream.read_exact(&mut one)?;
        answer.push(one[0]);
    }
    let first = answer.split(|b| *b == b'\r').next().unwrap_or_default();
    match first.split(|b| *b == b' ').nth(1) {
        Some(b"200") => Ok(stream),
        _ => Err(io::ErrorKind::ConnectionRefused.into()),
    }
}
