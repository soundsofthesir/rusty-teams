//! One draft in the mailbox: created at the first save, changed by later ones, then sent.

use chatsvc::outlook_mail;
use graph::{Graph, MailAddress, MailBody, MailContent, MailMessage, MailReply};
use session::Session;

use super::actions::Cancelled;
use super::draft_body;
use crate::notice::short_error;

/// Graph's name for the folder.
const DELETED_ITEMS: &str = "deleteditems";

/// What the compose pane edits.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComposeText {
    pub to: Vec<MailAddress>,
    pub cc: Vec<MailAddress>,
    pub bcc: Vec<MailAddress>,
    pub subject: String,
    pub text: String,
}

impl ComposeText {
    pub fn has_recipients(&self) -> bool {
        !(self.to.is_empty() && self.cc.is_empty() && self.bcc.is_empty())
    }

    pub(super) fn is_blank(&self) -> bool {
        !self.has_recipients() && self.subject.trim().is_empty() && self.text.trim().is_empty()
    }

    pub(super) fn content(&self, base: &MailBody) -> MailContent {
        MailContent {
            to: self.to.clone(),
            cc: self.cc.clone(),
            bcc: self.bcc.clone(),
            subject: self.subject.clone(),
            body: draft_body::with_text(base, &self.text),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DraftSource {
    New,
    Reply {
        message_id: String,
        reply: MailReply,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SavedDraft {
    pub id: String,
    pub web_link: Option<String>,
}

impl From<&MailMessage> for SavedDraft {
    fn from(message: &MailMessage) -> Self {
        SavedDraft {
            id: message.id.clone(),
            web_link: message.web_link.clone(),
        }
    }
}

/// Where a pane's draft is. Shared by its saves and its send, which run one after the other.
#[derive(Debug)]
pub(super) struct DraftPlace {
    pub source: DraftSource,
    /// The body below the typed text.
    pub base: MailBody,
    pub saved: Option<SavedDraft>,
    pub sending: Sending,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Sending {
    NotTried,
    /// Outlook was asked to send this and may have done so: if the draft is gone, it went out.
    Unclear(ComposeText),
    /// Nothing is saved or sent any more.
    Sent(ComposeText),
}

impl DraftPlace {
    pub(super) fn new(source: DraftSource) -> Self {
        DraftPlace {
            source,
            base: MailBody::html(String::new()),
            saved: None,
            sending: Sending::NotTried,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Saved {
    InDrafts,
    /// It turned out that the mail went out, with this text.
    Sent,
    /// It turned out that the mail went out, without the changes made since.
    SentBefore,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SendFailure {
    NotSent(String),
    Unclear,
    /// An earlier try went out, without the changes made since.
    SentBefore,
}

impl From<Cancelled> for SendFailure {
    fn from(_: Cancelled) -> Self {
        SendFailure::Unclear
    }
}

/// What a draft needs of the mailbox.
pub(super) trait DraftMailbox {
    async fn create(&self, content: &MailContent) -> graph::Result<MailMessage>;
    async fn create_reply(&self, message_id: &str, reply: MailReply) -> graph::Result<MailMessage>;
    async fn update(&self, message_id: &str, content: &MailContent) -> graph::Result<()>;
    async fn is_draft(&self, message_id: &str) -> graph::Result<bool>;
    async fn send(&self, message_id: &str) -> chatsvc::Result<()>;
    /// Moves it to Deleted Items.
    async fn delete(&self, message_id: &str) -> graph::Result<()>;
}

/// Graph keeps the drafts, Outlook's own service sends them.
pub(super) struct SessionMailbox(pub Session);

impl SessionMailbox {
    fn graph(&self) -> Graph {
        Graph::new(self.0.clone())
    }
}

impl DraftMailbox for SessionMailbox {
    async fn create(&self, content: &MailContent) -> graph::Result<MailMessage> {
        self.graph().create_mail(content).await
    }

    async fn create_reply(&self, message_id: &str, reply: MailReply) -> graph::Result<MailMessage> {
        self.graph().create_mail_reply(message_id, reply).await
    }

    async fn update(&self, message_id: &str, content: &MailContent) -> graph::Result<()> {
        self.graph().update_mail(message_id, content).await
    }

    async fn is_draft(&self, message_id: &str) -> graph::Result<bool> {
        self.graph().mail_is_draft(message_id).await
    }

    async fn send(&self, message_id: &str) -> chatsvc::Result<()> {
        outlook_mail::send_draft(&self.0, message_id).await
    }

    async fn delete(&self, message_id: &str) -> graph::Result<()> {
        self.graph().move_mail(message_id, DELETED_ITEMS).await?;
        Ok(())
    }
}

impl DraftPlace {
    fn sent(&self, text: &ComposeText) -> Option<Saved> {
        match &self.sending {
            Sending::Sent(sent) if sent == text => Some(Saved::Sent),
            Sending::Sent(_) => Some(Saved::SentBefore),
            Sending::NotTried | Sending::Unclear(_) => None,
        }
    }
}

/// Puts `text` into the draft. A draft that was deleted elsewhere is created again, one that was
/// sent is left alone.
pub(super) async fn save(
    place: &mut DraftPlace,
    mailbox: &impl DraftMailbox,
    text: &ComposeText,
) -> graph::Result<Saved> {
    if let Some(sent) = place.sent(text) {
        return Ok(sent);
    }
    if let Some(saved) = &place.saved {
        let updated = mailbox.update(&saved.id, &text.content(&place.base)).await;
        match updated {
            Err(error) if error.is_not_found() => {}
            updated => return updated.map(|()| Saved::InDrafts),
        }
        if let Sending::Unclear(sent) = &place.sending {
            place.sending = Sending::Sent(sent.clone());
            return Ok(place.sent(text).unwrap_or(Saved::SentBefore));
        }
        place.saved = None;
    }
    match &place.source {
        DraftSource::New => {
            let draft = mailbox.create(&text.content(&place.base)).await?;
            place.saved = Some(SavedDraft::from(&draft));
        }
        DraftSource::Reply { message_id, reply } => {
            let draft = mailbox.create_reply(message_id, *reply).await?;
            let saved = SavedDraft::from(&draft);
            let id = saved.id.clone();
            place.saved = Some(saved);
            place.base = draft.body.unwrap_or_else(|| MailBody::html(String::new()));
            mailbox.update(&id, &text.content(&place.base)).await?;
        }
    }
    Ok(Saved::InDrafts)
}

/// Saves the draft and sends it, at most once however often it is called.
pub(super) async fn send(
    place: &mut DraftPlace,
    mailbox: &impl DraftMailbox,
    text: &ComposeText,
) -> Result<(), SendFailure> {
    match save(place, mailbox, text).await {
        Ok(Saved::InDrafts) => {}
        Ok(Saved::Sent) => return Ok(()),
        Ok(Saved::SentBefore) => return Err(SendFailure::SentBefore),
        Err(error) => return Err(SendFailure::NotSent(short_error(&error))),
    }
    let Some(id) = place.saved.as_ref().map(|saved| saved.id.clone()) else {
        return Err(SendFailure::Unclear);
    };
    // Set before the call, which can be cut off at any point.
    let before = std::mem::replace(&mut place.sending, Sending::Unclear(text.clone()));
    let Err(error) = mailbox.send(&id).await else {
        place.sending = Sending::Sent(text.clone());
        return Ok(());
    };
    let gone = outlook_mail::is_gone(&error);
    if !gone && !outlook_mail::may_have_been_sent(&error) {
        place.sending = before;
        return Err(SendFailure::NotSent(short_error(&error)));
    }
    // "Not found" is also what a service that was switched off answers: only Graph knows.
    match (mailbox.is_draft(&id).await, before) {
        (Ok(true), _) => Err(SendFailure::NotSent(short_error(&error))),
        (Ok(false), Sending::Unclear(sent)) if gone => {
            place.sending = Sending::Sent(sent);
            match place.sent(text) {
                Some(Saved::Sent) => Ok(()),
                _ => Err(SendFailure::SentBefore),
            }
        }
        (Ok(false), _) if !gone => {
            place.sending = Sending::Sent(text.clone());
            Ok(())
        }
        _ => Err(SendFailure::Unclear),
    }
}

/// Moves the draft to Deleted Items, with `text` in it when that is not saved yet. Answers the id
/// it had in Drafts. Text that the mailbox refuses is dropped, as the user asked for that.
pub(super) async fn discard(
    place: &mut DraftPlace,
    mailbox: &impl DraftMailbox,
    text: Option<&ComposeText>,
) -> graph::Result<Option<String>> {
    if let Some(text) = text {
        match save(place, mailbox, text).await {
            Err(error) if !error.is_refusal() => return Err(error),
            _ => {}
        }
    }
    if matches!(place.sending, Sending::Sent(_)) {
        return Ok(None);
    }
    let Some(id) = place.saved.as_ref().map(|saved| saved.id.clone()) else {
        return Ok(None);
    };
    match mailbox.delete(&id).await {
        Err(error) if !error.is_not_found() => Err(error),
        _ => {
            place.saved = None;
            Ok(Some(id))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use serde_json::Value;

    use super::*;

    fn refused(status: u16) -> session::Error {
        session::Error::api(status, "u", Value::Null)
    }

    /// A mailbox whose next answers can be made to fail.
    #[derive(Default)]
    struct FakeMailbox {
        drafts: RefCell<Vec<(String, MailContent)>>,
        sent: RefCell<Vec<MailContent>>,
        deleted: RefCell<Vec<MailContent>>,
        created: Cell<usize>,
        update_fails: Cell<Option<u16>>,
        /// The status the next send answers, and whether the mail goes out all the same.
        send_fails: Cell<Option<(u16, bool)>>,
        check_fails: Cell<bool>,
    }

    impl FakeMailbox {
        fn add(&self, content: MailContent) -> MailMessage {
            self.created.set(self.created.get() + 1);
            let id = format!("draft-{}", self.created.get());
            let body = content.body.clone();
            self.drafts.borrow_mut().push((id.clone(), content));
            MailMessage {
                id,
                body: Some(body),
                ..MailMessage::default()
            }
        }

        fn take(&self, message_id: &str) -> Option<MailContent> {
            let mut drafts = self.drafts.borrow_mut();
            let index = drafts.iter().position(|(id, _)| id == message_id)?;
            Some(drafts.remove(index).1)
        }
    }

    impl DraftMailbox for FakeMailbox {
        async fn create(&self, content: &MailContent) -> graph::Result<MailMessage> {
            Ok(self.add(content.clone()))
        }

        async fn create_reply(&self, _: &str, _: MailReply) -> graph::Result<MailMessage> {
            Ok(self.add(MailContent {
                body: MailBody::html("<hr>quoted".to_owned()),
                ..MailContent::default()
            }))
        }

        async fn update(&self, message_id: &str, content: &MailContent) -> graph::Result<()> {
            if let Some(status) = self.update_fails.take() {
                return Err(refused(status).into());
            }
            let mut drafts = self.drafts.borrow_mut();
            let draft = drafts.iter_mut().find(|(id, _)| id == message_id);
            let Some((_, saved)) = draft else {
                return Err(refused(404).into());
            };
            *saved = content.clone();
            Ok(())
        }

        async fn is_draft(&self, message_id: &str) -> graph::Result<bool> {
            if self.check_fails.take() {
                return Err(refused(0).into());
            }
            Ok(self.drafts.borrow().iter().any(|(id, _)| id == message_id))
        }

        async fn send(&self, message_id: &str) -> chatsvc::Result<()> {
            let failure = self.send_fails.take();
            if failure.is_none_or(|(_, goes_out)| goes_out) {
                let Some(content) = self.take(message_id) else {
                    return Err(refused(404).into());
                };
                self.sent.borrow_mut().push(content);
            }
            match failure {
                Some((status, _)) => Err(refused(status).into()),
                None => Ok(()),
            }
        }

        async fn delete(&self, message_id: &str) -> graph::Result<()> {
            let content = self.take(message_id).ok_or_else(|| refused(404))?;
            self.deleted.borrow_mut().push(content);
            Ok(())
        }
    }

    fn text(words: &str) -> ComposeText {
        ComposeText {
            to: vec![MailAddress {
                name: None,
                address: Some("mara@example.test".to_owned()),
            }],
            subject: "Plan".to_owned(),
            text: words.to_owned(),
            ..ComposeText::default()
        }
    }

    fn reply() -> DraftPlace {
        DraftPlace::new(DraftSource::Reply {
            message_id: "mail".to_owned(),
            reply: MailReply::Reply,
        })
    }

    #[tokio::test]
    async fn every_save_changes_the_same_draft() {
        let mailbox = FakeMailbox::default();
        let mut place = reply();
        save(&mut place, &mailbox, &text("first")).await.unwrap();
        save(&mut place, &mailbox, &text("second")).await.unwrap();
        let drafts = mailbox.drafts.borrow();
        assert_eq!(drafts.len(), 1);
        let body = drafts[0].1.body.content.as_deref().unwrap();
        assert!(body.contains("second") && !body.contains("first"));
        assert!(body.ends_with("<hr>quoted"));
    }

    #[tokio::test]
    async fn a_reply_whose_text_was_refused_keeps_its_draft() {
        let mailbox = FakeMailbox::default();
        let mut place = reply();
        mailbox.update_fails.set(Some(500));
        assert!(save(&mut place, &mailbox, &text("hi")).await.is_err());
        save(&mut place, &mailbox, &text("hi")).await.unwrap();
        assert_eq!(mailbox.created.get(), 1);
    }

    #[tokio::test]
    async fn a_draft_deleted_elsewhere_is_created_again() {
        let mailbox = FakeMailbox::default();
        let mut place = DraftPlace::new(DraftSource::New);
        save(&mut place, &mailbox, &text("hi")).await.unwrap();
        mailbox.take("draft-1").unwrap();
        save(&mut place, &mailbox, &text("hi again")).await.unwrap();
        assert_eq!(mailbox.drafts.borrow().len(), 1);
    }

    #[tokio::test]
    async fn sending_takes_the_last_text() {
        let mailbox = FakeMailbox::default();
        let mut place = DraftPlace::new(DraftSource::New);
        save(&mut place, &mailbox, &text("first")).await.unwrap();
        send(&mut place, &mailbox, &text("last")).await.unwrap();
        let sent = mailbox.sent.borrow();
        assert_eq!(sent.len(), 1);
        assert!(sent[0].body.content.as_deref().unwrap().contains("last"));
        assert!(mailbox.drafts.borrow().is_empty());
    }

    #[tokio::test]
    async fn a_refused_send_can_be_repeated() {
        let mailbox = FakeMailbox::default();
        let mut place = DraftPlace::new(DraftSource::New);
        mailbox.send_fails.set(Some((403, false)));
        let failure = send(&mut place, &mailbox, &text("hi")).await.unwrap_err();
        assert!(matches!(failure, SendFailure::NotSent(_)));
        send(&mut place, &mailbox, &text("hi")).await.unwrap();
        assert_eq!(mailbox.sent.borrow().len(), 1);
    }

    #[tokio::test]
    async fn a_lost_answer_is_checked_against_drafts() {
        for goes_out in [true, false] {
            let mailbox = FakeMailbox::default();
            let mut place = DraftPlace::new(DraftSource::New);
            mailbox.send_fails.set(Some((0, goes_out)));
            let answer = send(&mut place, &mailbox, &text("hi")).await;
            assert_eq!(answer.is_ok(), goes_out);
            assert_eq!(mailbox.sent.borrow().len(), usize::from(goes_out));
        }
    }

    #[tokio::test]
    async fn sending_again_after_an_unclear_answer_sends_no_second_mail() {
        let mailbox = FakeMailbox::default();
        let mut place = DraftPlace::new(DraftSource::New);
        mailbox.send_fails.set(Some((0, true)));
        mailbox.check_fails.set(true);
        assert_eq!(
            send(&mut place, &mailbox, &text("hi")).await,
            Err(SendFailure::Unclear)
        );
        send(&mut place, &mailbox, &text("hi")).await.unwrap();
        assert_eq!(mailbox.sent.borrow().len(), 1);
        assert_eq!(mailbox.created.get(), 1);
    }

    /// A send whose answer and check were both lost, after which the mail was gone.
    async fn lost_send(mailbox: &FakeMailbox) -> DraftPlace {
        let mut place = DraftPlace::new(DraftSource::New);
        mailbox.send_fails.set(Some((0, true)));
        mailbox.check_fails.set(true);
        assert_eq!(
            send(&mut place, mailbox, &text("hi")).await,
            Err(SendFailure::Unclear)
        );
        place
    }

    #[tokio::test]
    async fn changes_after_an_unclear_send_are_not_reported_as_sent() {
        let mailbox = FakeMailbox::default();
        let mut place = lost_send(&mailbox).await;
        for _ in 0..2 {
            assert_eq!(
                send(&mut place, &mailbox, &text("hi, changed")).await,
                Err(SendFailure::SentBefore)
            );
        }
        assert_eq!(mailbox.sent.borrow().len(), 1);
        assert_eq!(mailbox.created.get(), 1);
    }

    #[tokio::test]
    async fn a_mail_that_left_drafts_late_is_not_created_again() {
        for (last, expected) in [
            ("hi", Ok(())),
            ("hi, changed", Err(SendFailure::SentBefore)),
        ] {
            let mailbox = FakeMailbox::default();
            let mut place = DraftPlace::new(DraftSource::New);
            // The answer is lost and the draft is still listed: "not sent".
            mailbox.send_fails.set(Some((0, false)));
            let first = send(&mut place, &mailbox, &text("hi")).await;
            assert!(matches!(first, Err(SendFailure::NotSent(_))));
            // It leaves between the save and the second send, which is told that it is gone.
            mailbox.send_fails.set(Some((404, true)));
            assert_eq!(send(&mut place, &mailbox, &text(last)).await, expected);
            assert_eq!(send(&mut place, &mailbox, &text(last)).await, expected);
            assert_eq!(mailbox.sent.borrow().len(), 1);
            assert_eq!(mailbox.created.get(), 1);
        }
    }

    #[tokio::test]
    async fn a_service_that_was_switched_off_sends_nothing() {
        let mailbox = FakeMailbox::default();
        let mut place = DraftPlace::new(DraftSource::New);
        for status in [404, 0, 404, 410, 404] {
            mailbox.send_fails.set(Some((status, false)));
            let answer = send(&mut place, &mailbox, &text("hi")).await;
            assert!(matches!(answer, Err(SendFailure::NotSent(_))), "{status}");
        }
        assert_eq!(mailbox.drafts.borrow().len(), 1);
        assert_eq!(mailbox.created.get(), 1);
        send(&mut place, &mailbox, &text("hi")).await.unwrap();
        assert_eq!(mailbox.sent.borrow().len(), 1);
    }

    #[tokio::test]
    async fn a_refusal_does_not_forget_an_unclear_send() {
        let mailbox = FakeMailbox::default();
        let mut place = DraftPlace::new(DraftSource::New);
        mailbox.send_fails.set(Some((0, false)));
        send(&mut place, &mailbox, &text("hi")).await.unwrap_err();
        mailbox.send_fails.set(Some((429, false)));
        send(&mut place, &mailbox, &text("hi")).await.unwrap_err();
        mailbox.take("draft-1").unwrap();
        assert_eq!(send(&mut place, &mailbox, &text("hi")).await, Ok(()));
        assert_eq!(mailbox.created.get(), 1);
    }

    #[tokio::test]
    async fn refused_text_can_be_discarded() {
        let mailbox = FakeMailbox::default();
        let mut place = DraftPlace::new(DraftSource::New);
        save(&mut place, &mailbox, &text("first")).await.unwrap();
        mailbox.update_fails.set(Some(500));
        let last = text("last");
        assert!(discard(&mut place, &mailbox, Some(&last)).await.is_err());
        mailbox.update_fails.set(Some(400));
        discard(&mut place, &mailbox, Some(&last)).await.unwrap();
        assert!(mailbox.drafts.borrow().is_empty());
        assert_eq!(mailbox.deleted.borrow().len(), 1);
    }

    #[tokio::test]
    async fn a_sent_mail_is_neither_saved_nor_discarded_again() {
        let mailbox = FakeMailbox::default();
        let mut place = lost_send(&mailbox).await;
        let last = text("hi");
        let saved = save(&mut place, &mailbox, &last).await.unwrap();
        assert_eq!(saved, Saved::Sent);
        let saved = save(&mut place, &mailbox, &text("new")).await.unwrap();
        assert_eq!(saved, Saved::SentBefore);
        let mut place = lost_send(&mailbox).await;
        assert_eq!(
            discard(&mut place, &mailbox, Some(&last)).await.unwrap(),
            None
        );

        let mut place = DraftPlace::new(DraftSource::New);
        send(&mut place, &mailbox, &last).await.unwrap();
        send(&mut place, &mailbox, &last).await.unwrap();
        save(&mut place, &mailbox, &last).await.unwrap();
        assert!(mailbox.drafts.borrow().is_empty());
        assert_eq!(mailbox.sent.borrow().len(), 3);
    }

    #[tokio::test]
    async fn a_send_that_was_cut_off_is_not_repeated() {
        let mailbox = FakeMailbox::default();
        let mut place = DraftPlace::new(DraftSource::New);
        save(&mut place, &mailbox, &text("hi")).await.unwrap();
        place.sending = Sending::Unclear(text("hi"));
        mailbox.take("draft-1").unwrap();
        send(&mut place, &mailbox, &text("hi")).await.unwrap();
        assert_eq!(mailbox.created.get(), 1);
    }

    #[tokio::test]
    async fn discarding_keeps_the_last_text_in_deleted_items() {
        let mailbox = FakeMailbox::default();
        let mut place = DraftPlace::new(DraftSource::New);
        save(&mut place, &mailbox, &text("first")).await.unwrap();
        let id = discard(&mut place, &mailbox, Some(&text("last")))
            .await
            .unwrap();
        assert_eq!(id.as_deref(), Some("draft-1"));
        assert!(mailbox.drafts.borrow().is_empty());
        let deleted = mailbox.deleted.borrow();
        assert!(deleted[0].body.content.as_deref().unwrap().contains("last"));

        let mut unwritten = reply();
        assert_eq!(discard(&mut unwritten, &mailbox, None).await.unwrap(), None);
    }
}
