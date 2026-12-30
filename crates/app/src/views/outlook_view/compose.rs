//! The compose pane: a new mail, a reply or a draft.

use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Enter, Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use graph::MailReply;

use super::body_text::html_text;
use super::compose_files::file_row;
use super::recipients::{RecipientEvent, RecipientField};
use super::skin::skin;
use crate::app_state::{AppEvent, AppState};
use crate::i18n::{tr, tr_with};
use crate::views::shortcuts::{OpenHeaderTab, ShowCommands, ToggleDetails};
use crate::views::widgets::icon;
use app_composer::views::attachment_tray::{
    Destination, PasteAction, paste_action, prepare_pasted_image,
};
use state::outlook_mail::{ComposeFiles, ComposeStep, ComposeText, FileSource, OutlookCompose};

pub const OUTLOOK_COMPOSE_TAG: &str = "shell/islands/outlook/compose";
pub const OUTLOOK_SEND_TAG: &str = "outlook-compose/send";
pub const OUTLOOK_ATTACH_TAG: &str = "outlook-compose/attach";
/// The message field when the mail it answers is below it.
const ANSWER_HEIGHT: f32 = 220.;
const MIN_TEXT_HEIGHT: f32 = 120.;
/// What a text field puts beside its text, taken back so that the text starts under "To".
const FIELD_INSET: f32 = 10.;
const TEXT_SIZE: f32 = 15.;

pub(super) struct ComposePane {
    state: Entity<AppState>,
    pub id: u64,
    to: Entity<RecipientField>,
    cc: Entity<RecipientField>,
    bcc: Entity<RecipientField>,
    copies: bool,
    subject: Entity<InputState>,
    text: Entity<TextareaState>,
    /// The mail that a saved draft answers.
    quoted: Option<String>,
    /// Why Send did nothing.
    problem: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl ComposePane {
    pub(super) fn new(
        state: Entity<AppState>,
        compose: &OutlookCompose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let ComposeText {
            to,
            cc,
            bcc,
            subject,
            text,
        } = compose.text.clone();
        let copies = !(cc.is_empty() && bcc.is_empty());
        let mut field = |label, addresses| {
            let state = state.clone();
            cx.new(|cx| RecipientField::new(state, label, addresses, window, cx))
        };
        let to = field("outlook.to", to);
        let cc = field("outlook.cc", cc);
        let bcc = field("outlook.bcc", bcc);
        let subject = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tr("outlook.subject"))
                .default_value(subject)
        });
        let text = cx.new(|cx| TextareaState::new(window, cx).default_value(text));
        let mut subscriptions = vec![
            cx.subscribe(&subject, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.changed(cx);
                }
            }),
            cx.subscribe(&text, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.changed(cx);
                }
            }),
            cx.subscribe(&state, |_, _, event: &AppEvent, cx| {
                if matches!(event, AppEvent::Outlook | AppEvent::Settings(_)) {
                    cx.notify();
                }
            }),
        ];
        subscriptions.extend([&to, &cc, &bcc].map(|field| {
            cx.subscribe(field, |this, _, event, cx| match event {
                RecipientEvent::Changed => this.changed(cx),
            })
        }));
        ComposePane {
            state,
            id: compose.id,
            to,
            cc,
            bcc,
            copies,
            subject,
            text,
            quoted: compose
                .quoted
                .as_ref()
                .map(|body| {
                    let content = body.content.as_deref().unwrap_or_default();
                    if body.is_plain_text() {
                        content.trim().to_owned()
                    } else {
                        html_text(content)
                    }
                })
                .filter(|text| !text.is_empty()),
            problem: None,
            _subscriptions: subscriptions,
        }
    }

    /// Replies start in the text, mail without a recipient starts in To.
    pub(super) fn focus(
        &self,
        reply: Option<MailReply>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let answers = reply.is_some_and(|reply| reply != MailReply::Forward);
        if answers || !self.to.read(cx).addresses(cx).is_empty() {
            self.text.update(cx, |text, cx| text.focus(window, cx));
        } else {
            self.to.update(cx, |to, cx| to.focus(window, cx));
        }
    }

    pub(super) fn has_focus(&self, window: &Window, cx: &App) -> bool {
        let fields = [&self.to, &self.cc, &self.bcc];
        fields
            .iter()
            .any(|field| field.read(cx).focused(window, cx))
            || self.subject.focus_handle(cx).is_focused(window)
            || self.text.focus_handle(cx).is_focused(window)
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.problem = None;
        let text = ComposeText {
            to: self.to.read(cx).addresses(cx),
            cc: self.cc.read(cx).addresses(cx),
            bcc: self.bcc.read(cx).addresses(cx),
            subject: self.subject.read(cx).value().to_string(),
            text: self.text.read(cx).value().to_string(),
        };
        let id = self.id;
        self.state
            .update(cx, |state, cx| state.edit_outlook_compose(id, text, cx));
        cx.notify();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for field in [&self.to, &self.cc, &self.bcc] {
            if let Err(text) = field.update(cx, |field, cx| field.commit(window, cx)) {
                self.problem = Some(tr_with("outlook.not_an_address", &[("text", &text)]));
                cx.notify();
                return;
            }
        }
        self.changed(cx);
        let id = self.id;
        self.state
            .update(cx, |state, cx| state.send_outlook_compose(id, cx));
    }

    fn attach(&mut self, files: Vec<FileSource>, cx: &mut Context<Self>) {
        self.problem = None;
        let id = self.id;
        self.state
            .update(cx, |state, cx| state.attach_outlook_files(id, files, cx));
        cx.notify();
    }

    fn pick_files(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let files = paths.into_iter().map(FileSource::Path).collect();
                this.update(cx, |this, cx| this.attach(files, cx)).ok();
            }
        })
        .detach();
    }

    /// Answers whether the clipboard held files. Text is left to the text field.
    fn paste(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        match paste_action(item) {
            PasteAction::Text => return false,
            PasteAction::Files(paths) => {
                self.attach(paths.into_iter().map(FileSource::Path).collect(), cx);
            }
            // As it was copied: only a chat shrinks large pictures.
            PasteAction::Image(image) => match prepare_pasted_image(image, Destination::Channel) {
                Ok(picture) => {
                    let name = picture.file_name.unwrap_or_default();
                    let bytes = picture.bytes;
                    self.attach(vec![FileSource::Bytes { name, bytes }], cx);
                }
                Err(reason) => {
                    self.problem = Some(reason);
                    cx.notify();
                }
            },
        }
        true
    }

    fn has_recipients(&self, cx: &App) -> bool {
        [&self.to, &self.cc, &self.bcc].iter().any(|field| {
            let field = field.read(cx);
            !field.addresses(cx).is_empty() || !field.pending(cx).is_empty()
        })
    }

    fn actions(&self, step: ComposeStep, files_ready: bool, cx: &mut Context<Self>) -> Div {
        let skin = skin();
        let writing = step == ComposeStep::Writing;
        let can_send = writing && files_ready && self.has_recipients(cx);
        let (fill, color) = if can_send {
            (skin.button, skin.on_button)
        } else {
            (skin.hover, skin.text_disabled)
        };
        let label = if step == ComposeStep::Sending {
            tr("common.sending")
        } else {
            tr("common.send")
        };
        let command = |id: &'static str, name: IconName, text: &'static str| {
            div()
                .id(id)
                .flex_none()
                .p(px(7.))
                .rounded(px(4.))
                .when(writing, |button| {
                    button
                        .cursor_pointer()
                        .hover(move |button| button.bg(skin.hover))
                })
                .tooltip(move |window, cx| Tooltip::new(tr(text)).build(window, cx))
                .child(icon(
                    name,
                    18.,
                    if writing {
                        skin.icon_neutral
                    } else {
                        skin.text_disabled
                    },
                ))
        };
        let state = &self.state;
        let on_state = |run: fn(&mut AppState, &mut Context<AppState>)| {
            let state = state.clone();
            move |_: &ClickEvent, _: &mut Window, cx: &mut App| state.update(cx, run)
        };
        h_flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .child(
                h_flex()
                    .id("outlook-send")
                    .debug_selector(|| OUTLOOK_SEND_TAG.into())
                    .flex_none()
                    .h(px(32.))
                    .px(px(12.))
                    .gap(px(6.))
                    .items_center()
                    .rounded(px(4.))
                    .bg(fill)
                    .text_size(px(14.))
                    .text_color(color)
                    .when(can_send, |button| {
                        button
                            .cursor_pointer()
                            .hover(move |button| button.bg(skin.button_hover))
                            .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
                    })
                    .child(icon(IconName::Send, 16., color))
                    .child(label),
            )
            .child(
                command("outlook-attach", IconName::Paperclip, "outlook.attach")
                    .debug_selector(|| OUTLOOK_ATTACH_TAG.into())
                    .when(writing, |button| {
                        button.on_click(cx.listener(|this, _, _, cx| this.pick_files(cx)))
                    }),
            )
            .child(div().flex_1())
            .child(
                command(
                    "outlook-compose-web",
                    IconName::ExternalLink,
                    "outlook.open_in_outlook",
                )
                .on_click(on_state(AppState::open_outlook_compose_in_web)),
            )
            .child(
                command("outlook-discard", IconName::Trash, "outlook.discard")
                    .on_click(on_state(AppState::discard_outlook_compose)),
            )
            .child(
                command("outlook-compose-close", IconName::Close, "common.close")
                    .on_click(on_state(AppState::close_outlook_compose)),
            )
    }

    fn line(&self) -> Div {
        h_flex()
            .flex_none()
            .w_full()
            .items_start()
            .border_b_1()
            .border_color(skin().stroke)
    }

    fn copies_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let skin = skin();
        div()
            .id("outlook-copies")
            .flex_none()
            .my(px(6.))
            .px(px(6.))
            .py(px(2.))
            .rounded(px(4.))
            .cursor_pointer()
            .hover(move |button| button.bg(skin.hover))
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(skin.text_soft)
            .child(format!("{} {}", tr("outlook.cc"), tr("outlook.bcc")))
            .on_click(cx.listener(|this, _, window, cx| {
                this.copies = true;
                this.cc.update(cx, |cc, cx| cc.focus(window, cx));
                cx.notify();
            }))
    }

    fn card(
        &self,
        step: ComposeStep,
        error: Option<String>,
        files: &ComposeFiles,
        fill: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let skin = skin();
        let locked = step != ComposeStep::Writing;
        let pane = cx.weak_entity();
        let error = self.problem.clone().or(error);
        v_flex()
            .debug_selector(|| OUTLOOK_COMPOSE_TAG.into())
            .w_full()
            .map(|card| {
                if fill {
                    card.flex_1().min_h_0()
                } else {
                    card.flex_none()
                }
            })
            .px(px(16.))
            .pt(px(12.))
            .pb(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(skin.card_stroke)
            .bg(skin.panel)
            .shadow_sm()
            .drag_over::<ExternalPaths>(move |card, _, _, _| {
                if locked {
                    card
                } else {
                    card.bg(skin.message_selected)
                }
            })
            .on_drop(cx.listener(|this, dropped: &ExternalPaths, _, cx| {
                let files = dropped.paths().iter().cloned();
                this.attach(files.map(FileSource::Path).collect(), cx);
            }))
            .child(self.actions(step, files.are_settled(), cx))
            .children(error.map(|error| {
                div()
                    .flex_none()
                    .pt(px(8.))
                    .text_size(px(14.))
                    .text_color(skin.icon_red)
                    .child(error)
            }))
            .child(
                self.line()
                    .pt(px(8.))
                    .child(self.to.clone())
                    .when(!self.copies, |line| line.child(self.copies_button(cx))),
            )
            .when(self.copies, |card| {
                card.child(self.line().child(self.cc.clone()))
                    .child(self.line().child(self.bcc.clone()))
            })
            .child(
                self.line().py(px(4.)).text_color(skin.text).child(
                    div().flex_1().min_w_0().mx(px(-FIELD_INSET)).child(
                        Input::new(&self.subject)
                            .appearance(false)
                            .bordered(false)
                            .disabled(locked)
                            .text_size(px(TEXT_SIZE)),
                    ),
                ),
            )
            .children(file_row(&self.state, self.id, files, !locked))
            .child(
                div()
                    .debug_selector(|| "outlook-compose/text".into())
                    .mx(px(-FIELD_INSET))
                    .pt(px(8.))
                    .text_color(skin.text)
                    .map(|text| {
                        if fill {
                            text.flex_1().min_h(px(MIN_TEXT_HEIGHT))
                        } else {
                            text.flex_none().h(px(ANSWER_HEIGHT))
                        }
                    })
                    .child(
                        Textarea::new(&self.text)
                            .appearance(false)
                            .bordered(false)
                            .disabled(locked)
                            .on_paste(move |item, _, cx| {
                                pane.update(cx, |this, cx| this.paste(item, cx))
                                    .unwrap_or(false)
                            })
                            .text_size(px(TEXT_SIZE))
                            .h(relative(1.)),
                    ),
            )
    }

    fn quoted_card(&self) -> Option<Div> {
        let skin = skin();
        self.quoted.clone().map(|text| {
            div()
                .w_full()
                .p(px(16.))
                .rounded(px(8.))
                .border_1()
                .border_color(skin.card_stroke)
                .bg(skin.panel)
                .text_size(px(15.))
                .line_height(px(20.))
                .text_color(skin.text)
                .child(text)
        })
    }
}

impl Render for ComposePane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let outlook = &self.state.read(cx).outlook;
        let answers_open_mail = outlook.answers_open_mail();
        let (step, error, files) = outlook
            .compose
            .as_ref()
            .filter(|compose| compose.id == self.id)
            .map_or(
                (ComposeStep::Sending, None, ComposeFiles::default()),
                |compose| (compose.step, compose.error.clone(), compose.files.clone()),
            );
        let locked = step != ComposeStep::Writing;
        for field in [&self.to, &self.cc, &self.bcc] {
            if field.read(cx).disabled != locked {
                field.update(cx, |field, cx| {
                    field.disabled = locked;
                    cx.notify();
                });
            }
        }
        let fill = !answers_open_mail && self.quoted.is_none();
        v_flex()
            .w_full()
            .when(fill, |pane| pane.size_full())
            .gap(px(8.))
            .capture_action(cx.listener(|this, action: &Enter, window, cx| {
                if action.secondary {
                    this.send(window, cx);
                    cx.stop_propagation();
                }
            }))
            // Keys of the chat behind this tab stop here, so the mail keeps the focus.
            .on_action(|_: &ShowCommands, _, _| {})
            .on_action(|_: &ToggleDetails, _, _| {})
            .on_action(|_: &OpenHeaderTab, _, _| {})
            .child(self.card(step, error, &files, fill, cx))
            .children(self.quoted_card())
    }
}
