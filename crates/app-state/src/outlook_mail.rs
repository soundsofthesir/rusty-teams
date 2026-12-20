//! The Outlook mailbox tab, through Microsoft Graph with the Teams web session's own sign-in.
//! Loading is here, new mail comes in through `arrivals`, the commands that change the mailbox are
//! in `actions`, writing mail is in `compose` and its files in `files`. `new_mail` notifies about
//! new mail in the Inbox, also while another tab is open.

mod actions;
mod arrivals;
mod compose;
mod demo;
mod draft;
mod draft_body;
mod draft_files;
#[cfg(test)]
mod fake_mailbox;
mod files;
mod new_mail;
mod received_files;
mod reply;
mod search;
mod writes;

use std::collections::HashSet;

use gpui_kit::Context;
use graph::{MailFlag, MailFolder, MailMessage};

use self::arrivals::Arrivals;
pub use self::compose::{ComposeKind, ComposeStep, OutlookCompose};
use self::demo::{DemoMailbox, demo_default_folders};
pub use self::draft::ComposeText;
use self::draft::SessionMailbox;
pub use self::files::{ComposeFiles, FileSource, PendingFile};
pub use self::new_mail::NewMail;
use self::new_mail::NewMailWatch;
pub use self::received_files::{MailFiles, ReceivedFiles};
use self::search::ListSource;
use self::writes::{Field, Writes};
use crate::app_state::{AppEvent, AppState};

const PAGE_SIZE: usize = 50;

/// Graph ids of the default folders. A mailbox can miss one, such as Archive.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DefaultFolders {
    pub drafts: Option<String>,
    pub sent: Option<String>,
    pub deleted: Option<String>,
    pub junk: Option<String>,
    pub archive: Option<String>,
}

/// `known` fills in for a folder that could not be read this time.
async fn default_folders(graph: &graph::Graph, known: DefaultFolders) -> DefaultFolders {
    let id =
        async |name: &str, known: Option<String>| match graph.mail_well_known_folder(name).await {
            Ok(folder) => Some(folder.id),
            Err(graph::Error::Session(session::Error::Api { status: 404, .. })) => None,
            Err(_) => known,
        };
    let (drafts, sent, deleted, junk, archive) = tokio::join!(
        id("drafts", known.drafts),
        id("sentitems", known.sent),
        id("deleteditems", known.deleted),
        id("junkemail", known.junk),
        id("archive", known.archive),
    );
    DefaultFolders {
        drafts,
        sent,
        deleted,
        junk,
        archive,
    }
}

#[derive(Debug, Default)]
pub struct OutlookMailState {
    pub folders: Vec<MailFolder>,
    pub inbox_id: Option<String>,
    pub default_folders: DefaultFolders,
    pub selected_folder_id: Option<String>,
    /// What the search box looked for. While set, the list holds the mail it found in every
    /// folder instead of the open folder's.
    pub search: Option<String>,
    pub messages: Vec<MailMessage>,
    pub selected_message_id: Option<String>,
    pub open_message: Option<MailMessage>,
    /// The selected mail counts as read once it shows. Off when the user set its read state first.
    read_once_shown: bool,
    pub folders_loading: bool,
    pub messages_loading: bool,
    pub message_loading: bool,
    pub folders_error: Option<String>,
    pub messages_error: Option<String>,
    pub message_error: Option<String>,
    pub visible: bool,
    /// The files of the open mail.
    pub received: ReceivedFiles,
    pub compose: Option<OutlookCompose>,
    /// Closed panes whose text did not reach Drafts. They open again one by one.
    unsaved: Vec<OutlookCompose>,
    autosave: Option<gpui_kit::Task<()>>,
    composes: u64,
    /// Ids of moved mail: a list that was already on its way must not bring them back.
    moved_away: HashSet<String>,
    writes: Writes,
    arrivals: Arrivals,
    new_mail: NewMailWatch,
    demo: Option<DemoMailbox>,
    pending: bool,
    folders_request: u64,
    messages_request: u64,
    message_request: u64,
    counts_request: u64,
}

impl OutlookMailState {
    /// The selected mail: in full once it has loaded, until then as the list has it.
    pub fn selected_message(&self) -> Option<&MailMessage> {
        let selected = self.selected_message_id.as_deref()?;
        self.open_message
            .as_ref()
            .filter(|message| message.id == selected)
            .or_else(|| self.messages.iter().find(|message| message.id == selected))
    }

    pub fn folder(&self, folder_id: &str) -> Option<&MailFolder> {
        self.folders.iter().find(|folder| folder.id == folder_id)
    }

    /// The folder a mail is in. Graph names it for each mail; a mail without one is in the open
    /// folder, unless the list holds search results from every folder.
    pub fn folder_of_message<'a>(&'a self, message: &'a MailMessage) -> Option<&'a str> {
        message.parent_folder_id.as_deref().or(self
            .selected_folder_id
            .as_deref()
            .filter(|_| self.search.is_none()))
    }

    fn folder_of(&self, message_id: &str) -> Option<String> {
        self.messages
            .iter()
            .chain(self.open_message.iter())
            .find(|message| message.id == message_id)
            .and_then(|message| self.folder_of_message(message))
            .or(self
                .selected_folder_id
                .as_deref()
                .filter(|_| self.search.is_none()))
            .map(str::to_owned)
    }

    /// Not in Deleted Items, where Outlook would delete for good.
    pub fn can_delete(&self, message: &MailMessage) -> bool {
        self.can_move_to(message, self.default_folders.deleted.as_deref())
    }

    pub fn can_archive(&self, message: &MailMessage) -> bool {
        self.can_move_to(message, self.default_folders.archive.as_deref())
    }

    fn can_move_to(&self, message: &MailMessage, folder_id: Option<&str>) -> bool {
        folder_id.is_some() && folder_id != self.folder_of_message(message)
    }

    /// An empty list, with nothing open, for a folder or a search to fill.
    fn clear_list(&mut self) {
        self.message_request += 1;
        self.selected_message_id = None;
        self.open_message = None;
        self.messages.clear();
        self.messages_error = None;
        self.message_error = None;
        self.messages_loading = false;
        self.message_loading = false;
    }

    fn demo_mailbox(&mut self) -> &mut DemoMailbox {
        self.demo.get_or_insert_with(DemoMailbox::new)
    }

    /// Returns whether the mail is listed and was not already so.
    fn change(&mut self, message_id: &str, field: Field, value: bool) -> bool {
        let changed = self.apply(message_id, field, value);
        if changed && let Some(folder_id) = self.folder_of(message_id) {
            self.count_change(&folder_id, field, value);
        }
        changed
    }

    fn begin_edit(&mut self, message_id: &str, field: Field, value: bool) {
        let folder_id = self.folder_of(message_id).unwrap_or_default();
        self.writes.begin_edit(message_id, field, &folder_id, value);
    }

    /// Once nothing is on its way for this mail any more, it shows what was saved.
    fn end_edit(&mut self, message_id: &str, field: Field, value: bool, saved: bool) {
        let Some(edit) = self.writes.end_edit(message_id, field, value, saved) else {
            return;
        };
        self.apply(message_id, field, edit.saved);
        if edit.saved != edit.shown {
            self.count_change(&edit.folder_id, field, edit.saved);
        }
    }

    fn count_change(&mut self, folder_id: &str, field: Field, value: bool) {
        if field == Field::Read {
            self.adjust_counts(folder_id, if value { -1 } else { 1 }, 0);
        }
    }

    /// Changes the mail in the list and in the reading pane; the answer is the list's.
    fn apply(&mut self, message_id: &str, field: Field, value: bool) -> bool {
        if let Some(open) = self
            .open_message
            .as_mut()
            .filter(|message| message.id == message_id)
        {
            set_field(open, field, value);
        }
        self.messages
            .iter_mut()
            .find(|message| message.id == message_id)
            .is_some_and(|message| set_field(message, field, value))
    }

    fn adjust_counts(&mut self, folder_id: &str, unread: i32, total: i32) {
        if let Some(folder) = self
            .folders
            .iter_mut()
            .find(|folder| folder.id == folder_id)
        {
            folder.unread_item_count = folder.unread_item_count.saturating_add_signed(unread);
            folder.total_item_count = folder.total_item_count.saturating_add_signed(total);
        }
    }

    /// Takes a mail out of the list and its folder, and counts it in `to`.
    fn take_message(&mut self, message_id: &str, to: &str) -> Option<TakenMail> {
        let from = self.folder_of(message_id)?;
        let index = self
            .messages
            .iter()
            .position(|message| message.id == message_id)?;
        let message = self.messages.remove(index);
        let next = self
            .messages
            .get(index)
            .or(self.messages.last())
            .map(|message| message.id.clone());
        let taken = TakenMail {
            message,
            list: self.list_source(),
            from,
            to: to.to_owned(),
            next,
        };
        self.count_move(&taken, 1);
        self.moved_away.insert(message_id.to_owned());
        Some(taken)
    }

    fn put_back(&mut self, taken: TakenMail) {
        self.count_move(&taken, -1);
        self.moved_away.remove(&taken.message.id);
        let listed = self
            .messages
            .iter()
            .any(|message| message.id == taken.message.id);
        if !listed && taken.list.is_some() && taken.list == self.list_source() {
            insert_by_date(&mut self.messages, taken.message);
        }
    }

    fn count_move(&mut self, taken: &TakenMail, direction: i32) {
        let unread = if taken.message.is_read { 0 } else { direction };
        self.adjust_counts(&taken.from, -unread, -direction);
        self.adjust_counts(&taken.to, unread, direction);
    }

    /// Shows the list as Graph has it. An open mail that is not in the folder any more closes.
    fn show_messages(&mut self, messages: Vec<MailMessage>) {
        let pushed_out = self.pushed_out(&messages);
        self.messages = messages
            .into_iter()
            .chain(pushed_out)
            .filter(|message| !self.moved_away.contains(&message.id))
            .collect();
        for (message_id, field, value) in self.writes.shown_edits() {
            self.apply(&message_id, field, value);
        }
        let Some(selected) = self.selected_message_id.as_deref() else {
            return;
        };
        match self.messages.iter().find(|message| message.id == selected) {
            Some(listed) => {
                if let Some(open) = self
                    .open_message
                    .as_mut()
                    .filter(|open| open.id == selected)
                {
                    open.is_read = listed.is_read;
                    open.flag = listed.flag.clone();
                }
            }
            None => {
                self.selected_message_id = None;
                self.open_message = None;
            }
        }
    }

    /// The list is ahead of a mail that was asked for before a change.
    fn show_open_message(&mut self, mut open: MailMessage) {
        if let Some(listed) = self.messages.iter().find(|listed| listed.id == open.id) {
            open.is_read = listed.is_read;
            open.flag = listed.flag.clone();
        }
        self.open_message = Some(open);
    }

    /// The mail that opening has just read. One that asks for a read receipt stays unread:
    /// Graph does not say whether marking it sends the receipt, and only the user may send one.
    fn take_read_by_opening(&mut self) -> Option<String> {
        let open = self.open_message.as_ref().filter(|_| self.visible)?;
        (std::mem::take(&mut self.read_once_shown)
            && !open.is_read
            && !open.is_draft
            && !open.wants_read_receipt())
        .then(|| open.id.clone())
    }
}

/// Returns whether the mail changed.
fn set_field(message: &mut MailMessage, field: Field, value: bool) -> bool {
    match field {
        Field::Read => std::mem::replace(&mut message.is_read, value) != value,
        Field::Flagged => {
            let changed = message.is_flagged() != value;
            message.flag = Some(MailFlag::new(value));
            changed
        }
    }
}

/// A mail taken out of the list while Graph moves it.
#[derive(Debug, Clone)]
struct TakenMail {
    message: MailMessage,
    /// The list it was taken from: it goes back only into that one.
    list: Option<ListSource>,
    from: String,
    to: String,
    /// The mail to open instead.
    next: Option<String>,
}

/// Newest first, as Graph lists a folder.
fn insert_by_date(messages: &mut Vec<MailMessage>, message: MailMessage) {
    let index = messages.partition_point(|other| other.received_at() > message.received_at());
    messages.insert(index, message);
}

impl AppState {
    pub fn outlook_available(&self) -> bool {
        self.orgs.active_guest().is_none() && self.mode.capabilities().calendar()
    }

    /// Show the Outlook tab. Loads the folder list once; opening it again keeps the view and
    /// looks for new mail.
    pub fn open_outlook_mail(&mut self, cx: &mut Context<Self>) {
        if !self.outlook_available() {
            return;
        }
        self.outlook.visible = true;
        if self.outlook.folders.is_empty()
            && !self.outlook.folders_loading
            && self.outlook.folders_error.is_none()
        {
            self.load_outlook_folders(cx);
        }
        self.check_outlook_mail(cx);
        self.watch_outlook_mail(cx);
        // It may have loaded while another tab was open.
        self.read_open_outlook_message(cx);
        cx.emit(AppEvent::Outlook);
        cx.notify();
    }

    pub fn close_outlook_mail(&mut self) {
        self.outlook.visible = false;
        self.outlook.arrivals.stop();
    }

    pub fn refresh_outlook_mail(&mut self, cx: &mut Context<Self>) {
        if !self.outlook_available() {
            return;
        }
        self.load_outlook_folders(cx);
    }

    /// Retry after an inline error.
    pub fn retry_outlook_mail(&mut self, cx: &mut Context<Self>) {
        if self.outlook.folders_error.is_some() || self.outlook.folders.is_empty() {
            self.load_outlook_folders(cx);
        } else if self.outlook.messages_error.is_some() {
            self.load_outlook_messages(cx);
        } else if self.outlook.message_error.is_some()
            && let Some(message_id) = self.outlook.selected_message_id.clone()
        {
            self.load_outlook_message(&message_id, cx);
        }
    }

    pub fn select_outlook_folder(&mut self, folder_id: &str, cx: &mut Context<Self>) {
        if self.outlook.selected_folder_id.as_deref() == Some(folder_id)
            && self.outlook.search.is_none()
            && !self.outlook.messages.is_empty()
        {
            return;
        }
        self.outlook.search = None;
        self.outlook.selected_folder_id = Some(folder_id.to_owned());
        self.outlook.clear_list();
        self.load_outlook_messages(cx);
        cx.emit(AppEvent::Outlook);
        cx.notify();
    }

    pub fn select_outlook_message(&mut self, message_id: &str, cx: &mut Context<Self>) {
        if self.outlook.selected_message_id.as_deref() == Some(message_id)
            && self.outlook.message_error.is_none()
            && (self.outlook.open_message.is_some() || self.outlook.message_loading)
        {
            self.leave_outlook_compose(Some(message_id), cx);
            self.edit_open_outlook_draft(cx);
            return;
        }
        self.leave_outlook_compose(None, cx);
        self.outlook.selected_message_id = Some(message_id.to_owned());
        self.outlook.read_once_shown = true;
        self.outlook.message_error = None;
        self.outlook.open_message = None;
        self.load_outlook_message(message_id, cx);
        cx.emit(AppEvent::Outlook);
        cx.notify();
    }

    pub fn clear_outlook_message(&mut self, cx: &mut Context<Self>) {
        self.outlook.message_request += 1;
        self.outlook.selected_message_id = None;
        self.outlook.open_message = None;
        self.outlook.message_loading = false;
        self.outlook.message_error = None;
        cx.emit(AppEvent::Outlook);
        cx.notify();
    }

    pub(crate) fn run_pending_outlook_load(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.outlook.pending) && self.outlook.visible {
            self.load_outlook_folders(cx);
        }
    }

    fn load_outlook_folders(&mut self, cx: &mut Context<Self>) {
        if !self.outlook_available() {
            return;
        }
        if self.mode.demo {
            let folders = self.outlook.demo_mailbox().folders();
            let inbox_id = folders
                .iter()
                .find(|folder| folder.name() == "Inbox")
                .or_else(|| folders.first())
                .map(|folder| folder.id.clone());
            self.outlook.folders = folders;
            self.outlook.inbox_id = inbox_id.clone();
            self.outlook.default_folders = demo_default_folders();
            self.outlook.folders_error = None;
            self.outlook.folders_loading = false;
            let keep = self
                .outlook
                .selected_folder_id
                .take()
                .filter(|id| self.outlook.folders.iter().any(|folder| folder.id == *id));
            self.outlook.selected_folder_id = keep.or(inbox_id);
            self.outlook.messages_error = None;
            self.load_outlook_messages(cx);
            cx.emit(AppEvent::Outlook);
            return;
        }
        let Some(engine) = self.engine.clone() else {
            self.outlook.pending = true;
            self.outlook.folders_loading = false;
            cx.notify();
            return;
        };
        self.outlook.folders_request += 1;
        let request = self.outlook.folders_request;
        let mark = self.outlook.writes.mark();
        let known = self.outlook.default_folders.clone();
        self.outlook.folders_loading = true;
        self.outlook.folders_error = None;
        cx.emit(AppEvent::Outlook);
        cx.notify();
        let receiver = crate::runtime::spawn(async move {
            let graph = graph::Graph::new(engine.remote().session().clone());
            let (folders, inbox, defaults) = tokio::join!(
                graph.mail_folders(),
                graph.mail_well_known_folder("inbox"),
                default_folders(&graph, known),
            );
            match (folders, inbox) {
                (Ok(folders), Ok(inbox)) => Ok((folders, inbox.id, defaults)),
                _ => Err(()),
            }
        });
        cx.spawn(async move |this, cx| {
            let loaded = receiver.await.unwrap_or(Err(()));
            this.update(cx, |state, cx| {
                if state.outlook.folders_request != request {
                    return;
                }
                state.outlook.folders_loading = false;
                match loaded {
                    Ok((folders, inbox_id, defaults)) => {
                        state.outlook.folders = folders;
                        state.check_outlook_counts(mark, cx);
                        state.outlook.default_folders = defaults;
                        state.outlook.inbox_id = Some(inbox_id.clone());
                        state.outlook.folders_error = None;
                        let keep = state.outlook.selected_folder_id.take().filter(|id| {
                            state.outlook.folders.iter().any(|folder| folder.id == *id)
                        });
                        state.outlook.selected_folder_id = keep
                            .or_else(|| {
                                state
                                    .outlook
                                    .folders
                                    .iter()
                                    .any(|folder| folder.id == inbox_id)
                                    .then_some(inbox_id)
                            })
                            .or_else(|| {
                                state
                                    .outlook
                                    .folders
                                    .first()
                                    .map(|folder| folder.id.clone())
                            });
                        state.load_outlook_messages(cx);
                    }
                    Err(()) => {
                        state.outlook.folders_error =
                            Some(app_base::ui_locale::tr("outlook.error_folders"));
                    }
                }
                cx.emit(AppEvent::Outlook);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Reads the counts again if the ones asked for at `mark` may miss a change.
    fn check_outlook_counts(&mut self, mark: u64, cx: &mut Context<Self>) {
        self.outlook.writes.note_counts();
        if self.outlook.writes.outdated(mark) {
            self.refresh_outlook_counts(cx);
        }
    }

    fn refresh_outlook_counts(&mut self, cx: &mut Context<Self>) {
        let Some(engine) = self.engine.clone() else {
            return;
        };
        self.outlook.counts_request += 1;
        let request = self.outlook.counts_request;
        let mark = self.outlook.writes.mark();
        let receiver = crate::runtime::spawn(async move {
            graph::Graph::new(engine.remote().session().clone())
                .mail_folders()
                .await
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(folders)) = receiver.await else {
                crate::diagnostics::record("the Outlook folder counts could not be read again");
                return;
            };
            this.update(cx, |state, cx| {
                if state.outlook.counts_request != request {
                    return;
                }
                if !state.outlook.writes.busy() {
                    state.outlook.folders = folders;
                }
                state.check_outlook_counts(mark, cx);
                cx.emit(AppEvent::Outlook);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn load_outlook_messages(&mut self, cx: &mut Context<Self>) {
        if !self.outlook_available() {
            return;
        }
        let Some(source) = self.outlook.list_source() else {
            return;
        };
        if self.mode.demo {
            self.outlook.messages = match &source {
                ListSource::Folder(folder_id) => self.outlook.demo_mailbox().messages(folder_id),
                ListSource::Search(query) => self.outlook.demo_mailbox().search(query),
            };
            self.outlook.messages_loading = false;
            self.outlook.messages_error = None;
            self.outlook.message_loading = false;
            self.outlook.message_error = None;
            if let Some(message_id) = self.outlook.selected_message_id.clone() {
                self.outlook.open_message = self
                    .outlook
                    .messages
                    .iter()
                    .find(|message| message.id == message_id)
                    .cloned();
                if self.outlook.open_message.is_none() {
                    self.outlook.selected_message_id = None;
                }
            }
            cx.emit(AppEvent::Outlook);
            return;
        }
        let Some(engine) = self.engine.clone() else {
            self.outlook.pending = true;
            return;
        };
        self.outlook.messages_request += 1;
        let request = self.outlook.messages_request;
        let mark = self.outlook.writes.mark();
        self.outlook.messages_loading = true;
        self.outlook.messages_error = None;
        cx.emit(AppEvent::Outlook);
        cx.notify();
        let requested = source.clone();
        let receiver = crate::runtime::spawn(async move {
            let graph = graph::Graph::new(engine.remote().session().clone());
            let result = match &requested {
                ListSource::Folder(folder_id) => graph.mail_messages(folder_id, PAGE_SIZE).await,
                ListSource::Search(query) => graph
                    .search_mail(query, PAGE_SIZE)
                    .await
                    .map(search::newest_first),
            };
            result.map(|messages| (requested, messages)).map_err(|_| ())
        });
        cx.spawn(async move |this, cx| {
            let loaded = receiver.await.unwrap_or(Err(()));
            this.update(cx, |state, cx| {
                if state.outlook.messages_request != request {
                    return;
                }
                state.outlook.messages_loading = false;
                match loaded {
                    Ok((source, messages)) => {
                        if state.outlook.list_source() != Some(source) {
                            return;
                        }
                        state.outlook.show_messages(messages);
                        state.outlook.messages_error = None;
                        if state.outlook.writes.outdated(mark) {
                            state.load_outlook_messages(cx);
                        }
                    }
                    Err(()) => {
                        state.outlook.messages_error =
                            Some(app_base::ui_locale::tr("outlook.error_messages"));
                    }
                }
                cx.emit(AppEvent::Outlook);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn load_outlook_message(&mut self, message_id: &str, cx: &mut Context<Self>) {
        if !self.outlook_available() {
            return;
        }
        let message_id = message_id.to_owned();
        if self.mode.demo {
            self.outlook.open_message = self
                .outlook
                .messages
                .iter()
                .find(|message| message.id == message_id)
                .cloned();
            self.outlook.message_loading = false;
            self.outlook.message_error = None;
            self.read_open_outlook_message(cx);
            self.edit_open_outlook_draft(cx);
            self.load_outlook_files(cx);
            cx.emit(AppEvent::Outlook);
            return;
        }
        let Some(engine) = self.engine.clone() else {
            self.outlook.pending = true;
            return;
        };
        self.outlook.message_request += 1;
        let request = self.outlook.message_request;
        self.outlook.message_loading = true;
        self.outlook.message_error = None;
        cx.emit(AppEvent::Outlook);
        cx.notify();
        let requested_id = message_id.clone();
        // A draft opens for writing, so it must not miss a save that is still on its way.
        let in_drafts = self.outlook.folder_of(&message_id) == self.outlook.default_folders.drafts;
        let mut turn =
            (in_drafts && self.outlook.writes.busy()).then(|| self.outlook.writes.queue());
        let waited = turn.is_some();
        let receiver = crate::runtime::spawn(async move {
            if let Some(turn) = &mut turn {
                turn.wait().await;
            }
            let graph = graph::Graph::new(engine.remote().session().clone());
            let result = graph.mail_message(&requested_id).await;
            result
                .map(|message| (requested_id, message))
                .map_err(|_| ())
        });
        cx.spawn(async move |this, cx| {
            let loaded = receiver.await.unwrap_or(Err(()));
            this.update(cx, |state, cx| {
                if waited && state.outlook.writes.finish(false) {
                    state.refresh_outlook_counts(cx);
                }
                if state.outlook.message_request != request {
                    return;
                }
                state.outlook.message_loading = false;
                match loaded {
                    Ok((message_id, message)) => {
                        if state.outlook.selected_message_id.as_deref() != Some(message_id.as_str())
                        {
                            return;
                        }
                        state.outlook.show_open_message(message);
                        state.outlook.message_error = None;
                        state.read_open_outlook_message(cx);
                        state.edit_open_outlook_draft(cx);
                        state.load_outlook_files(cx);
                    }
                    Err(()) => {
                        state.outlook.message_error =
                            Some(app_base::ui_locale::tr("outlook.error_message"));
                    }
                }
                cx.emit(AppEvent::Outlook);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn mail(id: &str, minute: u32, read: bool) -> MailMessage {
        MailMessage {
            id: id.to_owned(),
            received_date_time: Some(format!("2026-12-15T10:{minute:02}:00Z").parse().unwrap()),
            is_read: read,
            ..MailMessage::default()
        }
    }

    pub(super) fn folder(id: &str, unread: u32, total: u32) -> MailFolder {
        MailFolder {
            id: id.to_owned(),
            display_name: id.to_owned(),
            parent_folder_id: None,
            child_folder_count: 0,
            unread_item_count: unread,
            total_item_count: total,
        }
    }

    pub(super) fn mailbox() -> OutlookMailState {
        OutlookMailState {
            folders: vec![folder("inbox", 2, 3), folder("deleted", 0, 5)],
            default_folders: DefaultFolders {
                deleted: Some("deleted".to_owned()),
                ..DefaultFolders::default()
            },
            selected_folder_id: Some("inbox".to_owned()),
            messages: vec![
                mail("new", 30, false),
                mail("middle", 20, false),
                mail("old", 10, true),
            ],
            ..OutlookMailState::default()
        }
    }

    pub(super) fn ids(outlook: &OutlookMailState) -> Vec<&str> {
        outlook
            .messages
            .iter()
            .map(|message| message.id.as_str())
            .collect()
    }

    pub(super) fn counts(outlook: &OutlookMailState, folder_id: &str) -> (u32, u32) {
        let folder = outlook.folder(folder_id).unwrap();
        (folder.unread_item_count, folder.total_item_count)
    }

    #[test]
    fn a_taken_mail_leaves_the_list_and_both_folders_count_it() {
        let mut outlook = mailbox();
        let taken = outlook.take_message("middle", "deleted").unwrap();
        assert_eq!(ids(&outlook), ["new", "old"]);
        assert_eq!(taken.next.as_deref(), Some("old"));
        assert_eq!(counts(&outlook, "inbox"), (1, 2));
        assert_eq!(counts(&outlook, "deleted"), (1, 6));

        outlook.put_back(taken);
        assert_eq!(ids(&outlook), ["new", "middle", "old"]);
        assert_eq!(counts(&outlook, "inbox"), (2, 3));
        assert_eq!(counts(&outlook, "deleted"), (0, 5));
    }

    #[test]
    fn the_last_mail_is_followed_by_the_one_above_it() {
        let mut outlook = mailbox();
        let next = |outlook: &mut OutlookMailState, id: &str| {
            outlook.take_message(id, "deleted").unwrap().next
        };
        assert_eq!(next(&mut outlook, "old").as_deref(), Some("middle"));
        assert_eq!(next(&mut outlook, "middle").as_deref(), Some("new"));
        assert_eq!(next(&mut outlook, "new"), None);
        assert!(outlook.take_message("new", "deleted").is_none());
    }

    #[test]
    fn a_late_list_does_not_bring_a_moved_mail_back() {
        let mut outlook = mailbox();
        let late = outlook.messages.clone();
        let taken = outlook.take_message("new", "deleted").unwrap();
        outlook.show_messages(late.clone());
        assert_eq!(ids(&outlook), ["middle", "old"]);

        outlook.put_back(taken);
        outlook.show_messages(late);
        assert_eq!(ids(&outlook), ["new", "middle", "old"]);
    }

    #[test]
    fn a_failed_move_does_not_list_the_mail_in_another_folder() {
        let mut outlook = mailbox();
        let taken = outlook.take_message("new", "deleted").unwrap();
        outlook.selected_folder_id = Some("deleted".to_owned());
        outlook.messages.clear();
        outlook.put_back(taken);
        assert!(outlook.messages.is_empty());
        assert_eq!(counts(&outlook, "inbox"), (2, 3));
    }

    #[test]
    fn reading_and_flagging_change_the_list_and_the_open_mail() {
        let mut outlook = mailbox();
        outlook.selected_message_id = Some("new".to_owned());
        outlook.open_message = Some(outlook.messages[0].clone());
        assert!(outlook.change("new", Field::Read, true));
        assert!(!outlook.change("new", Field::Read, true));
        assert!(outlook.change("new", Field::Flagged, true));
        assert_eq!(counts(&outlook, "inbox"), (1, 3));
        let open = outlook.open_message.as_ref().unwrap();
        assert!(open.is_read && open.is_flagged());
        assert!(outlook.messages[0].is_read && outlook.messages[0].is_flagged());
        assert!(!outlook.change("unknown", Field::Read, true));
    }

    #[test]
    fn opening_reads_an_unread_mail_once() {
        let opened = |change: fn(&mut MailMessage)| {
            let mut outlook = mailbox();
            change(&mut outlook.messages[0]);
            outlook.visible = true;
            outlook.read_once_shown = true;
            assert_eq!(outlook.take_read_by_opening(), None);
            outlook.open_message = Some(outlook.messages[0].clone());
            let first = outlook.take_read_by_opening();
            assert_eq!(outlook.take_read_by_opening(), None);
            first
        };
        assert_eq!(opened(|_| {}).as_deref(), Some("new"));
        assert_eq!(opened(|mail| mail.is_read = true), None);
        assert_eq!(opened(|mail| mail.is_draft = true), None);
        assert_eq!(
            opened(|mail| mail.is_read_receipt_requested = Some(true)),
            None
        );
    }

    #[test]
    fn a_refused_change_goes_back_even_after_a_folder_switch() {
        let mut outlook = mailbox();
        outlook.change("new", Field::Read, true);
        outlook.begin_edit("new", Field::Read, true);
        outlook.selected_folder_id = Some("deleted".to_owned());
        let inbox = std::mem::take(&mut outlook.messages);
        outlook.end_edit("new", Field::Read, true, false);
        assert_eq!(counts(&outlook, "inbox"), (2, 3));
        assert_eq!(counts(&outlook, "deleted"), (0, 5));

        outlook.selected_folder_id = Some("inbox".to_owned());
        outlook.show_messages(inbox);
        outlook.change("middle", Field::Read, true);
        outlook.begin_edit("middle", Field::Read, true);
        outlook.end_edit("middle", Field::Read, true, false);
        assert!(!outlook.messages[1].is_read);
    }

    #[test]
    fn two_quick_changes_end_with_the_second() {
        let mut outlook = mailbox();
        for read in [true, false] {
            outlook.change("new", Field::Read, read);
            outlook.begin_edit("new", Field::Read, read);
        }
        outlook.end_edit("new", Field::Read, true, true);
        assert!(!outlook.messages[0].is_read);
        outlook.end_edit("new", Field::Read, false, true);
        assert!(!outlook.messages[0].is_read);
        assert_eq!(counts(&outlook, "inbox"), (2, 3));
    }

    #[test]
    fn an_older_answer_does_not_undo_a_change() {
        let mut outlook = mailbox();
        let older = outlook.messages.clone();
        outlook.change("new", Field::Flagged, true);
        outlook.begin_edit("new", Field::Flagged, true);
        outlook.show_messages(older.clone());
        assert!(outlook.messages[0].is_flagged());
        outlook.show_open_message(older[0].clone());
        assert!(outlook.open_message.as_ref().unwrap().is_flagged());
    }

    #[test]
    fn deleting_needs_a_deleted_items_folder_that_is_not_open() {
        let mut outlook = mailbox();
        let listed = mail("new", 30, false);
        assert!(outlook.can_delete(&listed));
        assert!(!outlook.can_archive(&listed));
        outlook.selected_folder_id = Some("deleted".to_owned());
        assert!(!outlook.can_delete(&listed));
    }

    #[gpui_kit::test]
    fn demo_mailbox_opens_reads_and_switches_folders(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::AppContext as _;
        use std::sync::Arc;
        cx.update(gpui_kit::init);
        let store = Arc::new(store::Store::open_in_memory().unwrap());
        let app = cx.update(|cx| {
            cx.new(|_| {
                AppState::new(
                    store,
                    crate::app_state::Mode {
                        demo: true,
                        ..Default::default()
                    },
                )
            })
        });
        cx.update(|cx| {
            app.update(cx, |state, cx| {
                assert!(state.outlook_available());
                state.open_outlook_mail(cx);
                assert!(state.outlook.visible);
                assert_eq!(
                    state.outlook.selected_folder_id.as_deref(),
                    Some("demo-inbox")
                );
                assert_eq!(state.outlook.messages.len(), 4);

                state.select_outlook_message("demo-mail-1", cx);
                let open = state.outlook.open_message.as_ref().expect("open message");
                assert_eq!(open.sender_label(), "Mara Lindqvist");
                assert!(open.body_html().unwrap().contains("regression suite"));

                state.select_outlook_folder("demo-sent", cx);
                assert_eq!(state.outlook.messages.len(), 2);
                assert!(state.outlook.selected_message_id.is_none());
                assert!(state.outlook.open_message.is_none());

                state.select_outlook_message("demo-mail-sent-1", cx);
                assert_eq!(
                    state
                        .outlook
                        .open_message
                        .as_ref()
                        .unwrap()
                        .subject
                        .as_deref(),
                    Some("Re: Release 42 go/no-go")
                );
                state.clear_outlook_message(cx);
                assert!(state.outlook.selected_message_id.is_none());
                assert!(state.outlook.open_message.is_none());

                state.select_outlook_folder("demo-junk", cx);
                assert!(state.outlook.messages.is_empty());
            })
        });
    }
}
