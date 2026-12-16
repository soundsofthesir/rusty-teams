//! The commands on a mail: in the command bar, on the open mail and in a row's context menu.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{Disableable as _, Icon, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use graph::{MailMessage, MailReply};

use super::skin::{Skin, skin};
use super::{OUTLOOK_COMMANDS_TAG, OUTLOOK_REFRESH_TAG, OutlookView, folders};
use crate::app_state::AppState;
use crate::i18n::tr;
use crate::outlook_mail::OutlookMailState;
use crate::views::widgets::{icon, menu_icon};

const BUTTON_SIZE: f32 = 32.;
const ICON_SIZE: f32 = 18.;
const MOVE_MENU_HEIGHT: f32 = 360.;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum MailCommand {
    Delete,
    Archive,
    Reply(MailReply),
    ToggleRead,
    ToggleFlag,
}

pub(super) const REPLIES: [MailCommand; 3] = [
    MailCommand::Reply(MailReply::Reply),
    MailCommand::Reply(MailReply::ReplyAll),
    MailCommand::Reply(MailReply::Forward),
];

impl MailCommand {
    fn id(self) -> &'static str {
        match self {
            MailCommand::Delete => "delete",
            MailCommand::Archive => "archive",
            MailCommand::Reply(MailReply::Reply) => "reply",
            MailCommand::Reply(MailReply::ReplyAll) => "reply-all",
            MailCommand::Reply(MailReply::Forward) => "forward",
            MailCommand::ToggleRead => "read",
            MailCommand::ToggleFlag => "flag",
        }
    }

    fn icon(self, message: Option<&MailMessage>) -> Icon {
        let name = match self {
            MailCommand::Delete => IconName::Trash,
            MailCommand::Archive => IconName::Archive,
            MailCommand::Reply(MailReply::Reply) => IconName::Reply,
            MailCommand::Reply(MailReply::ReplyAll) => IconName::ReplyAll,
            MailCommand::Reply(MailReply::Forward) => IconName::Reply,
            MailCommand::ToggleRead if message.is_some_and(|message| message.is_read) => {
                IconName::Mail
            }
            MailCommand::ToggleRead => IconName::MailOpen,
            MailCommand::ToggleFlag => IconName::Flag,
        };
        // Outlook's forward arrow is its reply arrow mirrored; the app's own one has two heads.
        if self == MailCommand::Reply(MailReply::Forward) {
            menu_icon(name).transform(Transformation::scale(size(-1., 1.)))
        } else {
            menu_icon(name)
        }
    }

    fn tint(self, skin: &Skin) -> Hsla {
        match self {
            MailCommand::Delete | MailCommand::ToggleRead => skin.icon_neutral,
            MailCommand::Archive => skin.icon_green,
            MailCommand::Reply(MailReply::Forward) => skin.icon_blue,
            MailCommand::Reply(_) => skin.icon_purple,
            MailCommand::ToggleFlag => skin.icon_red,
        }
    }

    /// What the command does to this mail.
    fn label(self, message: Option<&MailMessage>) -> String {
        tr(match self {
            MailCommand::Delete => "outlook.delete",
            MailCommand::Archive => "outlook.archive",
            MailCommand::Reply(MailReply::Reply) => "outlook.reply",
            MailCommand::Reply(MailReply::ReplyAll) => "outlook.reply_all",
            MailCommand::Reply(MailReply::Forward) => "outlook.forward",
            MailCommand::ToggleRead if message.is_some_and(|message| message.is_read) => {
                "outlook.mark_unread"
            }
            MailCommand::ToggleRead => "outlook.mark_read",
            MailCommand::ToggleFlag if message.is_some_and(MailMessage::is_flagged) => {
                "outlook.clear_flag"
            }
            MailCommand::ToggleFlag => "outlook.flag",
        })
    }

    /// The text beside the icon when the command bar has room for it.
    fn bar_label(self) -> Option<String> {
        match self {
            MailCommand::Delete | MailCommand::Archive => Some(self.label(None)),
            MailCommand::ToggleRead => Some(tr("outlook.read_unread")),
            MailCommand::Reply(_) | MailCommand::ToggleFlag => None,
        }
    }

    pub(super) fn enabled(self, message: &MailMessage, outlook: &OutlookMailState) -> bool {
        match self {
            MailCommand::Delete => outlook.can_delete(),
            MailCommand::Archive => outlook.can_archive(),
            MailCommand::Reply(_) => !message.is_draft,
            MailCommand::ToggleRead | MailCommand::ToggleFlag => true,
        }
    }

    fn run(self, message: &MailMessage, state: &Entity<AppState>, cx: &mut App) {
        state.update(cx, |state, cx| match self {
            MailCommand::Delete => state.delete_outlook_message(&message.id, cx),
            MailCommand::Archive => state.archive_outlook_message(&message.id, cx),
            MailCommand::Reply(reply) => state.reply_to_outlook_message(&message.id, reply, cx),
            MailCommand::ToggleRead => state.set_outlook_read(&message.id, !message.is_read, cx),
            MailCommand::ToggleFlag => {
                state.set_outlook_flagged(&message.id, !message.is_flagged(), cx)
            }
        });
    }
}

impl OutlookView {
    pub(super) fn command_bar(&self, labels: bool, cx: &App) -> Div {
        let skin = skin();
        let outlook = &self.state.read(cx).outlook;
        let message = outlook.selected_message();
        let compose_state = self.state.clone();
        let refresh_state = self.state.clone();
        let button = |command: MailCommand| {
            command_button(
                "outlook-bar",
                command,
                message,
                outlook,
                labels,
                &self.state,
            )
        };
        h_flex()
            .debug_selector(|| OUTLOOK_COMMANDS_TAG.into())
            .flex_none()
            .h(px(40.))
            .mx(px(8.))
            .mt(px(8.))
            .px(px(4.))
            .items_center()
            .rounded(px(8.))
            .bg(skin.panel)
            .shadow_sm()
            .overflow_hidden()
            .child(
                h_flex()
                    .id("outlook-new-email")
                    .flex_none()
                    .h(px(BUTTON_SIZE))
                    .px(px(12.))
                    .gap(px(6.))
                    .items_center()
                    .rounded(px(4.))
                    .bg(skin.button)
                    .hover(move |button| button.bg(skin.button_hover))
                    .cursor_pointer()
                    .text_size(px(14.))
                    .text_color(skin.on_button)
                    .child(icon(IconName::Pencil, ICON_SIZE, skin.on_button))
                    .child(tr("outlook.new_email"))
                    .on_click(move |_, _, cx| {
                        compose_state.update(cx, |state, cx| state.compose_outlook_mail(cx));
                    }),
            )
            .child(divider())
            .child(button(MailCommand::Delete))
            .child(button(MailCommand::Archive))
            .child(self.move_button(message, outlook, labels))
            .child(divider())
            .children(REPLIES.map(button))
            .child(divider())
            .child(button(MailCommand::ToggleRead))
            .child(button(MailCommand::ToggleFlag))
            .child(divider())
            .child(self.open_web_button(message, outlook))
            .child(
                bar_button(
                    "outlook-refresh",
                    menu_icon(IconName::RefreshCw),
                    skin.icon_neutral,
                    None,
                    tr("outlook.refresh"),
                    true,
                )
                .debug_selector(|| OUTLOOK_REFRESH_TAG.into())
                .on_click(move |_, _, cx| {
                    refresh_state.update(cx, |state, cx| state.refresh_outlook_mail(cx));
                }),
            )
    }

    fn open_web_button(
        &self,
        message: Option<&MailMessage>,
        outlook: &OutlookMailState,
    ) -> Stateful<Div> {
        // An open draft has its own button, which saves it first.
        let link = message
            .filter(|message| !outlook.edits_draft(&message.id))
            .and_then(web_link);
        let state = self.state.clone();
        let button = bar_button(
            "outlook-open-web",
            menu_icon(IconName::ExternalLink),
            skin().icon_neutral,
            None,
            tr("outlook.open_in_outlook"),
            link.is_some(),
        );
        match link {
            Some(link) => button.on_click(move |_, _, cx| {
                let store = state.read(cx).store.clone();
                crate::external_browser::open_url(cx, &store, &link);
            }),
            None => button,
        }
    }

    fn move_button(
        &self,
        message: Option<&MailMessage>,
        outlook: &OutlookMailState,
        labels: bool,
    ) -> AnyElement {
        let skin = skin();
        let enabled = message.is_some();
        let (tint, text) = if enabled {
            (skin.icon_blue, skin.text)
        } else {
            (skin.text_disabled, skin.text_disabled)
        };
        let button = Button::new("outlook-bar-move")
            .ghost()
            .h(px(BUTTON_SIZE))
            .px(px(7.))
            .rounded(px(4.))
            .disabled(!enabled)
            .when(!labels, |button| button.tooltip(tr("outlook.move_to")))
            .child(
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .text_size(px(14.))
                    .text_color(text)
                    .child(icon(IconName::FolderInput, ICON_SIZE, tint))
                    .when(labels, |button| button.child(tr("outlook.move_to"))),
            );
        let Some(message) = message else {
            return button.into_any_element();
        };
        let menu = MoveMenu::new(message, outlook, &self.state);
        button
            .dropdown_menu(move |popup, _, _| menu.fill(popup))
            .into_any_element()
    }
}

/// The mail in Outlook on the web. A draft opens there for writing.
fn web_link(message: &MailMessage) -> Option<String> {
    let link = message
        .web_link
        .as_deref()
        .map(str::trim)
        .filter(|link| !link.is_empty())?;
    let draft = message
        .is_draft
        .then(|| teams_core::outlook_draft_link(link))
        .flatten();
    Some(draft.unwrap_or_else(|| link.to_owned()))
}

/// One command as an icon button, with its text when `labels`.
pub(super) fn command_button(
    place: &'static str,
    command: MailCommand,
    message: Option<&MailMessage>,
    outlook: &OutlookMailState,
    labels: bool,
    state: &Entity<AppState>,
) -> Stateful<Div> {
    let enabled = message.is_some_and(|message| command.enabled(message, outlook));
    let button = bar_button(
        format!("{place}-{}", command.id()),
        command.icon(message),
        command.tint(&skin()),
        labels.then(|| command.bar_label()).flatten(),
        command.label(message),
        enabled,
    );
    match message.filter(|_| enabled) {
        Some(message) => {
            let (message, state) = (message.clone(), state.clone());
            button.on_click(move |_, _, cx| command.run(&message, &state, cx))
        }
        None => button,
    }
}

fn bar_button(
    id: impl Into<SharedString>,
    icon: Icon,
    tint: Hsla,
    label: Option<String>,
    tooltip: String,
    enabled: bool,
) -> Stateful<Div> {
    let skin = skin();
    let (tint, text) = if enabled {
        (tint, skin.text)
    } else {
        (skin.text_disabled, skin.text_disabled)
    };
    let has_label = label.is_some();
    h_flex()
        .id(id.into())
        .flex_none()
        .h(px(BUTTON_SIZE))
        .min_w(px(BUTTON_SIZE))
        .px(px(7.))
        .gap(px(6.))
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .text_size(px(14.))
        .text_color(text)
        .when(enabled, |button| {
            button
                .cursor_pointer()
                .hover(move |button| button.bg(skin.hover))
        })
        .when(enabled && !has_label, |button| {
            button.tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        })
        .child(icon.size(px(ICON_SIZE)).text_color(tint))
        .children(label)
}

fn divider() -> Div {
    div()
        .flex_none()
        .w(px(1.))
        .h(px(20.))
        .mx(px(6.))
        .bg(skin().stroke)
}

/// The folders a mail can go to.
#[derive(Clone)]
struct MoveMenu {
    folders: Vec<(String, String)>,
    message_id: String,
    state: Entity<AppState>,
}

impl MoveMenu {
    fn new(message: &MailMessage, outlook: &OutlookMailState, state: &Entity<AppState>) -> Self {
        MoveMenu {
            folders: outlook
                .folders
                .iter()
                .filter(|folder| outlook.selected_folder_id.as_ref() != Some(&folder.id))
                .map(|folder| (folder.id.clone(), folders::name(folder)))
                .collect(),
            message_id: message.id.clone(),
            state: state.clone(),
        }
    }

    fn fill(&self, popup: PopupMenu) -> PopupMenu {
        let popup = popup.max_h(px(MOVE_MENU_HEIGHT)).scrollable(true);
        self.folders.iter().fold(popup, |popup, (id, name)| {
            let (id, message_id) = (id.clone(), self.message_id.clone());
            let state = self.state.clone();
            popup.item(PopupMenuItem::new(name.clone()).on_click(move |_, _, cx| {
                state.update(cx, |state, cx| {
                    state.move_outlook_message(&message_id, &id, cx)
                });
            }))
        })
    }
}

/// The context menu of a mail in the list.
#[derive(Clone)]
pub(super) struct MailMenu {
    message: MailMessage,
    /// Per group, with a line between the groups.
    commands: Vec<Vec<(MailCommand, bool)>>,
    move_menu: MoveMenu,
    state: Entity<AppState>,
}

impl MailMenu {
    pub(super) fn new(
        message: &MailMessage,
        outlook: &OutlookMailState,
        state: &Entity<AppState>,
    ) -> Self {
        let group = |commands: &[MailCommand]| {
            commands
                .iter()
                .map(|command| (*command, command.enabled(message, outlook)))
                .collect()
        };
        MailMenu {
            message: message.clone(),
            commands: vec![
                group(&REPLIES),
                group(&[MailCommand::ToggleRead, MailCommand::ToggleFlag]),
                group(&[MailCommand::Delete, MailCommand::Archive]),
            ],
            move_menu: MoveMenu::new(message, outlook, state),
            state: state.clone(),
        }
    }

    pub(super) fn fill(
        &self,
        popup: PopupMenu,
        window: &mut Window,
        cx: &mut Context<PopupMenu>,
    ) -> PopupMenu {
        let popup = self
            .commands
            .iter()
            .enumerate()
            .fold(popup, |popup, (index, group)| {
                let popup = if index > 0 { popup.separator() } else { popup };
                group.iter().fold(popup, |popup, (command, enabled)| {
                    popup.item(self.item(*command, *enabled))
                })
            });
        let move_menu = self.move_menu.clone();
        popup.submenu_with_icon(
            Some(menu_icon(IconName::FolderInput)),
            tr("outlook.move_to"),
            window,
            cx,
            move |popup, _, _| move_menu.fill(popup),
        )
    }

    fn item(&self, command: MailCommand, enabled: bool) -> PopupMenuItem {
        let (message, state) = (self.message.clone(), self.state.clone());
        PopupMenuItem::new(command.label(Some(&message)))
            .icon(command.icon(Some(&message)))
            .disabled(!enabled)
            .on_click(move |_, _, cx| command.run(&message, &state, cx))
    }
}

#[cfg(test)]
mod tests {
    use graph::{MailFlag, MailMessage, MailReply};

    use super::MailCommand;
    use crate::outlook_mail::OutlookMailState;

    fn mailbox(open_folder: &str) -> OutlookMailState {
        let mut outlook = OutlookMailState::default();
        outlook.default_folders.deleted = Some("deleted".to_owned());
        outlook.selected_folder_id = Some(open_folder.to_owned());
        outlook
    }

    #[test]
    fn read_and_flag_name_the_opposite_of_what_the_mail_is() {
        let label = |command: MailCommand, message: &MailMessage| command.label(Some(message));
        let mut message = MailMessage::default();
        assert_eq!(label(MailCommand::ToggleRead, &message), "Mark as read");
        assert_eq!(label(MailCommand::ToggleFlag, &message), "Flag");
        message.is_read = true;
        message.flag = Some(MailFlag::new(true));
        assert_eq!(label(MailCommand::ToggleRead, &message), "Mark as unread");
        assert_eq!(label(MailCommand::ToggleFlag, &message), "Clear flag");
    }

    #[test]
    fn a_draft_has_no_reply_and_deleted_mail_is_not_deleted_again() {
        let reply = MailCommand::Reply(MailReply::Reply);
        let mut message = MailMessage::default();
        assert!(reply.enabled(&message, &mailbox("inbox")));
        assert!(MailCommand::Delete.enabled(&message, &mailbox("inbox")));
        assert!(!MailCommand::Delete.enabled(&message, &mailbox("deleted")));
        assert!(!MailCommand::Archive.enabled(&message, &mailbox("inbox")));
        message.is_draft = true;
        assert!(!reply.enabled(&message, &mailbox("drafts")));
    }
}
