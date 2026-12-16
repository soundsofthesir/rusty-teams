use gpui_kit::{AppContext as _, Entity, TestAppContext};
use graph::MailAddress;

use super::*;
use crate::app_state::Mode;

const OWN_MAIL: &str = "dana.demo@example.com";

fn mails(addresses: &[MailAddress]) -> Vec<&str> {
    addresses
        .iter()
        .filter_map(|address| address.address.as_deref())
        .collect()
}

fn demo_app(cx: &mut TestAppContext) -> Entity<AppState> {
    cx.update(gpui_kit::init);
    let store = Arc::new(store::Store::open_in_memory().unwrap());
    let app = cx.update(|cx| {
        cx.new(|_| {
            let mode = Mode {
                demo: true,
                ..Default::default()
            };
            let mut state = AppState::new(store, mode);
            state.own_email = OWN_MAIL.to_owned();
            state
        })
    });
    app.update(cx, |state, cx| state.open_outlook_mail(cx));
    app
}

fn compose(state: &AppState) -> &OutlookCompose {
    state.outlook.compose.as_ref().expect("an open pane")
}

fn write(state: &mut AppState, words: &str, cx: &mut Context<AppState>) {
    let (id, text) = (compose(state).id, compose(state).text.clone());
    let text = ComposeText {
        text: words.to_owned(),
        ..text
    };
    state.edit_outlook_compose(id, text, cx);
}

fn total(state: &AppState, folder_id: &str) -> u32 {
    state.outlook.folder(folder_id).unwrap().total_item_count
}

#[gpui_kit::test]
fn a_reply_is_sent_and_leaves_no_draft(cx: &mut TestAppContext) {
    let app = demo_app(cx);
    app.update(cx, |state, cx| {
        state.reply_to_outlook_message("demo-mail-1", MailReply::Reply, cx);
        assert_eq!(
            mails(&compose(state).text.to),
            ["mara.lindqvist@example.com"]
        );
        assert_eq!(compose(state).text.subject, "Re: Release 42 go/no-go");
        assert_eq!(total(state, "demo-drafts"), 1);
        write(state, "Go from my side.", cx);
        let id = compose(state).id;
        state.send_outlook_compose(id, cx);
        assert!(state.outlook.compose.is_none());
        assert_eq!(
            state.outlook.selected_message_id.as_deref(),
            Some("demo-mail-1")
        );
        assert_eq!(total(state, "demo-drafts"), 1);
        state.select_outlook_folder("demo-sent", cx);
        let sent = &state.outlook.messages[0];
        assert_eq!(sent.subject.as_deref(), Some("Re: Release 42 go/no-go"));
        let body = sent.body_html().unwrap();
        let typed = body.find("Go from my side.").expect("the typed text");
        assert!(typed < body.find("regression suite").expect("the quoted mail"));
    });
}

#[gpui_kit::test]
fn nothing_is_sent_without_a_recipient(cx: &mut TestAppContext) {
    let app = demo_app(cx);
    app.update(cx, |state, cx| {
        state.compose_outlook_mail(cx);
        write(state, "To nobody", cx);
        assert!(!compose(state).can_send());
        let id = compose(state).id;
        state.send_outlook_compose(id, cx);
        assert_eq!(compose(state).step, ComposeStep::Writing);
        assert_eq!(total(state, "demo-sent"), 2);
    });
}

#[gpui_kit::test]
fn a_pause_saves_the_draft_once(cx: &mut TestAppContext) {
    let app = demo_app(cx);
    app.update(cx, |state, cx| {
        state.compose_outlook_mail(cx);
        write(state, "First", cx);
        write(state, "First and second", cx);
        assert_eq!(total(state, "demo-drafts"), 1);
    });
    cx.executor().advance_clock(AUTOSAVE_DELAY);
    cx.run_until_parked();
    app.update(cx, |state, cx| {
        assert_eq!(total(state, "demo-drafts"), 2);
        assert_eq!(compose(state).text.text, "First and second");
        write(state, "Third", cx);
    });
    cx.executor().advance_clock(AUTOSAVE_DELAY);
    cx.run_until_parked();
    app.update(cx, |state, _| assert_eq!(total(state, "demo-drafts"), 2));
}

#[gpui_kit::test]
fn opening_another_mail_keeps_the_text_in_drafts(cx: &mut TestAppContext) {
    let app = demo_app(cx);
    app.update(cx, |state, cx| {
        state.reply_to_outlook_message("demo-mail-1", MailReply::Reply, cx);
        state.select_outlook_message("demo-mail-1", cx);
        assert!(state.outlook.compose.is_some());
        state.select_outlook_message("demo-mail-2", cx);
        assert!(state.outlook.compose.is_none());
        assert_eq!(total(state, "demo-drafts"), 1);

        state.reply_to_outlook_message("demo-mail-1", MailReply::Reply, cx);
        write(state, "Half a\n\nthought", cx);
        state.select_outlook_message("demo-mail-2", cx);
        assert!(state.outlook.compose.is_none());
        assert_eq!(total(state, "demo-drafts"), 2);

        state.select_outlook_folder("demo-drafts", cx);
        let draft = state.outlook.messages[0].id.clone();
        state.select_outlook_message(&draft, cx);
        assert_eq!(compose(state).text.text, "Half a\n\nthought");
        assert!(compose(state).quoted.is_some());
        write(state, "A whole thought", cx);
        state.close_outlook_compose(cx);
        assert!(state.outlook.selected_message_id.is_none());
        assert_eq!(total(state, "demo-drafts"), 2);
        state.select_outlook_message(&draft, cx);
        assert_eq!(compose(state).text.text, "A whole thought");
        let id = compose(state).id;
        state.send_outlook_compose(id, cx);
        assert_eq!(total(state, "demo-drafts"), 1);
        assert_eq!(total(state, "demo-sent"), 3);
    });
}

#[gpui_kit::test]
fn discarding_moves_what_was_written_to_deleted_items(cx: &mut TestAppContext) {
    let app = demo_app(cx);
    app.update(cx, |state, cx| {
        state.compose_outlook_mail(cx);
        state.discard_outlook_compose(cx);
        assert!(state.outlook.compose.is_none());
        assert_eq!(total(state, "demo-deleted"), 0);

        state.compose_outlook_mail(cx);
        write(state, "Never mind", cx);
        state.discard_outlook_compose(cx);
        assert!(state.outlook.compose.is_none());
        assert_eq!(total(state, "demo-drafts"), 1);
        assert_eq!(total(state, "demo-deleted"), 1);
    });
}

#[gpui_kit::test]
fn deleting_an_open_draft_closes_its_pane(cx: &mut TestAppContext) {
    let app = demo_app(cx);
    app.update(cx, |state, cx| {
        state.select_outlook_folder("demo-drafts", cx);
        state.select_outlook_message("demo-mail-draft-1", cx);
        write(state, "Changed", cx);
        state.delete_outlook_message("demo-mail-draft-1", cx);
        assert!(state.outlook.compose.is_none());
        assert_eq!(total(state, "demo-drafts"), 0);
        assert_eq!(total(state, "demo-deleted"), 1);
    });
}

#[gpui_kit::test]
fn a_refusal_brings_the_text_back(cx: &mut TestAppContext) {
    let app = demo_app(cx);
    app.update(cx, |state, cx| {
        state.compose_outlook_mail(cx);
        write(state, "Important", cx);
        let refused = compose(state).clone();
        state.outlook.compose = None;
        state.bring_back_outlook_compose(refused.clone(), "Not sent".to_owned(), cx);
        assert_eq!(compose(state).text.text, "Important");
        assert_eq!(compose(state).error.as_deref(), Some("Not sent"));

        state.compose_outlook_mail(cx);
        let newer = compose(state).id;
        state.bring_back_outlook_compose(refused, "Not sent".to_owned(), cx);
        assert_eq!(compose(state).id, newer);
        assert!(state.notice.is_some());
        state.close_outlook_compose(cx);
        assert_eq!(compose(state).text.text, "Important");
    });
}

#[gpui_kit::test]
fn a_failed_save_does_not_open_a_running_send_again(cx: &mut TestAppContext) {
    let app = demo_app(cx);
    app.update(cx, |state, cx| {
        state.reply_to_outlook_message("demo-mail-1", MailReply::Reply, cx);
        write(state, "Once", cx);
        let saving = compose(state).clone();
        state.outlook.compose.as_mut().unwrap().step = ComposeStep::Sending;
        let sending = compose(state).clone();
        state.bring_back_outlook_compose(saving, "Not saved".to_owned(), cx);
        assert_eq!(compose(state).step, ComposeStep::Sending);
        assert!(!compose(state).can_send());
        assert!(compose(state).error.is_none());
        state.bring_back_outlook_compose(sending, "Not sent".to_owned(), cx);
        assert!(compose(state).can_send());
    });
}

#[gpui_kit::test]
fn a_mail_that_went_out_before_can_be_closed(cx: &mut TestAppContext) {
    let app = demo_app(cx);
    app.update(cx, |state, cx| {
        state.compose_outlook_mail(cx);
        write(state, "Too late", cx);
        let late = compose(state).clone();
        state.tell_sent_before(late.clone(), cx);
        assert!(compose(state).error.is_some());
        state.close_outlook_compose(cx);
        assert!(state.outlook.compose.is_none());
        assert_eq!(total(state, "demo-drafts"), 1);

        state.tell_sent_before(late, cx);
        state.discard_outlook_compose(cx);
        assert!(state.outlook.compose.is_none());
        assert_eq!(total(state, "demo-deleted"), 0);
    });
}

#[gpui_kit::test]
fn a_pane_that_cannot_be_saved_stays(cx: &mut TestAppContext) {
    let app = demo_app(cx);
    app.update(cx, |state, cx| {
        state.compose_outlook_mail(cx);
        write(state, "Keep me", cx);
        state.mode.read_only = true;
        state.close_outlook_compose(cx);
        assert_eq!(compose(state).text.text, "Keep me");
        assert!(compose(state).error.is_some());
        state.select_outlook_message("demo-mail-1", cx);
        assert_eq!(compose(state).text.text, "Keep me");

        state.mode.read_only = false;
        state.close_outlook_compose(cx);
        assert!(state.outlook.compose.is_none());
        assert_eq!(total(state, "demo-drafts"), 2);
    });
}

#[gpui_kit::test]
fn a_forward_names_the_files_it_takes_along(cx: &mut TestAppContext) {
    let app = demo_app(cx);
    app.update(cx, |state, cx| {
        state.reply_to_outlook_message("demo-mail-2", MailReply::Forward, cx);
        assert!(compose(state).has_attachments);
        state.reply_to_outlook_message("demo-mail-2", MailReply::Reply, cx);
        assert!(!compose(state).has_attachments);
    });
}
