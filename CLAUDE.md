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
- `crates/app/modules/example` keeps the interface for modules alive, and CI builds it. When you change `modules.rs`, what `ui/modules.slint` shares with them or anything else that `modules/README.md` says they can use, change the example and `modules/README.md` too. `own` in the same folder is the owner's: leave it alone, unless you are asked to write or change a module.
- Asked for a module, or for something playful or personal in the window? Follow [`crates/app/modules/README.md`](crates/app/modules/README.md). It goes in `own` in the clone itself and not in a worktree, and nothing outside `own` changes, so there is no issue, branch or pull request here.
- Add a dependency's version in the root `Cargo.toml`, and use `workspace = true` in the crate.
- The app runs on Windows. Code for other systems is there so that it can be tested on Linux; keep it small.

## Checks before committing

```
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```

Run one test suite at a time: they can disturb each other.

`cargo fmt` and the checks above don't cover the example module:

```
rustfmt --check --edition 2024 crates/app/modules/none/mod.rs crates/app/modules/example/mod.rs
SESSION_HUB_MODULES=example cargo clippy -p session-hub --all-targets --locked -- -D warnings
```

Leftover merge markers stop CI too. This prints the file and line of each one in the files git follows, and nothing when there are none:

```
git grep -nIE '^(<{7}|>{7})([[:space:]]|$)'
```

CI runs the same on Windows. From Linux, `cargo clippy --target x86_64-pc-windows-msvc` checks the Windows-only code without linking.

The hub's tests run against a stand-in for Claude Code, `crates/hub/stand-in`, which needs no sign-in. The first word of a message picks what it does. When Claude Code turns out to behave differently, change the stand-in first.

`sbx` has a stand-in too, `crates/hub/stand-in-sbx`, and no test may run the real one. It does in Rust what the scripts in `crates/hub/src/inside` do in a sandbox. Those need Linux: `sh crates/hub/tests/inside.sh` and `inside-worktree.sh` beside it test them, in CI or in WSL. Change both together.

To see what the real Claude Code does, without a sign-in and without using the plan, use the tools in [`tools/real`](tools/real/README.md).

The chosen look is in `docs/design/layout-b`, one page per state of the window. After every change to the window, compare with it:

```
cargo build && node tools/look.mjs
```

It draws the layout and the window with the same content and writes the pictures to `target/look`. Open each `<state>-both.png` and fix what isn't meant to differ before handing it over. The figures only tell where to look first. Meant to differ: the model button, copy icons, times, account and version lines, answer fields where the layout has buttons, and a plan's items on "Needs you". A change that is meant to look different changes the page in `docs/design` too. It needs Playwright: `npm ci --prefix tools`, run from the root of the repository, installs the version in `tools/package-lock.json`. Windows uses Edge. Linux also needs Playwright's Chromium (`npm exec --prefix tools -- playwright install chromium`), `xvfb-run` and the font [Selawik](https://github.com/microsoft/Selawik/releases), which has the widths of Segoe UI. CI does the same on Windows and keeps the pictures as `look`.

To try a hub of your own, set `SESSION_HUB_DIR` to a scratch folder for every command. Without it, `session-hub quit` ends the owner's real hub.

For a change to the window, also run it with the sample conversations (`cargo run -- --samples`, or `--samples checkout` to open one of them), look at your own screenshots and fix what looks wrong before handing it over. On Linux: `xvfb-run`, with `libxkbcommon-x11-0` installed. Set `SESSION_HUB_DIR` here too, so that real data is left alone.

## Planning

Work is planned as GitHub issues and milestones. One issue is one pull request, which closes it with `Closes #n`. Follow-ups become issues, not TODO comments.

Write issues, pull requests, commits and sample content as if anyone can read them: nothing about the owner's employer, colleagues, accounts, computers or private plans. Say "the owner", not a name.

Claude may squash-merge its own pull requests here once CI is green and no question to the owner is open. One with a default counts as open until it is answered. The exception to merging them is what sessions are told: their role (`crates/hub/src/roles.rs`), the descriptions of the tools (`crates/hub/src/tools.rs`) and what the hub writes to them. The owner approves every change to those texts, so show the exact wording before and after, and wait. On the owner's PC, work in a git worktree, never in the clone itself. Only modules are written there, in `crates/app/modules/own`.

## From pull request to merge

- Run the code-review skill as soon as the pull request is open, while CI runs. Give the level: `medium`, or `low` for a few lines or only text. Push the fixes together.
- Fix what it finds in your change. Anything else it finds becomes an issue, unless there is one already. Review again only if the fixes changed the design or added behaviour.
- Something broken that isn't part of the issue gets an issue of its own too, unless it stops your work.
- A test that fails once and then passes gets an issue, unless there is one.
- A change without Rust or Slint doesn't need the cargo checks locally, since CI runs them.
- CI has to be green on the pull request's last commit before the merge.
- If `main` has moved, rebase locally and run the checks there. Push the rebase and wait for CI only if there were conflicts or `main` changed the same files. Otherwise leave it unpushed, since a push starts CI anyway, and merge the commit that CI has passed. If the only files that both you and `main` changed are `.md` files, and the rebase had no conflicts, run the checks locally but don't wait for CI again.
- Force-push only your own branch. Delete it after the merge with `git push origin --delete <branch>`. `gh pr merge --delete-branch` may try to switch to `main`, which is checked out elsewhere.
