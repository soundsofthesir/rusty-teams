//! The search box of the Outlook tab looks through every folder, as Outlook's does. Its results
//! take the place of the open folder's list until a folder is picked or the box is cleared.

use std::cmp::Reverse;

use gpui_kit::Context;
use graph::MailMessage;

use super::OutlookMailState;
use crate::app_state::{AppEvent, AppState};

/// What the message list shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum ListSource {
    Folder(String),
    Search(String),
}

impl OutlookMailState {
    pub(super) fn list_source(&self) -> Option<ListSource> {
        match &self.search {
            Some(query) => Some(ListSource::Search(query.clone())),
            None => self.selected_folder_id.clone().map(ListSource::Folder),
        }
    }
}

/// The list groups mail by day, so results come in date order whatever order Graph found them in.
pub(super) fn newest_first(mut messages: Vec<MailMessage>) -> Vec<MailMessage> {
    messages.sort_by_key(|message| Reverse(message.received_at()));
    messages
}

impl AppState {
    /// An empty query goes back to the open folder.
    pub fn search_outlook_mail(&mut self, query: &str, cx: &mut Context<Self>) {
        let query = query.trim();
        // Graph gets the words only, without quotes or backslashes.
        if !query
            .chars()
            .any(|c| !matches!(c, '"' | '\\') && !c.is_whitespace())
        {
            self.clear_outlook_search(cx);
            return;
        }
        if !self.outlook_available() {
            return;
        }
        self.outlook.search = Some(query.to_owned());
        self.show_outlook_list(cx);
    }

    pub fn clear_outlook_search(&mut self, cx: &mut Context<Self>) {
        if self.outlook.search.take().is_some() {
            self.show_outlook_list(cx);
        }
    }

    fn show_outlook_list(&mut self, cx: &mut Context<Self>) {
        self.outlook.clear_list();
        self.load_outlook_messages(cx);
        cx.emit(AppEvent::Outlook);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::newest_first;
    use crate::app_state::AppState;
    use crate::outlook_mail::tests::{counts, ids, mail, mailbox};

    #[test]
    fn a_result_counts_in_its_own_folder() {
        let mut outlook = mailbox();
        outlook.search = Some("budget".to_owned());
        let mut found = mail("found", 1, false);
        found.parent_folder_id = Some("archive".to_owned());
        outlook.messages = vec![found.clone()];
        assert_eq!(outlook.folder_of("found").as_deref(), Some("archive"));
        found.parent_folder_id = None;
        outlook.messages = vec![found.clone()];
        assert_eq!(outlook.folder_of("found"), None);
        outlook.search = None;
        assert_eq!(outlook.folder_of("found"), outlook.selected_folder_id);
    }

    #[test]
    fn deleting_a_result_depends_on_its_folder_not_the_open_one() {
        let mut outlook = mailbox();
        outlook.default_folders.deleted = Some("deleted".to_owned());
        outlook.selected_folder_id = Some("deleted".to_owned());
        outlook.search = Some("budget".to_owned());
        let mut found = mail("found", 1, false);
        found.parent_folder_id = Some("inbox".to_owned());
        assert!(outlook.can_delete(&found));
        found.parent_folder_id = Some("deleted".to_owned());
        assert!(!outlook.can_delete(&found));
    }

    #[test]
    fn a_failed_move_goes_back_only_into_the_list_it_left() {
        let mut outlook = mailbox();
        outlook.search = Some("budget".to_owned());
        let mut found = mail("found", 1, false);
        found.parent_folder_id = Some("inbox".to_owned());
        outlook.messages = vec![found];
        let taken = outlook.take_message("found", "deleted").expect("taken");
        assert_eq!(counts(&outlook, "inbox"), (1, 2));
        outlook.search = Some("other".to_owned());
        outlook.put_back(taken);
        assert!(ids(&outlook).is_empty());
        assert_eq!(counts(&outlook, "inbox"), (2, 3));

        let mut found = mail("found", 1, false);
        found.parent_folder_id = Some("inbox".to_owned());
        outlook.messages = vec![found];
        let taken = outlook.take_message("found", "deleted").expect("taken");
        outlook.put_back(taken);
        assert_eq!(ids(&outlook), ["found"]);
    }

    #[test]
    fn results_are_newest_first_and_new_mail_checks_leave_them() {
        let ordered = newest_first(vec![mail("old", 1, true), mail("new", 9, true)]);
        assert_eq!(ordered[0].id, "new");
        let mut outlook = mailbox();
        outlook.visible = true;
        assert_eq!(outlook.folder_to_check().as_deref(), Some("inbox"));
        outlook.search = Some("budget".to_owned());
        assert_eq!(outlook.folder_to_check(), None);
    }

    #[gpui_kit::test]
    fn demo_search_lists_every_folder_and_a_folder_ends_it(cx: &mut TestAppContext) {
        use gpui_kit::AppContext as _;
        use std::sync::Arc;
        cx.update(gpui_kit::init);
        let store = Arc::new(store::Store::open_in_memory().unwrap());
        let mode = crate::app_state::Mode {
            demo: true,
            ..Default::default()
        };
        let state = cx.update(|cx| cx.new(|_| AppState::new(store, mode)));
        cx.update(|cx| {
            state.update(cx, |state, cx| state.open_outlook_mail(cx));
        });
        cx.update(|cx| {
            state.update(cx, |state, cx| {
                state.search_outlook_mail("  release 42 ", cx);
                assert_eq!(state.outlook.search.as_deref(), Some("release 42"));
                assert_eq!(ids(&state.outlook), ["demo-mail-sent-1", "demo-mail-1"]);
                state.select_outlook_message("demo-mail-sent-1", cx);
                state.search_outlook_mail("offsite", cx);
                assert_eq!(state.outlook.selected_message_id, None);
                assert_eq!(ids(&state.outlook), ["demo-mail-sent-2"]);
                let inbox = state.outlook.inbox_id.clone().expect("inbox");
                state.select_outlook_folder(&inbox, cx);
                assert_eq!(state.outlook.search, None);
                assert!(ids(&state.outlook).contains(&"demo-mail-1"));
                state.search_outlook_mail("offsite", cx);
                state.search_outlook_mail(" ", cx);
                assert_eq!(state.outlook.search, None);
                assert!(ids(&state.outlook).contains(&"demo-mail-1"));
            })
        });
    }
}
