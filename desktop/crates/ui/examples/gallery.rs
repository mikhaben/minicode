use std::path::PathBuf;
use std::process::ExitCode;

use gpui::{
    AnyView, App, AppContext, Bounds, Context, Entity, IntoElement, ParentElement, Render, Styled,
    Window, WindowBounds, WindowOptions, div, px, size,
};
use minicode_platform::screenshot::COMPOSITE_DELAY;
use std::rc::Rc;

use minicode_markdown::Document;
use minicode_theme::{DEFAULT_APPEARANCE, MiniMode, Theme, derive_theme, minibot_tokens};
use minicode_ui::field::{self, Field, FieldColors, FieldKind};
use minicode_ui::markdown::{Markdown, MarkdownLook};
use minicode_ui::menu::{self, ActionMenu, MenuEntry, MenuItem};
use minicode_ui::notice::{NoticeRow, NoticeShell, NoticeStack, NoticeTone};
use minicode_ui::popover::{Align, Anchor, AnchorSlot, Popover, PopoverOptions};
use minicode_ui::screenshot;
use minicode_ui::type_scale::{PX_12_5, PX_13, TypeScaled};
use minicode_ui::{
    Backdrop, Button, HugeIcon, Icon, IconAssets, IconButton, IconButtonTone, backdrop,
};

const COMPONENTS: &[&str] = &[
    "field", "backdrop", "button", "popover", "menu", "notice", "markdown",
];

struct Request {
    component: String,
    out: PathBuf,
}

fn parse(args: &[String]) -> Result<Request, String> {
    let usage = format!(
        "usage: gallery --component <{}> --out <png>",
        COMPONENTS.join("|")
    );
    let mut component = None;
    let mut out = None;
    let mut rest = args.iter();
    while let Some(flag) = rest.next() {
        let value = rest
            .next()
            .ok_or_else(|| format!("{flag} needs a value; {usage}"))?;
        match flag.as_str() {
            "--component" => component = Some(value.clone()),
            "--out" => out = Some(PathBuf::from(value)),
            other => return Err(format!("unknown flag {other}; {usage}")),
        }
    }
    let component = component.ok_or_else(|| usage.clone())?;
    if !COMPONENTS.contains(&component.as_str()) {
        return Err(format!("unknown component {component}; {usage}"));
    }
    Ok(Request {
        component,
        out: out.ok_or(usage)?,
    })
}

struct FieldGallery {
    theme: Theme,
    fields: Vec<Entity<Field>>,
}

impl FieldGallery {
    fn new(theme: Theme, cx: &mut Context<Self>) -> Self {
        let empty = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder("Search sessions", cx);
            field
        });
        let typed = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_text("Minicode native field", cx);
            field.select_range(9..15, cx);
            field
        });
        let composer = cx.new(|cx| {
            let mut field = Field::new(FieldKind::MultiLine, cx);
            field.set_height_range(px(20.), px(100.), cx);
            field.set_text(
                "A multi-line composer wraps long text across rows and grows with it until its cap.\nA second paragraph.",
                cx,
            );
            field
        });
        Self {
            theme,
            fields: vec![empty, typed, composer],
        }
    }
}

impl Render for FieldGallery {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(16.))
            .p(px(24.))
            .bg(self.theme.bg)
            .text_color(self.theme.text)
            .text_step(PX_13)
            .line_height(px(20.))
            .children(
                self.fields
                    .iter()
                    .map(|field| div().w(px(320.)).child(field.clone())),
            )
    }
}

struct BackdropGallery {
    theme: Theme,
}

impl Render for BackdropGallery {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let stripes = [
            theme.failed,
            theme.done,
            theme.accent,
            theme.working,
            theme.needs,
            theme.link,
        ];
        let panel = |glass: Backdrop| {
            div().relative().w(px(100.)).h(px(180.)).child(backdrop(
                glass,
                theme.bg.opacity(0.2),
                px(16.),
            ))
        };
        div()
            .size_full()
            .relative()
            .bg(theme.bg)
            .child(
                div()
                    .absolute()
                    .size_full()
                    .flex()
                    .children(stripes.map(|color| div().flex_1().h_full().bg(color))),
            )
            .child(
                div()
                    .absolute()
                    .size_full()
                    .flex()
                    .gap(px(20.))
                    .p(px(30.))
                    .child(panel(Backdrop::MINICODE_FROST))
                    .child(panel(Backdrop::MINIBOT_GLASS))
                    .child(panel(Backdrop {
                        blur: px(22.),
                        saturation: 0.,
                    })),
            )
            .child(
                div()
                    .absolute()
                    .top(px(216.))
                    .left(px(30.))
                    .w(px(340.))
                    .h(px(36.))
                    .rounded(px(999.))
                    .child(backdrop(
                        Backdrop::MINIBOT_GLASS,
                        theme.bg.opacity(0.6),
                        px(999.),
                    )),
            )
    }
}

struct ButtonGallery {
    theme: Theme,
}

impl Render for ButtonGallery {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let row = || div().flex().items_center().gap(px(12.));
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(16.))
            .p(px(24.))
            .bg(self.theme.bg)
            .child(
                row()
                    .child(Button::primary("primary", "Save"))
                    .child(Button::primary("danger", "Delete").danger(true))
                    .child(Button::primary("off", "Disabled").disabled(true)),
            )
            .child(
                row()
                    .child(Button::ghost("ghost", "Cancel"))
                    .child(Button::secondary("secondary", "Open folder").icon(HugeIcon::Folder))
                    .child(Button::secondary("remove", "Remove").danger(true)),
            )
            .child(
                row()
                    .child(IconButton::new(
                        "quiet",
                        HugeIcon::Search,
                        px(16.),
                        "Search",
                    ))
                    .child(
                        IconButton::new("active", HugeIcon::Settings, px(16.), "Settings")
                            .tone(IconButtonTone::Active),
                    )
                    .child(
                        IconButton::new("accent", HugeIcon::Pin, px(16.), "Pinned")
                            .tone(IconButtonTone::Accent),
                    )
                    .child(IconButton::new("none", HugeIcon::X, px(16.), "Close").disabled(true)),
            )
    }
}

struct PopoverGallery {
    theme: Theme,
    anchor: AnchorSlot,
}

impl Render for PopoverGallery {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = &self.theme;
        let line = |text: &'static str, color| div().text_step(PX_13).text_color(color).child(text);
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(24.))
            .bg(theme.bg)
            .child(
                div().flex().justify_end().child(
                    div()
                        .relative()
                        .child(
                            Button::secondary("trigger", "Sonnet 5.5").icon(HugeIcon::ChevronDown),
                        )
                        .child(self.anchor.probe()),
                ),
            )
            .child(line(
                "Behind the frosted surface, the transcript keeps its colour.",
                theme.text,
            ))
            .child(line("A link in the feed", theme.link))
            .child(line("A needs-you notice", theme.needs))
            .child(line("A failed tool call", theme.failed))
            .child(line("The accent colour", theme.accent))
            .child(
                Popover::new("menu", Anchor::Slot(self.anchor.clone()))
                    .options(PopoverOptions {
                        align: Align::End,
                        width: Some(px(272.)),
                        ..PopoverOptions::default()
                    })
                    .child(
                        div()
                            .p(px(4.))
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .px(px(8.))
                                    .py(px(6.))
                                    .text_step(PX_12_5)
                                    .text_color(theme.text_secondary)
                                    .child("Sonnet 5.5"),
                            )
                            .child(
                                div()
                                    .px(px(8.))
                                    .py(px(6.))
                                    .text_step(PX_12_5)
                                    .text_color(theme.text_secondary)
                                    .child("Opus 5.5"),
                            )
                            .child(
                                div()
                                    .px(px(8.))
                                    .py(px(6.))
                                    .text_step(PX_12_5)
                                    .text_color(theme.text_secondary)
                                    .child("Haiku 5.5"),
                            ),
                    ),
            )
    }
}

struct MenuGallery {
    theme: Theme,
    anchor: AnchorSlot,
}

impl Render for MenuGallery {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .justify_end()
            .items_start()
            .p(px(24.))
            .bg(self.theme.bg)
            .child(
                div()
                    .relative()
                    .child(IconButton::new(
                        "more",
                        HugeIcon::MoreHorizontal,
                        px(16.),
                        "More",
                    ))
                    .child(self.anchor.probe()),
            )
            .child(
                ActionMenu::new(
                    "actions",
                    Anchor::Slot(self.anchor.clone()),
                    "Session actions",
                    |_, _, _| {},
                )
                .opened_by_keyboard()
                .entry(MenuEntry::LockNote(
                    "Running sessions keep their folder".into(),
                ))
                .entry(MenuEntry::Heading("Session".into()))
                .entry(MenuItem::new("Pin", |_, _| {}).icon(HugeIcon::Pin))
                .entry(
                    MenuItem::new("Rename", |_, _| {})
                        .icon(HugeIcon::Pencil)
                        .hint("Only on this machine"),
                )
                .entry(
                    MenuItem::new("Move to folder", |_, _| {})
                        .icon(HugeIcon::Folder)
                        .disabled(true),
                )
                .entry(MenuEntry::Separator)
                .entry(
                    MenuItem::new("Stop agents", |_, _| {})
                        .icon(HugeIcon::Square)
                        .warning("2 running"),
                )
                .entry(
                    MenuItem::new("Archive", |_, _| {})
                        .icon(HugeIcon::Archive)
                        .danger(true),
                ),
            )
    }
}

const MARKDOWN_SAMPLE: &str = concat!(
    "```rust\nfn main() {\n    let s = \"hi\";\n}\n```\n\n",
    "```src/main.rs\nfn one() {}\n```\n\n",
    "```12:13:src/lib.rs\nfn two() {}\nfn three() {}\n```\n\n",
    "```text\nplain words 42\n```\n\n",
    "```\nuntagged \"words\" 7\n```\n\n",
    "```ts noLineNumbers\nconst a = 1;\n```\n\n",
    "```js startLine=98\na();\nb();\nc();\n```\n",
);

struct MarkdownGallery {
    theme: Theme,
    document: Document,
}

impl Render for MarkdownGallery {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let blocks = self.document.blocks().to_vec();
        let minibot = minibot_tokens(MiniMode::Night);
        div()
            .size_full()
            .flex()
            .gap(px(16.))
            .p(px(16.))
            .bg(self.theme.bg)
            .child(
                div()
                    .flex_1()
                    .text_color(self.theme.text)
                    .child(Markdown::new(
                        "minicode",
                        blocks.clone(),
                        Rc::new(MarkdownLook::minicode(
                            &self.theme,
                            minicode_ui::font::mono_family(cx),
                        )),
                    )),
            )
            .child(div().flex_1().bg(minibot.bg).p(px(8.)).child(Markdown::new(
                "minibot",
                blocks,
                Rc::new(MarkdownLook::minibot(&minibot)),
            )))
    }
}

struct NoticeGallery {
    theme: Theme,
}

impl Render for NoticeGallery {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let theme = &self.theme;
        div().size_full().bg(theme.bg).child(
            NoticeStack::new()
                .child(
                    NoticeShell::new(
                        "approval",
                        "Approval needed",
                        "Claude wants to run a command",
                    )
                    .tone(NoticeTone::Warn)
                    .on_dismiss("Dismiss", false, |_, _, _| {})
                    .child(
                        NoticeRow::new(
                            "command",
                            Icon::new(HugeIcon::Terminal, px(14.), theme.text_tertiary),
                            "pnpm test --filter core",
                        )
                        .below("Polish the session sidebar · minicode"),
                    )
                    .action(Button::secondary("deny", "Deny"))
                    .action(Button::primary("allow", "Allow")),
                )
                .child(
                    NoticeShell::new("failed", "Update failed", "Backend update failed")
                        .tone(NoticeTone::Error)
                        .on_dismiss("Dismiss", false, |_, _, _| {})
                        .footer("The previous backend keeps running."),
                ),
        )
    }
}

struct Gallery {
    view: AnyView,
}

impl Render for Gallery {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.view.clone())
    }
}

fn open(request: Request, cx: &mut App) {
    let theme = derive_theme(&DEFAULT_APPEARANCE);
    field::bind_keys(cx);
    menu::bind_keys(cx);
    cx.set_global(FieldColors::minicode(&theme));
    cx.set_global(theme);
    screenshot::enter_capture_mode(cx);
    let window_size = match request.component.as_str() {
        "popover" => size(px(420.), px(300.)),
        "menu" => size(px(420.), px(380.)),
        "notice" => size(px(420.), px(420.)),
        "markdown" => size(px(1248.), px(1000.)),
        _ => size(px(400.), px(260.)),
    };
    let bounds = Bounds::centered(None, window_size, cx);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            ..WindowOptions::default()
        },
        |_, cx| {
            let view: AnyView = match request.component.as_str() {
                "field" => cx.new(|cx| FieldGallery::new(theme, cx)).into(),
                "backdrop" => cx.new(|_| BackdropGallery { theme }).into(),
                "button" => cx.new(|_| ButtonGallery { theme }).into(),
                "notice" => cx.new(|_| NoticeGallery { theme }).into(),
                "markdown" => cx
                    .new(|_| MarkdownGallery {
                        theme,
                        document: Document::new(MARKDOWN_SAMPLE),
                    })
                    .into(),
                "menu" => cx
                    .new(|_| MenuGallery {
                        theme,
                        anchor: AnchorSlot::default(),
                    })
                    .into(),
                "popover" => cx
                    .new(|_| PopoverGallery {
                        theme,
                        anchor: AnchorSlot::default(),
                    })
                    .into(),
                other => unreachable!("parse admits only known components, got {other}"),
            };
            cx.new(|_| Gallery { view })
        },
    );
    let window = match opened {
        Ok(window) => window,
        Err(error) => {
            eprintln!("gallery: cannot open a window: {error:#}");
            std::process::exit(1);
        }
    };
    cx.activate(true);
    let out = request.out;
    window
        .update(cx, |_, window, _| {
            window.on_next_frame(move |window, cx| {
                window
                    .spawn(cx, async move |cx| {
                        cx.background_executor().timer(COMPOSITE_DELAY).await;
                        cx.update(|window, cx| match screenshot::save_png(window, &out) {
                            Ok(()) => cx.quit(),
                            Err(error) => {
                                eprintln!("gallery: {error}");
                                std::process::exit(1);
                            }
                        })
                        .ok();
                    })
                    .detach();
            });
        })
        .ok();
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let request = match parse(&args) {
        Ok(request) => request,
        Err(message) => {
            eprintln!("gallery: {message}");
            return ExitCode::from(2);
        }
    };
    gpui_platform::application()
        .with_assets(IconAssets)
        .run(move |cx| open(request, cx));
    ExitCode::SUCCESS
}
