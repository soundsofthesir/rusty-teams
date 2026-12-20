//! New mail comes in by itself while the tab is open.
//!
//! Graph announces new mail only to a public web address, which a desktop app does not have. So
//! the open folder and the folder counts are read again at short intervals, without any sign of
//! loading.

use std::time::Duration;

use gpui_kit::{Context, Task};
use graph::{Graph, MailFolder, MailMessage};

use super::{OutlookMailState, PAGE_SIZE};
use crate::app_state::AppState;
use crate::notice::short_error;

const CHECK_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Debug, Default)]
pub(super) struct Arrivals {
    checking: bool,
    /// The last check got no answer.
    failed: bool,
    /// Checks until it is dropped.
    watch: Option<Task<()>>,
}

impl Arrivals {
    pub(super) fn stop(&mut self) {
        self.watch = None;
    }
}

/// What a check must still find when its answer comes. Otherwise something newer is on the
/// screen, or on its way there.
#[derive(Debug, PartialEq, Eq)]
struct Asked {
    folders_request: u64,
    messages_request: u64,
    counts_request: u64,
    writes: u64,
}

impl OutlookMailState {
    fn asked(&self) -> Asked {
        Asked {
            folders_request: self.folders_request,
            messages_request: self.messages_request,
            counts_request: self.counts_request,
            writes: self.writes.mark(),
        }
    }

    /// The folder to look at, unless a load or a change is under way that shows its own result.
    /// Search results stay as they were found.
    pub(super) fn folder_to_check(&self) -> Option<String> {
        let occupied = self.search.is_some()
            || self.arrivals.checking
            || self.folders_loading
            || self.messages_loading
            || self.writes.busy();
        self.selected_folder_id
            .clone()
            .filter(|_| self.visible && !occupied)
    }

    /// Answers whether anything on the screen changed.
    fn take_check(
        &mut self,
        asked: &Asked,
        folders: Vec<MailFolder>,
        messages: Vec<MailMessage>,
    ) -> bool {
        if *asked != self.asked() || self.writes.busy() {
            return false;
        }
        let before = self.messages.clone();
        let failed_before =
            self.messages_error.take().is_some() | self.folders_error.take().is_some();
        self.show_messages(messages);
        let counts_changed = self.folders != folders;
        self.folders = folders;
        counts_changed || failed_before || self.messages != before
    }

    /// The selected mail, when newer mail has pushed it out of a full list. It stays at the end,
    /// so that the user can go on reading and answer it.
    pub(super) fn pushed_out(&self, listed: &[MailMessage]) -> Option<MailMessage> {
        let selected = self.selected_message_id.as_deref()?;
        let last = listed.last().filter(|_| listed.len() >= PAGE_SIZE)?;
        if listed.iter().any(|message| message.id == selected) {
            return None;
        }
        let open = self.messages.iter().find(|message| message.id == selected);
        open.filter(|open| open.received_at() <= last.received_at())
            .cloned()
    }
}

impl AppState {
    /// From now until the tab closes.
    pub(super) fn watch_outlook_mail(&mut self, cx: &mut Context<Self>) {
        if self.mode.demo {
            return;
        }
        self.outlook.arrivals.watch = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(CHECK_INTERVAL).await;
                let checked = this.update(cx, |state, cx| state.check_outlook_mail(cx));
                if checked.is_err() {
                    break;
                }
            }
        }));
    }

    /// Looks for new mail now. A failure stays silent: the next check is never far. A tab that
    /// could not load at all tries again.
    pub fn check_outlook_mail(&mut self, cx: &mut Context<Self>) {
        if self.mode.demo || !self.outlook_available() {
            return;
        }
        let Some(engine) = self.engine.clone() else {
            return;
        };
        let outlook = &self.outlook;
        if outlook.visible && outlook.folders.is_empty() && outlook.folders_error.is_some() {
            self.load_outlook_folders(cx);
            return;
        }
        if self.outlook.search.is_some() {
            // Results stay as they were found, but the folder counts keep up.
            if self.outlook.visible && !self.outlook.writes.busy() {
                self.refresh_outlook_counts(cx);
            }
            return;
        }
        let Some(folder_id) = self.outlook.folder_to_check() else {
            return;
        };
        self.outlook.arrivals.checking = true;
        let asked = self.outlook.asked();
        let receiver = crate::runtime::spawn(async move {
            let graph = Graph::new(engine.remote().session().clone());
            tokio::try_join!(
                graph.mail_folders(),
                graph.mail_messages(&folder_id, PAGE_SIZE)
            )
        });
        cx.spawn(async move |this, cx| {
            let found = receiver.await;
            this.update(cx, |state, cx| {
                state.outlook.arrivals.checking = false;
                let failed_before = state.outlook.arrivals.failed;
                state.outlook.arrivals.failed = !matches!(found, Ok(Ok(_)));
                match found {
                    Ok(Ok((folders, messages))) => {
                        if state.outlook.take_check(&asked, folders, messages) {
                            state.outlook_changed(cx);
                        }
                    }
                    Ok(Err(error)) if !failed_before => crate::diagnostics::record(format!(
                        "Outlook could not be checked for new mail: {}",
                        short_error(&error)
                    )),
                    _ => {}
                }
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{folder, ids, mail, mailbox};
    use super::super::writes::Field;
    use super::*;

    fn open(outlook: &mut OutlookMailState, id: &str) {
        outlook.selected_message_id = Some(id.to_owned());
        let listed = outlook.messages.iter().find(|message| message.id == id);
        outlook.open_message = listed.cloned();
    }

    #[test]
    fn new_mail_and_its_count_show_and_the_open_mail_stays_open() {
        let mut outlook = mailbox();
        open(&mut outlook, "middle");
        let asked = outlook.asked();
        let mut messages = outlook.messages.clone();
        messages.insert(0, mail("newest", 40, false));
        let folders = vec![folder("inbox", 3, 4), folder("deleted", 0, 5)];
        assert!(outlook.take_check(&asked, folders.clone(), messages.clone()));
        assert_eq!(ids(&outlook), ["newest", "new", "middle", "old"]);
        assert_eq!(outlook.folder("inbox").unwrap().unread_item_count, 3);
        assert_eq!(outlook.open_message.as_ref().unwrap().id, "middle");
        assert!(!outlook.take_check(&asked, folders, messages));
    }

    #[test]
    fn a_mail_that_was_read_or_removed_elsewhere_follows() {
        let mut outlook = mailbox();
        open(&mut outlook, "new");
        let asked = outlook.asked();
        let folders = outlook.folders.clone();
        let mut messages = outlook.messages.clone();
        messages[0].is_read = true;
        assert!(outlook.take_check(&asked, folders.clone(), messages.clone()));
        assert!(outlook.open_message.as_ref().unwrap().is_read);
        messages.remove(0);
        assert!(outlook.take_check(&asked, folders, messages));
        assert!(outlook.selected_message_id.is_none());
        assert!(outlook.open_message.is_none());
    }

    #[test]
    fn an_answer_from_before_a_change_is_dropped() {
        let mut outlook = mailbox();
        let (folders, messages) = (outlook.folders.clone(), Vec::new());
        let changes: [fn(&mut OutlookMailState); 4] = [
            |outlook| outlook.messages_request += 1,
            |outlook| outlook.folders_request += 1,
            |outlook| {
                outlook.writes.finish(false);
            },
            |outlook| drop(outlook.writes.queue()),
        ];
        for change in changes {
            let asked = outlook.asked();
            change(&mut outlook);
            assert!(!outlook.take_check(&asked, folders.clone(), messages.clone()));
            assert_eq!(outlook.messages.len(), 3);
        }
    }

    #[test]
    fn nothing_is_checked_behind_another_tab_or_during_a_change() {
        let mut outlook = mailbox();
        assert_eq!(outlook.folder_to_check(), None);
        outlook.visible = true;
        assert_eq!(outlook.folder_to_check().as_deref(), Some("inbox"));
        outlook.messages_loading = true;
        assert_eq!(outlook.folder_to_check(), None);
        outlook.messages_loading = false;
        let _turn = outlook.writes.queue();
        outlook.begin_edit("new", Field::Read, true);
        assert_eq!(outlook.folder_to_check(), None);
    }

    #[test]
    fn newer_mail_does_not_close_the_last_mail_of_a_full_list() {
        let mut outlook = mailbox();
        open(&mut outlook, "old");
        let full: Vec<_> = (0..PAGE_SIZE)
            .map(|index| mail(&format!("newer-{index}"), 59, false))
            .collect();
        outlook.show_messages(full.clone());
        assert_eq!(outlook.messages.len(), PAGE_SIZE + 1);
        assert_eq!(outlook.messages.last().unwrap().id, "old");
        assert!(outlook.open_message.is_some());
        outlook.show_messages(full);
        assert_eq!(outlook.messages.len(), PAGE_SIZE + 1);
        outlook.selected_message_id = None;
        outlook.show_messages(vec![mail("new", 30, false)]);
        assert_eq!(ids(&outlook), ["new"]);
    }
}
