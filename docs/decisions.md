# Decisions

Newest first. Add a line when something is settled that a later reader would otherwise question.

| Date | Decision | Why |
| --- | --- | --- |
| 2027-01-01 | Notifications on the desktop come from the window, through an icon by the clock. They are on from the start, and say nothing of what a question or a command says. | It needs no new dependency and nothing registered in Windows. The newer kind needs a registry entry and a COM component to hear a click. When the window is closed there is Slack. |
| 2027-01-01 | A module that is built in is off until `modules.json` switches it on. The samples have all of them on. | The owner wants to choose what runs, also when it is in the right folder. The samples are where a module is looked at while it is written. |
| 2026-12-31 | Modules can also draw over the list and on its rows. The build refuses anything there that could take a click, a key or the screen reader. It reads the modules' file with Slint's own compiler for that, in one place, `crates/app/drawn.rs`. | Slint can't make a part of the window ignore the mouse while it runs. The compiler is the one that `slint-build` brings along, and its private API can break our build, but not the modules. |
| 2026-12-31 | What modules draw stays in the list, and below "Needs you". | Nothing may cover what waits for the person. Beside the list, the message box is always in view and changes its height, and so do the cards. |
| 2026-12-31 | The app asks Slint whether the window is in front and tells its modules, in `Slots.in-front`. It uses Slint's private API for it, in one place in `modules.rs`. | Slint has no public way. When a new version moves it, CI here stops, instead of the owner's modules being left out of the next update. |
| 2026-12-31 | The app can write to its owner in Slack when something needs them, and take the answer from there. It is off from the start, and they make the Slack app themselves. | The owner wants to answer from a phone. Slack needs no program on the PC and no way in to it. Whoever is signed in to Slack as them can allow commands, which is why it only answers and starts nothing. |
| 2026-12-31 | Playful and personal additions to the window are [modules](../crates/app/modules/README.md): source in a folder that git ignores, compiled in. They hear what happens and draw in two places in the list. They have no part in what sessions do, or in permission requests and questions. | The owner wants such things without changing the app each time, and without a fork to keep up to date. Loading them while the app runs would need a stable interface between programs, or a script language, and cost more than it gives. |
| 2026-12-31 | `/clear` is the app's own. An orchestrator goes through its notes, the person sees them, and a new conversation begins with them. The old one can still be read. | The owner wants to clear an orchestrator without losing what matters. Claude Code's own `/clear` keeps nothing. |
| 2026-12-31 | The app has a page with its settings, and with what it tells its sessions, which can be read there and not changed. | The owner wants to see what the app does by itself. The text is changed in `roles.rs`, with the owner's yes. |
| 2026-12-31 | What is in the middle, such as the conversation, is centered in the room that it has. | The owner likes it better than along the list, and is used to it from similar apps. |
| 2026-12-31 | Two or more sessions of an orchestrator that are done fold into one line in the list, such as "4 done". One that asks, works or failed never does, nor the one that is shown. | They stayed in the list as long as their orchestrator. |
| 2026-12-31 | The icon is sessions in a stack, with the one that needs you in front. | Its shape and yellow front stand out among the blue icons in the taskbar. The drawings are in `crates/app/icon`. |
| 2026-12-31 | The window is compared with the chosen layout by a tool, `tools/look.mjs`, at every change. | The first build had drifted from the layout, and nobody saw it before the person who had chosen it. |
| 2026-12-31 | Steps between answers are folded to one line, in all sessions, and long output shows ten lines. | Every command on its own line hid the conversation. |
| 2026-12-31 | The owner approves every change to the instructions that the app gives its sessions. Green checks aren't enough. | The text steers every orchestrator, and there are no proven tests for it yet. |
| 2026-12-30 | An orchestrator can span several repositories. It starts with a main one, and more can be added later. | Work crosses repositories at times, and this is harder to add afterwards. |
| 2026-12-30 | Orchestrators and their sessions in a list on the left with "Needs you" on top, the conversation in the middle, and the plan in a panel to its right that can be hidden. [Mockup](https://claude.ai/artifact/6mYwgg339o6xW99xjz4Lsx#play-Beside). | The plan stays visible while talking to the orchestrator. The conversation gets narrower. The other choices were the plan as its own view, and all plans first. |
| 2026-12-30 | The app has its own repository. | Another language than session-board and almost no shared code. session-board stays usable until the switch. |
| 2026-12-30 | A Rust hub with a Slint window. | Small footprint is a requirement. At rest on Linux, Slint used 19 MB, against 144 MB for GPUI, 335 MB for Tauri and 361 MB for Dioxus. It held up in the trial on Windows. |
| 2026-12-30 | Not Electron. | Ruled out from the start. |
| 2026-12-30 | The app runs the sessions itself through `claude -p`. | The person works in the app, not in terminals. It counts against the Claude subscription, which is a requirement. |

## Known risk

Anthropic announced that `claude -p` would be billed separately from the subscription, and paused that on June 15, 2026. It hasn't said what comes next. For now, use with a plan's sign-in [draws from the plan's limits](https://support.claude.com/en/articles/15036540-use-the-claude-agent-sdk-with-your-claude-plan) (read October 7, 2026). If it changes, sessions can be reopened as ordinary terminal sessions with `claude --resume`. Keep that way open.
