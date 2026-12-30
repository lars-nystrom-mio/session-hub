# Session hub

The README covers what this is and how to build it. Read `docs/architecture.md` before changing how sessions start, talk or resume: it lists what the trial found out the hard way. `docs/decisions.md` says what is settled.

## Requirements that every change keeps

- Sessions run on the Claude subscription. Nothing may bring an API key or `--bare` into a session's command line or environment.
- Small footprint and low CPU use, also when idle. Question a new dependency, and never poll fast.
- Nothing is lost when the window closes or the hub restarts.
- Logs never hold conversation text, tokens or account details.
- Everything that listens does so on 127.0.0.1 only and asks for a token.

## Structure

- `crates/core` has no processes and no drawing, so it can be tested alone. `crates/hub` must not depend on Slint. `crates/app` keeps logic out of the `.slint` files.
- Add a dependency's version in the root `Cargo.toml`, and use `workspace = true` in the crate.
- The app runs on Windows. Code for other systems is there so that it can be tested on Linux; keep it small.

## Checks before committing

```
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

CI runs the same on Windows. From Linux, `cargo clippy --target x86_64-pc-windows-msvc` checks the Windows-only code without linking.

The hub's tests run against a stand-in for Claude Code, `crates/hub/stand-in`, which needs no sign-in. The first word of a message picks what it does. When Claude Code turns out to behave differently, change the stand-in first.

For a change to the window, also run it with the sample conversations (`cargo run -- --samples`, or `--samples checkout` to open one of them), look at your own screenshots and fix what looks wrong before handing it over. On Linux: `xvfb-run`, with `libxkbcommon-x11-0` installed. Set `SESSION_HUB_DIR` to a scratch folder so that real data is left alone.

## Planning

Work is planned as GitHub issues and milestones. One issue is one pull request, which closes it with `Closes #n`. Follow-ups become issues, not TODO comments.

Claude may squash-merge its own pull requests here once CI is green and no question to the owner is open. The exception is what sessions are told about their role (`crates/hub/src/roles.rs`): the owner approves every change to that text, so show the exact wording before and after, and wait. On the owner's PC, work in a git worktree, never in the clone itself.
