use gpui::{
    AppContext, Context, Entity, EventEmitter, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::*, px, relative,
};
use jiff::civil::Date;
use minicode_app_client::rules::calendar::{
    WEEKDAYS, date_key, monday_offset, month_cells, parse_date_key, shift_month,
};
use minicode_platform::date::SystemDateText;
use minicode_theme::{OPACITY, RADIUS_DESKTOP, Theme};
use minicode_ui::a11y::Named;
use minicode_ui::field::{Field, FieldEvent, FieldKind};
use minicode_ui::focus::{ButtonFocus, Reachable, TracksButton, minicode_outline};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::text::tabular_nums;
use minicode_ui::theme::theme;

use minicode_ui::font::mono_family;
use minicode_ui::type_scale::{PX_10, PX_12, TextStep, TypeScaled};
use minicode_ui::{InputLook, TextInput};

const HEADER_HEIGHT: f32 = 32.;
const HEADER_PAD_X: f32 = 4.;
const HEADER_GAP: f32 = 6.;
const HEADER_MB: f32 = 8.;
const MONTH_TEXT: TextStep = PX_12;
const NAV_SIZE: f32 = 28.;
const NAV_ICON: f32 = 14.;
const NAV_GAP: f32 = 2.;
const WEEKDAY_TEXT: TextStep = PX_10;
const WEEKDAY_PB: f32 = 6.;
const WEEK_PY: f32 = 2.;
const DAY_SIZE: f32 = 32.;
const DAY_TEXT: TextStep = PX_12;
const TODAY_DOT: f32 = 2.;
const TODAY_DOT_BOTTOM: f32 = 4.;
const TIME_MT: f32 = 12.;
const TIME_PT: f32 = 12.;
const TIME_GAP: f32 = 12.;
const TIME_LABEL_TEXT: TextStep = PX_12;
const TIME_LABEL_GAP: f32 = 6.;
const TIME_ICON: f32 = 12.;
const TIME_HINT_TEXT: TextStep = PX_10;
const TIME_HINT_MT: f32 = 2.;
const TIME_WIDTH: f32 = 80.;
const TIME_PAD_X: f32 = 8.;
const TIME_PAD_Y: f32 = 6.;
const TIME_TEXT: TextStep = PX_12;
pub const TIME_LABEL: &str = "Time";
pub const TIME_HINT: &str = "Local time, 24-hour";
pub const TIME_PLACEHOLDER: &str = "HH:mm";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerEvent {
    Changed(String),
    Submit,
}

pub struct DateTimePicker {
    value: String,
    today: Date,
    minimum: Option<Date>,
    month: Date,
    dates: SystemDateText,
    focused: Date,
    grid: ButtonFocus,
    time: Entity<Field>,
    _time: Subscription,
}

impl EventEmitter<PickerEvent> for DateTimePicker {}

fn day_of(value: &str) -> Option<Date> {
    value.get(..10).and_then(parse_date_key)
}

fn time_of(value: &str) -> &str {
    value.split_once('T').map_or("", |(_, time)| time)
}

impl DateTimePicker {
    pub fn new(value: String, today: Date, minimum: Option<Date>, cx: &mut Context<Self>) -> Self {
        let selected = day_of(&value).unwrap_or(today);
        let initial = match minimum {
            Some(minimum) if selected < minimum => minimum,
            _ => selected,
        };
        let time = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_placeholder(TIME_PLACEHOLDER, cx);
            field.set_label(TIME_LABEL);
            field.set_text(time_of(&value).to_owned(), cx);
            field
        });
        let typed = cx.subscribe(&time, |picker: &mut Self, field, event, cx| match event {
            FieldEvent::Changed => {
                let typed = field.read(cx).text().to_owned();
                let day = day_of(&picker.value).unwrap_or(picker.today);
                picker.value = format!("{}T{typed}", date_key(day));
                cx.emit(PickerEvent::Changed(picker.value.clone()));
                cx.notify();
            }
            FieldEvent::Submit => cx.emit(PickerEvent::Submit),
            FieldEvent::SubmitSecondary => {}
        });
        Self {
            value,
            today,
            minimum,
            month: initial.first_of_month(),
            dates: SystemDateText::new(None),
            focused: initial,
            grid: ButtonFocus::new(cx),
            time,
            _time: typed,
        }
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    pub fn time_field(&self) -> &Entity<Field> {
        &self.time
    }

    pub fn grid(&self) -> ButtonFocus {
        self.grid.clone()
    }

    pub fn month(&self) -> Date {
        self.month
    }

    pub fn pick(&mut self, day: Date, cx: &mut Context<Self>) {
        self.focused = day;
        self.value = format!("{}T{}", date_key(day), time_of(&self.value));
        cx.emit(PickerEvent::Changed(self.value.clone()));
        cx.notify();
    }

    pub fn navigate(&mut self, day: Date, cx: &mut Context<Self>) {
        let day = match self.minimum {
            Some(minimum) if day < minimum => minimum,
            _ => day,
        };
        self.focused = day;
        self.month = day.first_of_month();
        cx.notify();
    }

    fn previous_disabled(&self) -> bool {
        self.minimum
            .is_some_and(|minimum| self.month <= minimum.first_of_month())
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let day = self.focused;
        let offset = i64::from(monday_offset(day.weekday()));
        let step = match event.keystroke.key.as_str() {
            "enter" | "space" => {
                cx.stop_propagation();
                self.pick(day, cx);
                return;
            }
            "pageup" => {
                cx.stop_propagation();
                self.navigate(shift_month(day, -1), cx);
                return;
            }
            "pagedown" => {
                cx.stop_propagation();
                self.navigate(shift_month(day, 1), cx);
                return;
            }
            "left" => -1,
            "right" => 1,
            "up" => -7,
            "down" => 7,
            "home" => -offset,
            "end" => 6 - offset,
            _ => return,
        };
        cx.stop_propagation();
        if let Ok(next) = day.checked_add(jiff::Span::new().days(step)) {
            self.navigate(next, cx);
        }
    }

    fn nav_button(
        &self,
        id: &'static str,
        glyph: HugeIcon,
        disabled: bool,
        shift: i32,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let hover = theme.fill_subtle;
        let strong = theme.text;
        div()
            .id(id)
            .debug_selector(move || id.to_owned())
            .named(
                gpui::Role::Button,
                if shift < 0 {
                    "Previous month"
                } else {
                    "Next month"
                },
            )
            .flex()
            .size(px(NAV_SIZE))
            .items_center()
            .justify_center()
            .rounded(RADIUS_DESKTOP.xs)
            .text_color(theme.text_tertiary)
            .when(disabled, |button| button.opacity(OPACITY.disabled))
            .when(!disabled, |button| {
                button
                    .reachable(minicode_outline(theme))
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover).text_color(strong))
                    .on_click(cx.listener(move |picker, _, _, cx| {
                        let day = shift_month(picker.focused, shift);
                        picker.navigate(day, cx);
                    }))
            })
            .child(Icon::new(glyph, px(NAV_ICON), theme.text_tertiary))
    }

    fn day(&self, day: Date, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let key = date_key(day);
        let selected = day_of(&self.value) == Some(day);
        let disabled = self.minimum.is_some_and(|minimum| day < minimum);
        let today = day == self.today;
        let hover = theme.fill_subtle;
        let strong = theme.text;
        let ink = if disabled {
            theme.text_faint
        } else if selected {
            theme.text
        } else {
            theme.text_secondary
        };
        let selector = format!("date-picker-day-{key}");
        div()
            .id(SharedString::from(key.clone()))
            .debug_selector(move || selector.clone())
            .named(gpui::Role::Button, key)
            .when(!disabled && day == self.focused, |cell| {
                cell.track_button(&self.grid).focus_visible(|cell| {
                    cell.outline(minicode_ui::focus::RING_WIDTH, px(0.), theme.accent)
                })
            })
            .relative()
            .flex()
            .size(px(DAY_SIZE))
            .items_center()
            .justify_center()
            .rounded(RADIUS_DESKTOP.xs)
            .text_step(DAY_TEXT)
            .font_features(tabular_nums())
            .text_color(ink)
            .when(selected, |cell| {
                cell.bg(theme.accent_soft)
                    .font_weight(FontWeight::MEDIUM)
                    .border_1()
                    .border_color(theme.stroke_strong)
            })
            .when(!selected && !disabled, |cell| {
                cell.hover(move |style| style.bg(hover).text_color(strong))
            })
            .when(!disabled, |cell| {
                cell.cursor_pointer()
                    .on_click(cx.listener(move |picker, _, _, cx| picker.pick(day, cx)))
            })
            .child(day.day().to_string())
            .when(today, |cell| {
                cell.child(
                    div()
                        .absolute()
                        .bottom(px(TODAY_DOT_BOTTOM))
                        .left(relative(0.5))
                        .ml(px(-TODAY_DOT / 2.))
                        .size(px(TODAY_DOT))
                        .rounded_full()
                        .bg(ink),
                )
            })
    }
}

impl Render for DateTimePicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *theme(cx);
        let month = self.month;
        let label = self.dates.month(month);
        let cells = month_cells(month);
        let weeks: Vec<_> = cells
            .chunks(7)
            .map(|week| {
                div()
                    .flex()
                    .py(px(WEEK_PY))
                    .children(week.iter().map(|cell| {
                        div()
                            .flex()
                            .flex_1()
                            .justify_center()
                            .children(cell.map(|day| self.day(day, &theme, cx)))
                    }))
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .h(px(HEADER_HEIGHT))
                    .mb(px(HEADER_MB))
                    .px(px(HEADER_PAD_X))
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(HEADER_GAP))
                            .text_step(MONTH_TEXT)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .child(label)
                            .child(
                                div()
                                    .font_weight(FontWeight::NORMAL)
                                    .font_features(tabular_nums())
                                    .text_color(theme.text_faint)
                                    .child(month.year().to_string()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(NAV_GAP))
                            .child(self.nav_button(
                                "date-picker-previous",
                                HugeIcon::ChevronLeft,
                                self.previous_disabled(),
                                -1,
                                &theme,
                                cx,
                            ))
                            .child(self.nav_button(
                                "date-picker-next",
                                HugeIcon::ChevronRight,
                                false,
                                1,
                                &theme,
                                cx,
                            )),
                    ),
            )
            .child(
                div()
                    .id("date-picker-grid")
                    .named(
                        gpui::Role::Grid,
                        format!("{} {}", self.dates.month(month), month.year()),
                    )
                    .on_key_down(cx.listener(|picker, event, _, cx| picker.key(event, cx)))
                    .child(div().flex().children(WEEKDAYS.map(|weekday| {
                        div()
                            .flex()
                            .flex_1()
                            .justify_center()
                            .pb(px(WEEKDAY_PB))
                            .text_step(WEEKDAY_TEXT)
                            .text_color(theme.text_faint)
                            .child(weekday)
                    })))
                    .children(weeks),
            )
            .child(
                div()
                    .flex()
                    .mt(px(TIME_MT))
                    .pt(px(TIME_PT))
                    .px(px(HEADER_PAD_X))
                    .border_t_1()
                    .border_color(theme.stroke_separator)
                    .items_center()
                    .justify_between()
                    .gap(px(TIME_GAP))
                    .child(
                        div()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(TIME_LABEL_GAP))
                                    .text_step(TIME_LABEL_TEXT)
                                    .text_color(theme.text_secondary)
                                    .child(Icon::new(
                                        HugeIcon::Clock,
                                        px(TIME_ICON),
                                        theme.text_faint,
                                    ))
                                    .child(TIME_LABEL),
                            )
                            .child(
                                div()
                                    .mt(px(TIME_HINT_MT))
                                    .text_step(TIME_HINT_TEXT)
                                    .text_color(theme.text_faint)
                                    .child(TIME_HINT),
                            ),
                    )
                    .child(
                        div().font_features(tabular_nums()).child(
                            TextInput::new(
                                "notification-time",
                                self.time.clone(),
                                InputLook {
                                    font: Some(mono_family(cx)),
                                    ..InputLook::minicode(&theme)
                                        .padded(px(TIME_PAD_X), px(TIME_PAD_Y))
                                        .radius(RADIUS_DESKTOP.xs)
                                        .fill(theme.fill_subtle)
                                        .text(TIME_TEXT)
                                },
                            )
                            .width(px(TIME_WIDTH)),
                        ),
                    ),
            )
    }
}
