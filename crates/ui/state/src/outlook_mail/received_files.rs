//! The files of the open mail: listed once it shows, and saved one by one when the user clicks
//! one. A saved file is shown in its folder, as in chats.

use std::path::{Path, PathBuf};

use gpui_kit::Context;
use graph::{Graph, MailAttachment, MailFileKind};

use crate::app_state::AppState;
use crate::downloads::{self, ClickAction, DownloadKey, DownloadState, Downloads, PartFile};
use crate::notice::short_error;

/// Saves are tracked by mail and file under this name.
const SAVES: &str = "outlook";
const MAIL_EXTENSION: &str = ".eml";

#[derive(Debug, Default)]
pub struct ReceivedFiles {
    /// The mail that `files` belong to.
    message_id: Option<String>,
    files: Vec<MailAttachment>,
    loading: bool,
    failed: bool,
    request: u64,
    saves: Downloads,
}

/// What the reading pane shows for the files of a mail.
#[derive(Debug, PartialEq, Eq)]
pub enum MailFiles<'a> {
    Loading,
    Failed,
    Listed(&'a [MailAttachment]),
}

impl ReceivedFiles {
    pub fn of(&self, message_id: &str) -> MailFiles<'_> {
        if self.message_id.as_deref() != Some(message_id) || self.loading {
            MailFiles::Loading
        } else if self.failed {
            MailFiles::Failed
        } else {
            MailFiles::Listed(&self.files)
        }
    }

    pub fn save_state(&self, message_id: &str, file_id: &str) -> Option<&DownloadState> {
        self.saves.state(&save_key(message_id, file_id))
    }

    /// Starts listing the files of `message_id`, unless they are listed or on their way.
    fn begin(&mut self, message_id: &str) -> Option<u64> {
        if self.message_id.as_deref() == Some(message_id) && !self.failed {
            return None;
        }
        self.message_id = Some(message_id.to_owned());
        self.files.clear();
        self.failed = false;
        self.loading = true;
        self.request += 1;
        Some(self.request)
    }

    /// Returns whether the answer was still awaited.
    fn finish(&mut self, request: u64, listed: Option<Vec<MailAttachment>>) -> bool {
        if request != self.request {
            return false;
        }
        self.loading = false;
        self.failed = listed.is_none();
        self.files = listed.map(attached).unwrap_or_default();
        true
    }
}

/// Pictures inside the text are not attachments, as in Outlook.
fn attached(files: Vec<MailAttachment>) -> Vec<MailAttachment> {
    files.into_iter().filter(|file| !file.is_inline).collect()
}

fn save_key(message_id: &str, file_id: &str) -> DownloadKey {
    DownloadKey::new(SAVES, message_id, file_id)
}

/// An attached mail is saved as a message file that mail apps open.
fn save_name(file: &MailAttachment) -> String {
    let name = match file.name.trim() {
        // ".eml" alone would be a hidden file, which `safe_file_name` turns into "_eml".
        "" => downloads::safe_file_name(""),
        name => name.to_owned(),
    };
    if file.kind == MailFileKind::Item && !name.to_lowercase().ends_with(MAIL_EXTENSION) {
        format!("{name}{MAIL_EXTENSION}")
    } else {
        name
    }
}

/// The part file is claimed before the download starts, so that a file of the same name that
/// finishes first moves this one to the next free name instead of being replaced.
fn write_file(mut part: PartFile, bytes: &[u8]) -> std::io::Result<PathBuf> {
    part.write(bytes)?;
    part.finish()
}

impl AppState {
    /// Lists the files of the open mail when it has any.
    pub(super) fn load_outlook_files(&mut self, cx: &mut Context<Self>) {
        let Some(open) = self.outlook.open_message.as_ref() else {
            return;
        };
        if !open.has_attachments {
            return;
        }
        let message_id = open.id.clone();
        let Some(request) = self.outlook.received.begin(&message_id) else {
            return;
        };
        if self.mode.demo {
            let files = self.outlook.demo_mailbox().files(&message_id);
            self.outlook.received.finish(request, Some(files));
            return;
        }
        let Some(engine) = self.engine.clone() else {
            self.outlook.received.finish(request, None);
            return;
        };
        let log = self.diagnostics.clone();
        let receiver = crate::runtime::spawn(async move {
            Graph::new(engine.remote().session().clone())
                .mail_files(&message_id)
                .await
        });
        cx.spawn(async move |this, cx| {
            let listed = match receiver.await {
                Ok(Ok(files)) => Some(files),
                Ok(Err(error)) => {
                    log.record(format!(
                        "the files of an Outlook mail could not be listed: {}",
                        short_error(&error)
                    ));
                    None
                }
                Err(_) => None,
            };
            this.update(cx, |state, cx| {
                if state.outlook.received.finish(request, listed) {
                    state.outlook_changed(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn retry_outlook_files(&mut self, cx: &mut Context<Self>) {
        self.load_outlook_files(cx);
        self.outlook_changed(cx);
    }

    /// Saves the file into Downloads, or shows it there once it is saved.
    pub fn open_outlook_file(
        &mut self,
        message_id: &str,
        file: &MailAttachment,
        cx: &mut Context<Self>,
    ) {
        let key = save_key(message_id, &file.id);
        match downloads::click_action(self.outlook.received.saves.state(&key)) {
            ClickAction::Ignore => {}
            ClickAction::Reveal(path) => {
                let folder = path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_else(downloads::downloads_directory);
                match downloads::reveal_target(&path, path.exists(), folder) {
                    downloads::RevealTarget::File(path) => downloads::reveal_in_file_manager(&path),
                    downloads::RevealTarget::Folder(folder) => cx.open_with_system(&folder),
                }
            }
            ClickAction::Start => {
                let directory = if self.mode.demo {
                    downloads::demo_directory()
                } else {
                    downloads::downloads_directory()
                };
                let name = downloads::free_name(&directory, &save_name(file));
                if !downloads::load_ask_where(&self.store) {
                    self.save_outlook_file(key, directory.join(name), cx);
                    return;
                }
                let receiver = cx.prompt_for_new_path(&directory, Some(&name));
                cx.spawn(async move |this, cx| {
                    if let Ok(Ok(Some(target))) = receiver.await {
                        this.update(cx, |state, cx| state.save_outlook_file(key, target, cx))
                            .ok();
                    }
                })
                .detach();
            }
        }
    }

    fn save_outlook_file(&mut self, key: DownloadKey, target: PathBuf, cx: &mut Context<Self>) {
        let name = target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !self
            .outlook
            .received
            .saves
            .begin(&key, &name, &app_base::ui_locale::tr("rail.outlook"))
        {
            return;
        }
        self.outlook_changed(cx);
        if self.mode.demo {
            let outcome =
                downloads::write_demo_file(&target, None).map_err(|error| short_error(&error));
            self.outlook.received.saves.finish(&key, outcome);
            return;
        }
        let Some(engine) = self.engine.clone() else {
            let outcome = Err(app_base::ui_locale::tr("outlook.offline"));
            self.outlook.received.saves.finish(&key, outcome);
            return;
        };
        let part = match PartFile::create_at(&target, None) {
            Ok(part) => part,
            Err(error) => {
                self.outlook
                    .received
                    .saves
                    .finish(&key, Err(short_error(&error)));
                return;
            }
        };
        let (message_id, file_id) = (key.message_key.clone(), key.open_url.clone());
        let receiver = crate::runtime::spawn(async move {
            let bytes = Graph::new(engine.remote().session().clone())
                .mail_file_bytes(&message_id, &file_id)
                .await
                .map_err(|error| short_error(&error))?;
            write_file(part, &bytes).map_err(|error| short_error(&error))
        });
        cx.spawn(async move |this, cx| {
            let outcome = receiver
                .await
                .unwrap_or_else(|error| Err(short_error(&error)));
            this.update(cx, |state, cx| {
                state.outlook.received.saves.finish(&key, outcome);
                state.outlook_changed(cx);
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(id: &str, name: &str, inline: bool) -> MailAttachment {
        MailAttachment {
            id: id.to_owned(),
            name: name.to_owned(),
            is_inline: inline,
            ..MailAttachment::default()
        }
    }

    #[test]
    fn files_show_once_listed_and_pictures_in_the_text_stay_out() {
        let mut received = ReceivedFiles::default();
        let request = received.begin("mail").unwrap();
        assert_eq!(received.of("mail"), MailFiles::Loading);
        assert!(received.begin("mail").is_none());
        let listed = vec![file("a", "plan.pdf", false), file("b", "logo.png", true)];
        assert!(received.finish(request, Some(listed)));
        assert_eq!(
            received.of("mail"),
            MailFiles::Listed(&[file("a", "plan.pdf", false)])
        );
        assert_eq!(received.of("other"), MailFiles::Loading);
    }

    #[test]
    fn an_answer_for_a_mail_that_was_left_is_dropped() {
        let mut received = ReceivedFiles::default();
        let first = received.begin("first").unwrap();
        let second = received.begin("second").unwrap();
        assert!(!received.finish(first, Some(vec![file("a", "old.pdf", false)])));
        assert_eq!(received.of("second"), MailFiles::Loading);
        assert!(received.finish(second, Some(Vec::new())));
        assert_eq!(received.of("second"), MailFiles::Listed(&[]));
    }

    #[test]
    fn a_failed_list_can_be_asked_for_again() {
        let mut received = ReceivedFiles::default();
        let request = received.begin("mail").unwrap();
        received.finish(request, None);
        assert_eq!(received.of("mail"), MailFiles::Failed);
        assert!(received.begin("mail").is_some());
        assert_eq!(received.of("mail"), MailFiles::Loading);
    }

    #[test]
    fn an_attached_mail_is_saved_as_a_message_file() {
        let mail = MailAttachment {
            kind: MailFileKind::Item,
            ..file("a", "Re: Budget", false)
        };
        assert_eq!(save_name(&mail), "Re: Budget.eml");
        let saved = MailAttachment {
            kind: MailFileKind::Item,
            ..file("b", "Budget.EML", false)
        };
        assert_eq!(save_name(&saved), "Budget.EML");
        let unnamed = MailAttachment {
            kind: MailFileKind::Item,
            ..file("d", " ", false)
        };
        assert_eq!(downloads::safe_file_name(&save_name(&unnamed)), "file.eml");
        assert_eq!(save_name(&file("c", " plan.pdf ", false)), "plan.pdf");
    }

    #[test]
    fn two_files_of_one_name_are_both_kept_and_no_part_stays_behind() {
        let folder = tempfile::tempdir().unwrap();
        let target = folder.path().join("image.png");
        let first = PartFile::create_at(&target, None).unwrap();
        let second = PartFile::create_at(&target, None).unwrap();
        assert_eq!(write_file(second, b"second").unwrap(), target);
        let renamed = write_file(first, b"first").unwrap();
        assert_eq!(renamed, folder.path().join("image (1).png"));
        assert_eq!(std::fs::read(&target).unwrap(), b"second");
        assert_eq!(std::fs::read(&renamed).unwrap(), b"first");
        assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 2);
    }
}
