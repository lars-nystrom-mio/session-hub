# Modules

A module adds something playful or personal to the window, such as an animal instead of a session's dot. It is source code that is built into the app, without a change to the app's own.

| Folder | What |
| --- | --- |
| `own` | Your modules. Git ignores it, so it stays on your PC, and pulling and committing never see it. |
| `none` | What is built in when there is no `own/mod.rs`: nothing. |
| `example` | The smallest module that uses everything. CI builds it. It is never in the normal app. |

## Write one

Copy `example` to `own` and build as usual, with `update.cmd` or `cargo build`. A new, changed or removed `own` is noticed. If it doesn't build, for example since a new version of the app has changed what modules get, `update.cmd` builds without it and says so. `cargo build` stops at the error. The environment variable `SESSION_HUB_MODULES` picks another of the folders for a build: `none` leaves yours out, and `example` shows the example.

The app needs three files in the folder. The rest is up to you.

- **`mod.rs`** has `pub fn all(app: &App, data: &Path, is_on: &dyn Fn(&str) -> bool) -> Vec<Box<dyn Module>>`, which starts every module whose name `is_on`. `data` is the app's own folder, `%LOCALAPPDATA%\SessionHub`, for a small file of the module's own.
- **`globals.slint`** exports the globals that the Rust code sets, such as `Example`. It can be empty. The names are shared with the app, so `Look`, `Lights`, `RowHeight` and `Slots` are taken.
- **`slots.slint`** exports two components, also when they draw nothing:
  - `Mark`, with `in property <string> session` and `in property <color> light`, is what stands beside a session. Its place is 46 by 52 pixels. It is used when a module's `draws_marks` returns true.
  - `Side` is at the bottom of the list. It must set its `height`, 0 when it has nothing to show. More than 120 pixels is cut off.

  It can also export two that are drawn on top of the list. See [Draw over the list](#draw-over-the-list).

A module implements `Module` in [`src/modules.rs`](../src/modules.rs), and `hear` gets a `Happening`:

| Happening | When |
| --- | --- |
| `Connected` | The window has reached the hub. Forget all sessions, since they come again. |
| `Known(session)` | A session was there already. |
| `Started(session)` | A session is new. A hub from before modules can't tell, and then it is `Known`. |
| `Changed { before, now }` | Something other than the conversation changed. |
| `Reported(session)` | A session has reported, and `session.reported` has it. |
| `Wrote` | The person sent a message. |
| `Answered { refused }` | The person answered a permission request or a question, or gave a plan their go. |
| `Lost` | The connection to the hub is gone. |
| `Ending` | The person ended the hub, and the window closes. |

`Wrote` and `Answered` come when the request has been sent. They don't tell whether the hub took it.

Keep it light. The window's thread runs it, so the window stands still while `hear` works. Move things with a `Timer` in steps instead of `animate`, which draws the window again and again, and let nothing move when nothing happens. Undo in `Drop` what the module has put in the window. Use only the crates that the app has, since a new one changes files that git follows.

A module that moves should stand still when the window isn't in front, since the window may be open all day behind others. `Slots.in-front` is true while the window is active and not minimized. Put it in the `running` of every timer that moves something:

```
import { Slots } from "../../ui/modules.slint";

Timer { interval: 1s; running: Slots.in-front; triggered => { … } }
```

Let what stands still rest in a pose that is still true, whatever step it stopped at: the example's light is lit, and an animal that sleeps still looks asleep. What happens to the sessions should show at once also then. The app tells of a change as it comes, so nothing has to look for it. Don't ask Slint yourself, since that takes its private API, which may change in any version.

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

They cost nothing when they aren't used, and nothing while what they draw stands still. What moves costs more than its size. The window is drawn without the graphics card, and what has changed is gathered in at most three rectangles, with all that is in them drawn again. So a few small things that are spread out can draw most of the list at every step. Twelve of 6 by 6 pixels had about half of the list drawn again at each step, and drawing it took about 2 ms on a fast laptop at 200% scaling. Kept together in a band 100 pixels high they took a third of that. With what it takes to show the picture too, four steps a second come to roughly 1 to 3% of one processor core. When they stood still it was nothing. Move few things, in slow steps, all in the same step, and only while `Slots.in-front` is true. Remove with `if` what isn't shown.

## What it can use

| What | From | What it is |
| --- | --- | --- |
| `Module`, `Happening` | `crate::modules` | See above. |
| `Session` and what is in it | `hub_core::session` | What a `Happening` brings. |
| `waits(session)` | `crate::modules` | What the session waits for the person with, the oldest first: an id, and since when in seconds since 1970, or 0 if the hub doesn't say. The rules are those of "Needs you", except that this also has what the sessions of an orchestrator that is put away wait for. It doesn't tell what is asked. |
| `App` | `crate` | To reach the module's own globals, with `app.global::<Example>()`. |
| `Slots.in-front` | `ui/modules.slint` | The window is active and not minimized. |
| `Slots.rows-height` | `ui/modules.slint` | How high all rows of the list are together, also those out of view. One that is being renamed counts as usual. `Side` shares the column with them, and its height can depend on this. |
| `Look.warn`, `Look.bad`, `Look.side`, `Look.tiny` | `ui/look.slint` | The color of a session that needs the person and of one that an error stopped, the list's background, and the smallest text. |

Keep to these. The example uses them, so CI stops a change that would break them. Anything else in the app can be reached, but it may move at any time, and then `update.cmd` leaves your modules out.

To look at it without the hub: `cargo run -- --samples`. The samples have their own data folder, `session-hub-samples` in the temporary folder, which may be missing.

## Switch one off

`modules.json` in the app's folder, such as `{"pets": false}`. It is read when the window opens. Without the file, or if it can't be read, all modules are on.

## What a module can't do

- Change what sessions do or are told. It gets no connection to the hub.
- Hide, delay, draw or answer permission requests and questions. All its places are clipped and in the list, away from them, and it hears of something only when the window has been told, and of an answer only when it has been sent.
- Take the app with it when it panics in `hear` or while it starts. One that panics in `hear` is dropped, also if it panics again in `Drop`, the dots come back if it drew the marks, and `Over` and `OnRow` are gone unless another module draws them. If one panics while it starts, all of them are left out.

This is a boundary and not a lock. Modules are compiled in and run with the app's rights, so one that goes around `hear` can do what the app can, and one that is slow or panics in a timer or a callback of its own disturbs the window. Only build in code that you trust.
