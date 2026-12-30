use gpui_kit::TestAppContext;
use graph::{MailAddress, MailReply};

use super::super::compose::tests::{compose, demo_app, write};
use super::*;

fn names(files: &[MailAttachment]) -> Vec<&str> {
    files.iter().map(|file| file.name.as_str()).collect()
}

fn picture(name: &str) -> FileSource {
    FileSource::Bytes {
        name: name.to_owned(),
        bytes: vec![1; 10],
    }
}

fn address_it(state: &mut AppState, cx: &mut Context<AppState>) {
    let (id, mut text) = (compose(state).id, compose(state).text.clone());
    text.to = vec![MailAddress {
        name: None,
        address: Some("mara@example.test".to_owned()),
    }];
    state.edit_outlook_compose(id, text, cx);
}

#[gpui_kit::test]
fn an_attached_file_goes_out_with_the_mail(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("plan.txt");
    std::fs::write(&path, "the plan").unwrap();
    let app = demo_app(cx);
    app.update(cx, |state, cx| {
        state.compose_outlook_mail(cx);
        let id = compose(state).id;
        state.attach_outlook_files(id, vec![FileSource::Path(path), picture("a.png")], cx);
        let files = compose(state).files.attached();
        assert_eq!(names(&files), ["plan.txt", "a.png"]);
        assert_eq!(files[0].size, 8);
        state.remove_outlook_file(id, &files[1], cx);
        write(state, "Here it is", cx);
        address_it(state, cx);
        state.send_outlook_compose(id, cx);
        assert!(state.outlook.compose.is_none());
        state.select_outlook_folder("demo-sent", cx);
        let sent = state.outlook.messages[0].clone();
        assert!(sent.has_attachments);
        assert_eq!(
            names(&state.outlook.demo_mailbox().files(&sent.id)),
            ["plan.txt"]
        );
    });
}

#[gpui_kit::test]
fn a_file_that_cannot_be_read_holds_the_mail_until_it_is_dropped(cx: &mut TestAppContext) {
    let folder = tempfile::tempdir().unwrap();
    let empty = folder.path().join("empty.txt");
    std::fs::write(&empty, "").unwrap();
    let missing = folder.path().join("missing.txt");
    let app = demo_app(cx);
    app.update(cx, |state, cx| {
        state.compose_outlook_mail(cx);
        address_it(state, cx);
        let id = compose(state).id;
        let sources = [empty, missing, folder.path().to_owned()].map(FileSource::Path);
        state.attach_outlook_files(id, sources.to_vec(), cx);
        let pending = compose(state).files.pending();
        assert_eq!(pending.len(), 3);
        assert!(pending.iter().all(|file| file.error.is_some()));
        state.send_outlook_compose(id, cx);
        assert_eq!(compose(state).step, ComposeStep::Writing);
        for file in pending {
            assert!(!compose(state).can_send());
            state.drop_outlook_file(id, file.key, cx);
        }
        assert!(compose(state).can_send());
    });
}

#[gpui_kit::test]
fn a_forward_takes_its_files_along_and_a_reply_does_not(cx: &mut TestAppContext) {
    let app = demo_app(cx);
    app.update(cx, |state, cx| {
        state.reply_to_outlook_message("demo-mail-2", MailReply::Forward, cx);
        let files = compose(state).files.attached();
        assert_eq!(names(&files), ["Dashboard.png"]);
        let id = compose(state).id;
        state.attach_outlook_files(id, vec![picture("b.png")], cx);
        state.remove_outlook_file(id, &files[0], cx);
        assert_eq!(names(&compose(state).files.attached()), ["b.png"]);
        assert_eq!(
            names(&state.outlook.demo_mailbox().files("demo-mail-2")),
            ["Dashboard.png"]
        );
        state.reply_to_outlook_message("demo-mail-2", MailReply::Reply, cx);
        assert!(compose(state).files.attached().is_empty());
    });
}

#[gpui_kit::test]
fn a_draft_opens_with_its_files(cx: &mut TestAppContext) {
    let app = demo_app(cx);
    app.update(cx, |state, cx| {
        state.compose_outlook_mail(cx);
        let id = compose(state).id;
        state.attach_outlook_files(id, vec![picture("a.png")], cx);
        state.close_outlook_compose(cx);
        state.select_outlook_folder("demo-drafts", cx);
        let draft = state.outlook.messages[0].id.clone();
        state.select_outlook_message(&draft, cx);
        assert_eq!(names(&compose(state).files.attached()), ["a.png"]);
        assert!(compose(state).files.expected().is_some());
    });
}

#[gpui_kit::test]
fn read_only_mode_attaches_nothing(cx: &mut TestAppContext) {
    let app = demo_app(cx);
    app.update(cx, |state, cx| {
        state.compose_outlook_mail(cx);
        let id = compose(state).id;
        state.mode.read_only = true;
        state.attach_outlook_files(id, vec![picture("a.png")], cx);
        assert!(compose(state).files.are_settled());
        assert!(compose(state).files.attached().is_empty());
        assert!(state.notice.is_some());
    });
}

#[test]
fn a_copy_of_the_pane_sees_the_files_as_they_are_now() {
    let files = ComposeFiles::default();
    assert!(files.expected().is_none());
    let copy = files.clone();
    let pending = files.add("plan.pdf".to_owned());
    assert!(!copy.are_settled());
    copy.drop_pending(pending.key);
    assert!(files.are_settled());
    assert!(pending.stopped.load(Ordering::Relaxed));
    assert_eq!(files.expected(), Some(Vec::new()));
}

#[test]
fn a_file_leaves_at_once_and_comes_back_when_it_could_not_be_removed() {
    let file = |id: &str| MailAttachment {
        id: id.to_owned(),
        ..MailAttachment::default()
    };
    let files = ComposeFiles::unlisted();
    assert!(files.expected().is_none());
    files.set_attached(vec![file("a"), file("b"), file("c")]);
    files.begin_removal(&file("a"));
    files.begin_removal(&file("b"));
    files.end_removal(&file("a"), Some(vec![file("b"), file("c")]));
    assert_eq!(files.attached(), [file("c")]);
    files.end_removal(&file("b"), None);
    assert_eq!(files.attached(), [file("b"), file("c")]);
}
