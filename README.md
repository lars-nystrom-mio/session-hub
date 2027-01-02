# Session hub

Desktop app for running several Claude Code orchestrators in parallel, each with its own delivery and exploration sessions. Built in Rust and Slint.

**Status:** most of the first version is written: several orchestrators with their sessions, plans and one list of what needs you. It runs on Windows with a Claude subscription. What is left is planned as [milestones](https://github.com/lars-nystrom-mio/session-hub/milestones) and [issues](https://github.com/lars-nystrom-mio/session-hub/issues). The owner also uses [session-board](https://github.com/lars-nystrom-mio/session-board), for sessions in terminals, and runs more and more from this app over time.

## Build and run on Windows

You need Rust 1.96 or later and Claude Code, signed in.

```powershell
cd C:\Workspace\session-hub
.\update.cmd
```

That fetches the newest version, builds it, ends the one that is running and starts the new one. Use it for every update. Work that was under way goes on in the new version, and half-written messages are kept.

The first build downloads a few hundred packages from crates.io. If the linker is missing, open Visual Studio Installer and add "Desktop development with C++".

The window starts the hub, a process of its own that runs on when the window is closed. To open the window again, start `target\app\session-hub.exe`. With `quit` after it, it ends the hub and the open windows, and what was under way goes on the next time.

To see how the work went, run `.\figures.cmd`. It sums up the last seven days for each version of what sessions are told, with why turns failed, what sessions waited for, how deliveries ended, how long they took and how much of that they waited for you. Give it a number of days, or a first and a last day such as `2027-01-01 2027-01-14`, for another period.

To look at the window with made-up conversations, without Claude Code: `cargo run --release --locked -- --samples`.

## Run deliveries in a sandbox

Deliveries can run in a [Docker sandbox](https://docs.docker.com/ai/sandboxes/) instead of on your computer. They then work in the sandbox's own clone of the repository, and don't ask for permission unless you choose that they do. What they can reach is up to the sandbox. You make one for each repository. The app never makes, changes or removes any.

1. Install Docker Sandboxes, so that `sbx` is on your PATH. The app looks for it when the hub starts. If it was running already, run `target\app\session-hub.exe quit` and open the window again.
2. Make the sandbox, always with `--clone`. If the repository has an `sbxenv.yaml`:

   ```powershell
   sbx env run --clone C:\Workspace\web-shop
   ```

   Otherwise:

   ```powershell
   sbx create --clone --name web-shop claude C:\Workspace\web-shop
   ```

3. Sign it in with your Claude subscription. Start Claude Code there with `sbx run --name web-shop`, write `/login` and choose the subscription. `sbx inspect web-shop` then says `Auth mode: oauth · anthropic`. Anything else and the app starts nothing there:
   - No API key for Claude may be stored in Docker. `sbx secret rm anthropic` removes it, and signs out all your other sandboxes too.
   - Claude Code's settings may have no `ANTHROPIC_API_KEY` or `ANTHROPIC_AUTH_TOKEN`, neither in the sandbox nor in the repository's `.claude` folder. The only `apiKeyHelper` they may have is Docker's own, `echo proxy-managed`.
4. See that git in the sandbox can fetch from the repository's server and push to it, and has a name and an email address to commit with.
5. Press the button with the model at the top of an orchestrator, and choose "The repository's sandbox" under "Where its deliveries run from now on". For a single item, point to it in the plan and press "Use sandbox".

If you remove a sandbox to make it again, what is only in it is lost.

## Where things are

| Folder | What |
| --- | --- |
| `crates/core` | Conversations, Claude Code's messages, and where files live. Shared by the hub and the window. |
| `crates/hub` | The hub: starts and owns the Claude Code sessions. Its tests run against a stand-in for Claude Code in `stand-in`. |
| `crates/version` | Which commit the program was built from. |
| `crates/app` | The program and its Slint window. |
| `crates/app/modules` | [Modules](crates/app/modules/README.md): playful or personal additions to the window that you build in yourself. Point a coding agent to that page to have one written. |
| `docs` | [How it fits together](docs/architecture.md), [what has been decided](docs/decisions.md) and the chosen look (`design`). |
| `tools` | `look.mjs` compares the window with the chosen look. [`real`](tools/real/README.md) tests with the real Claude Code and a made-up model. |

## Plan

- **Milestones** are versions. An issue without a milestone is an idea for later.
- **Issues** are one pull request each, with a "Done when" list. "Blocked by" links give the order, and `/gh-orchestrate-delivery` reads them.
- **Labels** say which part: `hub`, `window` or `skills`. `decision` means it waits for an answer, not for code.

## License

[MIT](LICENSE). The window is made with [Slint](https://slint.dev), used under its [royalty-free license](https://github.com/slint-ui/slint/blob/master/LICENSES/LicenseRef-Slint-Royalty-free-2.0.md).

<a href="https://slint.dev"><picture><source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-dark.svg"><img alt="Made with Slint" height="80" src="https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-light.svg"></picture></a>
