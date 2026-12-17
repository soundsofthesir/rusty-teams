//! A mailbox for the tests of drafts and their files.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use graph::{MailAttachment, MailBody, MailContent, MailMessage, MailReply, UploadProgress};
use serde_json::Value;

use super::draft::DraftMailbox;

pub(super) fn refused(status: u16) -> session::Error {
    session::Error::api(status, "u", Value::Null)
}

/// A mailbox whose next answers can be made to fail.
#[derive(Default)]
pub(super) struct FakeMailbox {
    pub drafts: RefCell<Vec<(String, MailContent)>>,
    pub sent: RefCell<Vec<MailContent>>,
    pub deleted: RefCell<Vec<MailContent>>,
    pub created: Cell<usize>,
    pub update_fails: Cell<Option<u16>>,
    /// The status the next send answers, and whether the mail goes out all the same.
    pub send_fails: Cell<Option<(u16, bool)>>,
    pub check_fails: Cell<bool>,
    /// The files of each draft.
    pub files: RefCell<HashMap<String, Vec<MailAttachment>>>,
    /// What a forward takes along from its original.
    pub forwarded: Vec<MailAttachment>,
    pub files_made: Cell<usize>,
    /// The status the next added file answers, and whether it is there all the same.
    pub add_fails: Cell<Option<(u16, bool)>>,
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

    fn next_file_id(&self) -> String {
        self.files_made.set(self.files_made.get() + 1);
        format!("file-{}", self.files_made.get())
    }

    fn known(&self, message_id: &str) -> graph::Result<()> {
        let drafts = self.drafts.borrow();
        let known = drafts.iter().any(|(id, _)| id == message_id);
        known.then_some(()).ok_or_else(|| refused(404).into())
    }

    fn names_of(&self, message_id: &str) -> Vec<MailAttachment> {
        let files = self.files.borrow();
        files.get(message_id).cloned().unwrap_or_default()
    }

    pub fn take(&self, message_id: &str) -> Option<MailContent> {
        let mut drafts = self.drafts.borrow_mut();
        let index = drafts.iter().position(|(id, _)| id == message_id)?;
        self.files.borrow_mut().remove(message_id);
        Some(drafts.remove(index).1)
    }
}

impl DraftMailbox for FakeMailbox {
    async fn create(&self, content: &MailContent) -> graph::Result<MailMessage> {
        Ok(self.add(content.clone()))
    }

    async fn create_reply(&self, _: &str, reply: MailReply) -> graph::Result<MailMessage> {
        let draft = self.add(MailContent {
            body: MailBody::html("<hr>quoted".to_owned()),
            ..MailContent::default()
        });
        if reply == MailReply::Forward {
            let copies = self.forwarded.iter().map(|file| MailAttachment {
                id: self.next_file_id(),
                ..file.clone()
            });
            let copies = copies.collect();
            self.files.borrow_mut().insert(draft.id.clone(), copies);
        }
        Ok(draft)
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

    async fn files(&self, message_id: &str) -> graph::Result<Vec<MailAttachment>> {
        self.known(message_id)?;
        Ok(self.names_of(message_id))
    }

    async fn add_file(
        &self,
        message_id: &str,
        name: &str,
        bytes: &[u8],
        progress: UploadProgress<'_>,
    ) -> graph::Result<()> {
        self.known(message_id)?;
        if !progress(50) {
            return Err(graph::Error::Upload("stopped".to_owned()));
        }
        let failure = self.add_fails.take();
        if failure.is_none_or(|(_, is_there)| is_there) {
            let file = MailAttachment {
                id: self.next_file_id(),
                name: name.to_owned(),
                size: bytes.len() as u64,
                ..MailAttachment::default()
            };
            let mut files = self.files.borrow_mut();
            files.entry(message_id.to_owned()).or_default().push(file);
        }
        match failure {
            Some((status, _)) => Err(refused(status).into()),
            None => Ok(()),
        }
    }

    async fn remove_file(&self, message_id: &str, file_id: &str) -> graph::Result<()> {
        self.known(message_id)?;
        let mut files = self.files.borrow_mut();
        let files = files.entry(message_id.to_owned()).or_default();
        files.retain(|file| file.id != file_id);
        Ok(())
    }

    async fn delete(&self, message_id: &str) -> graph::Result<()> {
        let content = self.take(message_id).ok_or_else(|| refused(404))?;
        self.deleted.borrow_mut().push(content);
        Ok(())
    }
}
