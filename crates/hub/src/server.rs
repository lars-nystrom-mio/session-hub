//! Lets windows reach the hub, over a socket that only listens on this computer and asks for a token.
use crate::hub::{Config, Hub, StartError};
use hub_core::wire::{ADDRESS_FILE, Address, FromHub, Numbered};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

/// How long a new connection has to give its token.
const TIME_TO_GREET: Duration = Duration::from_secs(5);
/// Lines that may wait for a window that doesn't read. After that it has to connect again.
const BACKLOG: usize = 10_000;
/// How long windows get to take the last lines when the hub ends.
const TIME_TO_END: Duration = Duration::from_secs(1);
/// How long a new hub waits for the last one's process to end. Longer than `TIME_TO_END`, since the last one may have
/// the lock until then, and shorter than a window waits before it starts another.
const TIME_TO_TAKE_OVER: Duration = Duration::from_secs(3);

pub struct Server {
    hub: Arc<Hub>,
    address: Address,
    address_file: PathBuf,
    connections: Connections,
    ended: Arc<AtomicBool>,
}

/// To close when the hub ends.
type Connections = Arc<Mutex<HashMap<Uuid, Connection>>>;

struct Connection {
    socket: TcpStream,
    /// Lines for the window. `None` is the end.
    out: Out,
    /// Disconnected when the last line has been written.
    written: Receiver<()>,
}

type Out = SyncSender<Option<String>>;

impl Server {
    /// `version` is what windows hear that this hub is.
    pub fn start(config: Config, version: &'static str) -> Result<Self, StartError> {
        let address_file = config.data.join(ADDRESS_FILE);
        let end = Instant::now() + TIME_TO_TAKE_OVER;
        // One that runs has its address there, and is left alone. Otherwise this one would begin when that is ended.
        let may_wait = || !address_file.exists() && Instant::now() < end;
        let hub = loop {
            match Hub::start(config.clone()) {
                Err(StartError::AlreadyRunning) if may_wait() => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                started => break started?,
            }
        };
        Self::around(hub, address_file, version)
    }

    /// See `Hub::start_as_in_a_sandbox`.
    pub fn start_as_in_a_sandbox(
        config: Config,
        version: &'static str,
    ) -> Result<Self, StartError> {
        let address_file = config.data.join(ADDRESS_FILE);
        Self::around(Hub::start_as_in_a_sandbox(config)?, address_file, version)
    }

    fn around(hub: Hub, address_file: PathBuf, version: &'static str) -> Result<Self, StartError> {
        let hub = Arc::new(hub);
        let listener = TcpListener::bind("127.0.0.1:0").map_err(StartError::Io)?;
        let address = Address {
            port: listener.local_addr().map_err(StartError::Io)?.port(),
            token: Uuid::new_v4().to_string(),
        };
        let server = Server {
            hub: hub.clone(),
            address: address.clone(),
            address_file,
            connections: Connections::default(),
            ended: Arc::default(),
        };
        let (connections, ended) = (server.connections.clone(), server.ended.clone());
        std::thread::spawn(move || {
            for socket in listener.incoming().flatten() {
                if ended.load(Ordering::Relaxed) {
                    return;
                }
                let (hub, token) = (hub.clone(), address.token.clone());
                let connections = connections.clone();
                std::thread::spawn(move || {
                    let id = Uuid::new_v4();
                    // It only fails when the window has gone.
                    let _ = serve(&hub, socket, &token, &connections, id, version);
                    if let Some(c) = connections.lock().unwrap().remove(&id) {
                        let _ = c.socket.shutdown(Shutdown::Both);
                    }
                });
            }
        });
        server.write_address().map_err(StartError::Io)?;
        Ok(server)
    }

    /// In one step, so that a window never reads half of it.
    fn write_address(&self) -> std::io::Result<()> {
        let new = self.address_file.with_extension("new");
        std::fs::write(&new, serde_json::to_vec(&self.address)?)?;
        std::fs::rename(new, &self.address_file)
    }

    /// Returns when a window has asked the hub to quit and every session has ended.
    pub fn wait(self) {
        let lock = self.hub.ended();
        // Before another hub can write its own.
        let _ = std::fs::remove_file(&self.address_file);
        drop(lock);
        self.ended.store(true, Ordering::Relaxed);
        // Wakes the thread that waits for connections.
        let _ = TcpStream::connect(("127.0.0.1", self.address.port));
        // A window that doesn't hear that the person ended the hub would start another.
        let end = Instant::now() + TIME_TO_END;
        let connections = std::mem::take(&mut *self.connections.lock().unwrap());
        for c in connections.values() {
            let _ = c.out.try_send(None);
        }
        for c in connections.into_values() {
            let left = end.saturating_duration_since(Instant::now());
            let _ = c.written.recv_timeout(left);
            let _ = c.socket.shutdown(Shutdown::Both);
        }
    }
}

fn serve(
    hub: &Hub,
    mut socket: TcpStream,
    token: &str,
    connections: &Connections,
    id: Uuid,
    version: &str,
) -> std::io::Result<()> {
    let mut lines = BufReader::new(socket.try_clone()?);
    lines.get_ref().set_read_timeout(Some(TIME_TO_GREET))?;
    // The first line has to be the token, so a web page's request to this port ends here.
    let mut first = String::new();
    (&mut lines).take(200).read_line(&mut first)?;
    if first.trim_end() != token {
        return Ok(());
    }
    // On the copy that reads: on Windows each copy of a socket has its own timeout.
    lines.get_ref().set_read_timeout(None)?;
    let (out, queued) = sync_channel(BACKLOG);
    let (writing, written) = channel::<()>();
    let connection = Connection {
        socket: socket.try_clone()?,
        out: out.clone(),
        written,
    };
    connections.lock().unwrap().insert(id, connection);
    let closing = socket.try_clone()?;
    std::thread::spawn(move || {
        let _writing = writing;
        while let Ok(Some(line)) = queued.recv() {
            if writeln!(socket, "{line}").is_err() {
                break;
            }
        }
        // Neither side should go on believing in half a connection.
        let _ = socket.shutdown(Shutdown::Both);
    });
    tell(&out, &FromHub::Hello(version.into()));
    let updates = out.clone();
    hub.subscribe(move |u| {
        let taken = tell(&updates, &FromHub::Update(u.clone()));
        if !taken {
            let _ = closing.shutdown(Shutdown::Both);
        }
        taken
    });

    for line in lines.lines() {
        let Ok(asked) = serde_json::from_str::<Numbered>(&line?) else {
            // A window of another version. An answer needs a number, so there is none to give.
            continue;
        };
        if !tell(&out, &FromHub::Reply(asked.n, hub.ask(asked.request))) {
            break;
        }
    }
    Ok(())
}

/// False when the window is gone or doesn't read.
fn tell(out: &Out, what: &FromHub) -> bool {
    serde_json::to_string(what).is_ok_and(|line| out.try_send(Some(line)).is_ok())
}
