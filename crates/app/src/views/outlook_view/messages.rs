//! The message list, grouped by date.

use chrono::{DateTime, Datelike, Local, NaiveDate, Utc};
use gpui_kit::assets::IconName;
use gpui_kit::component::menu::ContextMenuExt as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use graph::MailMessage;

use super::commands::MailMenu;
use super::day_group::DayGroup;
use super::folders;
use super::skin::skin;
use super::{
    OUTLOOK_LIST_TAG, OutlookView, PANEL_HEADER_HEIGHT, error_block, notice, sender_name,
    subject_label,
};
use crate::format::{self, WeekdayWidth, Zone};
use crate::i18n::tr;
use crate::views::widgets::icon;

const ROW_HEIGHT: f32 = 77.;
const DAY_HEIGHT: f32 = 37.;
const AVATAR_SIZE: f32 = 32.;
/// Left edge of the avatar, and of the text beside it.
const AVATAR_LEFT: f32 = 32.;
const TEXT_LEFT: f32 = 72.;

impl OutlookView {
    /// `width` is `None` when the list takes the rest of the row.
    pub(super) fn message_list(&self, width: Option<f32>, cx: &mut Context<Self>) -> Div {
        let skin = skin();
        let outlook = &self.state.read(cx).outlook;
        let title = outlook
            .selected_folder_id
            .as_deref()
            .and_then(|id| outlook.folders.iter().find(|folder| folder.id == id))
            .map(folders::name)
            .unwrap_or_else(|| tr("rail.outlook"));
        let mut list = v_flex()
            .id("outlook-messages")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .track_scroll(&self.messages_scroll);
        if let Some(error) = &outlook.messages_error {
            list = list.child(error_block(
                error.clone(),
                "outlook-retry-messages",
                self.state.clone(),
            ));
        } else if outlook.messages.is_empty() {
            let loading = outlook.messages_loading || outlook.folders_loading;
            list = list.child(notice(tr(if loading {
                "outlook.loading"
            } else {
                "outlook.empty_messages"
            })));
        } else {
            list = list.children(self.message_rows(cx));
        }
        v_flex()
            .debug_selector(|| OUTLOOK_LIST_TAG.into())
            .map(|pane| match width {
                Some(width) => pane.w(px(width)).flex_none().rounded_tl(px(8.)),
                None => pane.flex_1().min_w_0().rounded_t(px(8.)),
            })
            .h_full()
            .border_1()
            .border_b_0()
            .border_color(skin.stroke)
            .bg(skin.canvas)
            .overflow_hidden()
            .child(
                h_flex()
                    .h(px(PANEL_HEADER_HEIGHT))
                    .flex_none()
                    .items_center()
                    .pl(px(TEXT_LEFT))
                    .pr(px(16.))
                    .bg(skin.panel)
                    .border_b_1()
                    .border_color(skin.stroke)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(16.))
                            .text_color(skin.text)
                            .child(title),
                    ),
            )
            .child(list)
    }

    fn message_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let today = Local::now().date_naive();
        let first_day = format::regional_first_day();
        let outlook = &self.state.read(cx).outlook;
        let selected_id = outlook.selected_message_id.as_deref();
        let mut rows = Vec::with_capacity(outlook.messages.len());
        let mut current = None;
        for message in &outlook.messages {
            let group = message.received_at().map_or(DayGroup::Older, |time| {
                DayGroup::of(Zone::Local.at(time).date_naive(), today, first_day)
            });
            let collapsed = self.collapsed_days.contains(&group);
            if current != Some(group) {
                current = Some(group);
                rows.push(
                    day_heading(group, collapsed)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !this.collapsed_days.remove(&group) {
                                this.collapsed_days.insert(group);
                            }
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
            if !collapsed {
                let selected = selected_id == Some(message.id.as_str());
                rows.push(self.message_row(message, selected, today, cx));
            }
        }
        rows
    }

    fn message_row(
        &self,
        message: &MailMessage,
        selected: bool,
        today: NaiveDate,
        cx: &App,
    ) -> AnyElement {
        let skin = skin();
        let state = self.state.clone();
        let menu = MailMenu::new(message, &self.state.read(cx).outlook, &self.state);
        let message_id = message.id.clone();
        let unread = !message.is_read;
        let preview = message
            .body_preview
            .as_deref()
            .unwrap_or_default()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let time = message
            .received_at()
            .map(|time| time_label(time, today))
            .unwrap_or_default();
        let (line_color, weight) = if unread {
            (skin.brand, FontWeight::BOLD)
        } else {
            (skin.text, FontWeight::NORMAL)
        };
        div()
            .id(SharedString::from(format!(
                "outlook-message-{}",
                message.id
            )))
            .debug_selector(|| format!("outlook-message-{}", message.id))
            .relative()
            .h(px(ROW_HEIGHT))
            .flex_none()
            .w_full()
            .border_b_1()
            .border_color(skin.stroke)
            .cursor_pointer()
            .bg(if selected {
                skin.message_selected
            } else {
                skin.panel
            })
            .when(!selected, |row| row.hover(move |row| row.bg(skin.hover)))
            .when(unread, |row| {
                row.child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(4.))
                        .bg(skin.brand),
                )
            })
            .child(
                div()
                    .absolute()
                    .left(px(AVATAR_LEFT))
                    .top(px(12.))
                    .child(self.sender_avatar(message, AVATAR_SIZE, cx)),
            )
            .child(
                v_flex()
                    .size_full()
                    .pl(px(TEXT_LEFT))
                    .pr(px(24.))
                    .pt(px(8.))
                    .child(
                        h_flex()
                            .h(px(20.))
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(14.))
                                    .line_height(px(20.))
                                    .font_weight(weight)
                                    .text_color(skin.text)
                                    .child(sender_name(message)),
                            )
                            .when(message.has_attachments, |line| {
                                line.child(icon(IconName::Paperclip, 16., skin.text_muted))
                            })
                            .when(message.is_flagged(), |line| {
                                line.child(icon(IconName::Flag, 16., skin.icon_red))
                            }),
                    )
                    .child(
                        h_flex()
                            .h(px(18.))
                            .items_center()
                            .gap(px(16.))
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .font_weight(weight)
                            .text_color(line_color)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .child(subject_label(message)),
                            )
                            .child(div().flex_none().child(time)),
                    )
                    .child(
                        div()
                            .h(px(18.))
                            .truncate()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .text_color(skin.text_muted)
                            .child(preview),
                    ),
            )
            .when(selected, |row| {
                row.child(
                    div()
                        .absolute()
                        .inset_0()
                        .border_1()
                        .border_color(skin.brand),
                )
            })
            .on_click(move |_, _, cx| {
                state.update(cx, |state, cx| {
                    state.select_outlook_message(&message_id, cx)
                });
            })
            .context_menu(move |popup, window, cx| menu.fill(popup, window, cx))
            .into_any_element()
    }
}

fn day_heading(group: DayGroup, collapsed: bool) -> Stateful<Div> {
    let skin = skin();
    h_flex()
        .id(SharedString::from(format!("outlook-day-{group:?}")))
        .h(px(DAY_HEIGHT))
        .flex_none()
        .w_full()
        .items_center()
        .pl(px(AVATAR_LEFT + 8.))
        .cursor_pointer()
        .border_b_1()
        .border_color(skin.stroke)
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
                .pl(px(TEXT_LEFT - AVATAR_LEFT - 24.))
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(skin.text)
                .child(group.label()),
        )
}

/// The clock today, weekday and clock in the last days, else the date.
fn time_label(time: DateTime<Utc>, today: NaiveDate) -> String {
    let local = Zone::Local.at(time);
    let days_ago = (today - local.date_naive()).num_days();
    if (1..7).contains(&days_ago) {
        format!(
            "{} {}",
            format::weekday_name(local.weekday(), WeekdayWidth::Short),
            local.format(format::clock_format())
        )
    } else {
        format::list_time_label(time, today, Zone::Local)
    }
}
