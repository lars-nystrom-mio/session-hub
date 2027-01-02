# Testing with the real Claude Code

The hub's tests run against a stand-in, which does what we believe that Claude Code does. These tools show what it really does: they run the Claude Code that is installed, with a made-up model on the same computer. No sign-in is needed and no plan is used. They need Windows and Python 3.12 or later, and CI doesn't run them.

```
cargo build --locked && cargo build --locked -p hub --example as-in-a-sandbox && python tools/real/check.py
```

The check takes about 30 seconds and ends with 1 if something failed. It sends a message through a real hub, restarts the hub, and shows what Claude Code wrote in the transcript. A session uses the hub's tools in both ways, also with a list of MCP servers that denies them. It also has Claude Code by itself write a file. With pywinpty it opens the same conversation in a terminal too. This puts pywinpty in `target` and nowhere else on the computer:

```
python -m pip install --target target/real/pip pywinpty==3.1.2
```

## Trying something else

Write a script in `target/real`, which git ignores, and run it from the root of the repository. `check.py` has more to copy from.

```python
import sys
sys.path.insert(0, "tools/real")
from real import Claude, Hub, Scratch, Terminal

with Scratch() as scratch:
    claude = Claude(scratch)
    print(claude.turn("hello")["result"])
    claude.end()
    print(scratch.transcript(claude.conversation))
```

| What | For |
| --- | --- |
| `Scratch` | The folders, the environment and the model. `scratch.model.requests` has all that Claude Code sent, `scratch.transcript(id)` what it wrote down. |
| `Claude` | Claude Code with `-p`, as the hub runs it. Takes more arguments, and `conversation=` to go on with one. |
| `Hub` | The hub that `cargo build` made. `ask` takes every request in `crates/core/src/wire.rs`. `quit` and `kill` end it in two ways. With `AS_IN_A_SANDBOX` as the program, sessions have their tools over stdin and stdout. If `TRY_SBX` (the path to sbx) and `TRY_SANDBOX` (a name) are in `scratch.env` too, those that an orchestrator starts run in that sandbox. |
| `Terminal` | Claude Code in a terminal that nobody sees: `type` into it, and read `text()`. |

The message picks what the model does: `tool <name> <JSON>` calls a tool, also one of the hub's, `slow` takes two seconds, and anything else gets an answer that repeats it. For more, change `answer` in `model.py`.

When something differs from the stand-in, change the stand-in, and write it down in `docs/architecture.md`.

## What to watch for

- **A real sandbox** is only for a try that the owner has allowed, made for it with all network denied. How is in a comment on [#41](https://github.com/lars-nystrom-mio/session-hub/issues/41). It has a model of its own inside. sbx needs the person's own `USERPROFILE`, `HOME`, `LOCALAPPDATA` and `APPDATA`. The service that all sandboxes run in has to be there first, started in a terminal of the person's own with `sbx ls`. One that a try or a session starts ends with it, and so does everything in every sandbox ([#220](https://github.com/lars-nystrom-mio/session-hub/issues/220)).
- **The key** is made up anew for each run. It is only in Claude Code's settings file in the scratch folder. Never put it in the app, or in a folder that wasn't made for the try.
- **The scratch folder** is a new one in `C:\Users\Public`. Claude Code reads `CLAUDE.md` in every folder above the one it works in, so `Scratch` refuses a place with one above it, and the person's own folder. Start processes with `scratch.start`, which gives them the environment of the try. With your own environment they would use your sign-in and your hub.
- **The end** of `with` stops what was started, and removes the folder, also after an error. `Scratch(keep=True)`, or `--keep` for the check, leaves the folder but not the key. If Python itself is killed, Windows stops the rest, but `session-hub-real-…` has to be removed by hand.
- The first command in `Bash` can take most of a minute, where Git's shell is slow to start: each try has a new home folder, so Claude Code looks through the shell anew.
- Settings that an organization has set for the whole computer still apply.
- The model is made up, so this says nothing of what Claude would answer, what the real API refuses, or how the subscription and its limits work.
