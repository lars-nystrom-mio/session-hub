# How it fits together

This is the target. Today's code has the pieces listed in the README, not the whole.

```
window (Slint)  <-- local socket -->  hub  <-- stdin/stdout, stream-json -->  claude -p  (one per session)
                                       ^                                          |
                                       +------------ the hub's MCP tools <--------+
```

**The hub** is a background process that starts Claude Code sessions, keeps their records and conversations, and passes messages between them. It is the only one that writes them.

**The window** shows what the hub has and sends what the person does. It holds nothing that matters, so closing it stops nothing. It asks for a conversation when the person opens it, and keeps the last four. The hub answers with an update to every window, so that the conversation comes in order with what continues it.

**Modules** can be built into the window, for things that are only for show. They hear what the window hears, after it, and get no connection to the hub. When a window connects, the hub sends every session and then says that it was all, so that a module can tell a new session from an old one. [How to write one](../crates/app/modules/README.md).

**A session** is an ordinary Claude Code session run with `claude -p`. Its conversation can be opened in a terminal with `claude --resume` and brought back. The hub ends its own process first, and the window opens the terminal. Afterwards what was said there is read from Claude Code's transcript, from where it ended before. A command that the person ran there with `!`, and what it printed, is shown as a step and isn't the person's words.

**The tools** are how sessions reach each other. An orchestrator can start a session with a brief, read it and message it. A session can report back. The hub knows who is calling from a token of the session's own, or from the process when the tools go over stdin and stdout. A report is saved before it is passed on, so one that can't be delivered waits until the hub starts again, the orchestrator is back from a terminal, or someone writes to it. The same goes for the news that a session has stopped.

A session on this computer reaches the tools over HTTP on 127.0.0.1. One in a sandbox can't, so its tools go over the stdin and stdout that the hub has already, and no token is written for it. `Reach::of` in `reach.rs` is the only place that decides which. In the app no session can run in a sandbox yet, so all of them use HTTP, also in a terminal, and no setting changes that. Only tests and `tools/real` start a hub the other way. What the tools are and do is the same for both (`reply` in `tools.rs`, `tool` in `hub.rs`).

An orchestrator can pass on what the person wrote. It quotes a part, and the hub looks for the quote among the person's own messages to that orchestrator. Without a match nothing is sent. With one, the hub copies the whole message unchanged, between two lines that only the hub writes (`passed.rs` in core): `[hub]` is taken out of everything that sessions write to each other. When an orchestrator copies the person's words into its own text instead, nothing is sent either, and it is told to quote them. So a quote is the only way for the person's approval to reach a session through an orchestrator.

An orchestrator also hears when one of its sessions ends its turn without having reported on what it was given, once for each thing it was given. A session with a command running in the background or a timer is still at work and isn't counted. What the person writes directly to a session wakes nobody. It comes with the session's next report, and is in the list until then. The line above it begins with `[hub]`, so a session can't write one like it in its report.

Both processes are the same program, so there is one file to build and install. Windows can't replace a program that is running, so `update.cmd` runs a copy of what was built.

## Inside the hub

One thread owns every session and handles one message at a time: requests from windows, lines from Claude Code, and the ends of processes. Nothing is shared and nothing polls. Work that takes time belongs on another thread that reports back to the same queue.

Where a session runs is in its record (`runs_in`): on this PC, or in a Docker sandbox by its name. `place.rs` is the one part that knows how things are done there: start it and write its instructions, read its transcript, work with git, and go to a terminal and back. The rest of the hub asks it, and never opens a session's folder or transcript by itself. It says which of its functions take time, and those are never called on the hub's thread. A record from before is on this PC. One with a place that the hub doesn't know is left out, so that the session isn't started here by mistake.

A delivery or an exploration can run in a sandbox, which the person has made. The hub runs `sbx exec -i` in place of `claude`, and the conversation, questions, messages and tools go over its stdin and stdout. Nothing in the app leads there yet: the hub gets no `sbx` from it (`sandboxes` in `Config`) until #174 checks what a sandbox is signed in with and #175 lets the person choose one. Without `sbx` such a session is refused, and never started on this PC.

- **Before every start** the hub asks the sandbox, on another thread, to end what is left of the conversation's last process and to give its transcript (`Site::settle`). Only an answer that says both counts. Otherwise nothing starts, the messages are kept, and the conversation says why. So a hub, a sandbox or a PC that ended in the middle needs nothing of its own.
- **The transcript** is a copy in the session's folder, and counts only from when it was fetched until Claude gets the next message (`copied` in `hub.rs`). "Not known" is an answer of its own, apart from "Claude has no conversation", which would begin it anew with its brief. `/clear` asks the sandbox first too, so that nothing goes on beside the new conversation and it gets nothing that Claude got in the old one. When the sandbox is gone or the transcript is too large, that can't be known. Then what the person wrote is let go of, and what came from the hub goes to the new conversation, though Claude may have had it in the old one. A transcript of more than 512 MB is refused, or with a line of more than 64 MB, and it is read on another thread. The copy isn't archived.
- **At the end** of a process the sandbox is only asked when Claude Code ended by itself or had to be killed. That can take a while. Meanwhile the session takes messages for its next process, and a hub that quits doesn't wait. A sandbox that has stopped isn't started for it. What was used in the background after the last turn is therefore not counted when the process was asked to end.
- **The record** has version 2, which older hubs refuse. Before there were sandboxes a hub didn't know `runs_in`, and would start the session here.
- **What comes from a sandbox is data.** A session there has the tools of its role, and an orchestrator is refused. What it says of its account isn't taken for the PC's. What sbx or something in the sandbox writes when it goes wrong is shown to the person under a title of its own, and its orchestrator gets only the hub's words. What goes into the log and the figures has to look like a version or a fixed word.
- **Sessions in the same sandbox aren't protected from each other.** They run as the same user. One can read and change another's transcript and files, end it, or take its output and report as that one. So "only as itself" holds for the sandbox and not for the session: a report came for certain from the sandbox that the session runs in. Nothing there can reach a session in another sandbox or on this PC through the hub, or speak as the person. What a sandbox can reach outside the hub, such as the network, is Docker's matter and the person's.
- **Worktrees** aren't made there yet (#173), so a delivery works in the sandbox's clone as it is. This PC's git is never run for it. Neither can it be opened in a terminal (#176).

Each process has a keeper thread that waits for its end and kills it if it won't go. It gets a second from when its output has closed. Silence is no sign of trouble, so a process that keeps its output open may take as long as it likes. A line may have 64 MB. A longer one ends the process, and the hub never holds more of it than that. In both cases the conversation says why, and goes on as when Claude Code ends by itself. A message to a session whose last process is still ending waits for that end, so two never write one conversation. On Windows each session is in a job object of its own, which also takes what it left running and an `npm` install's `claude.cmd` with it.

Everything is in `%LOCALAPPDATA%\SessionHub`. Each session has a folder under `sessions` with its record in `session.json`, replaced in one step, and its conversation as shown in `conversation.jsonl`, one item per line. The hub keeps no conversation in memory, only what kind of item each one ends with. It reads the file when something needs it: a window, a quote, a search. That takes less than 10 ms for 2 MB. The record has a version. What the person has chosen for the app as a whole is in `settings.json`, which the hub writes. A change applies at once, but a lower limit ends nothing that is running. The transcript that Claude Code resumes from is its own, under `.claude\projects`.

A record says when a turn is under way and which messages haven't been in a turn that has ended. The hub gives each message an id, which Claude Code uses in what it says and in the transcript. The end of a turn lists the messages that were in it, and the others wait for the next one. A session with a message that waits is still at work: it isn't idle between the turns, and its orchestrator isn't told that it was silent or that it stopped at an error.

After a restart the hub goes on with such turns: it tells Claude what happened, and sends again, with the same id, what Claude's transcript doesn't have. Whether Claude got a message can then only be unclear in two cases, and in both it is sent again, since a lost one would go unnoticed:

- Claude Code had begun with the message and was killed before it was in the transcript. That takes some hundredths of a second, which is less than an answer takes, so Claude hasn't done anything with it yet.
- A command of Claude Code's own, such as `/help`, which leaves nothing in the transcript, or `/compact`, which is there when it is done. To run those again does no harm. A skill is in the transcript before Claude reads it.

Messages from a hub before they had ids are looked for by their text. The transcript has a command in parts, also one that Claude Code runs itself, and a text that only begins with a path as it was written. After three tries in a row without a finished turn it leaves the session to the person. What Claude hasn't got by then goes along with the next message. What the person wrote doesn't, once they have gone on in a terminal or with `/clear`. What came from the hub still does. An orchestrator is told when one of its sessions fails, since such a session sends no report.

The same goes for what Claude hadn't got to when Claude Code ends by itself, by an error or a crash, also when it can't start at all. The conversation says how many messages are kept, and nothing starts until the next one. Only a turn that the end of a hub cut off is tried again by the next hub, when it couldn't go on because the folder was gone, unless the person has cleared it. A message that was still in line for a place or a process when the hub ended is sent by the next one, but the session isn't told that it was cut off, since no turn had begun (`in_line` in the record). The message that Claude was working on is in the transcript, so it isn't sent again. Neither is a command that Claude Code had begun with, such as `/compact`, since it may be what ended it. Another message that Claude Code ends with twice, before it is in the transcript, is let go of too, and the conversation says so. A session's brief isn't, since one without a conversation always gets it.

A session can also have ended its turn and wait for a command in the background, a monitor or a timer. The record says so too, and the hub tells windows with `under_way`, so that they show it as waiting and not as one with nothing to do. After a restart the hub tells the session that this has ended, so that it can start it again. Timers from `CronCreate` are different: Claude Code sets those again by itself when the conversation is resumed, if they are still to come. A session that has only such timers gets its process back and no message. One that has lost something else too is told that they are still there.

A session that has nothing to do for a while (ten minutes, if the person hasn't chosen another time) has its process ended, and the next message resumes it. One with a command running in the background or a timer set is left alone, since both live in the process. `timers.rs` follows the timers, so that one that has gone off no longer counts.

One limit (four, if the person hasn't chosen another) covers the processes of all sessions that orchestrators have started. Beyond it a session is `queued`, and idle ones are ended to make room. Orchestrators, and sessions that the person writes to, don't wait.

A delivery gets a git worktree in `.claude/worktrees` of the repository, on the newest commit of the default branch, before its process starts. The hub does one thing at a time in each repository, since two fetches at once make one of them fail. Without one it doesn't start, so it never works in the person's checkout. A folder that isn't in a repository is used as it is. Git's answer isn't enough to know that, since it ends the same way whatever went wrong, so when git fails the hub looks for a `.git` in the folder and those above it. On Windows git is refused a folder while another program has it open without sharing it, or to delete it, so the hub tries that a few times. A folder that is there already is used only when it is a whole worktree, which is looked at before every start: a `.git` that leads to a worktree's own folder in the repository, an `index` there, which git writes when all files are in place, and no mark from a removal. The hub leaves that mark before git begins to remove one, since git deletes its own folder last, and goes on alone if the hub ends. A mark is taken away after ten minutes if nothing was deleted. From a folder that has lost its `.git`, git finds the person's checkout. The hub never changes or deletes half a worktree, since there may be work in it. The person is told how to get on, and its orchestrator only to leave the folder alone. It makes a new one when the folder is gone. Git then forgets the old one, so commits from there that no branch has first get a ref, `refs/session-hub/<commit>`. The hub never makes git forget other worktrees whose folders are gone, so it doesn't prune, and its fetch doesn't let git tidy up. The exception is one whose last commit is lost, such as after a power cut, since no fetch in the repository succeeds with it. What git keeps of that one is moved to `session-hub-lost` in `.git`. The worktree is removed when the session has reported `DONE`, its process has ended, and merging what it holds into the default branch would change nothing, which also recognizes a squash merge. Anything uncommitted keeps it. If the session is woken later, it gets a new one in the same place, since Claude Code finds a conversation by its folder.

A pull request that a session reports is followed until it is merged or closed. The person does that in the browser, so the hub asks with their own `gh` or `az`: after 5 minutes at first and more seldom with time, when the person opens "Needs you" or a plan, and at once when a session reports `DONE`. After two weeks it asks only when the person looks. It never asks while the session is at work. The orchestrator hears of it as it hears of a report. The same question tells what reviewers say. Only the window shows that, since an orchestrator could take an approval for the person's go. Without `gh` or `az` the review stays in "Needs you" until the session reports something else or the person takes it off the list.

An orchestrator keeps its plan in its record, through a tool. While the plan waits for the person's go the hub starts no deliveries for it. The person gives the go with a button, or in words that the orchestrator reads. It can't lift the wait before the person has said something. When the orchestrator clears the plan, it stays in view as it ended until there is a new one, unless nothing was started from it. A session belongs to the item that it was started for. A delivery that was started before the plan, or without an item, belongs to the one that its name points out.

An orchestrator asks the person through a tool that answers at once, so its turn doesn't stop as with `AskUserQuestion`. The hub keeps the questions in the record. An answer goes back as the person's own message, but it isn't a go for a plan that waits.

The hub holds a delivery back until the items that its own comes `after` are finished, and says which are left. An item is finished when its pull request is merged, or when its session reports `DONE` and nothing is known of a pull request. The report that finishes the last one names the items that can start. The person can have an item start anyway from the plan, which reaches the orchestrator as their own words. An item that has a delivery gets no second one, unless the first is finished, `PARKED`, closed without a merge or stopped by an error.

An orchestrator also keeps short notes in its record, through a tool: what was decided, how the person wants things done, and what is still open. The person can change them. They are part of what the orchestrator is told when its conversation begins, and it gets them again after a compact, through a hook, since a summary may have lost them.

What the person changes in the notes or the list of folders is told with the orchestrator's next message, whoever that is from (`known.rs`). It wakes nobody. The record has the notes and folders that the orchestrator last knew, and what is told is the difference, so what was changed back is never told, and neither is what the orchestrator wrote itself. It comes after the message, since one that begins with `[hub]` isn't the person's. A command takes nothing along, as it would be read as the command's arguments, and neither does a picture without text. The next message does. What was told is kept until Claude's transcript has it. If it isn't there when a process starts, it is taken out of the messages that are sent again and told as it is by then.

`/clear` is the hub's own, and never reaches Claude Code. The orchestrator first goes through its notes, and the person sees them and says go. Then the process ends, and the next message starts a new conversation with a new id, so the id of a conversation is kept apart from the id of the session, which its folder and its sessions go by. What was said moves to `earlier-<n>.jsonl` and can be read in the window. The plan and the sessions stay. Another session has no notes, and starts over from its brief.

In a terminal `/clear` is Claude Code's own, and begins a conversation with a new id. Claude Code runs this program through hooks there (`session-hub heard`), which writes the ids down in `heard.jsonl` in the session's folder. When the session is taken back the hub follows them from the conversation that it left (`went` in `terminal.rs`), and the rest is as with the app's own `/clear`, except that nobody has gone through the notes. It gets the newest instructions, the notes and a brief with the next message. Only what the hooks told for certain is followed: a conversation that the person went to with `/resume` or `/branch` isn't the session's, nor is one that began when that was cleared. When something is missing, or the hooks are turned off, the session goes on with the conversation that it had and says so.

An orchestrator can search what it no longer has in front of it, through a tool: its earlier conversations, and the current one up to where it was last compacted. Its sessions' reports are part of those. The person can search the earlier ones in the window. There is no index: the files are read at each search.

Every session can keep a short list of its own steps in its record, also through a tool. It writes the whole list each time. Claude Code's own task tools aren't used: on newer models they are off unless `CLAUDE_CODE_ENABLE_TODO_TOOLS` or `--allowedTools` turns them on, and then they are hidden until the model searches for them.

Pictures that the person pastes are files in the folder `pictures`, written by the window: the picture as it was, and a small copy that is all the window draws. Messages, records and drafts only have their names, so a message that an orchestrator passes on takes its pictures along. The hub reads a file when it gives the message to Claude, and keeps no picture in memory. Nothing removes a picture that was sent, since the conversation shows it. Those that were pasted for a new orchestrator or with an answer are removed the next time the window opens, as the text that they belong to is not kept either.

An orchestrator that is put away can be archived: it moves with its sessions, their conversations and pictures into a zip file in the folder `archive`, and "Bring back" takes it out again. `role.txt` and `mcp.json` are left out, since they are written at each start and the second holds a token, and so is the copy of a sandbox's transcript. The hub writes the file, reads all of it back and only then takes the folders away. Until that is done the file ends in `.moving`, and while it is brought back in `.restoring`, so the next hub finishes what was cut off. The sessions can't be reached meanwhile, and are back as they were if it fails. The hub never deletes a finished zip that hasn't been brought back. The person may move or delete one, or put one back in the folder; the hub looks for new ones when it starts. Claude Code's own transcripts and the worktrees stay where they are. Claude Code deletes its transcripts after 30 days by default, so an orchestrator that comes back later than that shows its conversation but Claude has only the notes.

`hub.log` names sessions by the start of their id. Their names are the person's words, and error output may quote the conversation.

Its line about what the hub used is read from Windows once, when the hub ends (`used.rs`), so a hub that was killed has none. It is the hub's own process, not the window or the sessions. The memory is the peak working set.

## Notifications on the desktop

The window gives them, so there are none while it is closed. They come for what "Needs you" shows and for sessions that an error has stopped, when the window isn't in front. What begins within two seconds becomes one. Each wait is told of once, and what waited when the window opened isn't told of (`untold.rs` in core). The text says which session and what kind of thing it is, never what it says, since others may see the screen.

On Windows they go through an icon by the clock (`notify.rs`), which Windows shows as banners. A click brings the window to the front. Windows 11 doesn't keep a missed one in its notification center, but "Needs you" has it.

## What sessions were told, and how it went

A conversation keeps the wording of its instructions that it began with (`wording.rs`), also when the app is updated. A new one, or one begun again with `/clear`, gets the newest. What belongs to the session is filled in at each start: the folders, the notes, and the parts about a worktree and about earlier conversations. So these make no new version.

What is filled in at a later start doesn't reach Claude by that. Claude Code writes down the instructions of a conversation's first request and goes by those until a compact, whatever it is started with (seen with 2.1.358). `--system-prompt-snapshot off` turns that off, and is only used in a terminal, since every change would cost a new prompt cache. That is why changed notes and folders are told in a message. The first request after a compact writes down the instructions anew, with the notes and folders that its process was started with.

A version is a hash of the text, and `instructions/<version>.json` has the text. The tools' descriptions, and what else the hub says along the way, have a version of their own. A conversation can't keep those, since they go with what the hub can do. Together they are written as `3f2a1c9b+77aa01bc`. A conversation from before versions were kept, or whose text can't be found, keeps the newest text from then on and counts as `unknown`.

`figures` in a session's record has counts for each day and each set of versions: of what it is told, of Claude Code, the model, and what its orchestrator is told. They are numbers and fixed words, never anything that was said:

- Turns, errors, turns without a report, and messages that the person wrote to it past its orchestrator.
- Each error under a fixed word for its cause, by `Failure` in `failure.rs` in core. Only Claude Code's own labels and the status are read for it, never the text, and what isn't known there is `unknown`. So is an error that was counted before causes were kept.
- Turns that the end of a hub cut off, when they go on with the next one. A message that only waited for a place or a process hadn't begun a turn, and isn't counted.
- Starts that the hub refused, by `Refusal` in `figures.rs` in core.
- How long questions, permission requests and approvals waited. An approval is a plan that waits for the go, or work in review. The hub compares what waits at each save, so nothing has to say that a wait is over. A permission request or a question from Claude Code that was called off, or that ended with its process, isn't counted. A question that an orchestrator takes back is. A review ends when the hub hears that the pull request is merged, which can be a while after it was, or when the session reports `DONE` or `PARKED`. One that is reported again is the same review, and one that the session left for a question or other work isn't counted. A wait counts for the versions that it began with.
- How long a session waited for a place to run, when the limit made it wait. The time that git takes for the worktree isn't in it. If the hub ends meanwhile, the wait ends there and another begins with the next hub. If the hub was killed, the part before that isn't counted, since nobody knows when it was. Neither is a wait that the person ended by ending the session.
- How long items in a plan waited for earlier ones, among the orchestrator's counts: from when the plan had them and its go, until the last one before them was finished, or the person or the orchestrator decided that they don't have to wait. One that is then held, skipped, taken out or started anyway isn't counted, nor while the orchestrator is put away. What waits is in the record and not in the figures, since an item's name is someone's own words.

A delivery's figures also say how it went as a whole (`delivery.rs` in core): how it ended, on what day, how long it took from when it was started, and how much of that it waited for the person. There is one of these for each session, so nothing that happens to a session can count it twice. It counts for the versions that it began with. The hub looks at each save:

- `merged` when it hears that the pull request is merged, which can be a while after it was. That is final.
- `done` at `DONE` with no pull request, or with one that nothing is known of, as in a plan. It stands when the session is woken for something more. Only a pull request that is then open, closed or merged changes it.
- `closed` when it hears that the pull request was closed without being merged, until there is another or this one is open or merged after all.
- `parked` at `PARKED`, until the session reports something else. When it is parked again, the last time counts.
- `stopped` when the person ends the session or puts its orchestrator away and nothing else has come of it, until someone writes to it. One that never got to start isn't counted, and one that is open in a terminal goes on until its orchestrator is archived. So one that is merged after its orchestrator was put away or archived counts as stopped, unless the orchestrator comes back and the hub hears of it.

The waiting is that of the session's own questions, permission requests and review, as above, and a minute with two of them counts once. What still waits at the end is part of it. A question that goes by way of the orchestrator waits there, and isn't. The cost is all that the session has used, also after the end, since a turn's cost is known after the report in it. A delivery that was started before this was kept isn't counted: nobody knows how long it had waited.

`figures.cmd` sums them up per version, for the last seven days or the period that is asked for. It reads the files itself, those in the archive too, so no hub has to run. One that does run may move sessions between their folders and the archive meanwhile, so the folders are read both before and after the archive. The archive is read again if a file in it has got another name, since a folder that is listed during a rename may have the file under neither. For each way that deliveries ended it gives how many there were, and the medians of theirs, since a few long ones would hide the rest in an average.

A session can say in a report what made its work harder. That is text, so it is only in `hindered.jsonl`, with the version and the session's id. It isn't in the log, the record, the summary or what the orchestrator gets.

## How much was used

`cost` in those counts is what each day's turns would have cost at the API's prices, in millionths of a dollar. The window adds it up: for an orchestrator with its sessions under its name, and for all sessions today at the bottom of the list. An archive keeps its own sum, so that what was archived today counts too.

Claude Code says at the end of each turn what the whole conversation has cost, and not what the turn did, so the hub counts the difference. When a process ends by itself it writes the total to the transcript, as a `cost-state` line, and the next one goes on from the last such line. One that was killed wrote none, so the next goes on from an older total, or from 0. That is why the hub reads that line each time it resumes a conversation, and doesn't go by the last total that it heard. What ran on in the background after the last turn is counted when the process has ended, from the same line. What was used in a terminal is the difference between the lines before and after. A `/clear` there writes the line, and the new conversation counts from 0, so each conversation that is followed adds its own.

- A turn counts for the day that it ends on, in the PC's time zone, and what was used in a terminal for the day that the session comes back.
- Use in a conversation that isn't followed from the terminal isn't in the sums, nor in one that the person left again with `/resume` to go back to the one before the `/clear`.
- Use from before the hub counted it isn't in the sums, and neither is a turn that was cut off before its end. In a transcript with no such line in its last 64 MB the first turn after a resume isn't counted either.

## Slack

Off until the person turns it on in the settings. The hub then writes to them in Slack when something has waited for half a minute, either only that it does, or what it is with buttons to answer. The text above the buttons, which a phone shows when it is locked, never says what it is about.

`slack.rs` in the hub follows the hub as a window does, on a thread of its own, and answers with a window's requests. So it can't do more than a window, and the hub never waits for Slack. Nothing listens on this computer: what is pressed comes over a connection that the hub opens (Slack's Socket Mode). Only the person whose member ID is in the settings counts.

- A command can be allowed there only when all of it is shown. Otherwise the message says to answer in the app, and can only refuse. Text of the person's own can't be written there.
- A message has who asks and for what on top, and a question looks as in the window: in bold, with each choice by itself and why one is recommended on its own line. If Slack turns the layout down, the person is only told that something waits. Slack runs the lines of a plain text together, so what has lines is rich text. What is read before "Allow" or "Go" is sections, with the command as code, since only a section can be told not to fold.
- A message is changed when it no longer waits, wherever it was answered. It keeps the question and says what was chosen.
- `slack-sent.json` has the ids of what was sent, so that a restart repeats nothing.
- The tokens are in `slack-keys`, encrypted for the Windows account. They go from a window to the hub and never back, and not into the log.
- When Slack can't be reached it tries again after half a minute, and then less and less often, down to every half hour. The settings say what is wrong.

## What the trial taught us

These cost time to find. Keep them in mind when writing the real version.

**Starting Claude Code**
- Remove `ANTHROPIC_API_KEY` and `ANTHROPIC_AUTH_TOKEN` from the environment, or the session is billed to the key instead of the subscription.
- Never pass `--bare`: it ignores the subscription's sign-in.
- Pass the role's instructions and the MCP settings as files. `claude.cmd` can't take line breaks in an argument, and a token on the command line is visible to other programs.
- Claude Code writes down the system prompt of a conversation's first request and uses it from then on, until a compact. What `--append-system-prompt-file` says at a later start is ignored. After a compact the next request writes down new ones, also when another process makes it. `--system-prompt-snapshot off` writes nothing down and goes by what the process was started with. The next process without it goes by the old ones again, unless the conversation was compacted meanwhile. The terminal has it, so that what begins there gets its instructions from the hub's next start.
- Use `--resume` only when a transcript exists, otherwise `--session-id`.
- Permission requests and questions arrive as `can_use_tool` control requests when `--permission-prompt-tool stdio` is set.
- Set `alwaysLoad` for the hub in the MCP settings. Otherwise Claude Code hides the tools until the model searches for them.
- The MCP settings can name a server of the type `sdk`. Claude Code then sends each MCP message as a `control_request` with the subtype `mcp_message`, the server's name and the `message`, and takes the answer as a `control_response` with `mcp_response`. The command line's documentation doesn't describe this, only the source of the SDK shows it, so another version may change it. `tools/real/check.py` tries it. Seen with 2.1.358:
  - It works for a new and for a resumed conversation, also one that began with the tools over HTTP, and back again. `alwaysLoad` and `--allowedTools mcp__hub` work as they do over HTTP. An answer may take 75 seconds.
  - Every message needs an answer, also a notification, where an empty one will do. When there is none, Claude Code waits 30 seconds, tries once more, and begins the first turn without the tools. An error has it give up at once. `mcp_servers` then says `failed`.
  - An interrupt during a call comes as the MCP message `notifications/cancelled`, and not as `control_cancel_request`. An answer that comes after it does no harm.
- An organization can decide which MCP servers Claude Code uses ([documentation](https://code.claude.com/docs/en/managed-mcp)). That is why sessions on this computer keep to HTTP:
  - The lists `allowedMcpServers` and `deniedMcpServers` don't count for a server of the type `sdk`. The documentation says so, and it was tried with 2.1.358 and the lists in the user's settings: denied by name, denied by address, and an empty list of allowed ones. Each stopped the server over HTTP, and the one of the type `sdk` connected and ran a tool.
  - With a `managed-mcp.json` Claude Code ends at once when it is given `--mcp-config`. The documentation also says that servers in the process of the app that started the session still load. Which of these holds for a server of the type `sdk` in `--mcp-config` hasn't been tried.
- A refused API request ends the turn with `subtype: "success"` and `is_error: true`. Only `is_error` tells. Why is in labels on the `assistant` line with `is_api_error_message`: `error`, such as `rate_limit` or `authentication_failed`, `api_error`, such as `connection_failed`, and `api_error_status`. The result only has the status, and `prompt_too_long` as its `terminal_reason` (seen with 2.1.358 and a made-up model, so not for a plan that is used up).
- An interrupt during a permission request withdraws it with `control_cancel_request`. The turn then ends as `error_during_execution`, with a diagnostic for its error text that isn't meant for people.
- The answer to `initialize` lists the commands and skills that work with `-p`, before any message and without using tokens. They differ between folders, so the hub keeps them per session.
- A message that comes during a turn reaches Claude with the next tool result, in the same turn. Only one that comes after the last tool call waits for the next turn.
- Messages that wait for the next turn become one, with a line break between them, and get one answer. After the text of a message with a picture there are two line breaks. One that begins with `/` stays by itself, also when it is a path. The line in the transcript has the id of the last as its `uuid`, and the others in `mergedSendUuids`.
- The transcript has each message word for word, also one that came during a turn: line breaks, backslashes, spaces at the ends, and the text next to a picture (seen with 2.1.358). After one with a picture comes a line of Claude Code's own, `[Image: source: …]`.
- A message can have a `uuid`. `command_lifecycle` lines then say when it is `queued`, `started`, and `completed` or `cancelled`, and a turn's result has those that were in it in `user_message_uuids`. The line with `completed` comes after the result. In the transcript it is the line's `uuid`, or `source_uuid` in the attachment for one that came during a turn (seen with 2.1.358).
- When Claude Code can't resume a conversation, it gives a `result` with an error and ends with exit code 1. No turn has begun, so there is no `init` line before it. The hub counts the two as one error.
- Claude Code doesn't give Claude a message again whose `uuid` a line in the transcript has as its own. It doesn't look in `mergedSendUuids` or `source_uuid`, so the hub does.
- `queued_turn_count` in a turn's result only counts messages with the `origin` of a person. The hub doesn't send that, since not all it sends is from a person, and Claude Code may stop a turn by itself for what a person wrote.
- When `--add-dir` has changed since the last start, Claude Code tells Claude so itself with the next message. It says nothing of where sessions can start.
- A message's `content` can be a list with pictures in base64 and a text. Claude Code looks for a command in the last one, so the text comes last. It makes large pictures smaller by itself (2000 pixels in 2.1.358), and writes the list to the transcript as it is.
- An answer to `AskUserQuestion` only holds text. A message with pictures that is written just before the `control_response` reaches Claude in the same request as the answer.
- A compact, by itself or by command, is a `compact_boundary` line, in the stream and in the transcript. The session keeps its id. `/clear` gives it a new one, after a `conversation_reset` line.
- `initialize` can ask for hooks, which then arrive as `hook_callback` control requests. `PreCompact` and `SessionStart` with the source `compact` work so. `SessionStart` when the process starts doesn't. What the latter answers as `additionalContext` comes after the summary, as a system message in the conversation, and stays there when it is resumed.
- A timer that goes off begins a turn after a `command_lifecycle` line with a `wakeup_source`. What the timer tools returned, such as when it goes off, is in `tool_use_result` of the line with the result.
- `set_model` and `set_permission_mode` control requests change a running session.
- `get_usage` with `skip_behaviors` tells how much of the plan is used. Without it, Claude Code reads through a week of conversations first.
- `apiKeySource` in a turn's first line says if a session runs on a key. `rate_limit_event` says if it runs beyond the plan.

**Docker Sandboxes** (sbx 0.57.0; what was tried is in [#41](https://github.com/lars-nystrom-mio/session-hub/issues/41))
- `sbx exec -i` carries the conversation as it is, without `-t`. Its exit code is the one of what it ran, and 125 when it couldn't run it.
- `sbx.exe` can hang with its output open when what it runs ends with input on its way. So the hub writes nothing before the script inside (`inside/start.sh`) says that it is ready. Claude Code can also end at once after that, such as when it can't resume, so the script stays around it. It says when Claude Code has ended, and reads on until the hub closes the input.
- Killing `sbx.exe` may leave `claude` at work inside. It holds a lock on the conversation by having its file open, and what it starts has a mark in its environment, since not every program lets others inherit its files. `inside/end.sh` ends all that have either. When the lock is free `claude` is gone for certain. Something that it started can only be missed if it has another environment, runs as another user, or hands over to a new process and ends just while the script looks. That never has the conversation, since the lock doesn't go by looking.
- `sbx` may start the service that all sandboxes run in, so its job on Windows holds only itself. That it starts it was read in the program and not tried.
- The hub's wait for each of these has a limit (`PATIENCE` in `sandbox.rs`).
- Tried with the scripts in plain Linux and not with sbx: the script around Claude Code, what ignores the request to end, and a detached process that keeps the lock.

**Windows**
- Each copy of a socket keeps its own read timeout. Clear it on the copy that reads, or the hub goes deaf after a few seconds.
- Shutting down a socket doesn't wake a read that already waits on another copy of it, as it does on Linux. Tell whoever waits in another way.
- A job object with "kill on close" ends a session when the hub ends, however it ends.
- Start processes without a console window, and the hub detached from the window.

**Two writers**
- Two processes must never write one conversation. Wait for the old one to end before resuming or opening a terminal, and hold a lock file so that only one hub runs. The threads that archive hold it too. A hub that quits doesn't wait for them, and the next one waits up to three seconds for the lock, unless the file with the address says that the other one runs. By then the old process has ended, and `recover` goes on with what it left.
- After `/clear` in a terminal, the new conversation's transcript doesn't say which one it came after. `session_id` in its lines is the one that the process began with, also when the person has been in another since. Only the hooks tell: `SessionEnd` with the reason `clear`, and then `SessionStart` with the source `clear`. Run through a shell, some of them were lost. With `args` the program is run directly, and none were.
- `claude agents --json --all` lists the sessions that are open in terminals, each with a `pid`. One that still asks whether to trust a folder isn't listed yet.

**Losing things**
- The window keeps the text until the hub has confirmed it.
- A restart cuts off open tool calls and prompts. The hub has to tell the session so and have it continue. That message must say that it is automated and not the person's answer.
- Messages the hub passes between sessions start with `[hub]` and are never the person's words or approval.

**Memory**
- The sessions are the heavy part: two used up to 691 MB together on Windows, the window 66 MB. Idle sessions should be ended and resumed at the next message.

**Slint**
- Its text element has no headings or tables, so `markdown.rs` cuts the text into blocks and the window draws each one.
- Text can only be selected within one block.
- What the person wrote is drawn as Markdown too, in one bubble. They may not have meant it as Markdown, so `typed` in `markdown.rs` keeps what Markdown would take away: backslashes in paths, tags, indentation, line breaks and the numbers of a list.
- A list keeps only the rows in view, and guesses the height of the others. To show the end, ask for the last row with `ensure-row-visible`; a position worked out from `content-height` is a guess. `rows.rs` ends with an empty row for this, since a row taller than the window would show its top.
- A text's smallest width is its longest word. Set `min-width: 0px`, or a long path pushes the row out of view instead of being broken.
- A layout with `x` or `width` set no longer gives its parent a height. The window's own layout is set so on purpose: otherwise nothing in it may depend on the window's height.
- `Path` draws nothing with the software renderer without the feature `software-renderer-path`.
- Color emojis work with the software renderer, from fonts with bitmaps or with color layers of the first kind (COLR version 0). Fonts are asked in this order: the text's own, the one for emojis, then the ones for the script. Segoe UI Symbol has emojis in black and white, so `main.rs` puts it among the last. Windows has no flags, and shows the country's letters.
- `StyledText` has no line height, so long answers have tighter lines than in the chosen layout.

## What the conversation shows

A person follows what was said, not what was run. Commands and other steps between two answers are one line, such as "Read 3 files, ran a command". It opens to one line per step, and a step opens to its command and the first ten lines of output, or the last ten if it failed. "Show all" gives the rest, and Copy always takes everything. `feed.rs` groups the steps, and `rows.rs` cuts the output.

The hub notes when each item came, and what is read from a transcript has the transcript's own time. The window shows it in the PC's time zone. Items from before that have no time, and show none.
