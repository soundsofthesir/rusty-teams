//! The demo mailbox. It lives in memory, so commands change it until the app closes.

use std::collections::HashMap;

use chrono::{DateTime, Duration, Utc};
use graph::{
    MailAddress, MailAttachment, MailBody, MailContent, MailFolder, MailMessage, MailRecipient,
};

use super::DefaultFolders;

const DRAFTS: &str = "demo-drafts";
const SENT: &str = "demo-sent";
const PREVIEW_LENGTH: usize = 120;

#[derive(Debug)]
pub(super) struct DemoMailbox {
    folders: Vec<(MailFolder, Vec<MailMessage>)>,
    files: HashMap<String, Vec<MailAttachment>>,
    drafts_made: usize,
    files_made: usize,
}

impl DemoMailbox {
    pub(super) fn new() -> Self {
        DemoMailbox {
            folders: demo_folders()
                .into_iter()
                .map(|folder| {
                    let messages = demo_messages(&folder.id);
                    (folder, messages)
                })
                .collect(),
            files: HashMap::from([(
                "demo-mail-2".to_owned(),
                vec![demo_file("demo-file", "Dashboard.png", 482_300)],
            )]),
            drafts_made: 0,
            files_made: 0,
        }
    }

    pub(super) fn folders(&self) -> Vec<MailFolder> {
        let count = |messages: &mut dyn Iterator<Item = &MailMessage>| messages.count() as u32;
        self.folders
            .iter()
            .map(|(folder, messages)| MailFolder {
                unread_item_count: count(&mut messages.iter().filter(|message| !message.is_read)),
                total_item_count: count(&mut messages.iter()),
                ..folder.clone()
            })
            .collect()
    }

    pub(super) fn messages(&self, folder_id: &str) -> Vec<MailMessage> {
        self.listed()
            .filter(|message| message.parent_folder_id.as_deref() == Some(folder_id))
            .collect()
    }

    /// Mail in any folder whose subject, preview or sender holds every word of `query`.
    pub(super) fn search(&self, query: &str) -> Vec<MailMessage> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut found: Vec<MailMessage> = self
            .listed()
            .filter(|message| {
                let text = [
                    message.subject.clone().unwrap_or_default(),
                    message.body_preview.clone().unwrap_or_default(),
                    message.sender_label(),
                    message
                        .from
                        .as_ref()
                        .and_then(|from| from.address())
                        .unwrap_or_default()
                        .to_owned(),
                ]
                .join(" ")
                .to_lowercase();
                !words.is_empty() && words.iter().all(|word| text.contains(word.as_str()))
            })
            .collect();
        found.sort_by_key(|message| std::cmp::Reverse(message.received_at()));
        found
    }

    /// Every mail, each knowing its folder as Graph lists it.
    fn listed(&self) -> impl Iterator<Item = MailMessage> + '_ {
        self.folders.iter().flat_map(|(folder, messages)| {
            messages.iter().map(|message| MailMessage {
                parent_folder_id: Some(folder.id.clone()),
                ..message.clone()
            })
        })
    }

    pub(super) fn edit(&mut self, message_id: &str, change: impl Fn(&mut MailMessage)) {
        self.folders
            .iter_mut()
            .flat_map(|(_, messages)| messages)
            .filter(|message| message.id == message_id)
            .for_each(change);
    }

    pub(super) fn move_to(&mut self, message_id: &str, folder_id: &str) {
        if let Some(message) = self.take(message_id) {
            self.insert(message, folder_id);
        }
    }

    /// The mail as Outlook quotes it below a reply.
    pub(super) fn quote(&self, message_id: &str) -> MailBody {
        let quoted = self
            .folders
            .iter()
            .flat_map(|(_, messages)| messages)
            .find(|message| message.id == message_id)
            .map(|message| {
                format!(
                    "<hr><div id=\"divRplyFwdMsg\"><b>From:</b> {}<br><b>Subject:</b> {}</div>{}",
                    message.sender_label(),
                    message.subject.as_deref().unwrap_or_default(),
                    message.body_html().unwrap_or_default()
                )
            });
        MailBody::html(quoted.unwrap_or_default())
    }

    /// Changes the draft `id`, or puts a new one into Drafts. Answers its id.
    pub(super) fn save_draft(&mut self, id: Option<&str>, content: &MailContent) -> String {
        let known = id.and_then(|id| self.take(id));
        let mut draft = known.unwrap_or_else(|| {
            self.drafts_made += 1;
            MailMessage {
                id: format!("demo-mail-new-draft-{}", self.drafts_made),
                from: Some(demo_address("Dana Demo", "dana.demo@example.com").recipient()),
                is_read: true,
                is_draft: true,
                ..MailMessage::default()
            }
        });
        draft.subject = Some(content.subject.clone());
        draft.to_recipients = recipients(&content.to);
        draft.cc_recipients = recipients(&content.cc);
        draft.bcc_recipients = recipients(&content.bcc);
        draft.body_preview = super::draft_body::split(&content.body).map(|(text, _)| {
            text.replace('\n', " ")
                .chars()
                .take(PREVIEW_LENGTH)
                .collect()
        });
        draft.body = Some(content.body.clone());
        draft.received_date_time = Some(Utc::now());
        let id = draft.id.clone();
        self.insert(draft, DRAFTS);
        id
    }

    pub(super) fn files(&self, message_id: &str) -> Vec<MailAttachment> {
        self.files.get(message_id).cloned().unwrap_or_default()
    }

    pub(super) fn attach(&mut self, message_id: &str, name: &str, size: u64) {
        self.files_made += 1;
        let file = demo_file(&format!("demo-file-{}", self.files_made), name, size);
        let files = self.files(message_id).into_iter().chain([file]);
        self.set_files(message_id, files.collect());
    }

    pub(super) fn detach(&mut self, message_id: &str, gone: &MailAttachment) {
        let files = self.files(message_id).into_iter();
        self.set_files(message_id, files.filter(|file| file != gone).collect());
    }

    pub(super) fn copy_files(&mut self, from: &str, to: &str) {
        self.set_files(to, self.files(from));
    }

    fn set_files(&mut self, message_id: &str, files: Vec<MailAttachment>) {
        let any = !files.is_empty();
        self.edit(message_id, |message| message.has_attachments = any);
        self.files.insert(message_id.to_owned(), files);
    }

    pub(super) fn send(&mut self, draft_id: &str) {
        if let Some(draft) = self.take(draft_id) {
            let sent = MailMessage {
                is_draft: false,
                sent_date_time: Some(Utc::now()),
                received_date_time: Some(Utc::now()),
                ..draft
            };
            self.insert(sent, SENT);
        }
    }

    fn take(&mut self, message_id: &str) -> Option<MailMessage> {
        self.folders.iter_mut().find_map(|(_, messages)| {
            let index = messages
                .iter()
                .position(|message| message.id == message_id)?;
            Some(messages.remove(index))
        })
    }

    fn insert(&mut self, message: MailMessage, folder_id: &str) {
        if let Some((_, messages)) = self
            .folders
            .iter_mut()
            .find(|(folder, _)| folder.id == folder_id)
        {
            super::insert_by_date(messages, message);
        }
    }
}

fn recipients(addresses: &[MailAddress]) -> Vec<MailRecipient> {
    addresses
        .iter()
        .map(|address| MailRecipient {
            email_address: Some(address.clone()),
        })
        .collect()
}

fn demo_file(id: &str, name: &str, size: u64) -> MailAttachment {
    MailAttachment {
        id: id.to_owned(),
        name: name.to_owned(),
        size,
        ..MailAttachment::default()
    }
}

fn demo_folder(id: &str, name: &str) -> MailFolder {
    MailFolder {
        id: id.to_owned(),
        display_name: name.to_owned(),
        parent_folder_id: None,
        child_folder_count: 0,
        unread_item_count: 0,
        total_item_count: 0,
    }
}

fn demo_folders() -> Vec<MailFolder> {
    vec![
        demo_folder("demo-inbox", "Inbox"),
        demo_folder("demo-drafts", "Drafts"),
        demo_folder("demo-sent", "Sent Items"),
        demo_folder("demo-archive", "Archive"),
        demo_folder("demo-deleted", "Deleted Items"),
        demo_folder("demo-junk", "Junk Email"),
    ]
}

pub(super) fn demo_default_folders() -> DefaultFolders {
    DefaultFolders {
        drafts: Some("demo-drafts".to_owned()),
        sent: Some("demo-sent".to_owned()),
        deleted: Some("demo-deleted".to_owned()),
        junk: Some("demo-junk".to_owned()),
        archive: Some("demo-archive".to_owned()),
    }
}

fn demo_address(name: &str, address: &str) -> MailAddressDemo {
    MailAddressDemo {
        name: name.to_owned(),
        address: address.to_owned(),
    }
}

struct MailAddressDemo {
    name: String,
    address: String,
}

impl MailAddressDemo {
    fn recipient(&self) -> MailRecipient {
        MailRecipient {
            email_address: Some(graph::MailAddress {
                name: Some(self.name.clone()),
                address: Some(self.address.clone()),
            }),
        }
    }
}

fn demo_message(
    id: &str,
    subject: &str,
    preview: &str,
    body: &str,
    from: (&str, &str),
    to: (&str, &str),
    when: DateTime<Utc>,
    unread: bool,
    has_attachments: bool,
) -> MailMessage {
    let from = demo_address(from.0, from.1);
    let to = demo_address(to.0, to.1);
    MailMessage {
        id: id.to_owned(),
        conversation_id: Some(format!("demo-conv-{id}")),
        parent_folder_id: None,
        subject: Some(subject.to_owned()),
        body_preview: Some(preview.to_owned()),
        body: Some(MailBody {
            content_type: Some("html".to_owned()),
            content: Some(format!("<div>{body}</div>")),
        }),
        from: Some(from.recipient()),
        to_recipients: vec![to.recipient()],
        reply_to: Vec::new(),
        cc_recipients: Vec::new(),
        bcc_recipients: Vec::new(),
        received_date_time: Some(when),
        sent_date_time: Some(when),
        is_read: !unread,
        is_read_receipt_requested: None,
        has_attachments,
        importance: Some("normal".to_owned()),
        web_link: Some(format!(
            "https://outlook.office.com/mail/deeplink/read/{id}"
        )),
        is_draft: false,
        flag: None,
    }
}

fn demo_messages(folder_id: &str) -> Vec<MailMessage> {
    let now = crate::call::calendar::demo_anchor();
    let dana = ("Dana Demo", "dana.demo@example.com");
    let mara = ("Mara Lindqvist", "mara.lindqvist@example.com");
    let jonas = ("Jonas Ortega", "jonas.ortega@example.com");
    let priya = ("Priya Nair", "priya.nair@example.com");
    let lea = ("Lea Schneider", "lea.schneider@example.com");
    match folder_id {
        "demo-inbox" => vec![
            demo_message(
                "demo-mail-1",
                "Release 42 go/no-go",
                "The regression suite is green on staging. Let us decide on Friday's rollout.",
                "Hi Dana,<br><br>The regression suite is green on staging: 412 passed, 0 failed. Please review the open items before Friday's go/no-go.<br><br>Thanks,<br>Mara",
                mara,
                dana,
                now - Duration::hours(1),
                true,
                false,
            ),
            demo_message(
                "demo-mail-2",
                "Staging dashboard screenshot",
                "Attached is the updated dashboard from this morning's run.",
                "Hi Dana,<br><br>Attached is the updated dashboard from this morning's run. The error budget is back under budget.<br><br>Jonas",
                jonas,
                dana,
                now - Duration::hours(3),
                true,
                true,
            ),
            demo_message(
                "demo-mail-3",
                "Welcome to the demo mailbox",
                "This tab reads Outlook mail through Microsoft Graph with the existing Teams sign-in.",
                "Welcome to the demo mailbox. Selecting a folder reloads its messages, and selecting a message opens it in the reading pane. Nothing here touches a real mailbox.",
                priya,
                dana,
                now - Duration::days(1),
                false,
                false,
            ),
            demo_message(
                "demo-mail-4",
                "Customer follow-up",
                "Could you send the updated onboarding notes before Thursday?",
                "Hi Dana,<br><br>Could you send the updated onboarding notes before Thursday? The customer team wants to share them in the next call.<br><br>Lea",
                lea,
                dana,
                now - Duration::days(2),
                false,
                false,
            ),
        ],
        "demo-sent" => vec![
            demo_message(
                "demo-mail-sent-1",
                "Re: Release 42 go/no-go",
                "Thanks Mara, I will review the open items this afternoon.",
                "Thanks Mara,<br><br>I will review the open items this afternoon and add my notes before the meeting.<br><br>Dana",
                dana,
                mara,
                now - Duration::minutes(45),
                false,
                false,
            ),
            demo_message(
                "demo-mail-sent-2",
                "Offsite agenda draft",
                "Sharing the first draft of the offsite agenda for feedback.",
                "Hi team,<br><br>Sharing the first draft of the offsite agenda for feedback. Please add anything missing by Wednesday.<br><br>Dana",
                dana,
                priya,
                now - Duration::days(1),
                false,
                false,
            ),
        ],
        "demo-drafts" => vec![MailMessage {
            is_draft: true,
            ..demo_message(
                "demo-mail-draft-1",
                "Weekly status update",
                "Draft: this week we finished the calendar view and started the mail tab...",
                "Draft: this week we finished the calendar view and started the Outlook mail tab. Next week we will polish reading and attachments.",
                dana,
                jonas,
                now - Duration::minutes(20),
                false,
                false,
            )
        }],
        "demo-archive" => vec![demo_message(
            "demo-mail-archive-1",
            "Quarterly planning notes",
            "Archived notes from last quarter's planning session.",
            "Archived notes from last quarter's planning session. The team agreed on the next three priorities for the release train.",
            priya,
            dana,
            now - Duration::days(30),
            false,
            false,
        )],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_inbox_has_unread_mail_and_every_folder_is_listed() {
        let mailbox = DemoMailbox::new();
        let folders = mailbox.folders();
        assert_eq!(folders.first().unwrap().id, "demo-inbox");
        assert_eq!(folders.len(), 6);
        assert_eq!(folders[0].unread_item_count, 2);
        assert_eq!(folders[0].total_item_count, 4);
        let inbox = mailbox.messages("demo-inbox");
        assert_eq!(inbox.len(), 4);
        assert!(inbox[0].body_html().is_some());
        assert!(inbox[1].has_attachments);
    }

    #[test]
    fn demo_folder_without_messages_is_empty() {
        let mailbox = DemoMailbox::new();
        assert!(mailbox.messages("demo-junk").is_empty());
        assert_eq!(mailbox.messages("demo-sent").len(), 2);
        assert_eq!(mailbox.messages("demo-drafts").len(), 1);
    }

    #[test]
    fn a_draft_is_changed_in_place_and_leaves_drafts_when_sent() {
        let mut mailbox = DemoMailbox::new();
        let content = |subject: &str| MailContent {
            subject: subject.to_owned(),
            body: MailBody::html("<div>Hi</div>".to_owned()),
            ..MailContent::default()
        };
        let id = mailbox.save_draft(None, &content("First"));
        assert_eq!(mailbox.save_draft(Some(&id), &content("Second")), id);
        let drafts = mailbox.messages(DRAFTS);
        assert_eq!(drafts.len(), 2);
        assert_eq!(drafts[0].subject.as_deref(), Some("Second"));
        mailbox.send(&id);
        assert_eq!(mailbox.messages(DRAFTS).len(), 1);
        let sent = mailbox.messages(SENT);
        assert_eq!(sent[0].subject.as_deref(), Some("Second"));
        assert!(!sent[0].is_draft);
    }

    #[test]
    fn search_finds_every_word_in_any_folder_newest_first() {
        let mailbox = DemoMailbox::new();
        let ids = |query: &str| -> Vec<String> {
            mailbox
                .search(query)
                .into_iter()
                .map(|message| message.id)
                .collect()
        };
        assert_eq!(
            ids("release 42"),
            ["demo-mail-sent-1", "demo-mail-1"].map(str::to_owned)
        );
        assert_eq!(
            ids("MARA go/no-go"),
            ["demo-mail-sent-1", "demo-mail-1"].map(str::to_owned)
        );
        assert_eq!(
            ids("jonas.ortega@example.com"),
            ["demo-mail-2"].map(str::to_owned)
        );
        assert!(ids("release nothing").is_empty());
        assert!(ids("  ").is_empty());
        let found = mailbox.search("offsite");
        assert_eq!(found[0].parent_folder_id.as_deref(), Some(SENT));
    }
}
