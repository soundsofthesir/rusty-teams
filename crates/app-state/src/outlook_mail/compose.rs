//! Writing mail: new mail, replies and drafts. The text is kept in Drafts while the user types, as
//! Outlook does, and nothing the user wrote is dropped: a pane that fails to save comes back.

use std::sync::Arc;
use std::time::Duration;

use app_base::ui_locale::{tr, tr_with};
use gpui_kit::Context;
use graph::{MailBody, MailMessage, MailReply};
use tokio::sync::Mutex;

use super::actions::Writer;
use super::draft::{self, ComposeText, DraftPlace, DraftSource, Saved, SavedDraft, SendFailure};
use super::files::ComposeFiles;
use super::reply::{addresses, reply_recipients, reply_subject};
use super::{SessionMailbox, draft_body};
use crate::app_state::AppState;
use crate::external_browser;
use crate::notice::short_error;

const AUTOSAVE_DELAY: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComposeKind {
    New,
    Reply {
        message_id: String,
        reply: MailReply,
    },
    /// A mail from the Drafts folder.
    Draft {
        message_id: String,
    },
}

impl ComposeKind {
    /// The mail in the list that this pane belongs to.
    pub fn message_id(&self) -> Option<&str> {
        match self {
            ComposeKind::New => None,
            ComposeKind::Reply { message_id, .. } | ComposeKind::Draft { message_id } => {
                Some(message_id)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeStep {
    Writing,
    Sending,
    /// On its way to Outlook on the web.
    Leaving,
}

/// The open compose pane.
#[derive(Debug, Clone)]
pub struct OutlookCompose {
    /// Tells this pane from the ones before it.
    pub id: u64,
    pub kind: ComposeKind,
    pub text: ComposeText,
    /// The mail below the typed text of a draft.
    pub quoted: Option<MailBody>,
    pub files: ComposeFiles,
    pub step: ComposeStep,
    pub error: Option<String>,
    unsaved: bool,
    /// The mailbox has a draft of it, or gets one from a save that is on its way.
    in_mailbox: bool,
    /// It went out without the last changes, as `error` says. There is nothing left to save.
    sent_before: bool,
    place: Arc<Mutex<DraftPlace>>,
}

impl OutlookCompose {
    fn new(id: u64, kind: ComposeKind, text: ComposeText) -> Self {
        let source = match &kind {
            ComposeKind::Reply { message_id, reply } => DraftSource::Reply {
                message_id: message_id.clone(),
                reply: *reply,
            },
            ComposeKind::New | ComposeKind::Draft { .. } => DraftSource::New,
        };
        OutlookCompose {
            id,
            kind,
            text,
            quoted: None,
            files: ComposeFiles::default(),
            step: ComposeStep::Writing,
            error: None,
            unsaved: false,
            in_mailbox: false,
            sent_before: false,
            place: Arc::new(Mutex::new(DraftPlace::new(source))),
        }
    }

    /// `None` when the draft has formatting that the text editor would drop.
    fn of_draft(id: u64, message: &MailMessage) -> Option<Self> {
        let body = message.body.clone().unwrap_or_default();
        let (typed, base) = draft_body::split(&body)?;
        let text = ComposeText {
            to: addresses(&message.to_recipients),
            cc: addresses(&message.cc_recipients),
            bcc: addresses(&message.bcc_recipients),
            subject: message.subject.clone().unwrap_or_default(),
            text: typed,
        };
        let kind = ComposeKind::Draft {
            message_id: message.id.clone(),
        };
        let mut place = DraftPlace::new(DraftSource::New);
        place.saved = Some(SavedDraft::from(message));
        place.base = base.clone();
        Some(OutlookCompose {
            quoted: Some(base),
            files: if message.has_attachments {
                ComposeFiles::unlisted()
            } else {
                ComposeFiles::default()
            },
            in_mailbox: true,
            place: Arc::new(Mutex::new(place)),
            ..OutlookCompose::new(id, kind, text)
        })
    }

    /// Not while a file is on its way or did not get there: the mail would go out without it.
    pub fn can_send(&self) -> bool {
        self.step == ComposeStep::Writing && self.text.has_recipients() && self.files.are_settled()
    }

    /// Before a change that saves the pane. `true` when Drafts gets one mail more.
    pub(super) fn enter_mailbox(&mut self) -> bool {
        !std::mem::replace(&mut self.in_mailbox, true)
    }

    pub(super) fn place(&self) -> Arc<Mutex<DraftPlace>> {
        self.place.clone()
    }

    pub fn reply(&self) -> Option<MailReply> {
        match self.kind {
            ComposeKind::Reply { reply, .. } => Some(reply),
            _ => None,
        }
    }
}

impl AppState {
    pub fn compose_outlook_mail(&mut self, cx: &mut Context<Self>) {
        if self.outlook_writer(cx).is_some() {
            self.open_outlook_compose(ComposeKind::New, ComposeText::default(), cx);
        }
    }

    pub fn reply_to_outlook_message(
        &mut self,
        message_id: &str,
        reply: MailReply,
        cx: &mut Context<Self>,
    ) {
        if self.outlook_writer(cx).is_none() {
            return;
        }
        let kind = ComposeKind::Reply {
            message_id: message_id.to_owned(),
            reply,
        };
        if self.outlook.compose.as_ref().map(|open| &open.kind) == Some(&kind) {
            return;
        }
        self.select_outlook_message(message_id, cx);
        let Some(message) = self.outlook.selected_message() else {
            return;
        };
        let has_attachments = reply == MailReply::Forward && message.has_attachments;
        let (to, cc) = reply_recipients(message, reply, &self.own_email);
        let text = ComposeText {
            to,
            cc,
            subject: reply_subject(message.subject.as_deref().unwrap_or_default(), reply),
            ..ComposeText::default()
        };
        self.open_outlook_compose(kind, text, cx);
        if has_attachments && let Some(compose) = &mut self.outlook.compose {
            compose.files = ComposeFiles::unlisted();
            self.list_outlook_files(message_id, cx);
        }
    }

    fn open_outlook_compose(
        &mut self,
        kind: ComposeKind,
        text: ComposeText,
        cx: &mut Context<Self>,
    ) {
        self.close_outlook_compose(cx);
        // Still there when it could not be saved.
        let unsaved = self.outlook.compose.take();
        self.outlook.unsaved.extend(unsaved);
        let id = self.outlook.next_compose_id();
        self.outlook.compose = Some(OutlookCompose::new(id, kind, text));
        self.outlook_changed(cx);
    }

    /// The Drafts folder opens its mail for writing, as Outlook does.
    pub(super) fn edit_open_outlook_draft(&mut self, cx: &mut Context<Self>) {
        let drafts = self.outlook.default_folders.drafts.as_deref();
        let in_drafts = drafts.is_some()
            && self
                .outlook
                .open_message
                .as_ref()
                .and_then(|open| self.outlook.folder_of_message(open))
                == drafts;
        if !in_drafts || self.mode.read_only || self.outlook.compose.is_some() {
            return;
        }
        let Some(draft) = self
            .outlook
            .open_message
            .clone()
            .filter(|open| open.is_draft)
        else {
            return;
        };
        let id = self.outlook.next_compose_id();
        self.outlook.compose = OutlookCompose::of_draft(id, &draft);
        if draft.has_attachments {
            self.list_outlook_files(&draft.id, cx);
        }
        self.outlook_changed(cx);
    }

    /// The pane `id` has this text now. It goes to Drafts once the user pauses.
    pub fn edit_outlook_compose(&mut self, id: u64, text: ComposeText, cx: &mut Context<Self>) {
        let Some(compose) = self.outlook.compose.as_mut() else {
            return;
        };
        if compose.id != id || compose.text == text || compose.step != ComposeStep::Writing {
            return;
        }
        compose.text = text;
        compose.unsaved = true;
        // Takes the place of the timer of the edit before.
        self.outlook.autosave = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(AUTOSAVE_DELAY).await;
            this.update(cx, |state, cx| {
                let writing = state.outlook.compose.as_ref().is_some_and(|compose| {
                    compose.id == id && compose.step == ComposeStep::Writing
                });
                if writing {
                    state.save_outlook_compose(cx);
                }
            })
            .ok();
        }));
    }

    /// Whether everything written is in Drafts or on its way there.
    fn save_outlook_compose(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(compose) = self.outlook.compose.as_ref() else {
            return true;
        };
        if !compose.unsaved
            || compose.sent_before
            || (compose.text.is_blank() && !compose.in_mailbox)
        {
            return true;
        }
        let writer = self.outlook_writer(cx);
        let Some(compose) = self.outlook.compose.as_mut() else {
            return true;
        };
        let Some(writer) = writer else {
            let reason = tr("conversation.notice.not_connected");
            compose.error = Some(tr_with("outlook.not_saved", &[("reason", &reason)]));
            self.outlook_changed(cx);
            return false;
        };
        compose.unsaved = false;
        let first = compose.enter_mailbox();
        let compose = compose.clone();
        self.store_outlook_draft(compose, first, writer, cx);
        true
    }

    /// `first` when Drafts gets one mail more.
    fn store_outlook_draft(
        &mut self,
        compose: OutlookCompose,
        first: bool,
        writer: Writer,
        cx: &mut Context<Self>,
    ) {
        match writer {
            Writer::Demo => {
                self.outlook.save_demo_draft(&compose);
                self.outlook_drafts_changed(first, cx);
            }
            Writer::Mailbox(engine) => {
                let (place, text) = (compose.place.clone(), compose.text.clone());
                let mailbox = SessionMailbox(engine.remote().session().clone());
                self.queue_mail_write(
                    async move {
                        let mut place = place.lock().await;
                        draft::save(&mut place, &mailbox, &text)
                            .await
                            .map_err(|error| short_error(&error))
                    },
                    move |state, saved: Result<Saved, String>, cx| match saved {
                        Ok(Saved::Sent) => state.finish_outlook_send(&compose, None, cx),
                        Ok(Saved::SentBefore) => state.tell_sent_before(compose, cx),
                        Ok(Saved::InDrafts) => {
                            let open = state.outlook.compose.as_mut();
                            if let Some(open) = open.filter(|open| open.id == compose.id)
                                && open.step == ComposeStep::Writing
                            {
                                open.error = None;
                            }
                            state.outlook_drafts_changed(first, cx);
                        }
                        Err(reason) => {
                            let error = tr_with("outlook.not_saved", &[("reason", &reason)]);
                            state.bring_back_outlook_compose(compose, error, cx);
                        }
                    },
                    cx,
                );
            }
        }
    }

    /// Closes the pane and keeps what was written in Drafts. Stays open when that cannot be saved.
    pub fn close_outlook_compose(&mut self, cx: &mut Context<Self>) {
        let Some(compose) = &self.outlook.compose else {
            return;
        };
        if compose.step == ComposeStep::Writing && !self.save_outlook_compose(cx) {
            return;
        }
        self.drop_outlook_compose(cx);
    }

    /// Back to the list, in a window with room for one of both.
    pub fn leave_outlook_mail(&mut self, cx: &mut Context<Self>) {
        self.close_outlook_compose(cx);
        self.clear_outlook_message(cx);
    }

    fn drop_outlook_compose(&mut self, cx: &mut Context<Self>) {
        let closed = self.outlook.compose.take();
        if let Some(ComposeKind::Draft { message_id }) = closed.map(|closed| closed.kind)
            && self.outlook.selected_message_id.as_ref() == Some(&message_id)
        {
            self.clear_outlook_message(cx);
        }
        self.outlook.compose = self.outlook.unsaved.pop();
        self.outlook_changed(cx);
    }

    /// Before another mail opens, or before the mail of the pane moves away.
    pub(super) fn leave_outlook_compose(&mut self, next: Option<&str>, cx: &mut Context<Self>) {
        let stays = self
            .outlook
            .compose
            .as_ref()
            .is_none_or(|compose| next.is_some() && compose.kind.message_id() == next);
        if !stays {
            self.close_outlook_compose(cx);
        }
    }

    pub(super) fn leave_outlook_compose_of(&mut self, message_id: &str, cx: &mut Context<Self>) {
        let of_message = self
            .outlook
            .compose
            .as_ref()
            .is_some_and(|compose| compose.kind.message_id() == Some(message_id));
        if of_message {
            self.close_outlook_compose(cx);
        }
    }

    /// Moves what was written to Deleted Items and closes the pane.
    pub fn discard_outlook_compose(&mut self, cx: &mut Context<Self>) {
        let Some(compose) = self
            .outlook
            .compose
            .clone()
            .filter(|compose| compose.step == ComposeStep::Writing)
        else {
            return;
        };
        let written = compose.unsaved && !compose.text.is_blank();
        if compose.sent_before || (!compose.in_mailbox && !written) {
            compose.files.stop();
            self.drop_outlook_compose(cx);
            return;
        }
        let Some(writer) = self.outlook_writer(cx) else {
            return;
        };
        compose.files.stop();
        self.drop_outlook_compose(cx);
        match writer {
            Writer::Demo => {
                if let Some(id) = self.outlook.save_demo_draft(&compose) {
                    let deleted = self.outlook.default_folders.deleted.clone();
                    self.outlook
                        .demo_mailbox()
                        .move_to(&id, &deleted.unwrap_or_default());
                }
                self.outlook_drafts_changed(true, cx);
            }
            Writer::Mailbox(engine) => {
                let (place, text) = (compose.place.clone(), compose.text.clone());
                let unsaved = compose.unsaved;
                let mailbox = SessionMailbox(engine.remote().session().clone());
                self.queue_mail_write(
                    async move {
                        let mut place = place.lock().await;
                        draft::discard(&mut place, &mailbox, unsaved.then_some(&text))
                            .await
                            .map_err(|error| short_error(&error))
                    },
                    move |state, moved: Result<_, String>, cx| match moved {
                        Ok(old_id) => {
                            state.outlook.forget_message(old_id);
                            state.outlook_drafts_changed(true, cx);
                        }
                        Err(reason) => {
                            let error = tr_with(
                                "state.action_failed",
                                &[("label", &tr("outlook.discard")), ("reason", &reason)],
                            );
                            state.bring_back_outlook_compose(compose, error, cx);
                        }
                    },
                    cx,
                );
            }
        }
    }

    /// Sends the mail of the pane `id` as it is now.
    pub fn send_outlook_compose(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(writer) = self.outlook_writer(cx) else {
            return;
        };
        let Some(compose) = self
            .outlook
            .compose
            .as_mut()
            .filter(|compose| compose.id == id && compose.can_send())
        else {
            return;
        };
        compose.step = ComposeStep::Sending;
        compose.error = None;
        compose.in_mailbox = true;
        let compose = compose.clone();
        self.outlook_changed(cx);
        match writer {
            Writer::Demo => {
                if let Some(id) = self.outlook.save_demo_draft(&compose) {
                    self.outlook.demo_mailbox().send(&id);
                }
                self.finish_outlook_send(&compose, None, cx);
            }
            Writer::Mailbox(engine) => {
                let (place, text) = (compose.place.clone(), compose.text.clone());
                let files = compose.files.expected();
                let mailbox = SessionMailbox(engine.remote().session().clone());
                self.queue_mail_write(
                    async move {
                        let mut place = place.lock().await;
                        draft::send(&mut place, &mailbox, &text, files.as_deref()).await?;
                        Ok(place.saved.clone().map(|saved| saved.id))
                    },
                    move |state, sent, cx| match sent {
                        Ok(old_id) => state.finish_outlook_send(&compose, old_id, cx),
                        Err(SendFailure::SentBefore) => state.tell_sent_before(compose, cx),
                        Err(SendFailure::NotSent(reason)) => {
                            let error = tr_with("outlook.not_sent", &[("reason", &reason)]);
                            state.outlook_drafts_changed(true, cx);
                            state.bring_back_outlook_compose(compose, error, cx);
                        }
                        Err(SendFailure::OtherFiles(held)) => {
                            compose.files.set_attached(held);
                            state.outlook_drafts_changed(true, cx);
                            let error = tr("outlook.other_files");
                            state.bring_back_outlook_compose(compose, error, cx);
                        }
                        Err(SendFailure::Unclear) => {
                            let error = tr("outlook.send_unclear");
                            state.outlook_drafts_changed(true, cx);
                            state.bring_back_outlook_compose(compose, error, cx);
                        }
                    },
                    cx,
                );
            }
        }
    }

    /// `draft_id` is gone from Drafts; the mail in Sent Items has another one.
    fn finish_outlook_send(
        &mut self,
        sent: &OutlookCompose,
        draft_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.outlook.forget_message(draft_id);
        if self.outlook.compose.as_ref().map(|open| open.id) == Some(sent.id) {
            self.drop_outlook_compose(cx);
        }
        self.outlook_drafts_changed(true, cx);
        self.raise_notice(tr("outlook.sent"), None, cx);
    }

    /// For what the pane cannot do, such as formatting.
    pub fn open_outlook_compose_in_web(&mut self, cx: &mut Context<Self>) {
        let Some(writer) = self.outlook_writer(cx) else {
            return;
        };
        let Some(compose) = self
            .outlook
            .compose
            .as_mut()
            .filter(|compose| compose.step == ComposeStep::Writing)
        else {
            return;
        };
        if compose.text.is_blank() && !compose.in_mailbox {
            self.drop_outlook_compose(cx);
            external_browser::open_url(cx, &self.store.clone(), teams_core::OUTLOOK_COMPOSE);
            return;
        }
        let first = compose.enter_mailbox();
        compose.step = ComposeStep::Leaving;
        compose.error = None;
        let compose = compose.clone();
        self.outlook_changed(cx);
        match writer {
            Writer::Demo => {
                self.outlook.save_demo_draft(&compose);
                self.drop_outlook_compose(cx);
                self.outlook_drafts_changed(first, cx);
            }
            Writer::Mailbox(engine) => {
                let (place, text) = (compose.place.clone(), compose.text.clone());
                let mailbox = SessionMailbox(engine.remote().session().clone());
                self.queue_mail_write(
                    async move {
                        let mut place = place.lock().await;
                        let saved = draft::save(&mut place, &mailbox, &text)
                            .await
                            .map_err(|error| short_error(&error))?;
                        let draft = place.saved.clone();
                        Ok((saved, draft.and_then(|draft| draft.web_link)))
                    },
                    move |state, saved: Result<_, String>, cx| match saved {
                        Ok((Saved::Sent, _)) => state.finish_outlook_send(&compose, None, cx),
                        Ok((Saved::SentBefore, _)) => state.tell_sent_before(compose, cx),
                        Ok((Saved::InDrafts, web_link)) => {
                            if state.outlook.compose.as_ref().map(|open| open.id)
                                == Some(compose.id)
                            {
                                state.drop_outlook_compose(cx);
                            }
                            state.outlook_drafts_changed(first, cx);
                            let link = web_link
                                .map(|link| teams_core::outlook_draft_link(&link).unwrap_or(link))
                                .unwrap_or_else(|| teams_core::OUTLOOK_COMPOSE.to_owned());
                            external_browser::open_url(cx, &state.store.clone(), &link);
                        }
                        Err(reason) => {
                            let error = tr_with("outlook.not_saved", &[("reason", &reason)]);
                            state.bring_back_outlook_compose(compose, error, cx);
                        }
                    },
                    cx,
                );
            }
        }
    }

    fn tell_sent_before(&mut self, mut compose: OutlookCompose, cx: &mut Context<Self>) {
        compose.sent_before = true;
        self.outlook_drafts_changed(true, cx);
        self.bring_back_outlook_compose(compose, tr("outlook.sent_before"), cx);
    }

    /// The mailbox refused what `compose` was doing when it was copied. What the user wrote stays
    /// on the screen, or comes back to it once the pane that is open now closes.
    fn bring_back_outlook_compose(
        &mut self,
        mut compose: OutlookCompose,
        error: String,
        cx: &mut Context<Self>,
    ) {
        match &mut self.outlook.compose {
            Some(open) if open.id == compose.id => {
                open.unsaved = true;
                open.sent_before |= compose.sent_before;
                // A save that failed behind a send says nothing about the send.
                if open.step == compose.step {
                    open.step = ComposeStep::Writing;
                    open.error = Some(error);
                }
            }
            open => {
                compose.step = ComposeStep::Writing;
                compose.unsaved = true;
                compose.error = Some(error.clone());
                if open.is_none() {
                    *open = Some(compose);
                } else {
                    self.outlook
                        .unsaved
                        .retain(|waiting| waiting.id != compose.id);
                    self.outlook.unsaved.push(compose);
                    self.raise_notice(error, None, cx);
                }
            }
        }
        self.outlook_changed(cx);
    }

    /// Shows a change of Drafts, and reads the folder counts again when a mail came or went.
    pub(super) fn outlook_drafts_changed(&mut self, count_changed: bool, cx: &mut Context<Self>) {
        if self.mode.demo {
            self.outlook.folders = self.outlook.demo_mailbox().folders();
        } else if count_changed {
            self.refresh_outlook_counts(cx);
        }
        let folders = &self.outlook.default_folders;
        let touched = [&folders.drafts, &folders.sent, &folders.deleted];
        if self.outlook.search.is_none()
            && self.outlook.selected_folder_id.is_some()
            && touched.contains(&&self.outlook.selected_folder_id)
        {
            self.load_outlook_messages(cx);
        }
        self.outlook_changed(cx);
    }
}

impl super::OutlookMailState {
    /// The open pane is a reply and its mail is the one on the screen.
    pub fn answers_open_mail(&self) -> bool {
        self.compose.as_ref().is_some_and(|compose| {
            compose.reply().is_some()
                && compose.kind.message_id() == self.selected_message_id.as_deref()
        })
    }

    pub fn edits_draft(&self, message_id: &str) -> bool {
        self.compose.as_ref().is_some_and(|compose| {
            matches!(&compose.kind, ComposeKind::Draft { message_id: id } if id == message_id)
        })
    }

    fn next_compose_id(&mut self) -> u64 {
        self.composes += 1;
        self.composes
    }

    /// A list that is already on its way must not bring this mail back.
    fn forget_message(&mut self, message_id: Option<String>) {
        if let Some(message_id) = message_id {
            self.messages.retain(|message| message.id != message_id);
            self.moved_away.insert(message_id);
        }
    }

    /// The id of the draft.
    pub(super) fn save_demo_draft(&mut self, compose: &OutlookCompose) -> Option<String> {
        let mut place = compose.place.try_lock().ok()?;
        let mut forwarded = None;
        if place.saved.is_none()
            && let DraftSource::Reply { message_id, reply } = &place.source
        {
            forwarded = (*reply == MailReply::Forward).then(|| message_id.clone());
            let base = self.demo_mailbox().quote(message_id);
            place.base = base;
        }
        let content = compose.text.content(&place.base);
        let id = self.demo_mailbox().save_draft(
            place.saved.as_ref().map(|saved| saved.id.as_str()),
            &content,
        );
        if let Some(original) = forwarded {
            self.demo_mailbox().copy_files(&original, &id);
        }
        place.saved = Some(SavedDraft {
            id: id.clone(),
            web_link: None,
        });
        Some(id)
    }
}

#[cfg(test)]
pub(super) mod tests;
