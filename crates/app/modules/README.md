# Modules

A module adds something playful or personal to the window, such as an animal instead of a session's dot. It is source code that is built into the app, without a change to the app's own.

This is all that it takes to write or change a module, for people and for coding agents. Start with the steps. [`example`](example) shows each thing in working code.

| Folder | What |
| --- | --- |
| `own` | Your modules. Git ignores it here, so pulling and committing never see it. |
| `none` | What is built in when there is no `own/mod.rs`: nothing. |
| `example` | The smallest module that uses everything. CI builds it. It is never in the normal app. |

## Steps

1. **Work in the clone that the app is built from**, in `crates/app/modules/own`. A new git worktree doesn't have that folder. Change nothing outside it: a module that needs more from the app needs a change to the app first.
2. **If `own/mod.rs` is there, add to it** and keep the modules that it has. Read `own/README.md` too if there is one. Otherwise copy the three files of `example` to `own`, and take out `Squares`, `Example` and the tests. Most of those check the app, but `it_counts_what_waits` is a good start for one of your own.
3. **Give the module a folder**, such as `own/garden`, and put it in the [three files](#the-files) that the app needs.
4. **Use only what is under [What it can use](#what-it-can-use).**
5. **[Check it](#check-it)**: build it, test it and look at a picture of it.
6. **[Switch it on](#switch-it-on).** A module that is built in stays off until `modules.json` has its name.
7. Build the app with `update.cmd`, which also fetches the newest version and starts it anew. That is for the person to do, or to ask for.

If `own` is a git repository of its own, commit there. Nothing in it belongs in this one, which is public.

A new, changed or removed `own` is noticed by the build. If it doesn't build, for example since a new version of the app has changed what modules get, `update.cmd` builds without it and says so. `cargo build` stops at the error. The environment variable `SESSION_HUB_MODULES` picks another of the folders for a build: `none` leaves yours out, and `example` shows the example.

## The files

The app needs three files in `own`. The rest is up to you.

- **`mod.rs`** has `pub fn all(app: &App, data: &Path, is_on: &dyn Fn(&str) -> bool) -> Vec<Box<dyn Module>>`, which starts every module whose name `is_on`. `data` is the app's own folder, `%LOCALAPPDATA%\SessionHub`, for a small file of the module's own.
- **`globals.slint`** exports the globals that the Rust code sets, such as `Example`, and the structs and enums that go with them. All of them come to Rust as `crate::Example`. It can be empty. The names are shared with the app, so `Look`, `Lights`, `RowHeight` and `Slots` are taken.
- **`slots.slint`** exports two components, also when they draw nothing:
  - `Mark`, with `in property <string> session` and `in property <color> light`, takes the place of the dot beside each session that an orchestrator has started. Orchestrators have no dot and get no `Mark`. Its place is 46 by 52 pixels. It is used when a module's `draws_marks` returns true.
  - `Side` is at the bottom of the list. It must set its `height`, 0 when it has nothing to show. More than 120 pixels is cut off. Its width is that of the list, now 320 pixels, so use `root.width`. It is there for as long as any module is on, so a timer that all marks share fits here, where it sets a global.

  It can also export two that are drawn on top of the list. See [Draw over the list](#draw-over-the-list).

With more than one module, these three files only put them together:

```
// own/mod.rs: `mod garden;` at the top, and in `all`
if is_on("garden") {
    all.push(Box::new(garden::Garden::new(app, data)));
}

// own/globals.slint
import { Garden } from "garden/garden.slint";
export { Garden }

// own/slots.slint
import { SproutMark } from "garden/garden.slint";
import { ClockSide } from "clock/clock.slint";
export component Mark {
    in property <string> session;
    in property <color> light;
    SproutMark { width: 100%; height: 100%; session: root.session; light: root.light; }
}
export component Side {
    height: clock.height;
    clock := ClockSide { width: 100%; }
}
```

Give each part its size, as above. Slint puts one without a size in the middle, where most of it may be cut off, and says nothing.

There is one of each component for all modules together. So each part must draw nothing while its own module is off, for example `height: Clock.line == "" ? 0px : 20px` with a global that only its Rust code sets. Only one should draw the marks, since a second one would be on top of the first.

## What it hears

A module implements `Module` in [`src/modules.rs`](../src/modules.rs), and `hear` gets a `Happening`:

| Happening | When |
| --- | --- |
| `Connected` | The window has reached the hub. Forget all sessions, since they come again. |
| `Known(session)` | A session was there already. |
| `Started(session)` | A session is new. A hub from before modules can't tell, and then it is `Known`. |
| `Changed { before, now }` | Something other than the conversation changed. |
| `Reported(session)` | A session has reported, and `session.reported` has it. `Changed` comes right after, with the same session. |
| `Wrote` | The person sent a message. |
| `Answered { refused }` | The person answered a permission request or a question, or gave a plan their go. |
| `Lost` | The connection to the hub is gone. |
| `Ending` | The person ended the hub, and the window closes. |

`Wrote` and `Answered` come when the request has been sent. They don't tell whether the hub took it.

A session is never taken away while the window is connected, not even when its orchestrator is archived. It is only missing after the next `Connected` ([#132](https://github.com/lars-nystrom-mio/session-hub/issues/132)).

Keep it light. The window's thread runs it, so the window stands still while `hear` works. Move things with a `Timer` in steps instead of `animate`, which draws the window again and again, and let nothing move when nothing happens. Undo in `Drop` what the module has put in the window. Use only the crates that the app has, since a new one changes files that git follows.

A module that moves should stand still when the window isn't in front, since the window may be open all day behind others. `Slots.in-front` is true while the window is active and not minimized. Put it in the `running` of every timer that moves something:

```
import { Slots } from "../../ui/modules.slint";

Timer { interval: 1s; running: Slots.in-front; triggered => { … } }
```

Let what stands still rest in a pose that is still true, whatever step it stopped at: the example's light is lit, and an animal that sleeps still looks asleep. What happens to the sessions should show at once also then. The app tells of a change as it comes, so nothing has to look for it. Don't ask Slint yourself, since that takes its private API, which may change in any version.

## Draw something for each session

`Mark` and `OnRow` only get the session's id. What they show about it comes from a global, through a callback that Rust answers. Slint asks again when one of the arguments changes, so pass a number that Rust raises with every change:

```
// globals.slint
export global Garden {
    pure callback asleep(session: string, changes: int) -> bool;
    in property <int> changes;
}

// In Mark
if Garden.asleep(root.session, Garden.changes): Text { text: "z"; }
```

```rust
// At the start. `sleeping` is an Rc<RefCell<HashSet<String>>> that `hear` changes.
let asked = sleeping.clone();
app.global::<Garden>().on_asleep(move |session, _| asked.borrow().contains(session.as_str()));

// After each change, when nothing has borrowed it any more
let garden = app.global::<Garden>();
garden.set_changes(garden.get_changes().wrapping_add(1));
```

The callback runs while the window is drawn, so it should only look up what is there. Keep a `Weak<App>` in the module, from `app.as_weak()`. The example does all this for the short lines under its marks.

## Draw over the list

Two more components in `slots.slint` are for what falls over the list or lies on its rows. Both are optional, also one without the other.

- **`Over`** covers the list from below "Needs you" to the bottom of the window, on top of everything there. It is used when a module's `draws_over` returns true.
- **`OnRow`**, with `in property <string> session`, is on top of each row, and there is one for each row that is in view. It is used when a module's `draws_on_rows` returns true. `session` is empty on a row that isn't a session: a heading, or an orchestrator in a zip file.

The app gives both their size, and cuts off what is outside. `OnRow` has the place that is lit when the mouse is over the row, so `y: 0px` is its top edge. It is a part of the row, so it follows when the list scrolls or folds, and its height is the row's own, also while the row is being renamed. It is over the field then too, so keep to the edge. The list makes and removes rows as they scroll in and out of view, and with them what `OnRow` has in its own properties. Keep what must last in a global.

```
import { Slots } from "../../ui/modules.slint";

export component Over {
    property <int> step;
    Timer { interval: 1s; running: Slots.in-front; triggered => { root.step = mod(root.step + 1, 50); } }
    Rectangle { x: 150px; y: root.step * 10px; width: 6px; height: 6px; background: white; }
}
export component OnRow {
    in property <string> session;
    if root.session != "": Rectangle { y: 0px; height: 3px; background: white; }
}
```

They take nothing from the app: clicks, scrolling, hovering, keys and the screen reader go to what is below. Slint can't make a part of the window ignore those while it runs, so the build sees to it, in [`drawn.rs`](../drawn.rs). It stops with an error if one of the two has something else in it, however deep, than `Rectangle`, `Image`, `Text`, `Path`, `Timer` and layouts. `Text` and `Image` need `accessible-role: none`, since a screen reader comes to them otherwise. What isn't checked is what their code does: a timer in `Over` can still set a global or call a callback that the module has made.

They cost nothing when they aren't used, and nothing while what they draw stands still. What moves costs more than its size. The window is drawn without the graphics card, and what has changed is gathered in at most three rectangles, with all that is in them drawn again. So a few small things that are spread out can draw most of the list at every step. Twelve of 6 by 6 pixels at four steps a second came to roughly 1 to 3% of one processor core, and a third of the drawing when they were kept together. Move few things, close to each other, in slow steps, all in the same step, and only while `Slots.in-front` is true. Remove with `if` what isn't shown.

## What it can use

| What | From | What it is |
| --- | --- | --- |
| `Module`, `Happening` | `crate::modules` | See above. |
| `Session` and what is in it | `hub_core::session` | What a `Happening` brings. |
| `waits(session)` | `crate::modules` | What the session waits for the person with, the oldest first: an id, and since when in seconds since 1970, or 0 if the hub doesn't say. The rules are those of "Needs you", except that this also has what the sessions of an orchestrator that is put away wait for. It doesn't tell what is asked. |
| `App` | `crate` | To reach the module's own globals, with `app.global::<Example>()`. |
| `Slots.in-front` | `ui/modules.slint` | The window is active and not minimized. |
| `Slots.rows-height` | `ui/modules.slint` | How high all rows of the list are together, also those out of view. One that is being renamed counts as usual. `Side` shares the column with them, and its height can depend on this. |
| `Look.warn`, `Look.bad`, `Look.side`, `Look.dim`, `Look.tiny` | `ui/look.slint` | The color of a session that needs the person and of one that an error stopped, the list's background, the color of quiet text, and the size of the smallest. |

Keep to these. The example uses them, so CI stops a change that would break them. Anything else in the app can be reached, but it may move at any time, and then `update.cmd` leaves your modules out.

Any element of Slint can be used in `Mark` and `Side`, also `Path`. `slint`, `image`, `serde_json`, `chrono` and the standard library are there too. For tests there are also `without_screen` and `all_panic` in `crate::modules`, and `SessionRow` in `crate`, which the example's tests use.

From a file in a folder of its own, such as `own/garden/garden.slint`, the app's are one step further away: `import { Slots } from "../../../ui/modules.slint";`.

### A session

The fields of `Session` that are of most use. The rest are in [`session.rs`](../../core/src/session.rs).

| Field | What |
| --- | --- |
| `id`, `name` | `id` stays the same, and is what `Mark` and `OnRow` get. The person can change an orchestrator's name. |
| `role` | `Role::Orchestrator`, `Delivery` or `Exploration`. |
| `parent` | The id of the orchestrator that started it. `None` for an orchestrator. |
| `state` | `State::Stopped` (no process, and the next message starts one), `Queued`, `Idle`, `Working`, `Waiting` (for the person) or `Terminal` (open in a terminal). |
| `under_way` | It has ended its turn, but waits for a command in the background or a timer of its own. Its `state` is `Idle` meanwhile. |
| `reported` | Its last report, which the next one takes the place of: `kind`, such as `STARTED`, `QUESTION`, `IN_REVIEW` or `DONE`, a `summary`, and when, `at`. |
| `steps` | Its task list, each with a `text` and a `state`: `Todo`, `Now` or `Done`. |
| `used` | What its use would have cost at the API's prices, in millionths of a dollar: in `total`, and on the last `day` with any. Without the sessions that it has started. |
| `put_away` | The person is finished with this orchestrator. Its sessions are out of the list, but modules still hear of them. |
| `is_finished()` | Its pull request is merged, or it reported `DONE` without one. |

Whether it waits for the person is best asked with `waits`, which also counts questions and reports. That an error stopped it isn't in `Session`. Only the `light` of `Mark` tells, as `Look.bad`.

Show as little as possible of what is said, such as `summary`, and never write it to a file or a log.

## Check it

In the clone's root folder:

```
rustfmt --edition 2024 crates/app/modules/own/mod.rs
cargo clippy -p session-hub --all-targets --locked -- -D warnings
cargo test -p session-hub --locked built_in
cargo run -- --samples checkout look.bmp
```

The last one saves a picture of the window with made-up sessions. Look at it, as a PNG if your tool can't read BMP, and delete it afterwards. Without the file name the window opens and stays. On Linux, put `xvfb-run` in front, with `libxkbcommon-x11-0` installed. None of this touches the app that is running or its data. The samples have every module on, whatever `modules.json` says, and a data folder of their own, `session-hub-samples` in the temporary folder, which may be missing.

The samples only say `Connected` and then `Known` for each session. To see what a module does when a session starts, changes or reports, write a test that calls `hear` and looks at the globals, or at the picture, as `it_counts_what_waits` in the example does. The window isn't in front in the saved picture or at the start of a test, so what follows `Slots.in-front` stands still there.

A test can save what it sees too, for states that the samples don't have:

```rust
let p = app.window().take_snapshot().unwrap();
image::save_buffer("look.png", p.as_bytes(), p.width(), p.height(), image::ColorType::Rgba8).unwrap();
```

It needs a window with a size and, for marks, a row with `child: true`, as the example's test has. The place of a `Mark` begins 18 pixels from the left.

## Switch it on

Being in `own` is not enough. A module is off until `modules.json` in the app's folder, `%LOCALAPPDATA%\SessionHub`, has its name, the one that `all` gives to `is_on`:

```json
{"garden": true, "clock": true}
```

It is read when the window opens, so close the window and open it again after a change. `false` switches a module off, and so does leaving it out. Without the file, or if it can't be read, all are off. A module can have a setting of its own there instead of `true`, such as `{"clock": "utc"}`, and read it from the file.

## What a module can't do

- Change what sessions do or are told. It gets no connection to the hub.
- Hide, delay, draw or answer permission requests and questions. All its places are clipped and in the list, away from them, and it hears of something only when the window has been told, and of an answer only when it has been sent.
- Take the app with it when it panics in `hear` or while it starts. One that panics in `hear` is dropped, also if it panics again in `Drop`, the dots come back if it drew the marks, and `Over` and `OnRow` are gone unless another module draws them. If one panics while it starts, all of them are left out.

This is a boundary and not a lock. Modules are compiled in and run with the app's rights, so one that goes around `hear` can do what the app can, and one that is slow or panics in a timer or a callback of its own disturbs the window. Only build in code that you trust.
