//! The files of the mail that is being written, under its subject.

use gpui_kit::assets::IconName;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use graph::MailAttachment;
use teams_core::FileKind;

use super::reader::attachments_label;
use super::skin::skin;
use crate::app_state::AppState;
use crate::format;
use crate::i18n::{tr, tr_with};
use crate::outlook_mail::{ComposeFiles, PendingFile};
use crate::views::widgets::icon;
use app_widgets::views::file_badge::file_badge;

pub const OUTLOOK_FILES_TAG: &str = "outlook-compose/files";
const CHIP_WIDTH: f32 = 230.;
const CHIP_HEIGHT: f32 = 44.;
const BADGE_SIZE: f32 = 28.;
/// About three rows of files. More of them scroll, so that the text keeps its room.
const MAX_HEIGHT: f32 = 160.;

/// `None` without files.
pub(super) fn file_row(
    state: &Entity<AppState>,
    compose_id: u64,
    files: &ComposeFiles,
    writing: bool,
) -> Option<AnyElement> {
    let unlisted = files.are_unlisted();
    let (attached, pending) = (files.attached(), files.pending());
    if attached.is_empty() && pending.is_empty() && !unlisted {
        return None;
    }
    let attached = attached.into_iter().map(|file| {
        let state = state.clone();
        let size = format::file_size_label(file.size);
        let remove = {
            let file = file.clone();
            move |cx: &mut App| {
                state.update(cx, |state, cx| {
                    state.remove_outlook_file(compose_id, &file, cx)
                });
            }
        };
        let id = chip_id(&file);
        chip(id, file.name, size, None, writing, remove)
    });
    let pending = pending.into_iter().map(|file| {
        let state = state.clone();
        let key = file.key;
        let remove = move |cx: &mut App| {
            state.update(cx, |state, cx| state.drop_outlook_file(compose_id, key, cx));
        };
        let id = format!("outlook-file-pending-{key}");
        let PendingFile { name, error, .. } = file;
        let progress = tr_with(
            "attachments.uploading",
            &[("percent", &file.percent.to_string())],
        );
        chip(id, name, progress, error, writing, remove)
    });
    Some(
        h_flex()
            .id("outlook-files")
            .debug_selector(|| OUTLOOK_FILES_TAG.into())
            .flex_none()
            .flex_wrap()
            .gap(px(6.))
            .mt(px(8.))
            .max_h(px(MAX_HEIGHT))
            .overflow_y_scroll()
            .when(unlisted, |row| row.child(attachments_label().w_full()))
            .children(attached)
            .children(pending)
            .into_any_element(),
    )
}

fn chip_id(file: &MailAttachment) -> String {
    format!("outlook-file-{}-{}", file.id, file.name)
}

fn chip(
    id: String,
    name: String,
    detail: String,
    error: Option<String>,
    writing: bool,
    remove: impl Fn(&mut App) + 'static,
) -> Stateful<Div> {
    let skin = skin();
    let tooltip = error.clone().unwrap_or_else(|| name.clone());
    let (detail, detail_color) = match error {
        Some(error) => (error, skin.icon_red),
        None => (detail, skin.text_muted),
    };
    let button_id = SharedString::from(format!("{id}-remove"));
    file_chip(id, name, detail, detail_color, tooltip)
        .pr(px(4.))
        .when(writing, |chip| {
            chip.child(
                div()
                    .id(button_id.clone())
                    .debug_selector(|| button_id.to_string())
                    .flex_none()
                    .p(px(5.))
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(move |button| button.bg(skin.stroke))
                    .tooltip(|window, cx| Tooltip::new(tr("common.remove")).build(window, cx))
                    .child(icon(IconName::Close, 14., skin.icon_neutral))
                    .on_click(move |_, _, cx| remove(cx)),
            )
        })
}

/// A file as a chip: its kind, name and one line below the name.
pub(super) fn file_chip(
    id: String,
    name: String,
    detail: String,
    detail_color: Hsla,
    tooltip: String,
) -> Stateful<Div> {
    let skin = skin();
    h_flex()
        .id(SharedString::from(id))
        .flex_none()
        .w(px(CHIP_WIDTH))
        .max_w_full()
        .h(px(CHIP_HEIGHT))
        .items_center()
        .gap(px(8.))
        .pl(px(8.))
        .rounded(px(4.))
        .bg(skin.hover)
        .tooltip(move |window, cx| Tooltip::new(tooltip.clone()).build(window, cx))
        .child(file_badge(FileKind::from_name(&name), BADGE_SIZE))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.))
                        .line_height(px(17.))
                        .text_color(skin.text)
                        .child(name),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(detail_color)
                        .child(detail),
                ),
        )
}
