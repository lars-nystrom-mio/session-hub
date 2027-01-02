"""The real Claude Code, by itself, under a real hub or in a terminal, with a made-up model. See README.md."""
import contextlib
import ctypes
import json
import os
import queue
import re
import shutil
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import time
import uuid
from ctypes import wintypes
from pathlib import Path

from model import Model

ROOT = Path(__file__).resolve().parents[2]
PYWINPTY = ROOT / "target/real/pip"
# The same hub, but with its tools over stdin and stdout, as for sessions in a sandbox.
AS_IN_A_SANDBOX = ROOT / "target/debug/examples/as-in-a-sandbox.exe"
KEPT = ("SystemRoot SystemDrive windir ComSpec PATHEXT ProgramFiles ProgramData OS NUMBER_OF_PROCESSORS "
        "PROCESSOR_ARCHITECTURE").split()
NO_WINDOW = 0x0800_0000
# What Claude Code writes has characters that a Windows console may not know.
sys.stdout.reconfigure(encoding="utf-8")


def wait_for(what, found, seconds=120):
    """Ask until there is an answer. Nothing here waits without an end, so that the cleaning up is reached."""
    end = time.monotonic() + seconds
    while not (value := found()):
        if time.monotonic() > end:
            raise TimeoutError(f"Waited {seconds} s for {what}.")
        time.sleep(0.05)
    return value


class Scratch:
    """Everything that a try needs in a new folder, and the model. Use it with `with`: the end stops and removes it all."""

    def __init__(self, parent=None, keep=False):
        if sys.platform != "win32":
            sys.exit("These tools only work on Windows.")
        self.keep = keep
        self.real_home = Path.home().resolve()
        real_config = Path(os.environ.get("CLAUDE_CONFIG_DIR") or self.real_home / ".claude").resolve()
        # Not the usual folder for temporary files, which is the person's own.
        parent = Path(parent or os.environ["PUBLIC"]).resolve()
        for above in [parent, *parent.parents]:
            if above in (self.real_home, real_config):
                sys.exit(f"{parent} is the person's own. Choose another folder.")
            for name in ("CLAUDE.md", "CLAUDE.local.md", ".claude"):
                if (above / name).exists():
                    sys.exit(f"Claude Code would read {above / name}. Choose another folder than {parent}.")
        self.claude = (shutil.which("claude.exe") or shutil.which(self.real_home / ".local/bin/claude.exe")
                       or shutil.which("claude.cmd") or sys.exit("Claude Code isn't installed."))
        self.job = Job()
        self.folder = Path(tempfile.mkdtemp(prefix="session-hub-real-", dir=parent)).resolve()
        try:
            self.model = Model()
            self.config = self.new("claude")
            self.data = self.new("hub")
            self.work = self.new("work")
            home = self.new("home")
            self.env = {k: os.environ[k] for k in KEPT if k in os.environ} | {
                "PATH": os.path.dirname(self.claude) + os.pathsep + os.environ["PATH"],
                **dict.fromkeys(("USERPROFILE", "HOME", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP"), str(home)),
                "CLAUDE_CONFIG_DIR": str(self.config),
                "SESSION_HUB_DIR": str(self.data),
                "DISABLE_AUTOUPDATER": "1",
                "CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC": "1",
                # Nothing but this computer can be reached.
                **dict.fromkeys(("HTTP_PROXY", "HTTPS_PROXY"), "http://127.0.0.1:9"),
                "NO_PROXY": "127.0.0.1,localhost",
            }
            # The hub takes a key out of the environment, so Claude Code gets it here. In the person's own folder this
            # would send their sessions to the made-up model. So it is only written to one that is new.
            if self.config == real_config or any(self.config.iterdir()):
                raise RuntimeError(f"{self.config} isn't a new folder.")
            to_model = {"ANTHROPIC_BASE_URL": self.model.url, "ANTHROPIC_API_KEY": self.model.key}
            (self.config / "settings.json").write_text(json.dumps({"env": to_model}))
        except BaseException:
            self.end()
            raise

    def __enter__(self):
        return self

    def __exit__(self, *_):
        self.end()

    def new(self, name):
        """A new folder."""
        folder = self.folder / name
        folder.mkdir()
        return folder

    def start(self, command, folder, **more):
        process = subprocess.Popen(command, cwd=folder, env=self.env, creationflags=NO_WINDOW, **more)
        self.job.add(process.pid)
        return process

    def transcript(self, conversation):
        """What Claude Code has written of a conversation, one value per line."""
        for file in self.config.glob(f"projects/*/{conversation}.jsonl"):
            return [json.loads(line) for line in file.read_text(encoding="utf-8").splitlines()]
        return []

    def end(self):
        self.job.end()
        if hasattr(self, "model"):
            self.model.shutdown()
            self.model.server_close()
        # The key goes also when the rest is kept. In a terminal it has been approved too.
        with_key = [self.folder / "claude" / name for name in ("settings.json", ".claude.json")]
        unwanted = with_key if self.keep else [self.folder]
        for _ in range(50):
            # Windows holds on to the files of a process for a moment after its end.
            for path in unwanted:
                remove(path)
            unwanted = [path for path in unwanted if path.exists()]
            if not unwanted:
                break
            time.sleep(0.2)
        else:
            print("Could not remove these. Remove them by hand:", *unwanted, file=sys.stderr)
        if self.keep:
            print(f"Kept: {self.folder}")


def remove(path):
    """Remove what can be removed of a file or a folder, also what git has made read-only."""
    def again(_, part, __):
        with contextlib.suppress(OSError):
            os.chmod(part, stat.S_IWRITE)
            os.unlink(part)

    if path.is_dir():
        shutil.rmtree(path, onexc=again)
    else:
        with contextlib.suppress(OSError):
            path.unlink(missing_ok=True)


class Job:
    """Holds what was started, and what that starts. Windows ends all of it with the job, also if Python is killed."""

    def __init__(self):
        self.windows = ctypes.WinDLL("kernel32", use_last_error=True)
        self.windows.CreateJobObjectW.restype = wintypes.HANDLE
        self.windows.OpenProcess.restype = wintypes.HANDLE
        self.job = wintypes.HANDLE(self.windows.CreateJobObjectW(None, None))
        # JOBOBJECT_EXTENDED_LIMIT_INFORMATION is 144 bytes, and LimitFlags comes after two 64-bit numbers.
        limits = (wintypes.DWORD * 36)()
        limits[4] = 0x2000  # JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        self.check(self.windows.SetInformationJobObject(self.job, 9, limits, ctypes.sizeof(limits)))

    def check(self, worked):
        if not worked:
            raise ctypes.WinError(ctypes.get_last_error())

    def add(self, pid):
        process = wintypes.HANDLE(self.windows.OpenProcess(0x0101, False, pid))  # PROCESS_SET_QUOTA | PROCESS_TERMINATE
        self.check(process)
        try:
            self.check(self.windows.AssignProcessToJobObject(self.job, process))
        except OSError:
            self.windows.TerminateProcess(process, 1)
            raise
        finally:
            self.windows.CloseHandle(process)

    def end(self):
        self.windows.TerminateJobObject(self.job, 1)


class Claude:
    """Claude Code by itself, run with -p as the hub runs it."""

    def __init__(self, scratch, *args, conversation=None, folder=None):
        self.conversation = conversation or str(uuid.uuid4())
        which = ["--resume" if conversation else "--session-id", self.conversation]
        self.errors = scratch.folder / "errors.txt"
        with open(self.errors, "ab") as errors:
            self.process = scratch.start(
                [scratch.claude, "-p", "--verbose", "--input-format", "stream-json", "--output-format", "stream-json",
                 "--permission-prompt-tool", "stdio", "--model", "sonnet", *args, *which],
                folder or scratch.work, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=errors)
        self.seen = []  # every line that `until` has gone past
        self.lines = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.process.stdout:
            self.lines.put(json.loads(line))
        self.lines.put(None)

    def write(self, value):
        self.process.stdin.write(json.dumps(value).encode() + b"\n")
        self.process.stdin.flush()

    def say(self, content):
        self.write({"type": "user", "message": {"role": "user", "content": content}})

    def until(self, wanted, seconds=120):
        """The first line that is `wanted`. Raises `queue.Empty` if there is none in time."""
        end = time.monotonic() + seconds
        while (line := self.lines.get(timeout=max(0, end - time.monotonic()))) is not None:
            self.seen.append(line)
            if wanted(line):
                return line
        raise RuntimeError("Claude Code ended: " + self.errors.read_text(encoding="utf-8", errors="replace"))

    def turn(self, content):
        """Say something and wait for the turn's result."""
        self.say(content)
        return self.until(lambda line: line["type"] == "result")

    def allow(self, seconds=120):
        """Wait until it asks to use a tool, and let it."""
        asks = lambda line: line["type"] == "control_request" and line["request"]["subtype"] == "can_use_tool"
        asked = self.until(asks, seconds)
        answer = {"behavior": "allow", "updatedInput": asked["request"]["input"]}
        self.write({"type": "control_response", "response": {
            "subtype": "success", "request_id": asked["request_id"], "response": answer}})

    def end(self):
        self.process.stdin.close()
        self.process.wait(30)


class Hub:
    """The app's hub, and a window's connection to it (crates/core/src/wire.rs). Start another for the same scratch
    folder after `quit` or `kill` to see what a restart does."""

    def __init__(self, scratch, program=ROOT / "target/debug/session-hub.exe"):
        if not program.exists():
            raise FileNotFoundError(f"{program} is missing. Build it first, see README.md.")
        self.scratch = scratch
        address = scratch.data / "hub.json"
        address.unlink(missing_ok=True)
        self.process = scratch.start([program, "hub"], scratch.folder, stdin=subprocess.DEVNULL,
                                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        wait_for("the hub to start", address.exists, 20)
        address = json.loads(address.read_text())
        self.socket = socket.create_connection(("127.0.0.1", address["port"]))
        self.lines = self.socket.makefile("rw", encoding="utf-8", newline="\n")
        self.updates = []  # everything that the hub tells windows
        self.sessions = {}  # the newest of each, by id
        self.changed = {}  # and when it came
        self.replies = {}
        self.asked = 0
        self.lines.write(address["token"] + "\n")
        self.lines.flush()
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        try:
            for line in self.lines:
                told = json.loads(line)
                if "reply" in told:
                    self.replies[told["reply"][0]] = told["reply"][1]
                elif "update" in told:
                    self.updates.append(told["update"])
                    if session := isinstance(told["update"], dict) and told["update"].get("session"):
                        self.changed[session["id"]] = time.monotonic()
                        self.sessions[session["id"]] = session
        except (OSError, ValueError):
            pass  # The hub has ended.

    def ask(self, ask, **more):
        """Any request in wire.rs, such as `ask("note", session=id, note={...})`. Gives what the reply has."""
        self.asked += 1
        n = self.asked
        self.lines.write(json.dumps({"n": n, "ask": ask, **more}) + "\n")
        self.lines.flush()
        reply = wait_for(f"a reply to {ask}", lambda: self.replies.get(n), 30)
        if "Err" in reply:
            raise RuntimeError(f"{ask}: {reply['Err']}")
        return reply["Ok"]

    def orchestrator(self, folder=None):
        """A new one, and its id."""
        return self.ask("create", name="Test", role="orchestrator", parent=None, folder=str(folder or self.scratch.work),
                        setup={"model": "sonnet", "mode": "manual"}, for_sessions=None, brief="")

    def send(self, session, text):
        self.ask("send", session=session, text=text, pictures=[])
        self.changed[session] = time.monotonic()

    def record(self, session):
        """What the hub keeps of a session."""
        return json.loads((self.scratch.data / "sessions" / session / "session.json").read_text(encoding="utf-8"))

    def conversation(self, session):
        """Claude Code's id for its conversation, for `Scratch.transcript`. Another than the session's after /clear."""
        return self.record(session).get("conversation") or session

    def until(self, session, *states, quiet=0, seconds=120):
        """Wait until a session is in one of the states, and nothing of it has changed for `quiet` seconds."""
        def there():
            at = self.sessions.get(session, {}).get("state")
            return at in states and time.monotonic() - self.changed[session] >= quiet
        wait_for(f"the session to be {' or '.join(states)}", there, seconds)

    def idle(self, session, quiet=1, seconds=120):
        """Wait until it has nothing to do. Messages that waited can begin a new turn, so it has to stay so a while."""
        self.until(session, "idle", "stopped", quiet=quiet, seconds=seconds)

    def quit(self):
        """As when the person ends the app."""
        self.lines.write(json.dumps({"n": 0, "ask": "quit"}) + "\n")
        self.lines.flush()
        self.process.wait(30)

    def kill(self):
        """As when the computer loses power."""
        self.process.kill()
        self.process.wait(30)


class Terminal:
    """Claude Code in a terminal that nobody sees. Needs pywinpty, see README.md."""

    def __init__(self, scratch, *args, folder=None):
        sys.path.insert(0, str(PYWINPTY))
        from winpty import PtyProcess

        folder = str(folder or scratch.work)
        # Otherwise it first asks about colors, the key and the folder.
        file = scratch.config / ".claude.json"
        known = json.loads(file.read_text(encoding="utf-8")) if file.exists() else {}
        known |= {"hasCompletedOnboarding": True, "theme": "dark",
                  "customApiKeyResponses": {"approved": [scratch.model.key], "rejected": []}}
        known.setdefault("projects", {}).setdefault(folder.replace("\\", "/"), {})["hasTrustDialogAccepted"] = True
        file.write_text(json.dumps(known), encoding="utf-8")
        self.output, self.came = "", time.monotonic()
        self.process = PtyProcess.spawn([scratch.claude, *args], cwd=folder, env=scratch.env, dimensions=(50, 160))
        scratch.job.add(self.process.pid)
        threading.Thread(target=self._read, daemon=True).start()
        wait_for("Claude Code to draw something", lambda: self.output, 30)
        self.quiet(2)

    def _read(self):
        try:
            while True:
                self.output += self.process.read(4096)
                self.came = time.monotonic()
        except (EOFError, OSError):
            pass  # It has ended.

    def quiet(self, seconds=1):
        """Wait until nothing has been drawn for a while. Claude Code draws all the time while it works."""
        wait_for("the terminal to be still", lambda: time.monotonic() - self.came > seconds)

    def type(self, text):
        self.process.write(text)
        time.sleep(0.5)  # Otherwise Enter counts as pasted, and only breaks the line.
        self.process.write("\r")
        self.came = time.monotonic()
        self.quiet()

    def text(self):
        """All that was drawn, without colors and places. What was drawn again is there again."""
        return re.sub(r"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b\[[0-9;?<>=]*[ -/]*[@-~]|\x1b.", "", self.output)

    def end(self):
        self.process.write("/exit")
        time.sleep(0.5)
        self.process.write("\r")
        wait_for("Claude Code to end in the terminal", lambda: not self.process.isalive(), 20)
