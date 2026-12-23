//! The files of the open mail, between its recipients and its text. A click saves a file into
//! Downloads, and once saved shows it there, as file cards in chats do.

use gpui_kit::assets::IconName;
use gpui_kit::component::h_flex;
use gpui_kit::*;
use graph::{MailAttachment, MailFileKind, MailMessage};

use super::OutlookView;
use super::commands::web_link;
use super::compose_files::file_chip;
use super::reader::attachments_label;
use super::skin::skin;
use crate::app_state::AppState;
use crate::i18n::tr;
use crate::views::widgets::{icon, symbol};
use app_base::downloads::{self, DownloadState};
use app_base::format;
use state::outlook_mail::MailFiles;

pub const OUTLOOK_RECEIVED_TAG: &str = "outlook-reader/files";
const SYMBOL_SIZE: f32 = 16.;

impl OutlookView {
    /// `None` for a mail without files.
    pub(super) fn received_files(&self, message: &MailMessage, cx: &App) -> Option<AnyElement> {
        if !message.has_attachments {
            return None;
        }
        let received = &self.state.read(cx).outlook.received;
        let files = match received.of(&message.id) {
            MailFiles::Loading => return Some(attachments_label().into_any_element()),
            MailFiles::Failed => return Some(files_error(self.state.clone())),
            MailFiles::Listed([]) => return None,
            MailFiles::Listed(files) => files,
        };
        let chips = files.iter().map(|file| {
            let saved = received.save_state(&message.id, &file.id);
            received_chip(message, file, saved, &self.state)
        });
        Some(
            h_flex()
                .debug_selector(|| OUTLOOK_RECEIVED_TAG.into())
                .flex_wrap()
                .gap(px(6.))
                .pt(px(8.))
                .children(chips)
                .into_any_element(),
        )
    }
}

/// What a click on a file does.
enum Click {
    Save,
    /// A link to a cloud file has no contents in Graph; Outlook on the web opens it.
    OpenWeb(String),
    Nothing,
}

fn received_chip(
    message: &MailMessage,
    file: &MailAttachment,
    saved: Option<&DownloadState>,
    state: &Entity<AppState>,
) -> Stateful<Div> {
    let skin = skin();
    let id = format!("outlook-received-{}", file.id);
    let selector = id.clone();
    let click = match file.kind {
        MailFileKind::Link => web_link(message).map_or(Click::Nothing, Click::OpenWeb),
        _ => Click::Save,
    };
    let size = format::file_size_label(file.size);
    let look = downloads::button_look(saved);
    let (detail, detail_color, action, trailing) = match (&click, saved) {
        (Click::Nothing, _) => (size, skin.text_muted, None, None),
        (Click::OpenWeb(_), _) => {
            let mark = icon(IconName::ExternalLink, SYMBOL_SIZE, skin.icon_neutral);
            let label = tr("outlook.open_in_outlook");
            (label.clone(), skin.text_muted, Some(label), Some(mark))
        }
        (Click::Save, Some(DownloadState::Failed(reason))) => {
            let mark = symbol(look.symbol, SYMBOL_SIZE, skin.icon_neutral);
            (
                reason.clone(),
                skin.icon_red,
                Some(look.tooltip),
                Some(mark),
            )
        }
        (Click::Save, Some(DownloadState::Saving(_))) => {
            let mark = symbol(look.symbol, SYMBOL_SIZE, skin.text_disabled);
            let label = tr("base.download.saving");
            (label, skin.text_muted, Some(look.tooltip), Some(mark))
        }
        (Click::Save, _) => {
            let mark = symbol(look.symbol, SYMBOL_SIZE, skin.icon_neutral);
            (size, skin.text_muted, Some(look.tooltip), Some(mark))
        }
    };
    let tooltip = match action {
        Some(action) => format!("{}\n{action}", file.name),
        None => file.name.clone(),
    };
    let chip = file_chip(id, file.name.clone(), detail, detail_color, tooltip)
        .debug_selector(move || selector)
        .pr(px(10.))
        .children(trailing.map(|mark| mark.flex_none()));
    if matches!(click, Click::Nothing) {
        return chip;
    }
    let (state, message_id, file) = (state.clone(), message.id.clone(), file.clone());
    chip.cursor_pointer()
        .hover(move |chip| chip.bg(skin.stroke))
        .on_click(move |_, _, cx| match &click {
            Click::OpenWeb(link) => {
                let store = state.read(cx).store.clone();
                crate::external_browser::open_url(cx, &store, link);
            }
            Click::Save => state.update(cx, |state, cx| {
                state.open_outlook_file(&message_id, &file, cx)
            }),
            Click::Nothing => {}
        })
}

fn files_error(state: Entity<AppState>) -> AnyElement {
    let skin = skin();
    h_flex()
        .pt(px(8.))
        .items_center()
        .gap(px(8.))
        .text_size(px(12.))
        .text_color(skin.text_muted)
        .child(icon(IconName::Paperclip, 14., skin.text_muted))
        .child(tr("outlook.files_error"))
        .child(
            div()
                .id("outlook-retry-files")
                .text_color(skin.text)
                .cursor_pointer()
                .hover(|link| link.underline())
                .child(tr("common.retry"))
                .on_click(move |_, _, cx| {
                    state.update(cx, |state, cx| state.retry_outlook_files(cx));
                }),
        )
        .into_any_element()
}
