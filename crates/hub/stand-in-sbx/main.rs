//! A stand-in for `sbx`, so that the hub can be tested without Docker. It does what the scripts in `src/inside` do in a
//! sandbox, since those need Linux. They have tests of their own, in `tests/inside.sh` and `tests/inside-worktree.sh`.
//!
//! `sbx-stand-in` in the folder for temporary files has one folder for each sandbox. In a sandbox's folder:
//!
//! | File or folder | What it is |
//! | --- | --- |
//! | `claude` | Claude Code's folder there, for the other stand-in |
//! | `locks/<conversation>` | the pid of the Claude Code that has the conversation. It goes on when this process is killed |
//! | `mounts` | what sbx says is mounted there, a line for each. The first is the person's checkout |
//! | `clone` | the sandbox's clone of it, if the test has made one |
//! | `auth-mode` | what `sbx inspect` says that it is signed in with. `oauth · anthropic` when there is no such file |
//! | `sign-in` | what Claude Code there says of it, as in `src/inside/sign-in.sh`. A plan when there is no such file |
//! | `stopped` | the sandbox has stopped. `exec` starts it, and takes the file away |
//! | `calls` | a line for each `exec` that did something: `start`, `busy`, or what the others answered. Not for `sign-in.sh` |
//! | `does` | has one of the words below |
//!
//! | Word | What goes wrong |
//! | --- | --- |
//! | `hangs` | sbx says nothing and doesn't end |
//! | `hangs-after` | it says that it is ready, and then nothing |
//! | `slow` | it takes three seconds to answer what is left |
//! | `very-slow` | half a minute |
//! | `slow-ls` | `ls` takes two seconds, also for others |
//! | `root` | Claude Code runs as root, and doesn't start without permission prompts |
//! | `must-ask` | its settings there don't allow it to do without them, which it says nothing of |
//! | `held` | what has a conversation can't be ended |
//! | `cut` | the transcript is cut off on its way |
//! | `no-answer` | the end script fails without an answer |
//! | `no-claude` | Claude Code isn't there |
//! | `offline` | the server can't be reached |
//! | `no-server` | the clone has none |
//! | `git-fails` | git fails in another way |
//! | `not-run` | sbx can't run anything |
//!
//! Real sbx hangs when what it runs ends with input on its way. This one ends with code 99 when something was written to
//! it before it said that it was ready.
use base64::prelude::*;
use hub::worktree::{Worktree, make, remove_if_merged};
use hub_core::claude::transcript_in;
use serde_json::json;
use std::io::{BufRead, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio, exit};
use std::sync::mpsc::channel;
use std::time::Duration;

/// The word for what goes wrong.
fn does_of(inside: &Path) -> String {
    std::fs::read_to_string(inside.join("does")).unwrap_or_default()
}

fn main() {
    let all = std::env::temp_dir().join("sbx-stand-in");
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == ["ls", "--json"] {
        // It isn't about one of them, so any can ask for it.
        let slow = |d: std::fs::DirEntry| {
            std::fs::read_to_string(d.path().join("does")).is_ok_and(|does| does == "slow-ls")
        };
        if std::fs::read_dir(&all)
            .into_iter()
            .flatten()
            .flatten()
            .any(slow)
        {
            std::thread::sleep(Duration::from_secs(2));
        }
        let list = std::fs::read_dir(&all)
            .into_iter()
            .flatten()
            .flatten()
            .map(|d| {
                let status = if d.path().join("stopped").exists() {
                    "stopped"
                } else {
                    "running"
                };
                let mounts = std::fs::read_to_string(d.path().join("mounts")).unwrap_or_default();
                let mounts: Vec<&str> = mounts.lines().collect();
                json!({"name":d.file_name().to_string_lossy(),"status":status,"mounts":mounts})
            });
        println!("{}", json!(list.collect::<Vec<_>>()));
        return;
    }
    if args[0] == "inspect" {
        let inside = all.join(&args[1]);
        if !inside.is_dir() {
            eprintln!("error: sandbox '{}' not found", args[1]);
            exit(1);
        }
        let mode = std::fs::read_to_string(inside.join("auth-mode"));
        let mode = mode.unwrap_or("oauth · anthropic".into());
        println!("  State:       running\n  Auth mode:   {mode}\n  Secrets:     a-stored-secret");
        return;
    }
    assert_eq!(args[0], "exec");
    let mut rest = args[1..].iter().map(String::as_str).peekable();
    let (mut input, mut folder) = (false, None);
    while let Some(flag) = rest.next_if(|a| a.starts_with('-')) {
        match flag {
            "-i" => input = true,
            "-w" => folder = rest.next(),
            _ => panic!("{flag} isn't known here"),
        }
    }
    let inside = all.join(rest.next().expect("a name"));
    let does = std::fs::read_to_string(inside.join("does")).unwrap_or_default();
    let does = does.trim();
    if !inside.is_dir() || does == "not-run" {
        eprintln!("ERROR: it could not be run");
        exit(125);
    }
    if std::fs::remove_file(inside.join("stopped")).is_ok() {
        eprintln!("✓ sandbox — started");
    }
    if does == "hangs" {
        std::thread::sleep(Duration::from_secs(600));
    }
    assert_eq!((rest.next(), rest.next()), (Some("sh"), Some("-c")));
    let script = rest.next().expect("a script");
    let called = rest.next().expect("what it is called");
    assert!(script.contains(called), "the script is another");
    if called == "hub-worktree" {
        return worktree(&inside, does, &rest.collect::<Vec<_>>());
    }
    if called == "hub-sign-in" {
        let folder = rest.next().expect("a folder");
        is_there(&inside, folder);
        assert_eq!(rest.next(), Some("claude"));
        let says = std::fs::read_to_string(inside.join("sign-in"));
        let says = says.unwrap_or("firstParty - - plan -".into());
        return out(&format!("hub sign-in {says}"));
    }
    let conversation = rest.next().expect("a conversation");
    std::fs::create_dir_all(inside.join("locks")).unwrap();
    match called {
        "hub-start" => {
            assert!(input);
            is_there(&inside, folder.expect("a folder to work in"));
            start(&inside, does, conversation, &rest.collect::<Vec<_>>());
        }
        "hub-end" => end(&inside, does, conversation),
        _ => panic!("{called} isn't known here"),
    }
}

/// The folder that a session is to work in, as far as there is one here.
fn is_there(inside: &Path, folder: &str) {
    if let Some((_, there)) = folder.split_once("/.claude/worktrees/") {
        let there = inside.join("clone/.claude/worktrees").join(there);
        assert!(there.is_dir(), "{folder} isn't there");
    }
}

fn called(inside: &Path, what: &str) {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(inside.join("calls"));
    writeln!(file.unwrap(), "{what}").unwrap();
}

fn out(line: &str) {
    let mut o = std::io::stdout().lock();
    let _ = writeln!(o, "{line}").and_then(|()| o.flush());
}

fn start(inside: &Path, does: &str, conversation: &str, command: &[&str]) {
    let lock = inside.join("locks").join(conversation);
    if std::fs::File::create_new(&lock).is_err() {
        called(inside, "busy");
        eprintln!("Something in the sandbox still has this conversation.");
        exit(75);
    }
    called(inside, "start");
    let leave = |code: i32| -> ! {
        let _ = std::fs::remove_file(&lock);
        exit(code)
    };
    if does == "no-claude" {
        eprintln!("claude was not found in the sandbox.");
        leave(127);
    }
    // Lines are read from the start, to see that none come too early.
    let (tx, lines) = channel();
    std::thread::spawn(move || {
        for l in std::io::stdin().lock().split(b'\n').map_while(Result::ok) {
            if tx.send(l).is_err() {
                return;
            }
        }
    });
    if lines.recv_timeout(Duration::from_millis(200)).is_ok() {
        eprintln!("something was written before it was ready");
        leave(99);
    }
    out(r#"{"type":"hub_ready"}"#);
    if does == "hangs-after" {
        std::thread::sleep(Duration::from_secs(600));
    }
    let role = inside.join("role.txt");
    let instructions = lines
        .recv()
        .ok()
        .and_then(|l| BASE64_STANDARD.decode(l).ok());
    std::fs::write(&role, instructions.expect("the instructions come first")).unwrap();
    assert_eq!(command[0], "claude");
    // The settings are a text there, and the other stand-in looks for files.
    let mut args: Vec<String> = command[1..].iter().map(|a| a.to_string()).collect();
    if let Some(at) = args.iter().position(|a| a == "--mcp-config") {
        let mcp = inside.join("mcp.json");
        std::fs::write(&mcp, &args[at + 1]).unwrap();
        args[at + 1] = mcp.to_string_lossy().into();
    }
    let claude = std::env::current_exe().unwrap();
    let claude = claude.with_file_name(format!("claude-stand-in{}", std::env::consts::EXE_SUFFIX));
    let child = Command::new(claude)
        .args(args)
        .arg("--append-system-prompt-file")
        .arg(role)
        .env("CLAUDE_CONFIG_DIR", inside.join("claude"))
        .env("STAND_IN_IS", does_of(inside))
        .stdin(Stdio::piped())
        .spawn();
    let mut child = child.unwrap();
    std::fs::write(&lock, child.id().to_string()).unwrap();
    let mut to_claude = child.stdin.take().unwrap();
    let (closed, input_closed) = channel::<()>();
    std::thread::spawn(move || {
        for l in lines {
            // It reads on when Claude Code has ended.
            let _ = to_claude
                .write_all(&[&l[..], b"\n"].concat())
                .and_then(|()| to_claude.flush());
        }
        drop((to_claude, closed));
    });
    let code = child.wait().unwrap().code().unwrap_or(-1);
    out(&format!("\n{{\"type\":\"hub_ended\",\"code\":{code}}}"));
    let _ = input_closed.recv();
    leave(code);
}

/// The rules are the same as on this PC, so what follows them there does it here too.
fn worktree(inside: &Path, does: &str, args: &[&str]) {
    let (what, root, name) = (args[0], args[1], args[2]);
    let clone = inside.join("clone");
    let path = clone.join(".claude").join("worktrees").join(name);
    let w = Worktree {
        repo: clone.clone(),
        folder: path.clone(),
        path,
    };
    let words = |e: String| {
        eprintln!("{e}");
        let half = w.path.is_dir() && w.is_whole().is_err();
        if half { "half" } else { "failed" }
    };
    assert!(root.starts_with('/'), "{root} isn't in a sandbox");
    let answer = match (does, what) {
        ("offline", _) => {
            eprintln!("fatal: unable to access the server");
            "not-fetched"
        }
        ("no-server", _) => "no-server",
        ("git-fails", _) => words("fatal: it went wrong".into()),
        _ if !clone.is_dir() => "no-clone",
        (_, "make") => match make(&clone, name) {
            Ok(Some(_)) if w.path.join(args[3]).is_dir() => "made folder",
            Ok(Some(_)) => "made top",
            Ok(None) => "no-clone",
            Err(e) => words(e),
        },
        (_, "remove") => match remove_if_merged(&w) {
            Ok(true) => "gone",
            Ok(false) => "kept",
            Err(e) => words(e),
        },
        _ => panic!("{what} isn't known here"),
    };
    called(inside, answer);
    out(&format!("hub {answer}"));
}

fn end(inside: &Path, does: &str, conversation: &str) {
    if does == "slow" {
        std::thread::sleep(Duration::from_secs(3));
    }
    if does == "very-slow" {
        std::thread::sleep(Duration::from_secs(30));
    }
    if does == "no-answer" {
        eprintln!("it could not be looked for");
        exit(1);
    }
    let lock = inside.join("locks").join(conversation);
    if does == "held" && lock.exists() {
        called(inside, "held");
        out("hub held");
        exit(1);
    }
    let how = match std::fs::read_to_string(&lock) {
        Ok(pid) => {
            let mut kill = match cfg!(windows) {
                true => Command::new("taskkill"),
                false => Command::new("kill"),
            };
            kill.args(if cfg!(windows) {
                ["/F", "/PID"]
            } else {
                ["-s", "KILL"]
            });
            // It may have ended by itself, as when its input closed.
            let _ = kill
                .arg(pid)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            std::fs::remove_file(lock).unwrap();
            "ended"
        }
        Err(_) => "free",
    };
    called(inside, how);
    let Some(file) = transcript_in(&inside.join("claude/projects"), conversation) else {
        return out(&format!("hub {how} none"));
    };
    let mut all = vec![];
    std::fs::File::open(file)
        .unwrap()
        .read_to_end(&mut all)
        .unwrap();
    out(&format!("hub {how} {}", all.len()));
    let end = if does == "cut" {
        all.len() / 2
    } else {
        all.len()
    };
    std::io::stdout().write_all(&all[..end]).unwrap();
}
