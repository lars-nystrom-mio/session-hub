//! The window's end of the connection. It starts the hub when none is running, and connects again when it is lost.
use hub_core::session::Update;
use hub_core::wire::{ADDRESS_FILE, Address, FromHub, Numbered, Outcome, Request};
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Write};
use std::net::{Shutdown, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Time for a new hub to come up before another is tried.
const TIME_TO_START: Duration = Duration::from_secs(5);

#[derive(Debug)]
#[allow(clippy::large_enum_variant)] // one at a time, never stored
pub enum Event {
    /// Forget all sessions. The updates that follow have every one of them.
    /// It comes with the hub's version.
    Connected(String),
    Update(Update),
    /// It is trying again already.
    Lost,
}

pub struct Timing {
    /// How often to check that the hub still listens.
    pub check: Duration,
    /// How long the hub gets to answer before the connection counts as dead.
    pub patience: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            check: Duration::from_secs(15),
            patience: Duration::from_secs(10),
        }
    }
}

pub struct Client {
    shared: Arc<Mutex<Shared>>,
    /// Dropping it ends the thread that checks the connection.
    _alive: Sender<()>,
}

#[derive(Default)]
struct Shared {
    socket: Option<TcpStream>,
    /// Takes the lines from the hub, and `None` when the connection is over.
    lines: Option<Sender<Option<Vec<u8>>>>,
    next: u64,
    asked: HashMap<u64, (Instant, Done)>,
    closed: bool,
}

type Done = Box<dyn FnOnce(Outcome) + Send>;

impl Client {
    /// `start_hub` starts a hub for `data`. `on_event` runs on the client's own thread.
    pub fn new(
        data: &Path,
        timing: Timing,
        start_hub: impl Fn() -> io::Result<()> + Send + 'static,
        on_event: impl Fn(Event) + Send + 'static,
    ) -> Self {
        let shared = Arc::<Mutex<Shared>>::default();
        let (alive, gone) = channel();
        let (checked, file) = (shared.clone(), data.join(ADDRESS_FILE));
        std::thread::spawn(move || {
            while gone.recv_timeout(timing.check.min(timing.patience))
                == Err(RecvTimeoutError::Timeout)
            {
                check(&checked, &timing);
            }
        });
        let connected = shared.clone();
        std::thread::spawn(move || stay_connected(&connected, &file, &start_hub, &on_event));
        Client {
            shared,
            _alive: alive,
        }
    }

    /// `done` hears what came of it, on another thread or before this returns. It always hears.
    pub fn ask(&self, request: Request, done: impl FnOnce(Outcome) + Send + 'static) {
        ask(&self.shared, request, Box::new(done));
    }

    /// End the hub too, and don't start another.
    pub fn quit(&self, done: impl FnOnce(Outcome) + Send + 'static) {
        lock(&self.shared).closed = true;
        self.ask(Request::Quit, done);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let mut s = lock(&self.shared);
        s.closed = true;
        s.hang_up();
    }
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    /// The thread that handles the lines notices, and tells everyone who waits.
    fn hang_up(&self) {
        if let Some(s) = &self.socket {
            let _ = s.shutdown(Shutdown::Both);
        }
        // On Windows a read that waits already doesn't notice that.
        if let Some(l) = &self.lines {
            let _ = l.send(None);
        }
    }
}

fn ask(shared: &Mutex<Shared>, request: Request, done: Done) {
    let mut s = lock(shared);
    if s.socket.is_none() {
        drop(s);
        return done(Err("The hub isn't connected. Try again in a moment.".into()));
    }
    s.next += 1;
    let n = s.next;
    s.asked.insert(n, (Instant::now(), done));
    let line = serde_json::to_string(&Numbered { n, request }).unwrap_or_default();
    let sent = s
        .socket
        .as_mut()
        .map(|to| to.write_all((line + "\n").as_bytes()));
    if !matches!(sent, Some(Ok(()))) {
        s.hang_up();
    }
}

fn check(shared: &Mutex<Shared>, timing: &Timing) {
    let (late, nothing_asked) = {
        let s = lock(shared);
        let late = s
            .asked
            .values()
            .any(|(at, _)| at.elapsed() > timing.patience);
        if late {
            s.hang_up();
        }
        (late, s.socket.is_some() && s.asked.is_empty())
    };
    if !late && nothing_asked {
        ask(shared, Request::Ping, Box::new(|_| ()));
    }
}

fn stay_connected(
    shared: &Mutex<Shared>,
    address: &Path,
    start_hub: &dyn Fn() -> io::Result<()>,
    on_event: &dyn Fn(Event),
) {
    let mut started: Option<Instant> = None;
    // The person ended the hub with this token, so it isn't for this window to start another.
    let mut ended: Option<String> = None;
    while !lock(shared).closed {
        let Ok((socket, from_hub, token, version)) = connect(address) else {
            if ended.is_none() && started.is_none_or(|t| t.elapsed() > TIME_TO_START) {
                started = Some(Instant::now());
                // Whether it worked shows when connecting.
                let _ = start_hub();
            }
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        started = None;
        // The old one may still answer while it ends.
        ended = ended.filter(|e| *e == token);
        let (tx, lines) = channel();
        {
            let mut s = lock(shared);
            (s.socket, s.lines) = (Some(socket), Some(tx.clone()));
        }
        std::thread::spawn(move || read(from_hub, &tx));
        on_event(Event::Connected(version));
        while let Ok(Some(line)) = lines.recv() {
            match serde_json::from_slice(&line) {
                Ok(FromHub::Update(u)) => {
                    if u == Update::Ending {
                        ended = Some(token.clone());
                    }
                    on_event(Event::Update(u));
                }
                Ok(FromHub::Reply(n, outcome)) => {
                    let asked = lock(shared).asked.remove(&n);
                    if let Some((_, done)) = asked {
                        done(outcome);
                    }
                }
                // Something that only a newer hub says.
                Ok(FromHub::Hello(_)) | Err(_) => {}
            }
        }
        let asked = {
            let mut s = lock(shared);
            (s.socket, s.lines) = (None, None);
            std::mem::take(&mut s.asked)
        };
        on_event(Event::Lost);
        for (_, done) in asked.into_values() {
            // It may have arrived all the same.
            done(Err(
                "The connection to the hub was lost before it answered.".into(),
            ));
        }
    }
}

/// Pass on lines until the connection ends or nobody wants them any more.
fn read(mut from_hub: impl BufRead, to: &Sender<Option<Vec<u8>>>) {
    let mut line = vec![];
    while matches!(from_hub.read_until(b'\n', &mut line), Ok(1..)) {
        if to.send(Some(std::mem::take(&mut line))).is_err() {
            return;
        }
    }
    let _ = to.send(None);
}

/// A connection where the hub has said hello, so what listens there is the hub and it took the token. Each hub has
/// a token of its own.
fn connect(file: &Path) -> io::Result<(TcpStream, BufReader<TcpStream>, String, String)> {
    let address: Address = serde_json::from_slice(&std::fs::read(file)?)?;
    let to = SocketAddr::from(([127, 0, 0, 1], address.port));
    let mut socket = TcpStream::connect_timeout(&to, Duration::from_secs(1))?;
    // A hub that doesn't read must not freeze the window.
    socket.set_write_timeout(Some(Duration::from_secs(2)))?;
    socket.set_nodelay(true)?;
    let mut lines = BufReader::new(socket.try_clone()?);
    lines
        .get_ref()
        .set_read_timeout(Some(Duration::from_secs(5)))?;
    writeln!(socket, "{}", address.token)?;
    let mut first = String::new();
    lines.read_line(&mut first)?;
    let FromHub::Hello(version) = serde_json::from_str(&first)? else {
        return Err(io::ErrorKind::InvalidData.into());
    };
    lines.get_ref().set_read_timeout(None)?;
    Ok((socket, lines, address.token, version))
}

/// Start this same program as a hub that lives on when the window closes.
pub fn start_hub_process() -> io::Result<()> {
    let mut c = Command::new(std::env::current_exe()?);
    c.arg("hub")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // The folder that the window was started in stays free to be moved or removed.
    c.current_dir(home());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0000_0200 | 0x0800_0000); // CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        c.process_group(0);
    }
    c.spawn().map(drop)
}

fn home() -> PathBuf {
    let home = hub_core::paths::home();
    if home.is_dir() {
        home
    } else {
        std::env::temp_dir()
    }
}
