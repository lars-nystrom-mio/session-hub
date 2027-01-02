//! Made-up conversations for looking at the window without Claude Code. `session-hub --samples` shows them.
use crate::clock;
use crate::pictures::Found;
use crate::window::name_of;
use chrono::TimeZone;
use hub_core::account::{Account, Limit, Window};
use hub_core::commands::Command;
use hub_core::conversation::{CUT_OFF, Item, Kind, describe_tool};
use hub_core::figures::today;
use hub_core::notes::{About, Note};
use hub_core::plan::{Gate, Plan};
use hub_core::pull::{Pull, PullState, Review};
use hub_core::question::{self, Question};
use hub_core::sandbox::{Fits, Found as SandboxFound};
use hub_core::search::{self, Hit};
use hub_core::session::{Earlier, Mode, Need, Place, Reported, Role, Session, Setup, State};
use hub_core::steps::{Progress, Step};
use hub_core::used::Used;
use serde_json::{Value, json};
use std::path::PathBuf;

pub struct Sample {
    pub session: Session,
    pub items: Vec<Item>,
    /// What Claude is writing just now.
    pub writing: &'static str,
}

pub const VERSION: &str = "c3f822c 1798684800";

pub fn account() -> Account {
    let limit = |window, used| Limit {
        window,
        used,
        resets: None,
    };
    Account {
        email: Some("person@example.com".into()),
        plan: Some("team".into()),
        limits: vec![limit(Window::FiveHours, 43.0), limit(Window::Week, 12.0)],
        beyond: false,
    }
}

/// Long, and with one that takes several lines.
const VAT_STEPS: [&str; 14] = [
    "Read the price code",
    "Find every rounding",
    "Write down the rules",
    "Round per row",
    "Round the total",
    "Move old orders",
    "Compare the new totals with what the old code gave for last month's orders, and look at each one that differs \
     by more than an öre to see which of the two is right",
    "Fix what differs",
    "Run the tests",
    "Update the docs",
    "Open the pull request",
    "Watch the checks",
    "Answer the review",
    "Merge and clean up",
];

/// Every repository has one but this, as `sbx` would say.
pub fn sandbox_of(folder: PathBuf) -> SandboxFound {
    let fits = match name_of(&folder) {
        name if name == "stock" => Fits::Nothing {
            top: folder.clone(),
            name,
            has_file: false,
        },
        name => Fits::One(name),
    };
    SandboxFound { folder, fits }
}

/// Items in the long conversation, which shows whether the window stays quick.
const LONG: usize = 40_000;

pub fn samples() -> Vec<Sample> {
    use Role::*;
    use State::*;
    vec![
        sample("checkout", Orchestrator, None, Waiting, checkout())
            .having_used(14_300_000, 6_250_000)
            .planning(checkout_plan())
            .needing(vec![question()]),
        sample(
            "1412-gift-cards",
            Delivery,
            Some("checkout"),
            Waiting,
            gift_cards(),
        )
        .needing(vec![permission(), change()])
        .on("webshop#1412"),
        sample("1415-vat", Delivery, Some("checkout"), Working, vat())
            .on("webshop#1415")
            .at_step(6, &VAT_STEPS),
        sample(
            "1426-receipt",
            Delivery,
            Some("checkout"),
            Idle,
            vec![claude(
                "The pull request is up. I'll merge it when its checks are green.",
            )],
        )
        .on("webshop#1426")
        .reporting("STARTED", "Building it now")
        .at_step(
            2,
            &["Build it", "Open the pull request", "Watch the checks"],
        )
        .with_something_under_way(),
        sample(
            "why-slow-cart",
            Exploration,
            Some("checkout"),
            Idle,
            slow_cart(),
        )
        .reporting("DONE", "The cart asks for stock once per row"),
        sample(
            "stock-service",
            Orchestrator,
            None,
            Working,
            stock_service(),
        )
        .planning(plan())
        .asking(old_endpoint())
        .writing(REVIEW),
        sample(
            "88-retry-queue",
            Delivery,
            Some("stock-service"),
            Stopped,
            retry_queue(),
        )
        .on("stock#88"),
        sample(
            "91-many-articles",
            Delivery,
            Some("stock-service"),
            Stopped,
            vec![claude(
                "The pull request is ready, and its checks are green.",
            )],
        )
        .on("stock#91")
        .reviewing(160),
        sample(
            "Översätt hjälptexter",
            Orchestrator,
            None,
            Terminal,
            translations(),
        ),
        sample("emojis", Orchestrator, None, Idle, emojis()),
        sample("typed", Orchestrator, None, Idle, typed()),
        sample("long-conversation", Orchestrator, None, Idle, long(LONG)),
        sample("just-started", Orchestrator, None, Stopped, vec![]),
    ]
}

/// Made-up screenshots, in the folder for pictures. The layout in `docs/design` has the same ones.
pub fn pictures() -> Vec<String> {
    const DARK: [u8; 3] = [0x20, 0x24, 0x2c];
    const PALE: [u8; 3] = [0xe9, 0xec, 0xf1];
    const RED: [u8; 3] = [0xd9, 0x4f, 0x4f];
    const BLUE: [u8; 3] = [0x3b, 0x6f, 0xc4];
    // Where each part begins, its size and its color.
    let list = [
        (0, 0, 1600, 90, BLUE),
        (0, 90, 360, 910, DARK),
        (420, 150, 1120, 120, [255; 3]),
        (420, 310, 1120, 120, RED),
        (420, 470, 1120, 120, [255; 3]),
        (420, 630, 1120, 120, [255; 3]),
    ];
    let badge = [
        (0, 0, 400, 40, DARK),
        (24, 70, 150, 40, RED),
        (24, 130, 350, 24, BLUE),
    ];
    let draw = |width: usize, height: usize, parts: &[(usize, usize, usize, usize, [u8; 3])]| {
        let color = |at: usize| {
            let (x, y) = (at % width, at / width);
            let is_in = |p: &&(usize, usize, usize, usize, [u8; 3])| {
                (p.0..p.0 + p.2).contains(&x) && (p.1..p.1 + p.3).contains(&y)
            };
            let [r, g, b] = parts.iter().rev().find(is_in).map_or(PALE, |p| p.4);
            [r, g, b, 255]
        };
        let bytes: Vec<u8> = (0..width * height).flat_map(color).collect();
        let picture = arboard::ImageData {
            width,
            height,
            bytes: bytes.into(),
        };
        Found::Pixels(picture).save().0
    };
    [draw(1600, 1000, &list), draw(400, 180, &badge)].concat()
}

/// The same content as the pictures of the chosen layout in `docs/design`, to compare the window with them.
pub fn layout() -> Vec<Sample> {
    use Role::*;
    use State::*;
    let one = |name, role, parent, state, said: &str| {
        let items = match said {
            "" => vec![],
            _ => vec![claude(said)],
        };
        sample(name, role, parent, state, items)
    };
    let (runs, import) = (Some("Remote runs cleanup"), Some("Order import rewrite"));
    let (checkout, upgrade) = ("Checkout bug batch", "Framework upgrade");
    let ask = |id: &str, tool: &str, input, asked| Need {
        id: id.into(),
        tool: tool.into(),
        input,
        asked,
    };
    let how_long = json!({"questions":[{"question":"How long should a run without an end time stay listed?",
        "options":[{"label":"6 hours"},{"label":"3 days"}]}]});
    let update = json!({"command":"dotnet ef database update --project Orders.Import"});
    let mut all = vec![
        sample(
            "Remote runs cleanup",
            Orchestrator,
            None,
            Idle,
            runs_cleanup(),
        )
        .in_repo("session-board")
        .having_used(9_820_000, 9_820_000)
        .remembering(&[
            (About::Decision, "A run without an end time counts as alive for three days, since builds on the build server can take that long."),
            (About::Wish, "Never merge before the person has looked at the pull request, also when it is small."),
            (About::Open, "Whether run files may be deleted by the board itself. The person wants to ask the team first."),
            (About::Decision, "The board only reads run files. The program that starts a run writes them."),
        ])
        .planning(runs_plan()),
        one(
            "96",
            Delivery,
            runs,
            Idle,
            "Run files are now read in one place.",
        )
        .on("session-board#96")
        .reporting("DONE", "Pull request 102 is merged")
        .with_pull("session-board/pull/102", PullState::Merged),
        sample("97", Delivery, runs, Waiting, end_time())
            .having_used(8_580_000, 8_580_000)
            .on("session-board#97")
            .at_step(
                3,
                &[
                    "Read how run files are listed",
                    "Keep runs without an end time",
                    "Add tests and run them",
                    "Settle how long they stay",
                    "Open the pull request",
                    "Watch the checks",
                    "Merge and clean up",
                ],
            )
            .needing(vec![ask("l1", "AskUserQuestion", how_long, waited(40))]),
        one("99", Delivery, runs, Working, "Running the tests.")
            .on("session-board#99")
            .at_step(
                2,
                &[
                    "Read the code",
                    "Retire dead runs",
                    "Run the tests",
                    "Open the pull request",
                ],
            ),
        one(
            "Where do run files get their end time?",
            Exploration,
            runs,
            Idle,
            "",
        )
        .reporting("DONE", "The program that starts the run writes it"),
        one(
            "Order import rewrite",
            Orchestrator,
            None,
            Idle,
            "#232 takes the CSV format.",
        )
        .in_repo("orders-api")
        .planning(import_plan()),
        one(
            "231",
            Delivery,
            import,
            Waiting,
            "The new table needs a migration.",
        )
        .on("orders-api#231")
        .needing(vec![ask("l2", "Bash", update, waited(5))]),
        one("232", Delivery, import, Working, "The CSV format is moved.")
            .on("orders-api#232")
            .at_step(
                2,
                &[
                    "Read the code",
                    "Move the format",
                    "Answer the review",
                    "Merge",
                    "Clean up",
                ],
            )
            .reporting("IN_REVIEW", "Pull request 88")
            .with_pull("orders-api/pull/88", PullState::Open),
        one(
            "Which formats use the old parser?",
            Exploration,
            import,
            Idle,
            "",
        )
        .reporting("DONE", "Four formats"),
        sample(checkout, Orchestrator, None, Idle, bug_batch())
            .in_repo("web-shop")
            .planning(bugs_plan()),
        one(
            upgrade,
            Orchestrator,
            None,
            Idle,
            "Two explorations compare upgrade paths.\n\nYou can paste this to the session that has the build scripts:\n\n> Another session is about to upgrade the framework in all three libraries. Leave `Directory.Build.props` as it is until its pull request is merged, or say so here if you are already changing it.\n\nI start when both have reported back.",
        )
        .in_repo("shared-libs")
        .having_used(41_050_000, 3_200_000)
        .planning(upgrade_plan()),
    ];
    for name in [
        "Which breaking changes affect us?",
        "Who depends on each library?",
    ] {
        all.push(one(name, Exploration, Some(upgrade), Working, ""));
    }
    // The same at any time of day, or a picture taken just after midnight has a line with the date.
    let today = chrono::Local::now().date_naive().and_hms_opt(14, 20, 0);
    let end = today.and_then(|t| t.and_local_timezone(chrono::Local).earliest());
    let end = end.map_or(0, |t| t.timestamp().unsigned_abs());
    for s in &mut all {
        s.items = dated(std::mem::take(&mut s.items), end);
    }
    all
}

fn runs_plan() -> Plan {
    let plan = json!({"title":"Remote runs that show the right state","items":[
        {"repo":"session-board","id":"96","title":"Read run files in one place","start":"now"},
        {"repo":"session-board","id":"97","title":"Keep runs without an end time","start":"later","after":["96"]},
        {"repo":"session-board","id":"99","title":"Retire dead remote runs","start":"later","after":["96"]},
        {"repo":"session-board","id":"98","title":"Fix wrong state in the remote badge","start":"later","after":["97"]},
        {"repo":"session-board","id":"101","title":"Document the run file format","start":"later","after":["98","99"]},
        {"repo":"session-board","id":"94","title":"Runs vanish after a restart","start":"skip","reason":"in #97's pull request"}]});
    going(&plan)
}

/// What has no issue gets a short name from the orchestrator instead of a number.
fn upgrade_plan() -> Plan {
    going(&json!({"title":"Move to the new framework","items":[
        {"repo":"shared-libs","id":"shared-base","title":"Upgrade the base library","start":"now"},
        {"repo":"shared-libs","id":"move-logging-to-new-api","title":"Move logging to the new interface, with the old one kept for a while","start":"later","after":["shared-base"]},
        {"repo":"shared-libs","id":"remove-shim","title":"Remove the shim","start":"later","after":["shared-base"]}]}))
}

fn import_plan() -> Plan {
    going(
        &json!({"title":"Move the order import off the old parser","items":[
        {"repo":"orders-api","id":"231","title":"Move the two formats that share a schema","start":"now"},
        {"repo":"orders-api","id":"232","title":"Move the CSV format","start":"now"},
        {"repo":"orders-api","id":"234","title":"Move the fixed-width format","start":"hold","reason":"no test file yet"},
        {"repo":"orders-api","id":"233","title":"Remove the old parser","start":"later","after":["231","232","234"]}]}),
    )
}

fn bugs_plan() -> Plan {
    let plan = json!({"title":"Open checkout bugs","items":[
        {"repo":"web-shop","id":"409","title":"Voucher disappears on reload","start":"now"},
        {"repo":"web-shop","id":"415","title":"Wrong total with two discounts","start":"now"},
        {"repo":"web-shop","id":"412","title":"Voucher error shows twice","start":"later","after":["409"],"proposed":true},
        {"repo":"web-shop","id":"418","title":"Gift card is charged twice","start":"hold","question":1},
        {"repo":"web-shop","id":"403","title":"Voucher gone after refresh","start":"skip","reason":"same as #409"}],
        "questions":["#418 touches the payment service, which is being replaced. Take it now, or wait?"]});
    Plan {
        gate: Some(Gate {
            since: waited(130),
            ..Plan::read(&plan)
                .ok()
                .and_then(|p| p.gate)
                .unwrap_or_default()
        }),
        ..Plan::read(&plan).expect("a plan")
    }
}

/// A plan that has got its go.
fn going(plan: &Value) -> Plan {
    let plan = Plan::read(plan).expect("a plan");
    Plan { gate: None, ..plan }
}

fn runs_cleanup() -> Vec<Item> {
    let mut v = vec![you("Clean up the remote runs issues. #101 last.")];
    for n in [94, 96, 97, 98, 99, 101] {
        let command = json!({"command":format!("gh issue view {n}")});
        v.extend(call("Bash", command, "Title and text"));
    }
    for file in [
        "dashboard/index.html",
        "hooks/lib.ts",
        "README.md",
        "server/serve.py",
    ] {
        v.extend(call("Read", json!({"file_path":file}), "What it says"));
    }
    v.extend([
        claude("Six issues, five to deliver. #94 is covered by #97, so it gets no session of its own."),
        between(
            "[hub] Automated report from session Where do run files get their end time?: DONE: The program that starts the run writes it\n\nThe program that starts the run writes it. The board never does, so #97 has to handle a missing end time.",
        ),
        between("[hub] Automated report from session 96: DONE: Pull request 102 is merged\n\nNo follow-ups."),
        claude("#99 is running its tests. #97 has a question for you, and #98 and #101 wait for it."),
    ]);
    v
}

fn end_time() -> Vec<Item> {
    let mut v = vec![];
    let edit = json!({"file_path":"dashboard/index.html","old_string":"a","new_string":"b"});
    v.extend(call("Edit", edit, ""));
    let edit = json!({"file_path":"dashboard/test_dashboard.py","old_string":"a","new_string":"b"});
    v.extend(call("Edit", edit, ""));
    v.extend(call(
        "Bash",
        json!({"command":"python -m unittest"}),
        "Ran 41 tests\n\nOK",
    ));
    v.push(claude(
        "Runs without an end time stay listed now, and the tests pass. One choice is yours before I open the pull request.",
    ));
    v
}

fn bug_batch() -> Vec<Item> {
    let mut v = vec![you("Take the open checkout bugs.")];
    v.extend(call(
        "Bash",
        json!({"command":"gh issue list --label checkout"}),
        "Five",
    ));
    for file in ["cart.ts", "voucher.ts", "total.ts"] {
        v.extend(call("Read", json!({"file_path":file}), "What it says"));
    }
    v.push(claude(
        "Five bugs, one of them a duplicate. I suggest taking #412 after #409, because both change the voucher code.",
    ));
    v.push(claude(
        "The plan is ready. Nothing starts until you say go.",
    ));
    v
}

/// Make the conversation end at this time. The person came back to it the day after they began.
fn dated(mut items: Vec<Item>, end: u64) -> Vec<Item> {
    const DAY: u64 = 24 * 3600;
    let mut at = end;
    let mut nights = 1;
    for (n, i) in items.iter_mut().enumerate().rev() {
        i.at = at;
        let before = match i.kind {
            Kind::User if nights > 0 => {
                nights -= 1;
                DAY
            }
            Kind::User | Kind::Report => 420,
            Kind::Result if n % 3 == 0 => 2 + n as u64 * 37 % 150,
            _ => 4,
        };
        at = at.saturating_sub(before);
    }
    items
}

/// This many minutes ago, in microseconds since 1970.
fn waited(minutes: u64) -> u64 {
    clock::now().saturating_sub(minutes * 60) * 1_000_000
}

fn sample(name: &str, role: Role, parent: Option<&str>, state: State, items: Vec<Item>) -> Sample {
    let items = dated(items, clock::now().saturating_sub(300));
    let session = Session {
        // The name does as id here.
        id: name.into(),
        name: name.into(),
        role,
        parent: parent.map(Into::into),
        folder: "C:\\Workspace\\webshop".into(),
        repos: vec![],
        runs_in: Place::ThisPc,
        setup: Setup {
            model: "sonnet".into(),
            mode: Mode::Manual,
        },
        for_sessions: None,
        deliveries_in: Default::default(),
        asks: Default::default(),
        items_in: Default::default(),
        actual: None,
        state,
        under_way: false,
        used: Used::default(),
        reported: None,
        pull: None,
        plan: None,
        item: None,
        steps: vec![],
        notes: vec![],
        fresh: false,
        earlier: vec![],
        questions: vec![],
        put_away: false,
        needs: vec![],
    };
    let writing = "";
    Sample {
        session,
        items,
        writing,
    }
}

impl Sample {
    fn in_repo(mut self, name: &str) -> Self {
        self.session.folder = format!("C:\\Workspace\\{name}").into();
        self
    }
    fn writing(self, writing: &'static str) -> Self {
        Self { writing, ..self }
    }
    fn reporting(mut self, kind: &str, summary: &str) -> Self {
        self.session.reported = Some(Reported {
            kind: kind.into(),
            summary: summary.into(),
            ..Reported::default()
        });
        self
    }
    fn with_pull(mut self, place: &str, state: PullState) -> Self {
        self.session.pull = Some(Pull {
            state: Some(state),
            ..Pull::new(format!("https://github.com/example/{place}"))
        });
        self
    }
    /// Waits for the person to decide on its pull request since this many minutes.
    fn reviewing(mut self, minutes: u64) -> Self {
        self.session.reported = Some(Reported {
            kind: "IN_REVIEW".into(),
            summary: "Answers for up to 500 articles at once, ready to merge".into(),
            details: "Merge it now, or wait until the peak is over? It changes the answer that the old endpoint \
                      gives, and I recommend now. https://github.com/example/stock/pull/97"
                .into(),
            at: waited(minutes) / 1_000_000,
            seen: false,
        });
        self.session.pull = Some(Pull {
            url: "https://github.com/example/stock/pull/97".into(),
            state: Some(PullState::Open),
            review: Some(Review::Approved),
        });
        self
    }
    /// In millionths of a dollar.
    fn having_used(mut self, total: u64, that_day: u64) -> Self {
        let day = today();
        self.session.used = Used {
            total,
            day,
            that_day,
        };
        self
    }

    fn with_something_under_way(mut self) -> Self {
        self.session.under_way = true;
        self
    }
    fn on(mut self, item: &str) -> Self {
        self.session.item = Some(item.into());
        self
    }
    /// `done` steps, then the one that it is at.
    fn at_step(mut self, done: usize, steps: &[&str]) -> Self {
        let one = |(i, text): (usize, &&str)| Step {
            text: (*text).into(),
            state: match i {
                _ if i < done => Progress::Done,
                _ if i == done => Progress::Now,
                _ => Progress::Todo,
            },
        };
        self.session.steps = steps.iter().enumerate().map(one).collect();
        self
    }
    /// Notes from the 29th and 30th, and two conversations before that.
    fn remembering(mut self, notes: &[(About, &str)]) -> Self {
        let day = |d: u32, hour| {
            let at = chrono::Local.with_ymd_and_hms(2026, 12, d, hour, 20, 0);
            at.earliest().map_or(0, |t| t.timestamp().unsigned_abs())
        };
        let one = |(i, (about, text)): (usize, &(About, &str))| Note {
            n: i as u32 + 1,
            about: *about,
            text: (*text).into(),
            at: day(29 + i as u32 % 2, 12),
        };
        self.session.notes = notes.iter().enumerate().map(one).collect();
        let earlier = |n, from, to| Earlier { n, from, to };
        self.session.earlier = vec![
            earlier(1, day(14, 9), day(22, 16)),
            earlier(2, day(23, 9), day(23, 15)),
        ];
        self
    }
    fn asking(mut self, question: Question) -> Self {
        self.session.questions.push(question);
        self
    }
    fn planning(mut self, plan: Plan) -> Self {
        self.session.plan = Some(plan);
        self
    }
    fn needing(mut self, needs: Vec<Need>) -> Self {
        self.session.needs = needs;
        self
    }
}

/// What a search of the earlier conversations came to.
pub fn found() -> search::Found {
    let hit = |which, kind, day, text: &str| Hit {
        which,
        item: 0,
        kind,
        at: chrono::Local
            .with_ymd_and_hms(2026, 12, day, 10, 5, 0)
            .earliest()
            .map_or(0, |t| t.timestamp().unsigned_abs()),
        text: text.into(),
    };
    search::Found {
        hits: vec![
            hit(
                2,
                Kind::Assistant,
                23,
                "The board counts a run without an end time as alive for three days. After that it is shown as gone.",
            ),
            hit(
                1,
                Kind::User,
                16,
                "Some runs never get an end time, since the build server kills them.",
            ),
        ],
        all: 2,
    }
}

fn you(text: &str) -> Item {
    Item::new(Kind::User, "", text)
}
fn claude(text: &str) -> Item {
    Item::new(Kind::Assistant, "", text)
}
fn between(text: &str) -> Item {
    Item::new(Kind::Report, "", text)
}
fn note(text: &str) -> Item {
    Item::new(Kind::Note, "", text)
}

/// A tool call and what it returned.
fn call(tool: &str, input: Value, output: &str) -> [Item; 2] {
    called(tool, input, "", output)
}
fn failed(tool: &str, input: Value, output: &str) -> [Item; 2] {
    called(tool, input, "failed", output)
}
fn called(tool: &str, input: Value, title: &str, output: &str) -> [Item; 2] {
    let text = describe_tool(tool, &input);
    // The same input twice in one conversation would need another id. No sample does that.
    let tool_id = format!("{tool} {text}");
    let tie = |i: Item| Item {
        tool_id: tool_id.clone(),
        ..i
    };
    [
        tie(Item::new(Kind::Tool, tool, text)),
        tie(Item::new(Kind::Result, title, output)),
    ]
}

fn old_endpoint() -> Question {
    let choice = |label: &str, leads_to: &str| question::Choice {
        label: label.into(),
        leads_to: leads_to.into(),
    };
    Question {
        id: "old-endpoint".into(),
        name: "old-endpoint".into(),
        text: "When can the old endpoint for one article go away? Two things still call it:\n\n\
               1. **The till app** reads `GET /stock/{id}` at every scan.\n\
               2. **The nightly export** does so once per article, and is *easy to change*."
            .into(),
        choices: vec![
            choice(
                "With this release",
                "The till app has to be updated the same day, or `/stock/{id}` gives it 404.",
            ),
            choice(
                "After the summer",
                "Both have to be kept working until then.",
            ),
        ],
        recommend: 2,
        why: "The till app is only updated twice a year.".into(),
        since: waited(20),
    }
}

fn question() -> Need {
    Need {
        id: "q1".into(),
        tool: "AskUserQuestion".into(),
        input: json!({"questions":[
            {"question":"Should a gift card be able to pay for shipping?","header":"Shipping","multiSelect":false,"options":[
                {"label":"Yes, the whole order","description":"The simplest for the customer. The accounting export needs one more row."},
                {"label":"No, only the goods","description":"As today. The customer pays the shipping with a card."}]},
            {"question":"Which receipts should show the remaining balance?","header":"Receipts","multiSelect":true,"options":[
                {"label":"Email","description":""},
                {"label":"Printed in store","description":"Needs a new template on the printers"},
                {"label":"My pages","description":""}]}]}),
        asked: waited(50),
    }
}

fn permission() -> Need {
    Need {
        id: "p1".into(),
        tool: "PowerShell".into(),
        input: json!({"command":"dotnet ef migrations add GiftCardBalance --project src/Checkout.Data --startup-project src/Checkout.Api --output-dir Migrations/2026 ; if ($LASTEXITCODE -eq 0) { dotnet ef database update --project src/Checkout.Data --startup-project src/Checkout.Api }",
            "description":"Add the migration and update the local database"}),
        asked: waited(95),
    }
}

fn checkout_plan() -> Plan {
    let plan = json!({"title":"Checkout 3.2","items":[
        {"repo":"webshop","id":"1412","title":"Pay with gift cards","start":"now"},
        {"repo":"webshop","id":"1415","title":"Wrong VAT when a campaign has several rates","start":"now"},
        {"repo":"webshop","id":"1419","title":"The cart takes four seconds to open","start":"later","after":["1415"],"proposed":true},
        {"repo":"webshop","id":"1423","title":"Remember the chosen store","start":"later","after":["1412"]},
        {"repo":"webshop","id":"1426","title":"Show the store on the receipt","start":"now"}]});
    Plan::read(&plan).expect("a plan")
}

fn plan() -> Plan {
    let mut plan = Plan::read(&json!({"title":"Stock service, what is left before the peak","items":[
        {"repo":"stock","id":"88","title":"Retry the queue when the warehouse doesn't answer","start":"now"},
        {"repo":"stock","id":"91","title":"Answer for many articles at once","start":"now"},
        {"repo":"stock","id":"93","title":"Remove the old endpoint","start":"later","after":["91"],"proposed":true},
        {"repo":"stock","id":"95","title":"Keep reservations when an order is changed","start":"hold","question":1},
        {"repo":"stock","id":"96","title":"Update the packages","start":"skip","reason":"another team does it"}],
        "questions":["How long should a reservation be kept when an order is changed?"]}))
    .expect("a plan");
    if let Some(gate) = &mut plan.gate {
        gate.since = waited(7);
    }
    plan
}

fn change() -> Need {
    Need {
        id: "p2".into(),
        tool: "Edit".into(),
        input: json!({"file_path":"C:\\Workspace\\webshop\\src\\Checkout.Api\\Payments.cs",
            "old_string":"var due = order.Total;",
            "new_string":"var due = order.Total - giftCard.Balance;\nif (due < 0) due = 0;"}),
        asked: waited(49),
    }
}

fn checkout() -> Vec<Item> {
    let mut v = vec![
        you(
            "Plan what is left in the milestone \"Checkout 3.2\" and get going.\n\nGift cards first. Don't touch the payment provider's code, it's being replaced.",
        ),
        claude(
            "I'll read the milestone and look at how the code is laid out before I suggest an order.",
        ),
    ];
    v.extend(call(
        "Bash",
        json!({"command":"gh api 'repos/example/webshop/issues?milestone=7&state=open' --jq '.[] | \"#\\(.number) \\(.title)\"'"}),
        "#1412 Pay with gift cards\n#1415 Wrong VAT when a campaign has several rates\n#1419 The cart takes four seconds to open\n#1423 Remember the chosen store",
    ));
    v.extend(call(
        "Read",
        json!({"file_path":"C:\\Workspace\\webshop\\docs\\architecture.md"}),
        "# Architecture\n\nThe checkout is a service of its own.",
    ));
    v.extend([
        claude(
            r#"## The plan

Four issues are left. Two can start now, and the last one waits for the first.

| Issue | What | Starts | Waits for |
| --- | --- | --- | --- |
| **#1412** | Pay with gift cards | now | |
| **#1415** | Wrong VAT when a campaign has several rates | now | |
| **#1419** | The cart takes four seconds to open | after an exploration, since nobody knows why it's slow | |
| **#1423** | Remember the chosen store | later | #1412, both change `CartSession.cs` |

1. I start deliveries for #1412 and #1415.
2. At the same time an exploration measures the cart:
   - where the time goes
   - whether it is the same in production
3. When #1412 is merged, #1423 starts.

> The payment provider's code stays as it is. #1412 only calls it through `IPaymentGateway`.

Shall I go ahead?"#,
        ),
        you("yes"),
    ]);
    v.extend(call(
        "mcp__hub__start_session",
        json!({"name":"1412-gift-cards","role":"delivery","brief":"Deliver issue #1412, Pay with gift cards.\n\nRead the issue first. Reach the payment provider only through IPaymentGateway."}),
        "Started 1412-gift-cards. Its report will arrive as a message, so end your turn instead of waiting.",
    ));
    v.extend(call(
        "mcp__hub__start_session",
        json!({"name":"1415-vat","role":"delivery","brief":"Deliver issue #1415, Wrong VAT when a campaign has several rates."}),
        "Started 1415-vat. Its report will arrive as a message, so end your turn instead of waiting.",
    ));
    v.extend(call(
        "mcp__hub__start_session",
        json!({"name":"why-slow-cart","role":"exploration","brief":"Find out why the cart takes four seconds to open. Change nothing."}),
        "Started why-slow-cart. Its report will arrive as a message, so end your turn instead of waiting.",
    ));
    v.extend([
        claude("All three are running. I'll tell you when there is something to decide."),
        between(
            "[hub] Automated report from session why-slow-cart: DONE: The cart asks for stock once per row\n\nEach row makes a call of its own to the stock service, 38 in a normal cart, one after another. Measured with 40 rows: **4,120 ms**, of which 3,890 ms is waiting for stock.\n\nThe service already has `POST /stock/batch`, which answers the same in 110 ms. Suggested fix: use it in `CartViewBuilder`.",
        ),
        claude(
            "The exploration is done: the cart asks the stock service **once per row**, one after another. With one call for the whole cart it should go from 4.1 to about 0.3 seconds. I'm adding that as the fix for #1419.",
        ),
        you("Good. For the VAT: round per row, not per order.\n\nAnd the gift cards mustn't touch the campaign code."),
    ]);
    v.extend(call(
        "mcp__hub__message_session",
        json!({"name":"1415-vat","quote":"For the VAT: round per row, not per order.","text":"This settles your open question. Add a test for an order with both rates."}),
        "Sent.",
    ));
    v.extend(call(
        "mcp__hub__message_session",
        json!({"name":"1412-gift-cards","quote":"the gift cards mustn't touch the campaign code"}),
        "Sent.",
    ));
    v.extend([
        claude("Passed both on to the deliveries they concern."),
        between(
            "[hub] Automated report from session 1412-gift-cards: QUESTION: Can a gift card pay for shipping?\n\nThe issue doesn't say. The accounting export has one row per kind of payment, so it matters before I write the migration.",
        ),
        claude("The gift card delivery needs two answers from you before it can go on."),
    ]);
    v
}

fn gift_cards() -> Vec<Item> {
    let mut v = vec![
        between(
            "[hub] Brief from the orchestrator checkout:\n\nDeliver issue #1412, Pay with gift cards.\n\nRead the issue first. Reach the payment provider only through `IPaymentGateway`.",
        ),
        claude("I'll start with the issue and the code around payments."),
    ];
    v.extend(failed(
        "Bash",
        json!({"command":"dotnet test tests/Checkout.Tests --filter GiftCard"}),
        "error MSB1009: Project file does not exist.\nSwitch: tests/Checkout.Tests",
    ));
    v.extend(call(
        "Bash",
        json!({"command":"dotnet test test/Checkout.UnitTests --logger 'console;verbosity=detailed'"}),
        &test_run(400),
    ));
    let [edit, edited] = call(
        "Edit",
        json!({"file_path":"C:\\Workspace\\webshop\\src\\Checkout\\Payments\\PaymentSplitter.cs",
            "old_string":"var rest = order.Total;\nreturn [new CardPayment(rest)];",
            "new_string":"var fromCard = Math.Min(card.Balance, order.Total);\nvar rest = order.Total - fromCard;\nreturn rest > 0\n    ? [new GiftCardPayment(card.Id, fromCard), new CardPayment(rest)]\n    : [new GiftCardPayment(card.Id, fromCard)];"}),
        "The file has been updated.",
    );
    v.extend([
        edit,
        note("You allowed Edit"),
        edited,
        claude(
            r#"The split works. This is the core of it:

```csharp
public IReadOnlyList<Payment> Split(Order order, GiftCard? card)
{
    if (card is null || card.Balance == 0)
        return [new CardPayment(order.Total)];

    var fromCard = Math.Min(card.Balance, order.Total); // never more than the order
    var rest = order.Total - fromCard;
    return rest > 0
        ? [new GiftCardPayment(card.Id, fromCard), new CardPayment(rest)]
        : [new GiftCardPayment(card.Id, fromCard)];
}
```

To try it yourself:

```powershell
cd C:\Workspace\webshop
$env:GIFT_CARDS = "on"
dotnet run --project src/Checkout.Api
```

The database needs a column for the balance, so I'm adding a migration."#,
        ),
    ]);
    v
}

/// What a test run prints, which is the usual long output.
fn test_run(tests: usize) -> String {
    let mut s = String::from("Starting test execution, please wait...\n");
    for i in 1..=tests {
        let ms = i * 7 % 90;
        s += &format!(
            "  Passed Checkout.UnitTests.Payments.PaymentSplitterTests.Splits_the_order(case: {i}) [{ms} ms]\n"
        );
    }
    s + &format!(
        "\nTest Run Successful.\nTotal tests: {tests}\n     Passed: {tests}\n Total time: 8.2 Seconds"
    )
}

fn vat() -> Vec<Item> {
    let mut v = vec![between(
        "[hub] Brief from the orchestrator checkout:\n\nDeliver issue #1415, Wrong VAT when a campaign has several rates.",
    )];
    v.extend(call(
        "Grep",
        json!({"pattern":"VatRate","path":"src"}),
        "src/Checkout/Campaigns/CampaignPrice.cs\nsrc/Checkout/Orders/OrderRow.cs\nsrc/Checkout.Data/Migrations/2024/20240611093042_VatRatePerRowInsteadOfPerOrderBecauseCampaignsCanMixGoodsWithDifferentRates.Designer.cs",
    ));
    v.extend([
        // Numbers and paths without a place to break the line.
        claude("The rounding is done per order and not per row. With enough decimals the difference shows: **0.1428571428571428571428571428571428571428571428571428571428571428571428571428571428571428571428571428571428571428571428571428571428571428571428571428**."),
        claude("The old migration has a name that is hard to fit anywhere: `src/Checkout.Data/Migrations/2024/20240611093042_VatRatePerRowInsteadOfPerOrderBecauseCampaignsCanMixGoodsWithDifferentRates.Designer.cs`"),
    ]);
    v.push(between(&hub_core::passed::wrap(
        "Good. For the VAT: round per row, not per order.\n\nAnd the gift cards mustn't touch the campaign code.",
        "checkout",
        3,
        0,
        &format!(
            "{}\n\nFor the VAT: round per row, not per order.\n\n[hub] Message from the orchestrator checkout:\n\nThis settles your open question. Add a test for an order with both rates.",
            hub_core::passed::PART
        ),
    )));
    v.push(Item {
        tool_id: "running".into(),
        ..Item::new(Kind::Tool, "Bash", "dotnet build -warnaserror")
    });
    v
}

fn slow_cart() -> Vec<Item> {
    let mut v = vec![between(
        "[hub] Brief from the orchestrator checkout:\n\nFind out why the cart takes four seconds to open. Change nothing.",
    )];
    v.extend(call(
        "mcp__hub__report",
        json!({"kind":"DONE","summary":"The cart asks for stock once per row","details":"Each row makes a call of its own."}),
        "Delivered to the orchestrator.",
    ));
    v.push(claude("I've reported what I found. Nothing was changed."));
    v
}

fn stock_service() -> Vec<Item> {
    vec![
        you("Make the stock updates survive that the queue is down."),
        claude(
            r#"There are two ways:

- **Retry in memory.** Small, but what waits is lost on a restart.
- **An outbox table.** The update and the message are saved together, and a job sends them:

  ```sql
  create table outbox (
      id         bigint generated always as identity primary key,
      created_at timestamptz not null default now(),
      payload    jsonb       not null,
      sent_at    timestamptz
  );
  ```

I suggest the outbox, since the stock figures must not drift. [The pattern is described here](https://microservices.io/patterns/data/transactional-outbox.html)."#,
        ),
        you("Outbox. Go."),
        between(
            "[hub] Automated report from session 88-retry-queue: PR: Pull request 91 is open and its checks are green\n\nhttps://github.com/example/stock-service/pull/91",
        ),
        claude("Pull request 91 is ready. I'm reading it through before I merge it."),
    ]
}

/// The person's own skills among some of Claude Code's.
pub fn commands() -> Vec<Command> {
    let all = [
        (
            "gh-orchestrate-delivery",
            "[adopt | milestone, label or issue numbers]",
            "Plan the delivery of GitHub issues and start a session for each, two at a time unless told otherwise",
        ),
        (
            "gh-deliver-issue",
            "<issue>",
            "Deliver one GitHub issue from branch to merged pull request",
        ),
        (
            "orchestrate-delivery",
            "[adopt | work items]",
            "The same for work items in Azure DevOps",
        ),
        (
            "explore",
            "<question>",
            "Find something out without changing anything",
        ),
        ("log-session", "", "Write down what this session did"),
        (
            "compact",
            "[instructions]",
            "Free up context by summarizing the conversation so far",
        ),
        ("context", "", "Show what takes up the context"),
        (
            "code-review",
            "[low|medium|high] [target]",
            "Review the current changes for bugs",
        ),
        (
            "security-review",
            "",
            "Complete a security review of the pending changes on the current branch",
        ),
        ("simplify", "", "Clean up the changed code"),
        ("init", "", "Write a CLAUDE.md for this folder"),
        ("usage", "", "Show how much of the plan is used"),
    ];
    let command = |(name, hint, about): (&str, &str, &str)| Command {
        name: name.into(),
        hint: hint.into(),
        about: about.into(),
        aliases: vec![],
    };
    all.map(command).into()
}

/// Long enough to scroll up in while it is written.
const REVIEW: &str = r#"## What I found in pull request 91

The outbox does what it should. A stock update and its message are saved in one transaction, so neither can be lost without the other. I read it with three questions in mind.

### Can a message be sent twice?

Yes, if the job stops between sending and setting `sent_at`. That is how an outbox works, and the receiver already ignores a message it has seen:

```csharp
if (await seen.ContainsAsync(message.Id, ct))
    return;
```

### Can messages arrive in the wrong order?

Not for one article. The job takes the rows in the order of `id`, and only one job runs at a time:

1. It takes a lock in the database.
2. It reads at most 100 rows.
3. It sends them and marks each one.

### What happens when the queue is down for long?

The table grows, and nothing else. With today's traffic an hour gives about 12,000 rows, which is little.

| Queue down | Rows waiting | Time to catch up |
| --- | --- | --- |
| 10 minutes | 2,000 | 4 seconds |
| 1 hour | 12,000 | 24 seconds |
| 1 day | 290,000 | 10 minutes |

Two things should be better before I merge:

- **Old rows are never removed.** A job that deletes sent rows after a week is enough.
- **Nobody notices when it stops.** An alarm on the age of the oldest row would have caught the last incident.

I'm sending both back to the delivery."#;

fn retry_queue() -> Vec<Item> {
    vec![
        between(
            "[hub] Brief from the orchestrator stock-service:\n\nDeliver issue #88 with an outbox table.",
        ),
        between(CUT_OFF),
        claude("Pull request 91 is open and its checks are green."),
        Item::new(
            Kind::Error,
            "Claude stopped",
            "exit code: 1\nAPI Error: Connection error.",
        ),
    ]
}

fn translations() -> Vec<Item> {
    vec![
        you("Översätt hjälptexterna i kassan till svenska. Behåll tonen: kort och vänlig."),
        claude(
            "Här är de tre första:\n\n1. *Your card was declined* → **Kortet nekades. Prova ett annat kort.**\n2. *Out of stock* → **Slut i lager just nu**\n3. *Something went wrong* → **Något gick fel. Försök igen om en stund.**\n\nSka resten ha samma ton?",
        ),
    ]
}

/// In color where they are emojis, and as plain signs where they are signs.
fn emojis() -> Vec<Item> {
    vec![
        you("Everything is green 😄🎉 Merge it 👍🏽"),
        claude(
            "Merged 🚀\n\n- One sign: 😀 🙂 🐛 🔥 ✅ ❌ ⚠️ ❤️ ✔️\n- Joined: 👩🏽‍💻 👨‍👩‍👧 🏳️‍🌈 🇸🇪 1️⃣\n- Not emojis: ✓ ✔ ✗ ▶ ▾ → ↓ ★ ☐ © 1 #\n\n**Bold 😄** and `code 😄`\n\n```\ntest result: ✅ 12 passed ✓\n```",
        ),
    ]
}

/// The person's own Markdown, and what isn't meant as Markdown.
fn typed() -> Vec<Item> {
    vec![
        you(
            "Also this happened:\n```\n   Compiling slint v1.19.1\nerror[E0432]: unresolved import `crate::needs::asked_by`\n --> C:\\Workspace\\session-hub\\crates\\app\\modules\\own\\clock\\hears.rs:4:25\n  |\n4 | use crate::needs::{Ask, asked_by};\n  |                         ^^^^^^^^ no `asked_by` in `needs`\n\nThat didn't build. Trying again without your modules in crates\\app\\modules\\own.\n```",
        ),
        claude("`asked_by` has moved. I'm mending it."),
        you(
            "## Two things\n\n1. **Mend** `hears.rs`\n3. Then *look at* [the docs](https://example.com):\n   - all of them\n\n> It has moved.\n\n```rust\nuse hub_core::asked::Ask;\n```\n\n| File | State |\n|---|---|\n| `hears.rs` | broken |",
        ),
        claude("Done."),
        you(
            "Look in C:\\Workspace\\.claude for <config> & co.\n    It is src/*.rs, not docs/*.md\n---\nOk?",
        ),
        you("```\ncargo test\n```"),
        you("Yes, *go*"),
    ]
}

/// Turns of six items each, with the kinds in about the amounts of a real conversation.
fn long(items: usize) -> Vec<Item> {
    let mut v = Vec::with_capacity(items + 5);
    for turn in 1.. {
        if v.len() >= items {
            break;
        }
        let file = format!("src/part{}/file{turn}.rs", turn % 12);
        v.push(you(&format!("Go on with part {turn}.")));
        v.extend(call(
            "Read",
            json!({"file_path":file}),
            &format!("pub fn part_{turn}() -> usize {{\n    {turn}\n}}\n").repeat(1 + turn % 9),
        ));
        v.extend(call(
            "Bash",
            json!({"command":format!("cargo test part_{turn}")}),
            "test result: ok. 1 passed; 0 failed",
        ));
        v.push(claude(&format!(
            "Part {turn} is done, and `{file}` has a test.\n\n- It returns **{turn}**\n- The next one is {}\n\n```rust\nassert_eq!(part_{turn}(), {turn});\n```",
            turn + 1
        )));
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_fit_together() {
        for all in [samples(), layout()] {
            fit_together(&all);
        }
        assert!(samples().iter().any(|s| s.items.len() >= LONG));
    }

    fn fit_together(all: &[Sample]) {
        let is_orchestrator = |id: &str| {
            all.iter()
                .any(|s| s.session.id == id && s.session.role == Role::Orchestrator)
        };
        for s in all {
            let (name, needs) = (&s.session.name, &s.session.needs);
            let parent = s.session.parent.as_deref();
            assert_eq!(
                parent.is_none(),
                s.session.role == Role::Orchestrator,
                "{name}"
            );
            assert!(parent.is_none_or(is_orchestrator), "{name}");
            assert_eq!(
                !needs.is_empty(),
                s.session.state == State::Waiting,
                "{name}"
            );
        }
    }

    #[test]
    fn every_result_has_its_call() {
        for s in samples() {
            let calls: std::collections::HashSet<_> = s
                .items
                .iter()
                .filter(|i| i.kind == Kind::Tool)
                .map(|i| &i.tool_id)
                .collect();
            for r in s.items.iter().filter(|i| i.kind == Kind::Result) {
                assert!(
                    calls.contains(&r.tool_id),
                    "{}: {}",
                    s.session.name,
                    r.tool_id
                );
            }
        }
    }
}
