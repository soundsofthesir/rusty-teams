//! The files of an open compose pane: added, removed and shown while they are on their way.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use app_base::ui_locale::{tr, tr_with};
use gpui_kit::Context;
use graph::{MAX_MAIL_FILE_BYTES, MailAttachment};
use tokio::sync::mpsc;

use super::actions::Writer;
use super::compose::{ComposeStep, OutlookCompose};
use super::{SessionMailbox, draft_files};
use crate::app_state::AppState;
use crate::notice::short_error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileSource {
    Path(PathBuf),
    /// A pasted picture.
    Bytes {
        name: String,
        bytes: Vec<u8>,
    },
}

impl FileSource {
    fn name(&self) -> String {
        match self {
            FileSource::Path(path) => file_name(path),
            FileSource::Bytes { name, .. } => name.clone(),
        }
    }

    /// Blocks on the disk.
    fn read(self) -> Result<Vec<u8>, String> {
        match self {
            FileSource::Path(path) => read_file(&path),
            FileSource::Bytes { bytes, .. } => Ok(bytes),
        }
    }
}

fn file_name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let name = file_name(path);
    let failure = |key| tr_with(key, &[("name", &name)]);
    let unreadable = |_| failure("attachments.read_failed");
    let metadata = std::fs::metadata(path).map_err(unreadable)?;
    if !metadata.is_file() {
        return Err(failure("attachments.read_failed"));
    }
    if metadata.len() == 0 {
        return Err(failure("attachments.empty_file"));
    }
    if metadata.len() > MAX_MAIL_FILE_BYTES {
        let size = (MAX_MAIL_FILE_BYTES / (1024 * 1024)).to_string();
        return Err(tr_with(
            "attachments.too_large",
            &[("name", &name), ("size", &size)],
        ));
    }
    std::fs::read(path).map_err(unreadable)
}

/// A file that is not on the draft yet.
#[derive(Debug, Clone)]
pub struct PendingFile {
    pub key: u64,
    pub name: String,
    pub percent: u8,
    /// Why it did not get there.
    pub error: Option<String>,
    stopped: Arc<AtomicBool>,
}

#[derive(Debug, Default)]
struct Files {
    /// What the draft holds. Before a forward is saved, what its original holds.
    attached: Vec<MailAttachment>,
    /// Those of `attached` that are being taken off.
    removing: Vec<MailAttachment>,
    pending: Vec<PendingFile>,
    /// The mail has files that were not listed yet.
    unlisted: bool,
    /// The draft had a file at some time, so sending must check what it holds.
    used: bool,
    keys: u64,
}

/// Shared by the copies of a pane, so that one that comes back after an error has its files as
/// they are by then.
#[derive(Debug, Clone, Default)]
pub struct ComposeFiles(Rc<RefCell<Files>>);

impl ComposeFiles {
    pub(super) fn unlisted() -> Self {
        ComposeFiles(Rc::new(RefCell::new(Files {
            unlisted: true,
            used: true,
            ..Files::default()
        })))
    }

    pub fn attached(&self) -> Vec<MailAttachment> {
        let files = self.0.borrow();
        let stays = |file: &&MailAttachment| !files.removing.contains(file);
        files.attached.iter().filter(stays).cloned().collect()
    }

    pub fn pending(&self) -> Vec<PendingFile> {
        self.0.borrow().pending.clone()
    }

    pub fn are_unlisted(&self) -> bool {
        self.0.borrow().unlisted
    }

    /// Whether every file the user added is on the draft.
    pub fn are_settled(&self) -> bool {
        self.0.borrow().pending.is_empty()
    }

    /// What the draft must hold to be sent.
    pub(super) fn expected(&self) -> Option<Vec<MailAttachment>> {
        let files = self.0.borrow();
        let known = files.used && !files.unlisted;
        drop(files);
        known.then(|| self.attached())
    }

    /// What the draft holds, as the mailbox has just said.
    pub(super) fn set_attached(&self, attached: Vec<MailAttachment>) {
        let mut files = self.0.borrow_mut();
        files.attached = attached;
        files.unlisted = false;
    }

    fn add(&self, name: String) -> PendingFile {
        let mut files = self.0.borrow_mut();
        files.keys += 1;
        files.used = true;
        let file = PendingFile {
            key: files.keys,
            name,
            percent: 0,
            error: None,
            stopped: Arc::default(),
        };
        files.pending.push(file.clone());
        file
    }

    fn change(&self, key: u64, change: impl FnOnce(&mut PendingFile)) {
        let mut files = self.0.borrow_mut();
        if let Some(file) = files.pending.iter_mut().find(|file| file.key == key) {
            change(file);
        }
    }

    fn drop_pending(&self, key: u64) {
        let mut files = self.0.borrow_mut();
        files.pending.retain(|file| {
            if file.key == key {
                file.stopped.store(true, Ordering::Relaxed);
            }
            file.key != key
        });
    }

    /// The user does not want the mail any more.
    pub(super) fn stop(&self) {
        for file in self.pending() {
            self.drop_pending(file.key);
        }
    }

    fn begin_removal(&self, file: &MailAttachment) {
        self.0.borrow_mut().removing.push(file.clone());
    }

    /// `held` is `None` when the file could not be removed.
    fn end_removal(&self, file: &MailAttachment, held: Option<Vec<MailAttachment>>) {
        self.0.borrow_mut().removing.retain(|other| other != file);
        if let Some(held) = held {
            self.set_attached(held);
        }
    }
}

impl AppState {
    /// Puts files on the mail of the pane `id`. They go up one after the other, in the order of
    /// all other changes, so a send that comes later takes them along.
    pub fn attach_outlook_files(
        &mut self,
        id: u64,
        sources: Vec<FileSource>,
        cx: &mut Context<Self>,
    ) {
        if sources.is_empty() || self.writable_pane(id).is_none() {
            return;
        }
        for source in sources {
            let Some(writer) = self.outlook_writer(cx) else {
                return;
            };
            let Some(compose) = self.pane_for_files(id) else {
                return;
            };
            let file = compose.files.add(source.name());
            match writer {
                Writer::Demo => self.attach_demo_file(&compose, &file, source),
                Writer::Mailbox(engine) => {
                    let mailbox = SessionMailbox(engine.remote().session().clone());
                    self.upload_outlook_file(compose, file, source, mailbox, cx);
                    continue;
                }
            }
            self.outlook_drafts_changed(true, cx);
        }
        self.outlook_changed(cx);
    }

    fn writable_pane(&mut self, id: u64) -> Option<&mut OutlookCompose> {
        let open = self.outlook.compose.as_mut();
        open.filter(|open| open.id == id && open.step == ComposeStep::Writing)
    }

    /// A copy of the pane for a change that saves it.
    fn pane_for_files(&mut self, id: u64) -> Option<OutlookCompose> {
        let compose = self.writable_pane(id)?;
        compose.enter_mailbox();
        Some(compose.clone())
    }

    fn attach_demo_file(&mut self, compose: &OutlookCompose, file: &PendingFile, from: FileSource) {
        match from.read() {
            Ok(bytes) => {
                if let Some(draft_id) = self.outlook.save_demo_draft(compose) {
                    let mailbox = self.outlook.demo_mailbox();
                    mailbox.attach(&draft_id, &file.name, bytes.len() as u64);
                    compose.files.set_attached(mailbox.files(&draft_id));
                }
                compose.files.drop_pending(file.key);
            }
            Err(reason) => compose
                .files
                .change(file.key, |file| file.error = Some(reason)),
        }
    }

    fn upload_outlook_file(
        &mut self,
        compose: OutlookCompose,
        file: PendingFile,
        source: FileSource,
        mailbox: SessionMailbox,
        cx: &mut Context<Self>,
    ) {
        let (percent_sender, mut percents) = mpsc::unbounded_channel();
        let (files, key) = (compose.files.clone(), file.key);
        cx.spawn(async move |this, cx| {
            while let Some(percent) = percents.recv().await {
                files.change(key, |file| file.percent = percent);
                if this
                    .update(cx, |state, cx| state.outlook_changed(cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        let (place, text) = (compose.place(), compose.text.clone());
        let (name, stopped) = (file.name.clone(), file.stopped.clone());
        self.queue_mail_write(
            async move {
                let mut place = place.lock().await;
                if stopped.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                let bytes = tokio::task::spawn_blocking(move || source.read())
                    .await
                    .unwrap_or_else(|_| Err(tr("state.cancelled")))?;
                let progress = |percent| {
                    let _ = percent_sender.send(percent);
                    !stopped.load(Ordering::Relaxed)
                };
                draft_files::attach(&mut place, &mailbox, &text, (&name, &bytes), &progress)
                    .await
                    .map(Some)
            },
            move |state, attached: Result<_, String>, cx| {
                match attached {
                    Ok(attached) => {
                        if let Some(attached) = attached {
                            compose.files.set_attached(attached);
                        }
                        compose.files.drop_pending(key);
                    }
                    Err(reason) => state.tell_not_attached(&compose, &file, reason, cx),
                }
                state.outlook_drafts_changed(true, cx);
            },
            cx,
        );
    }

    /// On the file itself, or in a notice when its pane is closed.
    fn tell_not_attached(
        &mut self,
        compose: &OutlookCompose,
        file: &PendingFile,
        reason: String,
        cx: &mut Context<Self>,
    ) {
        let on_screen = self
            .outlook
            .compose
            .iter()
            .any(|open| open.id == compose.id);
        if on_screen || file.stopped.load(Ordering::Relaxed) {
            let failed = |file: &mut PendingFile| file.error = Some(reason);
            compose.files.change(file.key, failed);
            return;
        }
        compose.files.drop_pending(file.key);
        let text = tr_with(
            "outlook.not_attached",
            &[("name", &file.name), ("reason", &reason)],
        );
        self.raise_notice(text, None, cx);
    }

    /// Takes back a file that is still on its way, or did not get there.
    pub fn drop_outlook_file(&mut self, id: u64, key: u64, cx: &mut Context<Self>) {
        if let Some(compose) = self.writable_pane(id) {
            compose.files.drop_pending(key);
            self.outlook_changed(cx);
        }
    }

    pub fn remove_outlook_file(&mut self, id: u64, file: &MailAttachment, cx: &mut Context<Self>) {
        let Some(writer) = self.outlook_writer(cx) else {
            return;
        };
        let Some(compose) = self.pane_for_files(id) else {
            return;
        };
        match writer {
            Writer::Demo => {
                if let Some(draft_id) = self.outlook.save_demo_draft(&compose) {
                    let mailbox = self.outlook.demo_mailbox();
                    mailbox.detach(&draft_id, file);
                    compose.files.set_attached(mailbox.files(&draft_id));
                }
                self.outlook_drafts_changed(true, cx);
            }
            Writer::Mailbox(engine) => {
                compose.files.begin_removal(file);
                self.outlook_changed(cx);
                let mailbox = SessionMailbox(engine.remote().session().clone());
                let (place, text) = (compose.place(), compose.text.clone());
                let (gone, file) = (file.clone(), file.clone());
                self.queue_mail_write(
                    async move {
                        let mut place = place.lock().await;
                        draft_files::detach(&mut place, &mailbox, &text, &gone).await
                    },
                    move |state, held: Result<_, String>, cx| {
                        let held = held.map_err(|reason| {
                            let label = tr("common.remove");
                            let text = tr_with(
                                "state.action_failed",
                                &[("label", &label), ("reason", &reason)],
                            );
                            state.raise_notice(text, None, cx);
                        });
                        compose.files.end_removal(&file, held.ok());
                        state.outlook_drafts_changed(true, cx);
                    },
                    cx,
                );
            }
        }
    }

    /// Lists the files of `message_id`, which the open pane writes or forwards.
    pub(super) fn list_outlook_files(&mut self, message_id: &str, cx: &mut Context<Self>) {
        let Some(compose) = &self.outlook.compose else {
            return;
        };
        let files = compose.files.clone();
        if self.mode.demo {
            files.set_attached(self.outlook.demo_mailbox().files(message_id));
            return;
        }
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let mailbox = SessionMailbox(engine.remote().session().clone());
        let message_id = message_id.to_owned();
        // In the queue, so that the answer is not older than a file the user adds meanwhile.
        self.queue_mail_write(
            async move {
                draft_files::list(&mailbox, &message_id)
                    .await
                    .map_err(|error| short_error(&error))
            },
            move |state, listed: Result<_, String>, _| match listed {
                Ok(listed) => files.set_attached(listed),
                Err(reason) => state.diagnostics.record(format!(
                    "the files of an Outlook draft could not be listed: {reason}"
                )),
            },
            cx,
        );
    }
}

#[cfg(test)]
mod tests;
