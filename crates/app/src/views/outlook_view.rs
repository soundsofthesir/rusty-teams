//! Native Outlook mail tab, laid out like Outlook on the web: command bar, folders, message list
//! and reading pane. Sizes are measured there; colours are in `skin`.

mod body_text;
mod commands;
mod compose;
mod compose_files;
mod day_group;
mod folders;
mod messages;
mod reader;
mod reader_files;
mod recipients;
mod skin;

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use graph::MailMessage;

use self::compose::ComposePane;
pub use self::compose::{OUTLOOK_ATTACH_TAG, OUTLOOK_COMPOSE_TAG, OUTLOOK_SEND_TAG};
pub use self::compose_files::OUTLOOK_FILES_TAG;
use self::day_group::DayGroup;
use self::messages::RowTop;
pub use self::reader_files::OUTLOOK_RECEIVED_TAG;
use self::skin::{avatar_colors, skin};
use super::avatar::person_avatar;
use super::title_bar::MailSearchBox;
use crate::app_state::{AppEvent, AppState};
use crate::data::AvatarState;
use crate::format;
use crate::i18n::tr;

pub const OUTLOOK_TAG: &str = "shell/islands/outlook";
pub const OUTLOOK_FOLDERS_TAG: &str = "shell/islands/outlook/folders";
pub const OUTLOOK_LIST_TAG: &str = "shell/islands/outlook/list";
pub const OUTLOOK_READER_TAG: &str = "shell/islands/outlook/reader";
pub const OUTLOOK_COMMANDS_TAG: &str = "outlook-commands";
pub const OUTLOOK_LAST_COMMAND_TAG: &str = "outlook-commands/last";
pub const OUTLOOK_REFRESH_TAG: &str = "outlook-refresh";
pub const COMPACT_WIDTH: f32 = 760.;
const MEDIUM_WIDTH: f32 = 1040.;
const FOLDER_WIDTH: f32 = 214.;
const MEDIUM_FOLDER_WIDTH: f32 = 188.;
const NARROW_FOLDER_WIDTH: f32 = 168.;
const LIST_WIDTH: f32 = 353.;
const MEDIUM_LIST_WIDTH: f32 = 290.;
const PANEL_HEADER_HEIGHT: f32 = 55.;

pub struct OutlookView {
    state: Entity<AppState>,
    folders_scroll: ScrollHandle,
    messages_scroll: ScrollHandle,
    row_tops: Vec<RowTop>,
    reader_scroll: ScrollHandle,
    collapsed_days: HashSet<DayGroup>,
    favourites_collapsed: bool,
    /// The open folder was chosen in Favourites, so it shows as selected there.
    favourite_open: bool,
    mailbox_collapsed: bool,
    compose: Option<Entity<ComposePane>>,
    /// The title bar's search box while this tab is open.
    search: MailSearchBox,
    /// The search the list showed when the box was last in step with it.
    shown_search: Option<String>,
    _observation: Subscription,
    _search_events: Subscription,
}

fn outlook_event(event: &AppEvent) -> bool {
    matches!(
        event,
        AppEvent::Outlook
            | AppEvent::Status
            | AppEvent::Refresh
            | AppEvent::Directory
            | AppEvent::Settings(_)
    )
}

impl OutlookView {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let observation =
            cx.subscribe_in(&state, window, |this, _, event: &AppEvent, window, cx| {
                if matches!(event, AppEvent::Outlook) {
                    this.follow_search(window, cx);
                    this.keep_list_steady(cx);
                    this.follow_compose(window, cx);
                    this.request_sender_photos(cx);
                }
                if outlook_event(event) {
                    cx.notify();
                }
            });
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(tr("outlook.search_hint")));
        let search_events = cx.subscribe_in(&input, window, Self::on_search_event);
        let search = MailSearchBox {
            input,
            shown: Rc::new(Cell::new(false)),
        };
        OutlookView {
            state,
            folders_scroll: ScrollHandle::new(),
            messages_scroll: ScrollHandle::new(),
            row_tops: Vec::new(),
            reader_scroll: ScrollHandle::new(),
            collapsed_days: HashSet::new(),
            favourites_collapsed: false,
            favourite_open: true,
            mailbox_collapsed: false,
            compose: None,
            search,
            shown_search: None,
            _observation: observation,
            _search_events: search_events,
        }
    }

    pub fn search_box(&self) -> MailSearchBox {
        self.search.clone()
    }

    /// Enter searches; emptying the box goes back to the open folder.
    fn on_search_event(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = input.read(cx).value().to_string();
        match event {
            InputEvent::PressEnter { .. } => self
                .state
                .update(cx, |state, cx| state.search_outlook_mail(&query, cx)),
            InputEvent::Change if query.trim().is_empty() => self
                .state
                .update(cx, |state, cx| state.clear_outlook_search(cx)),
            _ => {}
        }
    }

    /// Picking a folder ends a search, and then the box empties too.
    fn follow_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let search = self.state.read(cx).outlook.search.clone();
        if search.is_none() && self.shown_search.is_some() {
            self.search
                .input
                .update(cx, |input, cx| input.set_value("", window, cx));
        }
        self.shown_search = search;
    }

    /// One pane per mail that is being written.
    fn follow_compose(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let outlook = &self.state.read(cx).outlook;
        let Some(compose) = outlook.compose.clone() else {
            self.compose = None;
            return;
        };
        if self.compose.as_ref().map(|pane| pane.read(cx).id) == Some(compose.id) {
            return;
        }
        let take_focus = outlook.visible && compose.error.is_none();
        let state = self.state.clone();
        let pane = cx.new(|cx| ComposePane::new(state, &compose, window, cx));
        if take_focus {
            pane.update(cx, |pane, cx| pane.focus(compose.reply(), window, cx));
        }
        self.compose = Some(pane);
    }

    /// Only senders of the account's own mail domain: the directory knows no others.
    fn request_sender_photos(&self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            let Some(domain) = mail_domain(&state.own_email) else {
                return;
            };
            let addresses: Vec<String> = state
                .outlook
                .messages
                .iter()
                .filter_map(sender_address)
                .filter(|address| mail_domain(address).as_deref() == Some(domain.as_str()))
                .map(str::to_owned)
                .collect();
            state.request_address_avatars(addresses, cx);
        });
    }

    fn sender_avatar(&self, message: &MailMessage, size: f32, cx: &App) -> AnyElement {
        let directory = &self.state.read(cx).directory;
        let name = message.sender_label();
        let photo = sender_address(message)
            .and_then(|address| directory.user_id_for_address(address))
            .filter(|user_id| {
                matches!(
                    directory.avatar(user_id),
                    Some(AvatarState::Ready(_) | AvatarState::Icon(_))
                )
            });
        if let Some(user_id) = photo {
            return person_avatar(directory, Some(user_id), &name, size);
        }
        let (fill, text) = avatar_colors(sender_address(message).unwrap_or(&name));
        div()
            .size(px(size))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(fill)
            .text_color(text)
            .text_size(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(format::initials(&name))
            .into_any_element()
    }
}

fn sender_address(message: &MailMessage) -> Option<&str> {
    message.from.as_ref().and_then(|from| from.address())
}

fn mail_domain(address: &str) -> Option<String> {
    address
        .trim()
        .rsplit_once('@')
        .map(|(_, domain)| domain.to_lowercase())
        .filter(|domain| !domain.is_empty())
}

fn subject_label(message: &MailMessage) -> String {
    message
        .subject
        .as_deref()
        .map(str::trim)
        .filter(|subject| !subject.is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| tr("outlook.no_subject"))
}

fn sender_name(message: &MailMessage) -> String {
    let sender = message.sender_label();
    if sender.is_empty() {
        tr("outlook.unknown_sender")
    } else {
        sender
    }
}

fn notice(text: String) -> Div {
    v_flex()
        .w_full()
        .items_center()
        .px(px(16.))
        .py(px(32.))
        .text_size(px(14.))
        .text_color(skin().text_muted)
        .child(text)
}

fn error_block(message: String, id: &'static str, state: Entity<AppState>) -> Div {
    let skin = skin();
    notice(message).gap(px(10.)).child(
        div()
            .id(id)
            .px(px(12.))
            .py(px(6.))
            .rounded(px(4.))
            .border_1()
            .border_color(skin.stroke)
            .text_color(skin.text)
            .cursor_pointer()
            .hover(move |button| button.bg(skin.hover))
            .child(tr("common.retry"))
            .on_click(move |_, _, cx| {
                state.update(cx, |state, cx| state.retry_outlook_mail(cx));
            }),
    )
}

impl Render for OutlookView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let skin = skin();
        let window_width = f32::from(window.viewport_size().width);
        let reading =
            self.compose.is_some() || self.state.read(cx).outlook.selected_message_id.is_some();
        let compact = window_width < COMPACT_WIDTH;
        let medium = window_width < MEDIUM_WIDTH;
        let panes = h_flex().flex_1().min_h_0().w_full().pt(px(8.)).pr(px(8.));
        let panes = if compact && reading {
            panes.pl(px(8.)).child(self.reader_pane(true, cx))
        } else if compact {
            panes
                .child(self.folder_pane(NARROW_FOLDER_WIDTH, cx))
                .child(self.message_list(None, cx))
        } else {
            let (folders, list) = if medium {
                (MEDIUM_FOLDER_WIDTH, MEDIUM_LIST_WIDTH)
            } else {
                (FOLDER_WIDTH, LIST_WIDTH)
            };
            panes
                .child(self.folder_pane(folders, cx))
                .child(self.message_list(Some(list), cx))
                .child(self.reader_pane(false, cx))
        };
        v_flex()
            .debug_selector(|| OUTLOOK_TAG.into())
            .flex_1()
            .min_w_0()
            .size_full()
            .rounded(px(10.))
            .bg(skin.canvas)
            .overflow_hidden()
            .child(self.command_bar(!medium, cx))
            .child(panes)
    }
}

#[cfg(test)]
mod tests {
    use super::mail_domain;

    #[test]
    fn a_mail_domain_ignores_case_and_needs_an_address() {
        assert_eq!(
            mail_domain(" Mara@Example.COM "),
            Some("example.com".to_owned())
        );
        assert_eq!(mail_domain("Mara"), None);
        assert_eq!(mail_domain("mara@"), None);
    }
}
