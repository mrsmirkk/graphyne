//! The run configuration form (the list next to ▷ → New Configuration… / the pencil): a name,
//! a file or a command, arguments, environment variables, a `.env` file, a working folder.

use crate::assets::Icon;
use crate::components::{icon, small_icon_button, tooltip};
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::{self, c, color, color_a};
use gpui::prelude::*;
use gpui::{App, Context, Entity, EventEmitter, FocusHandle, Focusable, Subscription, Window, div, px};
use graphyne_core::run_config::{RunConfig, env_line, parse_env_line};

pub enum RunFormEvent {
    /// `old`: the name the configuration had (None: a new one).
    Save { old: Option<String>, config: RunConfig },
    Delete(String),
    Cancel,
}

/// The form's fields, in order.
const FIELDS: [(&str, &str, &str); 7] = [
    ("Name", "Server", ""),
    ("File", "app.py, src/main.rs …", "Run the usual way for its language (empty: use Command)"),
    ("Command", "npm run dev", "Run as it is in the terminal, when there is no File"),
    ("Arguments", "--port 8000 \"two words\"", "After the program"),
    ("Environment", "DEBUG=1; MODE=dev", "Variables, separated by ;"),
    (".env file", ".env", "Read first; the variables above win"),
    ("Working folder", "empty: the file's folder", "A folder in the project"),
];

pub struct RunConfigForm {
    old: Option<String>,
    /// The other configurations (names must differ).
    others: Vec<RunConfig>,
    fields: Vec<Entity<TextInput>>,
    error: Option<String>,
    focus_handle: FocusHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<RunFormEvent> for RunConfigForm {}

impl Focusable for RunConfigForm {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.fields.first().map(|f| f.focus_handle(cx)).unwrap_or_else(|| self.focus_handle.clone())
    }
}

impl RunConfigForm {
    pub fn new(config: RunConfig, old: Option<String>, others: Vec<RunConfig>, cx: &mut Context<Self>) -> Self {
        let values = [config.name.clone(), config.file.clone(), config.command.clone(), config.args.clone(), env_line(&config.env), config.env_file.clone(), config.cwd.clone()];
        let fields: Vec<Entity<TextInput>> = FIELDS
            .iter()
            .zip(values)
            .map(|((_, placeholder, _), value)| {
                cx.new(|cx| {
                    let mut input = TextInput::new(*placeholder, cx);
                    input.set_text(value, cx);
                    input
                })
            })
            .collect();
        let subs = fields
            .iter()
            .map(|f| {
                cx.subscribe(f, |this, _, ev, cx| match ev {
                    TextInputEvent::Submit => this.save(cx),
                    TextInputEvent::Cancel => cx.emit(RunFormEvent::Cancel),
                    TextInputEvent::Changed(_) => {
                        this.error = None;
                        cx.notify();
                    }
                    _ => {}
                })
            })
            .collect();
        Self { old, others, fields, error: None, focus_handle: cx.focus_handle(), _subs: subs }
    }

    fn value(&self, ix: usize, cx: &App) -> String {
        self.fields[ix].read(cx).text().trim().to_string()
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        let config = RunConfig {
            name: self.value(0, cx),
            file: self.value(1, cx).replace('\\', "/"),
            command: self.value(2, cx),
            args: self.value(3, cx),
            env: parse_env_line(&self.value(4, cx)),
            env_file: self.value(5, cx).replace('\\', "/"),
            cwd: self.value(6, cx).replace('\\', "/"),
        };
        if let Some(problem) = config.problem(&self.others) {
            self.error = Some(problem);
            cx.notify();
            return;
        }
        cx.emit(RunFormEvent::Save { old: self.old.clone(), config });
    }
}

impl Render for RunConfigForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editing = self.old.clone();
        let rows = FIELDS.iter().zip(self.fields.iter()).map(|((label, _, hint), field)| {
            div()
                .flex()
                .items_start()
                .gap(px(12.))
                .child(div().w(px(110.)).pt(px(7.)).text_color(color(c::TEXT_MUTED)).child(*label))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.))
                        .gap(px(3.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .h(px(30.))
                                .px(px(8.))
                                .rounded(px(6.))
                                .bg(color(c::CANVAS))
                                .border_1()
                                .border_color(color(c::BORDER))
                                .font_family(theme::fonts().code)
                                .child(field.clone()),
                        )
                        .when(!hint.is_empty(), |d| d.child(div().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_FAINT)).child(*hint))),
                )
        });
        let button = |id: &'static str, label: &'static str, primary: bool, danger: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(28.))
                .px(px(14.))
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(theme::UI_SMALL))
                .when(primary, |d| d.bg(color(c::ACCENT)).text_color(color(0xFFFFFF)).hover(|s| s.opacity(0.85)))
                .when(danger, |d| d.text_color(color(c::RED)).hover(|s| s.bg(color_a(c::RED, 0.12))))
                .when(!primary && !danger, |d| d.border_1().border_color(color(c::BORDER)).text_color(color(c::TEXT)).hover(|s| s.bg(color(c::HOVER))))
                .child(label)
        };
        div()
            .id("run-config-form")
            .occlude()
            .w(px(560.))
            .p(px(18.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .rounded(px(10.))
            .bg(color(c::POPUP))
            .border_1()
            .border_color(color(c::POPUP_BORDER))
            .shadow_lg()
            .font_family(theme::fonts().ui)
            .text_size(px(theme::UI_TEXT))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon(Icon::Play, 15., color(c::TEXT_MUTED)))
                    .child(div().flex_1().text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(if editing.is_some() { "Run Configuration" } else { "New Run Configuration" }))
                    .child(small_icon_button("run-form-close", Icon::Close, color(c::TEXT_MUTED)).tooltip(tooltip("Close (Esc)", None)).on_click(cx.listener(|_, _, _, cx| cx.emit(RunFormEvent::Cancel)))),
            )
            .children(rows)
            .child(div().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child("Saved in .graphyne/run.json in the project, so it can go into Git. Debug (Shift+F9) uses it too."))
            .when_some(self.error.clone(), |d, e| d.child(div().text_size(px(theme::UI_SMALL)).text_color(color(c::RED)).child(e)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .when_some(editing, |d, name| d.child(button("run-form-delete", "Delete", false, true).on_click(cx.listener(move |_, _, _, cx| cx.emit(RunFormEvent::Delete(name.clone()))))))
                    .child(div().flex_1())
                    .child(button("run-form-cancel", "Cancel", false, false).on_click(cx.listener(|_, _, _, cx| cx.emit(RunFormEvent::Cancel))))
                    .child(button("run-form-save", "Save", true, false).on_click(cx.listener(|this, _, _, cx| this.save(cx)))),
            )
    }
}
