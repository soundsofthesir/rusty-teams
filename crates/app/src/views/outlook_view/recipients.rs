//! A line of recipients: picked addresses as chips, then a text field that suggests people.

use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::h_flex;
use gpui_kit::component::input::{
    Backspace, Enter, Input, InputEvent, InputState, MoveDown, MoveUp,
};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use graph::{MailAddress, MailMessage, MailRecipient};
use teams_core::native::is_email_address;
use teams_core::substrate_search::SearchSession;

use super::skin::skin;
use crate::app_state::AppState;
use crate::i18n::tr;
use crate::theme::{self, ElevatedSurface as _};
use crate::views::widgets::icon;
use app_base::runtime;
use app_people::views::new_chat::{self, Pick};
use app_people::views::switcher::clamp_highlight;

const SEARCH_DEBOUNCE: Duration = Duration::from_millis(200);
const SUGGESTION_LIMIT: usize = 6;
const SUGGESTIONS_WIDTH: f32 = 340.;
const LABEL_WIDTH: f32 = 44.;
const CHIP_NAME_MAX_WIDTH: f32 = 220.;
const INPUT_MIN_WIDTH: f32 = 120.;

pub(super) enum RecipientEvent {
    Changed,
}

pub(super) struct RecipientField {
    state: Entity<AppState>,
    /// Text key of the label, which also tells the three fields apart.
    label: &'static str,
    query: Entity<InputState>,
    chips: Vec<MailAddress>,
    found: Vec<MailAddress>,
    highlighted: usize,
    open: bool,
    pub disabled: bool,
    search_session: SearchSession,
    search: Option<Task<()>>,
    _subscription: Subscription,
}

impl EventEmitter<RecipientEvent> for RecipientField {}

fn mail(address: &MailAddress) -> &str {
    address.address.as_deref().unwrap_or_default()
}

fn label(address: &MailAddress) -> String {
    address
        .name
        .as_deref()
        .map(str::trim)
        // A name that is another address would hide where the mail goes.
        .filter(|name| !name.is_empty() && !name.contains('@'))
        .unwrap_or(mail(address))
        .to_owned()
}

/// `mara@example.com` or `Mara Lindqvist <mara@example.com>`
fn parse_address(text: &str) -> Option<MailAddress> {
    let text = text.trim();
    let (name, address) = match text
        .strip_suffix('>')
        .and_then(|text| text.rsplit_once('<'))
    {
        Some((name, address)) => (name.trim().trim_matches('"').trim(), address.trim()),
        None => ("", text),
    };
    let valid = is_email_address(address)
        && address.matches('@').count() == 1
        && !address.contains(['<', '>', ',', ';', '"']);
    valid.then(|| MailAddress {
        name: (!name.is_empty()).then(|| name.to_owned()),
        address: Some(address.to_owned()),
    })
}

/// The addresses that a separator ends, and the text that is left. A comma in front of something
/// that is no address belongs to a name such as "Lindqvist, Mara".
fn parse_list(text: &str) -> (Vec<MailAddress>, String) {
    let mut addresses = Vec::new();
    let mut part = String::new();
    for character in text.chars() {
        let separator = matches!(character, ';' | ',' | '\n');
        match separator.then(|| parse_address(&part)).flatten() {
            Some(address) => {
                addresses.push(address);
                part.clear();
            }
            None => part.push(character),
        }
    }
    (addresses, part.trim_start().to_owned())
}

fn add_address(chips: &[MailAddress], address: MailAddress) -> Vec<MailAddress> {
    let known = chips
        .iter()
        .any(|chip| mail(chip).eq_ignore_ascii_case(mail(&address)));
    chips
        .iter()
        .cloned()
        .chain((!known).then_some(address))
        .collect()
}

/// Everyone in the loaded mails, then `found`, as far as they match and are not picked yet.
fn suggestions(
    messages: &[MailMessage],
    found: &[MailAddress],
    query: &str,
    chips: &[MailAddress],
) -> Vec<MailAddress> {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let known = messages
        .iter()
        .flat_map(|message| {
            message
                .from
                .iter()
                .chain(&message.to_recipients)
                .chain(&message.cc_recipients)
        })
        .filter_map(|recipient: &MailRecipient| recipient.email_address.as_ref())
        .filter(|address| {
            mail(address).to_lowercase().contains(&needle)
                || label(address).to_lowercase().contains(&needle)
        });
    let mut seen: Vec<String> = chips.iter().map(|chip| mail(chip).to_lowercase()).collect();
    known
        .chain(found)
        .filter(|address| {
            let key = mail(address).to_lowercase();
            let new = !key.is_empty() && !seen.contains(&key);
            if new {
                seen.push(key);
            }
            new
        })
        .take(SUGGESTION_LIMIT)
        .cloned()
        .collect()
}

fn address_of(pick: Pick) -> Option<MailAddress> {
    Some(MailAddress {
        address: Some(pick.mail.filter(|mail| is_email_address(mail))?),
        name: Some(pick.name),
    })
}

impl RecipientField {
    pub(super) fn new(
        state: Entity<AppState>,
        label: &'static str,
        chips: Vec<MailAddress>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx));
        let subscription = cx.subscribe_in(&query, window, Self::on_query_event);
        RecipientField {
            state,
            label,
            query,
            chips,
            found: Vec::new(),
            highlighted: 0,
            open: false,
            disabled: false,
            search_session: SearchSession::new(),
            search: None,
            _subscription: subscription,
        }
    }

    /// The picked recipients and an address that is typed in full.
    pub(super) fn addresses(&self, cx: &App) -> Vec<MailAddress> {
        match parse_address(&self.pending(cx)) {
            Some(typed) => add_address(&self.chips, typed),
            None => self.chips.clone(),
        }
    }

    pub(super) fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.query.update(cx, |input, cx| input.focus(window, cx));
    }

    /// Text that is not a recipient yet.
    pub(super) fn pending(&self, cx: &App) -> String {
        self.query.read(cx).value().trim().to_owned()
    }

    /// Turns typed addresses into recipients. `Err` is what is no address.
    pub(super) fn commit(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let (addresses, rest) = parse_list(&format!("{};", self.pending(cx)));
        let rest = rest.trim_end_matches(';').trim().to_owned();
        if !addresses.is_empty() {
            self.add(addresses, &rest, window, cx);
        }
        if rest.is_empty() { Ok(()) } else { Err(rest) }
    }

    fn suggestions(&self, cx: &App) -> Vec<MailAddress> {
        if !self.open || self.disabled {
            return Vec::new();
        }
        let messages = &self.state.read(cx).outlook.messages;
        suggestions(messages, &self.found, &self.pending(cx), &self.chips)
    }

    fn on_query_event(
        &mut self,
        _: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                let text = self.query.read(cx).value().to_string();
                let (addresses, rest) = parse_list(&text);
                if addresses.is_empty() {
                    self.look_up(cx);
                    cx.emit(RecipientEvent::Changed);
                } else {
                    self.add(addresses, &rest, window, cx);
                }
            }
            InputEvent::Blur => {
                self.open = false;
                // What is no address stays as typed text; sending names it.
                let _ = self.commit(window, cx);
            }
            InputEvent::Focus | InputEvent::PressEnter { .. } => {}
        }
        cx.notify();
    }

    fn add(
        &mut self,
        addresses: Vec<MailAddress>,
        rest: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.chips = addresses
            .into_iter()
            .fold(std::mem::take(&mut self.chips), |chips, address| {
                add_address(&chips, address)
            });
        let rest = rest.to_owned();
        self.query
            .update(cx, |input, cx| input.set_value(rest, window, cx));
        self.look_up(cx);
        cx.emit(RecipientEvent::Changed);
    }

    fn remove(&mut self, index: usize, cx: &mut Context<Self>) {
        if index < self.chips.len() && !self.disabled {
            self.chips.remove(index);
            cx.emit(RecipientEvent::Changed);
            cx.notify();
        }
    }

    fn look_up(&mut self, cx: &mut Context<Self>) {
        let query = self.pending(cx);
        self.open = !query.is_empty();
        self.highlighted = 0;
        self.search = None;
        self.found.clear();
        cx.notify();
        if query.is_empty() {
            return;
        }
        if self.state.read(cx).mode.demo {
            self.found = crate::demo::mention_candidates("", &query, None)
                .into_iter()
                .filter_map(new_chat::pick_from_candidate)
                .filter_map(address_of)
                .collect();
            return;
        }
        let Some(engine) = self.state.read(cx).engine.clone() else {
            return;
        };
        let session = self.search_session.clone();
        self.search = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DEBOUNCE).await;
            let receiver = runtime::spawn(async move {
                let (directory, suggested) = tokio::join!(
                    engine.search_people(&query),
                    engine.server_suggestions_without_email_lookup(&session, &query),
                );
                let directory = directory.unwrap_or_default();
                let suggested = suggested.map(|found| found.people).unwrap_or_default();
                new_chat::merge_remote(
                    suggested
                        .iter()
                        .filter_map(new_chat::pick_from_search_person)
                        .collect(),
                    directory
                        .into_iter()
                        .filter_map(|user| new_chat::pick_from_user(user, None))
                        .collect(),
                )
            });
            let Ok(people) = receiver.await else {
                return;
            };
            this.update(cx, |this, cx| {
                this.found = people.into_iter().filter_map(address_of).collect();
                cx.notify();
            })
            .ok();
        }));
    }

    fn move_highlight(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let length = self.suggestions(cx).len();
        if length == 0 {
            return false;
        }
        self.highlighted = clamp_highlight(self.highlighted, delta, length);
        cx.notify();
        true
    }

    fn accept(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = parse_address(&self.pending(cx));
        let picked = self.suggestions(cx).into_iter().nth(self.highlighted);
        if let Some(address) = typed.or(picked) {
            self.add(vec![address], "", window, cx);
        }
    }

    pub(super) fn focused(&self, window: &Window, cx: &App) -> bool {
        self.query.focus_handle(cx).is_focused(window)
    }

    fn chip(&self, index: usize, address: &MailAddress, cx: &mut Context<Self>) -> Stateful<Div> {
        let skin = skin();
        let tooltip = mail(address).to_owned();
        h_flex()
            .id(format!("{}-chip-{index}", self.label))
            .h(px(24.))
            .max_w_full()
            .min_w_0()
            .pl(px(8.))
            .pr(px(4.))
            .gap(px(4.))
            .items_center()
            .rounded(px(4.))
            .bg(skin.folder_selected)
            .text_size(px(14.))
            .text_color(skin.text)
            .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
            .child(
                div()
                    .max_w(px(CHIP_NAME_MAX_WIDTH))
                    .truncate()
                    .child(label(address)),
            )
            .when(!self.disabled, |chip| {
                chip.child(
                    div()
                        .id(format!("{}-chip-remove-{index}", self.label))
                        .flex_none()
                        .p(px(3.))
                        .rounded(px(4.))
                        .cursor_pointer()
                        .hover(move |button| button.bg(skin.hover))
                        .child(icon(IconName::Close, 12., skin.text_muted))
                        .on_click(cx.listener(move |this, _, _, cx| this.remove(index, cx))),
                )
            })
    }

    fn popup(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let found = self.suggestions(cx);
        if found.is_empty() {
            return None;
        }
        let rows = found.into_iter().enumerate().map(|(index, address)| {
            let detail = (label(&address) != mail(&address)).then(|| mail(&address).to_owned());
            let picked = address.clone();
            v_flex()
                .id(format!("{}-suggestion-{index}", self.label))
                .px(px(8.))
                .py(px(5.))
                .rounded(px(4.))
                .cursor_pointer()
                .when(index == self.highlighted, |row| {
                    row.bg(theme::popup_hover())
                })
                .hover(|row| row.bg(theme::popup_hover()))
                .child(
                    div()
                        .truncate()
                        .text_size(px(14.))
                        .text_color(theme::text())
                        .child(label(&address)),
                )
                .children(detail.map(|detail| {
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(theme::text_muted())
                        .child(detail)
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.add(vec![picked.clone()], "", window, cx);
                    this.focus(window, cx);
                }))
        });
        Some(
            deferred(
                v_flex()
                    .absolute()
                    .top(relative(1.))
                    .left(px(LABEL_WIDTH))
                    .w(px(SUGGESTIONS_WIDTH))
                    .max_w_full()
                    .mt(px(2.))
                    .p(px(4.))
                    .rounded(px(8.))
                    .flyout_surface()
                    .occlude()
                    .children(rows),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }
}

impl Render for RecipientField {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let skin = skin();
        let chips: Vec<_> = self
            .chips
            .clone()
            .iter()
            .enumerate()
            .map(|(index, address)| self.chip(index, address, cx))
            .collect();
        h_flex()
            .relative()
            .flex_1()
            .min_w_0()
            .items_start()
            .capture_action(cx.listener(|this, _: &MoveUp, window, cx| {
                if this.focused(window, cx) && this.move_highlight(-1, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &MoveDown, window, cx| {
                if this.focused(window, cx) && this.move_highlight(1, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Enter, window, cx| {
                if this.focused(window, cx) {
                    this.accept(window, cx);
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &Backspace, window, cx| {
                if this.focused(window, cx)
                    && this.query.read(cx).value().is_empty()
                    && !this.chips.is_empty()
                {
                    this.remove(this.chips.len() - 1, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                div()
                    .flex_none()
                    .w(px(LABEL_WIDTH))
                    .py(px(8.))
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .text_color(skin.text_muted)
                    .child(tr(self.label)),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(36.))
                    .py(px(4.))
                    .gap(px(4.))
                    .flex_wrap()
                    .items_center()
                    .children(chips)
                    .child(
                        div()
                            .debug_selector(|| format!("{}-field", self.label))
                            .flex_1()
                            .min_w(px(INPUT_MIN_WIDTH))
                            .child(
                                Input::new(&self.query)
                                    .appearance(false)
                                    .bordered(false)
                                    .disabled(self.disabled)
                                    .aria_label(tr(self.label)),
                            ),
                    ),
            )
            .children(self.popup(cx))
    }
}

#[cfg(test)]
mod tests {
    use graph::{MailAddress, MailMessage, MailRecipient};

    use super::{label, parse_address, parse_list, suggestions};

    fn address(name: &str, mail: &str) -> MailAddress {
        MailAddress {
            name: (!name.is_empty()).then(|| name.to_owned()),
            address: Some(mail.to_owned()),
        }
    }

    #[test]
    fn an_address_may_have_a_name() {
        assert_eq!(
            parse_address(" mara@example.com "),
            Some(address("", "mara@example.com"))
        );
        assert_eq!(
            parse_address("\"Lindqvist, Mara\" <mara@example.com>"),
            Some(address("Lindqvist, Mara", "mara@example.com"))
        );
        for wrong in ["", "mara", "mara@example", "a@b.c@d.e", "Mara <mara>", "<>"] {
            assert_eq!(parse_address(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn a_pasted_list_becomes_recipients() {
        let (addresses, rest) =
            parse_list("a@example.com, Lindqvist, Mara <m@example.com>; b@example.com\njon");
        assert_eq!(
            addresses,
            [
                address("", "a@example.com"),
                address("Lindqvist, Mara", "m@example.com"),
                address("", "b@example.com"),
            ]
        );
        assert_eq!(rest, "jon");
        let (addresses, rest) = parse_list("a@example.com");
        assert!(addresses.is_empty());
        assert_eq!(rest, "a@example.com");
    }

    #[test]
    fn suggestions_match_name_or_address_and_leave_out_picked_ones() {
        let recipient = |name: &str, mail: &str| MailRecipient {
            email_address: Some(address(name, mail)),
        };
        let messages = [MailMessage {
            from: Some(recipient("Mara Lindqvist", "ml@example.com")),
            to_recipients: vec![recipient("Jonas", "jonas@example.com")],
            ..MailMessage::default()
        }];
        let found = [
            address("Mara L.", "ML@example.com"),
            address("Maria", "maria@example.com"),
        ];
        let names = |query: &str, chips: &[MailAddress]| -> Vec<String> {
            suggestions(&messages, &found, query, chips)
                .iter()
                .map(label)
                .collect()
        };
        assert_eq!(names("mar", &[]), ["Mara Lindqvist", "Maria"]);
        let picked = [address("", "Ml@example.com")];
        assert_eq!(names("mar", &picked), ["Maria"]);
        assert!(names(" ", &[]).is_empty());
    }

    #[test]
    fn a_name_that_looks_like_an_address_is_not_shown() {
        assert_eq!(label(&address("Mara", "m@example.com")), "Mara");
        assert_eq!(
            label(&address("boss@example.com", "other@example.net")),
            "other@example.net"
        );
    }
}
