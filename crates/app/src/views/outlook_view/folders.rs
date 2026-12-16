//! The folder pane: favourites, then every folder of the mailbox.

use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{Icon, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use graph::MailFolder;

use super::skin::skin;
use super::{OUTLOOK_FOLDERS_TAG, OutlookView, error_block, notice};
use crate::i18n::tr;
use crate::outlook_mail::OutlookMailState;
use crate::views::widgets::{filled_icon, icon};

const ROW_HEIGHT: f32 = 36.;
const ICON_SIZE: f32 = 18.;

impl OutlookView {
    pub(super) fn folder_pane(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let skin = skin();
        let state = self.state.read(cx);
        let outlook = &state.outlook;
        let mut list = v_flex()
            .id("outlook-folders")
            .flex_1()
            .min_h_0()
            .px(px(8.))
            .pb(px(10.))
            .overflow_y_scrollbar()
            .track_scroll(&self.folders_scroll);
        if let Some(error) = &outlook.folders_error {
            list = list.child(error_block(
                error.clone(),
                "outlook-retry-folders",
                self.state.clone(),
            ));
        } else if outlook.folders.is_empty() {
            list = list.child(notice(tr(if outlook.folders_loading {
                "outlook.loading"
            } else {
                "outlook.empty_folders"
            })));
        } else {
            let mailbox = if state.own_email.is_empty() {
                tr("rail.outlook")
            } else {
                state.own_email.clone()
            };
            list = list.child(
                section(
                    "outlook-favourites",
                    tr("outlook.favourites"),
                    self.favourites_collapsed,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.favourites_collapsed = !this.favourites_collapsed;
                    cx.notify();
                })),
            );
            if !self.favourites_collapsed {
                list = list.children(
                    favourites(outlook)
                        .into_iter()
                        .map(|folder| self.folder_row("favourite", folder, false, outlook)),
                );
            }
            list = list.child(div().flex_none().h(px(20.))).child(
                section("outlook-mailbox", mailbox, self.mailbox_collapsed).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.mailbox_collapsed = !this.mailbox_collapsed;
                        cx.notify();
                    },
                )),
            );
            if !self.mailbox_collapsed {
                list = list.children(outlook.folders.iter().map(|folder| {
                    let selected = outlook.selected_folder_id.as_deref() == Some(&folder.id);
                    self.folder_row("folder", folder, selected, outlook)
                }));
            }
        }
        v_flex()
            .debug_selector(|| OUTLOOK_FOLDERS_TAG.into())
            .w(px(width))
            .h_full()
            .flex_none()
            .bg(skin.canvas)
            .child(list)
    }

    fn folder_row(
        &self,
        kind: &str,
        folder: &MailFolder,
        selected: bool,
        outlook: &OutlookMailState,
    ) -> AnyElement {
        let skin = skin();
        let state = self.state.clone();
        let folder_id = folder.id.clone();
        let count = folder_count(folder, outlook);
        h_flex()
            .id(SharedString::from(format!("outlook-{kind}-{}", folder.id)))
            .h(px(ROW_HEIGHT))
            .flex_none()
            .w_full()
            .items_center()
            .gap(px(8.))
            .pl(px(28.))
            .pr(px(8.))
            .rounded(px(4.))
            .cursor_pointer()
            .text_size(px(14.))
            .text_color(skin.text)
            .when(selected, |row| {
                row.bg(skin.folder_selected)
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!selected, |row| row.hover(move |row| row.bg(skin.hover)))
            .child(folder_icon(folder, selected, outlook))
            .child(div().flex_1().min_w_0().truncate().child(name(folder)))
            .children(count.map(|count| {
                let (text, color) = match count {
                    FolderCount::Unread(count) => (count.to_string(), skin.count),
                    FolderCount::Total(count) => (format!("[{count}]"), skin.text_muted),
                };
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color)
                    .child(text)
            }))
            .on_click(move |_, _, cx| {
                state.update(cx, |state, cx| state.select_outlook_folder(&folder_id, cx));
            })
            .into_any_element()
    }
}

fn section(id: &'static str, label: String, collapsed: bool) -> Stateful<Div> {
    let skin = skin();
    h_flex()
        .id(id)
        .h(px(ROW_HEIGHT))
        .flex_none()
        .w_full()
        .items_center()
        .gap(px(6.))
        .pl(px(4.))
        .pr(px(8.))
        .rounded(px(4.))
        .cursor_pointer()
        .hover(move |row| row.bg(skin.hover))
        .child(icon(
            if collapsed {
                IconName::ChevronRight
            } else {
                IconName::ChevronDown
            },
            16.,
            skin.text_soft,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(skin.text)
                .child(label),
        )
}

pub(super) fn name(folder: &MailFolder) -> String {
    if folder.name().is_empty() {
        tr("outlook.unnamed_folder")
    } else {
        folder.name().to_owned()
    }
}

/// Outlook's default favourites. Graph does not expose the ones the user picked.
fn favourites(outlook: &OutlookMailState) -> Vec<&MailFolder> {
    let defaults = &outlook.default_folders;
    [&outlook.inbox_id, &defaults.sent, &defaults.deleted]
        .into_iter()
        .flatten()
        .filter_map(|id| outlook.folders.iter().find(|folder| folder.id == *id))
        .collect()
}

#[derive(Debug, PartialEq, Eq)]
enum FolderCount {
    Unread(u32),
    Total(u32),
}

/// Drafts and Junk Email count every mail, in brackets; the others count unread ones.
fn folder_count(folder: &MailFolder, outlook: &OutlookMailState) -> Option<FolderCount> {
    let defaults = &outlook.default_folders;
    let id = Some(&folder.id);
    if id == defaults.drafts.as_ref() || id == defaults.junk.as_ref() {
        (folder.total_item_count > 0).then_some(FolderCount::Total(folder.total_item_count))
    } else {
        (folder.unread_item_count > 0).then_some(FolderCount::Unread(folder.unread_item_count))
    }
}

fn folder_icon(folder: &MailFolder, selected: bool, outlook: &OutlookMailState) -> Icon {
    let color = skin().text_soft;
    let defaults = &outlook.default_folders;
    let id = Some(&folder.id);
    let name = if id == outlook.inbox_id.as_ref() {
        IconName::Inbox
    } else if id == defaults.sent.as_ref() {
        IconName::Send
    } else if id == defaults.drafts.as_ref() {
        IconName::Pencil
    } else if id == defaults.deleted.as_ref() {
        IconName::Trash
    } else if id == defaults.junk.as_ref() {
        IconName::FolderMinus
    } else {
        IconName::Folder
    };
    if selected {
        filled_icon(name, ICON_SIZE, color)
    } else {
        icon(name, ICON_SIZE, color)
    }
}

#[cfg(test)]
mod tests {
    use graph::MailFolder;

    use super::{FolderCount, favourites, folder_count};
    use crate::outlook_mail::OutlookMailState;

    fn folder(id: &str, unread: u32, total: u32) -> MailFolder {
        MailFolder {
            id: id.to_owned(),
            display_name: id.to_owned(),
            parent_folder_id: None,
            child_folder_count: 0,
            unread_item_count: unread,
            total_item_count: total,
        }
    }

    fn mailbox() -> OutlookMailState {
        let mut outlook = OutlookMailState::default();
        outlook.folders = vec![
            folder("deleted", 4, 9),
            folder("drafts", 0, 45),
            folder("inbox", 7, 80),
            folder("sent", 0, 12),
        ];
        outlook.inbox_id = Some("inbox".to_owned());
        outlook.default_folders.drafts = Some("drafts".to_owned());
        outlook.default_folders.sent = Some("sent".to_owned());
        outlook.default_folders.deleted = Some("deleted".to_owned());
        outlook
    }

    #[test]
    fn favourites_are_inbox_sent_and_deleted_in_that_order() {
        let mut outlook = mailbox();
        let ids = |outlook: &OutlookMailState| -> Vec<String> {
            favourites(outlook)
                .iter()
                .map(|folder| folder.id.clone())
                .collect()
        };
        assert_eq!(ids(&outlook), ["inbox", "sent", "deleted"]);
        outlook.default_folders.sent = None;
        assert_eq!(ids(&outlook), ["inbox", "deleted"]);
    }

    #[test]
    fn drafts_count_every_mail_and_other_folders_the_unread_ones() {
        let outlook = mailbox();
        let count = |index: usize| folder_count(&outlook.folders[index], &outlook);
        assert_eq!(count(0), Some(FolderCount::Unread(4)));
        assert_eq!(count(1), Some(FolderCount::Total(45)));
        assert_eq!(count(2), Some(FolderCount::Unread(7)));
        assert_eq!(count(3), None);
    }
}
