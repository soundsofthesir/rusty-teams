//! A notification for new mail in the Inbox, also while another tab is open.
//!
//! Graph announces new mail only to a public web address, which a desktop app does not have. So
//! the newest mail of the Inbox is read every 30 seconds. The first answer only notes what is
//! there: mail from before the app started never notifies.

use std::collections::VecDeque;
use std::time::Duration;

use chrono::{DateTime, Utc};
use gpui_kit::{Context, Task};
use graph::{Graph, MailMessage};

use crate::app_state::{AppEvent, AppState};
use crate::notice::short_error;

const CHECK_INTERVAL: Duration = Duration::from_secs(30);
/// More new mail than this between two checks notifies as this many.
const LOOK_AT: usize = 10;
const SEEN_LIMIT: usize = 200;

/// A mail that came into the Inbox since the last check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMail {
    pub message_id: String,
    pub sender: String,
    pub subject: String,
}

impl NewMail {
    fn of(message: &MailMessage) -> Self {
        NewMail {
            message_id: message.id.clone(),
            sender: message.sender_label(),
            subject: message.subject.clone().unwrap_or_default(),
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct NewMailWatch {
    /// Set by the first answer: the time of the newest mail it held, if any. Older mail is never
    /// new, also when it is moved back into the Inbox.
    since: Option<Option<DateTime<Utc>>>,
    /// Mail already looked at, newest last.
    seen: VecDeque<String>,
    checking: bool,
    /// The last check got no answer.
    failed: bool,
    watch: Option<Task<()>>,
}

impl NewMailWatch {
    /// The unread mail of `inbox` that came in since the last answer, newest first.
    fn take(&mut self, inbox: &[MailMessage]) -> Vec<NewMail> {
        let newest = inbox.iter().filter_map(MailMessage::received_at).max();
        let Some(since) = self.since else {
            self.since = Some(newest);
            self.note(inbox);
            return Vec::new();
        };
        let fresh = inbox
            .iter()
            .filter(|message| !message.is_read && !self.seen.contains(&message.id))
            .filter(|message| match (since, message.received_at()) {
                (Some(since), Some(at)) => at >= since,
                _ => true,
            })
            .map(NewMail::of)
            .collect();
        self.since = Some(since.max(newest));
        self.note(inbox);
        fresh
    }

    fn note(&mut self, inbox: &[MailMessage]) {
        for message in inbox.iter().rev() {
            if !self.seen.contains(&message.id) {
                self.seen.push_back(message.id.clone());
            }
        }
        while self.seen.len() > SEEN_LIMIT {
            self.seen.pop_front();
        }
    }
}

impl AppState {
    /// From now until the app closes. Mail notifies only while Outlook is available.
    pub(crate) fn watch_new_outlook_mail(&mut self, cx: &mut Context<Self>) {
        if self.mode.demo || self.outlook.new_mail.watch.is_some() {
            return;
        }
        self.outlook.new_mail.watch = Some(cx.spawn(async move |this, cx| {
            loop {
                if this
                    .update(cx, |state, cx| state.check_new_outlook_mail(cx))
                    .is_err()
                {
                    break;
                }
                cx.background_executor().timer(CHECK_INTERVAL).await;
            }
        }));
    }

    /// A failure stays silent: the next check is never far.
    fn check_new_outlook_mail(&mut self, cx: &mut Context<Self>) {
        if self.mode.demo || !self.outlook_available() || self.outlook.new_mail.checking {
            return;
        }
        let Some(engine) = self.engine.clone() else {
            return;
        };
        self.outlook.new_mail.checking = true;
        let receiver = crate::runtime::spawn(async move {
            Graph::new(engine.remote().session().clone())
                .mail_messages("inbox", LOOK_AT)
                .await
        });
        cx.spawn(async move |this, cx| {
            let found = receiver.await;
            this.update(cx, |state, cx| {
                let watch = &mut state.outlook.new_mail;
                watch.checking = false;
                let failed_before = watch.failed;
                watch.failed = !matches!(found, Ok(Ok(_)));
                match found {
                    Ok(Ok(inbox)) => {
                        let fresh = watch.take(&inbox);
                        if !fresh.is_empty() {
                            cx.emit(AppEvent::NewMail(fresh));
                        }
                    }
                    Ok(Err(error)) if !failed_before => crate::diagnostics::record(format!(
                        "the Inbox could not be checked for new mail: {}",
                        short_error(&error)
                    )),
                    _ => {}
                }
            })
            .ok();
        })
        .detach();
    }

    /// Opens a mail of the Inbox from its notification, in the Outlook tab.
    pub fn show_new_outlook_mail(&mut self, message_id: &str, cx: &mut Context<Self>) {
        if !self.outlook_available() {
            return;
        }
        match self.outlook.inbox_id.clone() {
            Some(inbox_id) => self.select_outlook_folder(&inbox_id, cx),
            // The folders have not loaded yet: they open the Inbox when they do.
            None => self.outlook.selected_folder_id = None,
        }
        self.select_outlook_message(message_id, cx);
        cx.emit(AppEvent::OpenOutlook);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::mail;
    use super::*;

    fn ids(found: &[NewMail]) -> Vec<&str> {
        found.iter().map(|mail| mail.message_id.as_str()).collect()
    }

    #[test]
    fn mail_from_before_the_first_check_never_notifies() {
        let mut watch = NewMailWatch::default();
        let inbox = vec![mail("unread", 20, false), mail("read", 10, true)];
        assert!(watch.take(&inbox).is_empty());
        assert!(watch.take(&inbox).is_empty());
    }

    #[test]
    fn new_unread_mail_notifies_once_newest_first() {
        let mut watch = NewMailWatch::default();
        let mut inbox = vec![mail("old", 10, false)];
        watch.take(&inbox);
        inbox.insert(0, mail("second", 30, false));
        inbox.insert(1, mail("first", 20, false));
        assert_eq!(ids(&watch.take(&inbox)), ["second", "first"]);
        assert!(watch.take(&inbox).is_empty());
    }

    #[test]
    fn mail_read_elsewhere_or_moved_back_stays_quiet() {
        let mut watch = NewMailWatch::default();
        let mut inbox = vec![mail("old", 10, false)];
        watch.take(&inbox);
        inbox.insert(0, mail("read", 30, true));
        assert!(watch.take(&inbox).is_empty());
        inbox[0].is_read = false;
        assert!(watch.take(&inbox).is_empty(), "marked unread later");
        inbox.push(mail("moved back", 5, false));
        assert!(watch.take(&inbox).is_empty());
    }

    #[test]
    fn an_empty_inbox_at_the_start_notifies_the_first_mail() {
        let mut watch = NewMailWatch::default();
        watch.take(&[]);
        let found = watch.take(&[mail("first", 10, false)]);
        assert_eq!(ids(&found), ["first"]);
    }

    #[test]
    fn mail_of_the_same_minute_as_the_last_one_still_notifies() {
        let mut watch = NewMailWatch::default();
        let mut inbox = vec![mail("old", 10, false)];
        watch.take(&inbox);
        inbox.insert(0, mail("same time", 10, false));
        assert_eq!(ids(&watch.take(&inbox)), ["same time"]);
    }

    #[test]
    fn new_mail_without_a_time_still_notifies() {
        let mut watch = NewMailWatch::default();
        watch.take(&[mail("old", 10, false)]);
        let undated = MailMessage {
            id: "undated".to_owned(),
            ..MailMessage::default()
        };
        assert_eq!(ids(&watch.take(&[undated])), ["undated"]);
    }

    #[test]
    fn a_notice_names_the_sender_and_subject() {
        let mut message = mail("m", 10, false);
        message.subject = Some("Budget".to_owned());
        let notice = NewMail::of(&message);
        assert_eq!(notice.subject, "Budget");
        assert_eq!(notice.sender, message.sender_label());
    }
}
