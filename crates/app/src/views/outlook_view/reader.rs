//! The reading pane: the subject, then the mail on a card.

use chrono::{DateTime, Datelike, Utc};
use gpui_kit::assets::IconName;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use graph::{MailMessage, MailRecipient};

use super::body_text::mail_body_text;
use super::commands::{REPLIES, command_button};
use super::skin::skin;
use super::{
    OUTLOOK_READER_TAG, OutlookView, PANEL_HEADER_HEIGHT, error_block, notice, sender_address,
    sender_name, subject_label,
};
use crate::format::{self, WeekdayWidth, Zone};
use crate::i18n::tr;
use crate::views::widgets::icon;

const AVATAR_SIZE: f32 = 40.;

impl OutlookView {
    pub(super) fn reader_pane(&self, alone: bool, cx: &App) -> Div {
        let skin = skin();
        let outlook = &self.state.read(cx).outlook;
        let pane = v_flex()
            .debug_selector(|| OUTLOOK_READER_TAG.into())
            .flex_1()
            .min_w_0()
            .h_full();
        let reply = self.compose.clone().filter(|_| outlook.answers_open_mail());
        if let Some(compose) = self.compose.as_ref().filter(|_| reply.is_none()) {
            return pane.child(
                div()
                    .id("outlook-compose-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .pl(px(if alone { 0. } else { 10. }))
                    .pb(px(8.))
                    .child(compose.clone()),
            );
        }
        let Some(message) = outlook.selected_message() else {
            return pane.child(nothing_selected());
        };
        let content = if let Some(error) = &outlook.message_error {
            error_block(error.clone(), "outlook-retry-message", self.state.clone())
        } else if let Some(open) = &outlook.open_message {
            self.mail_card(open, cx)
        } else {
            notice(tr("outlook.loading"))
        };
        let back_state = self.state.clone();
        pane.border_1()
            .border_b_0()
            .border_color(skin.stroke)
            .map(|pane| {
                if alone {
                    pane.rounded_t(px(8.))
                } else {
                    pane.border_l_0().rounded_tr(px(8.))
                }
            })
            .overflow_hidden()
            .child(
                h_flex()
                    .h(px(PANEL_HEADER_HEIGHT))
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(if alone { 10. } else { 26. }))
                    .pr(px(20.))
                    .when(alone, |header| {
                        header.child(
                            div()
                                .id("outlook-back")
                                .flex_none()
                                .p(px(4.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .hover(move |button| button.bg(skin.hover))
                                .child(icon(IconName::ChevronLeft, 20., skin.text))
                                .on_click(move |_, _, cx| {
                                    back_state.update(cx, |state, cx| state.leave_outlook_mail(cx));
                                }),
                        )
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(px(20.))
                            .text_color(skin.text)
                            .child(subject_label(message)),
                    ),
            )
            .child(
                div()
                    .id("outlook-reader-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .track_scroll(&self.reader_scroll)
                    .child(
                        v_flex()
                            .gap(px(8.))
                            .pl(px(10.))
                            .pr(px(20.))
                            .pb(px(12.))
                            .children(reply)
                            .child(content),
                    ),
            )
    }

    fn mail_card(&self, message: &MailMessage, cx: &App) -> Div {
        let skin = skin();
        let sender = match sender_address(message) {
            Some(address) if address != message.sender_label() => {
                format!("{}<{address}>", sender_name(message))
            }
            _ => sender_name(message),
        };
        h_flex()
            .w_full()
            .items_start()
            .gap(px(12.))
            .pl(px(16.))
            .pr(px(12.))
            .pt(px(16.))
            .pb(px(20.))
            .rounded(px(8.))
            .border_1()
            .border_color(skin.card_stroke)
            .bg(skin.panel)
            .shadow_sm()
            .child(self.sender_avatar(message, AVATAR_SIZE, cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(4.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(skin.text)
                                    .child(sender),
                            )
                            .children(REPLIES.map(|command| {
                                command_button(
                                    "outlook-mail",
                                    command,
                                    Some(message),
                                    &self.state.read(cx).outlook,
                                    false,
                                    &self.state,
                                )
                            })),
                    )
                    .child(
                        h_flex()
                            .items_start()
                            .gap(px(12.))
                            .text_size(px(12.))
                            .text_color(skin.text_soft)
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .gap(px(2.))
                                    .children(recipients("outlook.to", &message.to_recipients))
                                    .children(recipients("outlook.cc", &message.cc_recipients)),
                            )
                            .children(
                                message
                                    .received_at()
                                    .map(|time| div().flex_none().child(full_time_label(time))),
                            ),
                    )
                    .when(message.has_attachments, |card| {
                        card.child(attachments_label())
                    })
                    .child(
                        div()
                            .pt(px(20.))
                            .pr(px(16.))
                            .text_size(px(15.))
                            .line_height(px(20.))
                            .text_color(skin.text)
                            .child(mail_body_text(message)),
                    ),
            )
    }
}

pub(super) fn attachments_label() -> Div {
    let skin = skin();
    h_flex()
        .flex_none()
        .items_center()
        .gap(px(5.))
        .text_size(px(12.))
        .text_color(skin.text_muted)
        .child(icon(IconName::Paperclip, 14., skin.text_muted))
        .child(tr("outlook.has_attachments"))
}

fn nothing_selected() -> Div {
    let skin = skin();
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .px(px(24.))
        .text_size(px(14.))
        .child(
            div()
                .pb(px(12.))
                .child(icon(IconName::MailOpen, 96., skin.text_disabled)),
        )
        .child(
            div()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(skin.text_soft)
                .child(tr("outlook.select_message")),
        )
        .child(
            div()
                .text_color(skin.text_muted)
                .child(tr("outlook.nothing_selected")),
        )
}

fn recipients(key: &'static str, list: &[MailRecipient]) -> Option<Div> {
    let names: Vec<String> = list
        .iter()
        .map(MailRecipient::label)
        .filter(|name| !name.is_empty())
        .collect();
    (!names.is_empty()).then(|| {
        div()
            .truncate()
            .child(format!("{}: {}", tr(key), names.join("; ")))
    })
}

/// "Tue 15/12/2026 09:24"
fn full_time_label(time: DateTime<Utc>) -> String {
    let local = Zone::Local.at(time);
    format!(
        "{} {} {}",
        format::weekday_name(local.weekday(), WeekdayWidth::Short),
        format::date_label(local.date_naive()),
        local.format(format::clock_format())
    )
}
