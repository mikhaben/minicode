use std::cell::RefCell;
use std::ops::Range;
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AppContext, AsyncApp, Context, Entity, Focusable, IntoElement, ParentElement, Render, Styled,
    Window, div,
};
use minicode_connection::machines::{MachineId, Machines};
use minicode_launch::window_options;
use minicode_native::composer::Composer;
use minicode_native::machine::Machine;
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};
use minicode_ui::FieldColors;
use minicode_ui::field;

const TITLE: &str = "minicode-linux-ime";
const DEADLINE: Duration = Duration::from_secs(20);
const COMMAND_SECONDS: &str = "10";
const POLL: Duration = Duration::from_millis(100);
const YOU: &str = "\u{4f60}";

struct Host {
    composer: Entity<Composer>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.composer.clone())
    }
}

#[derive(Debug, PartialEq)]
struct Typed {
    text: String,
    marked: Option<Range<usize>>,
}

fn typed(composer: &Entity<Composer>, cx: &mut AsyncApp) -> Typed {
    composer.read_with(cx, |composer, cx| {
        let field = composer.field().read(cx);
        Typed {
            text: field.text().to_owned(),
            marked: field.marked_range(),
        }
    })
}

async fn run(program: &str, args: &[&str], cx: &mut AsyncApp) -> Result<String, String> {
    let line = format!("{program} {}", args.join(" "));
    let program = program.to_owned();
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    let output = cx
        .background_executor()
        .spawn(async move {
            Command::new("timeout")
                .arg(COMMAND_SECONDS)
                .arg(program)
                .args(args)
                .output()
        })
        .await
        .map_err(|error| format!("cannot run {line}: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{line} exited with {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

async fn until(
    composer: &Entity<Composer>,
    expected: &Typed,
    what: &str,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let start = Instant::now();
    loop {
        let actual = typed(composer, cx);
        if actual == *expected {
            return Ok(());
        }
        if start.elapsed() > DEADLINE {
            return Err(format!(
                "no {what} within {} s: expected {expected:?}, the composer holds {actual:?}",
                DEADLINE.as_secs()
            ));
        }
        cx.background_executor().timer(POLL).await;
    }
}

async fn poll(
    what: &str,
    cx: &mut AsyncApp,
    mut check: impl AsyncFnMut(&mut AsyncApp) -> Result<bool, String>,
) -> Result<(), String> {
    let start = Instant::now();
    while !check(cx).await? {
        if start.elapsed() > DEADLINE {
            return Err(format!("no {what} within {} s", DEADLINE.as_secs()));
        }
        cx.background_executor().timer(POLL).await;
    }
    eprintln!("linux-ime: {what}");
    Ok(())
}

async fn compose(composer: Entity<Composer>, cx: &mut AsyncApp) -> Result<(), String> {
    let mut window = String::new();
    poll(
        &format!("window named {TITLE} on the display"),
        cx,
        async |cx| {
            let found = run("xdotool", &["search", "--name", TITLE], cx).await;
            window = found
                .unwrap_or_default()
                .lines()
                .next()
                .unwrap_or_default()
                .to_owned();
            Ok(!window.is_empty())
        },
    )
    .await?;
    run("xdotool", &["windowfocus", &window], cx).await?;
    poll("input focus on the window", cx, async |cx| {
        Ok(run("xdotool", &["getwindowfocus"], cx).await? == window)
    })
    .await?;
    run("xdotool", &["key", "ctrl+space"], cx).await?;
    poll(
        "active fcitx5 input method after its trigger key",
        cx,
        async |cx| Ok(run("fcitx5-remote", &[], cx).await? == "2"),
    )
    .await?;
    run("xdotool", &["type", "--delay", "100", "ni"], cx).await?;
    let preedit = Typed {
        text: "ni".to_owned(),
        marked: Some(0..2),
    };
    until(&composer, &preedit, "pinyin preedit", cx).await?;
    eprintln!("linux-ime: preedit {preedit:?}");
    run("xdotool", &["key", "space"], cx).await?;
    let committed = Typed {
        text: YOU.to_owned(),
        marked: None,
    };
    until(&composer, &committed, "committed candidate", cx).await?;
    eprintln!("linux-ime: committed {committed:?}");
    Ok(())
}

#[test]
#[ignore = "desktop/scripts/docker/linux-runtime.sh runs it under Xvfb with fcitx5 on a private session bus"]
fn fcitx5_pinyin_preedits_ni_and_commits_you_into_the_composer() {
    let display = std::env::var("DISPLAY").ok();
    let check = std::env::var("MINICODE_RUNTIME_CHECK_DISPLAY").ok();
    assert!(
        display.is_some() && display == check,
        "refusing to type into a display: DISPLAY is {display:?}, and only linux-runtime.sh's Xvfb, named by MINICODE_RUNTIME_CHECK_DISPLAY ({check:?}), may be used"
    );
    let outcome: Rc<RefCell<Option<Result<(), String>>>> = Rc::default();
    let reported = outcome.clone();
    gpui_platform::application().run(move |cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        field::bind_keys(cx);
        cx.set_global(FieldColors::minicode(&theme));
        cx.set_global(theme);
        let runtime = minicode_connection::runtime().expect("the connection runtime");
        let machines = cx.new(|_| {
            Machines::new(
                runtime.handle().clone(),
                minicode_native::app::client_options(),
            )
        });
        let machine = Machine {
            machines,
            id: MachineId::local(),
        };
        let composer = cx.new(|cx| Composer::new(None, false, machine, cx));
        let root = composer.clone();
        let opened = cx.open_window(
            window_options(TITLE, true, true, None, cx),
            move |window, cx| {
                window.focus(&root.focus_handle(cx), cx);
                cx.new(|_| Host { composer: root })
            },
        );
        if let Err(error) = opened {
            *reported.borrow_mut() =
                Some(Err(format!("cannot open the {TITLE} window: {error:#}")));
            cx.quit();
            return;
        }
        cx.spawn(async move |cx| {
            let result = compose(composer, cx).await;
            *reported.borrow_mut() = Some(result);
            cx.update(|cx| cx.quit());
        })
        .detach();
    });
    let outcome = outcome.borrow_mut().take();
    assert_eq!(outcome, Some(Ok(())));
}
