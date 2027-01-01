"""A short check that the real Claude Code still does what the hub needs. See README.md.

  cargo build --locked && python tools/real/check.py [--keep]
"""
import json
import re
import subprocess
import sys

from real import PYWINPTY, Claude, Hub, Scratch, Terminal

SAID = 'hello\n\n  from "C:\\new\\thing" å'
failed = []


def check(what, right):
    print(("ok      " if right else "FAILED  ") + what)
    if not right:
        failed.append(what)


def has(lines, kind, text):
    """Whether a transcript has a message with exactly this text."""
    content = [line["message"]["content"] for line in lines if line["type"] == kind]
    return any(c == text or isinstance(c, list) and any(b.get("text") == text for b in c) for c in content)


def names(folder, requests):
    """Whether they have the folder's path, with any slashes, and with the drive in any way."""
    asked = re.sub(r"[\\/]+", "/", json.dumps(requests, ensure_ascii=False))
    path = folder.as_posix().removeprefix(folder.drive)
    return re.search(re.escape(path) + r"(?!\w)", asked, re.IGNORECASE)


def show(lines):
    for line in lines:
        what = line.get("subtype") or line.get("attachment", {}).get("type") or ""
        content = json.dumps(line["message"]["content"], ensure_ascii=False) if "message" in line else ""
        print("       ", line["type"], what, content[:110])


def through_a_hub(scratch):
    hub = Hub(scratch)
    session = hub.orchestrator()
    hub.send(session, SAID)
    hub.idle(session)
    hub.quit()
    hub = Hub(scratch)
    hub.send(session, "and again")
    hub.idle(session)
    lines = scratch.transcript(hub.conversation(session))
    print("What Claude Code wrote in the transcript:")
    show(lines)
    check("a message through the hub is in the transcript, word for word", has(lines, "user", SAID))
    check("so is the answer", has(lines, "assistant", "Answer: " + SAID))
    check("the conversation goes on after the hub was restarted", has(lines, "assistant", "Answer: and again"))
    return hub, session


def by_itself(scratch):
    claude = Claude(scratch)
    file = scratch.work / "made-up.txt"
    # Not a command, since the first one can take most of a minute.
    claude.say("tool Write " + json.dumps({"file_path": str(file), "content": "made-up"}))
    claude.allow()
    claude.until(lambda line: line["type"] == "result")
    claude.end()
    check("Claude Code by itself asks before it writes a file, and writes it", file.exists())


def in_a_terminal(scratch, hub, session):
    if not (PYWINPTY / "winpty").exists():
        return print("skipped a terminal, since pywinpty isn't installed (see README.md)")
    opens = json.loads(hub.ask("to terminal", session=session))
    hub.until(session, "terminal")
    terminal = Terminal(scratch, *opens["args"], folder=opens["folder"])
    terminal.type("hello from a terminal")
    terminal.end()
    lines = scratch.transcript(hub.conversation(session))
    check("the conversation goes on in a terminal", has(lines, "assistant", "Answer: hello from a terminal"))
    hub.ask("from terminal", session=session)
    hub.until(session, "idle", "stopped")
    shown = (scratch.data / "sessions" / session / "conversation.jsonl").read_text(encoding="utf-8")
    check("and the hub has what was said there", "Answer: hello from a terminal" in shown)


with Scratch(keep="--keep" in sys.argv[1:]) as scratch:
    print("Claude Code", subprocess.run([scratch.claude, "--version"], env=scratch.env, cwd=scratch.work,
                                        capture_output=True, text=True, timeout=30).stdout.strip())
    in_a_terminal(scratch, *through_a_hub(scratch))
    by_itself(scratch)
    check("every request had the made-up key", scratch.model.requests and not scratch.model.refused)
    check("none of them names the person's own folder", not names(scratch.real_home, scratch.model.requests))
sys.exit(1 if failed else 0)
