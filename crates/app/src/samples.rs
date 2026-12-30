//! Made-up conversations for looking at the window without Claude Code. `session-hub --samples` shows them.
use hub_core::account::{Account, Limit, Window};
use hub_core::commands::Command;
use hub_core::conversation::{Item, Kind, describe_tool};
use hub_core::plan::Plan;
use hub_core::session::{Mode, Need, Reported, Role, Session, Setup, State};
use serde_json::{Value, json};

pub struct Sample {
    pub session: Session,
    pub items: Vec<Item>,
    /// What Claude is writing just now.
    pub writing: &'static str,
}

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

/// Items in the long conversation, which shows whether the window stays quick.
const LONG: usize = 40_000;

pub fn samples() -> Vec<Sample> {
    use Role::*;
    use State::*;
    vec![
        sample("checkout", Orchestrator, None, Waiting, checkout())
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
        sample("1415-vat", Delivery, Some("checkout"), Working, vat()).on("webshop#1415"),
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
            "Översätt hjälptexter",
            Orchestrator,
            None,
            Terminal,
            translations(),
        ),
        sample("long-conversation", Orchestrator, None, Idle, long(LONG)),
        sample("just-started", Orchestrator, None, Stopped, vec![]),
    ]
}

fn sample(name: &str, role: Role, parent: Option<&str>, state: State, items: Vec<Item>) -> Sample {
    let session = Session {
        // The name does as id here.
        id: name.into(),
        name: name.into(),
        role,
        parent: parent.map(Into::into),
        folder: "C:\\Workspace\\webshop".into(),
        repos: vec![],
        setup: Setup {
            model: "sonnet".into(),
            mode: Mode::Manual,
        },
        for_sessions: None,
        actual: None,
        state,
        reported: None,
        plan: None,
        item: None,
        steps: vec![],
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
    fn writing(self, writing: &'static str) -> Self {
        Self { writing, ..self }
    }
    fn reporting(mut self, kind: &str, summary: &str) -> Self {
        self.session.reported = Some(Reported {
            kind: kind.into(),
            summary: summary.into(),
        });
        self
    }
    fn on(mut self, item: &str) -> Self {
        self.session.item = Some(item.into());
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
        asked: 2,
    }
}

fn permission() -> Need {
    Need {
        id: "p1".into(),
        tool: "PowerShell".into(),
        input: json!({"command":"dotnet ef migrations add GiftCardBalance --project src/Checkout.Data --startup-project src/Checkout.Api --output-dir Migrations/2026 ; if ($LASTEXITCODE -eq 0) { dotnet ef database update --project src/Checkout.Data --startup-project src/Checkout.Api }",
            "description":"Add the migration and update the local database"}),
        asked: 1,
    }
}

fn checkout_plan() -> Plan {
    let plan = json!({"title":"Checkout 3.2","items":[
        {"repo":"webshop","id":"1412","title":"Pay with gift cards","start":"now"},
        {"repo":"webshop","id":"1415","title":"Wrong VAT when a campaign has several rates","start":"now"},
        {"repo":"webshop","id":"1419","title":"The cart takes four seconds to open","start":"later","after":["1415"],"proposed":true},
        {"repo":"webshop","id":"1423","title":"Remember the chosen store","start":"later","after":["1412"]}]});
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
        gate.since = 4;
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
        asked: 3,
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
        let all = samples();
        let is_orchestrator = |id: &str| {
            all.iter()
                .any(|s| s.session.id == id && s.session.role == Role::Orchestrator)
        };
        for s in &all {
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
        assert!(all.iter().any(|s| s.items.len() >= LONG));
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
