//! Outlook mail through Microsoft Graph.
//!
//! The Teams web session's Graph token carries `Mail.Read` and `Mail.ReadWrite`, not `Mail.Send`
//! (`examples/mail_scope_probe.rs`). Graph keeps the drafts; `chatsvc::outlook_mail` sends them.

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::{Value, json};
use session::{Method, Scope};

use crate::client::Graph;
use crate::error::Result;
use crate::urls;

pub(crate) const MAIL_SCOPE: &str = "Mail.Read";
pub(crate) const MAIL_WRITE_SCOPE: &str = "Mail.ReadWrite";
const FLAGGED: &str = "flagged";
const NOT_FLAGGED: &str = "notFlagged";

/// The drafts Graph can make from a received mail.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailReply {
    Reply,
    ReplyAll,
    Forward,
}

impl MailReply {
    pub(crate) fn action(self) -> &'static str {
        match self {
            MailReply::Reply => "createReply",
            MailReply::ReplyAll => "createReplyAll",
            MailReply::Forward => "createForward",
        }
    }
}

/// What a draft says. Saving it replaces all of it in the mailbox.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MailContent {
    pub to: Vec<MailAddress>,
    pub cc: Vec<MailAddress>,
    pub bcc: Vec<MailAddress>,
    pub subject: String,
    pub body: MailBody,
}

impl MailContent {
    fn to_json(&self) -> Value {
        json!({
            "subject": self.subject,
            "body": {
                "contentType": if self.body.is_plain_text() { "text" } else { "html" },
                "content": self.body.content.as_deref().unwrap_or_default(),
            },
            "toRecipients": recipients_json(&self.to),
            "ccRecipients": recipients_json(&self.cc),
            "bccRecipients": recipients_json(&self.bcc),
        })
    }
}

fn recipients_json(addresses: &[MailAddress]) -> Vec<Value> {
    addresses
        .iter()
        .filter_map(|address| {
            let mail = address.address.as_deref()?;
            Some(match address.name.as_deref() {
                Some(name) => json!({"emailAddress": {"name": name, "address": mail}}),
                None => json!({"emailAddress": {"address": mail}}),
            })
        })
        .collect()
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct MailFlag {
    #[serde(default)]
    pub flag_status: Option<String>,
}

impl MailFlag {
    pub fn new(flagged: bool) -> Self {
        MailFlag {
            flag_status: Some(if flagged { FLAGGED } else { NOT_FLAGGED }.to_owned()),
        }
    }
}

fn text_field(answer: &Value, name: &str) -> Option<String> {
    answer
        .get(name)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

fn flag_body(flagged: bool) -> Value {
    json!({"flag": {"flagStatus": if flagged { FLAGGED } else { NOT_FLAGGED }}})
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MailFolder {
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub parent_folder_id: Option<String>,
    #[serde(default)]
    pub child_folder_count: u32,
    #[serde(default)]
    pub unread_item_count: u32,
    #[serde(default)]
    pub total_item_count: u32,
}

impl MailFolder {
    pub fn name(&self) -> &str {
        self.display_name.trim()
    }

    pub fn is_child(&self) -> bool {
        self.parent_folder_id.is_some()
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct MailAddress {
    pub name: Option<String>,
    pub address: Option<String>,
}

impl MailAddress {
    pub fn label(&self) -> String {
        self.name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .or_else(|| {
                self.address
                    .as_deref()
                    .map(str::trim)
                    .filter(|address| !address.is_empty())
            })
            .unwrap_or_default()
            .to_owned()
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct MailRecipient {
    pub email_address: Option<MailAddress>,
}

impl MailRecipient {
    pub fn label(&self) -> String {
        self.email_address
            .as_ref()
            .map(MailAddress::label)
            .unwrap_or_default()
    }

    pub fn address(&self) -> Option<&str> {
        self.email_address
            .as_ref()
            .and_then(|address| address.address.as_deref())
            .map(str::trim)
            .filter(|address| !address.is_empty())
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct MailBody {
    pub content_type: Option<String>,
    pub content: Option<String>,
}

impl MailBody {
    pub fn html(content: String) -> Self {
        MailBody {
            content_type: Some("html".to_owned()),
            content: Some(content),
        }
    }

    pub fn is_plain_text(&self) -> bool {
        self.content_type
            .as_deref()
            .is_some_and(|kind| kind.eq_ignore_ascii_case("text"))
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct MailMessage {
    pub id: String,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub parent_folder_id: Option<String>,
    #[serde(default)]
    pub subject: Option<String>,
    #[serde(default)]
    pub body_preview: Option<String>,
    #[serde(default)]
    pub body: Option<MailBody>,
    #[serde(default)]
    pub from: Option<MailRecipient>,
    /// Where the sender wants answers to go, when that is not `from`.
    #[serde(default)]
    pub reply_to: Vec<MailRecipient>,
    #[serde(default)]
    pub to_recipients: Vec<MailRecipient>,
    #[serde(default)]
    pub cc_recipients: Vec<MailRecipient>,
    #[serde(default)]
    pub bcc_recipients: Vec<MailRecipient>,
    #[serde(default)]
    pub received_date_time: Option<DateTime<Utc>>,
    #[serde(default)]
    pub sent_date_time: Option<DateTime<Utc>>,
    #[serde(default)]
    pub is_read: bool,
    #[serde(default)]
    pub is_read_receipt_requested: Option<bool>,
    #[serde(default)]
    pub has_attachments: bool,
    #[serde(default)]
    pub importance: Option<String>,
    #[serde(default)]
    pub web_link: Option<String>,
    #[serde(default)]
    pub is_draft: bool,
    #[serde(default)]
    pub flag: Option<MailFlag>,
}

impl MailMessage {
    pub fn sender_label(&self) -> String {
        self.from
            .as_ref()
            .map(MailRecipient::label)
            .unwrap_or_default()
    }

    pub fn received_at(&self) -> Option<DateTime<Utc>> {
        self.received_date_time.or(self.sent_date_time)
    }

    pub fn is_high_importance(&self) -> bool {
        self.importance
            .as_deref()
            .is_some_and(|importance| importance.eq_ignore_ascii_case("high"))
    }

    pub fn wants_read_receipt(&self) -> bool {
        self.is_read_receipt_requested == Some(true)
    }

    pub fn is_flagged(&self) -> bool {
        self.flag
            .as_ref()
            .and_then(|flag| flag.flag_status.as_deref())
            .is_some_and(|status| status.eq_ignore_ascii_case(FLAGGED))
    }

    pub fn body_html(&self) -> Option<&str> {
        self.body
            .as_ref()
            .and_then(|body| body.content.as_deref())
            .filter(|content| !content.trim().is_empty())
    }

    pub fn body_is_plain_text(&self) -> bool {
        self.body.as_ref().is_some_and(MailBody::is_plain_text)
    }
}

impl Graph {
    pub async fn mail_folders(&self) -> Result<Vec<MailFolder>> {
        let page = self
            .get_page(&urls::mail_folders(), Scope::graph(MAIL_SCOPE))
            .await?;
        Ok(page.items)
    }

    /// A default folder by its Graph name (`inbox`, `sentitems`, ...): display names are localized.
    pub async fn mail_well_known_folder(&self, name: &str) -> Result<MailFolder> {
        let body = self
            .get(
                &urls::mail_well_known_folder(name),
                &Scope::graph(MAIL_SCOPE),
            )
            .await?;
        Ok(serde_json::from_value(body)?)
    }

    pub async fn mail_messages(&self, folder_id: &str, top: usize) -> Result<Vec<MailMessage>> {
        let page = self
            .get_page(
                &urls::mail_messages(folder_id, top),
                Scope::graph(MAIL_SCOPE),
            )
            .await?;
        Ok(page.items)
    }

    pub async fn search_mail(&self, query: &str, top: usize) -> Result<Vec<MailMessage>> {
        let page = self
            .get_page(&urls::mail_search(query, top), Scope::graph(MAIL_SCOPE))
            .await?;
        Ok(page.items)
    }

    pub async fn mail_message(&self, message_id: &str) -> Result<MailMessage> {
        let body = self
            .get(&urls::mail_message(message_id), &Scope::graph(MAIL_SCOPE))
            .await?;
        Ok(serde_json::from_value(body)?)
    }

    pub async fn set_mail_read(&self, message_id: &str, read: bool) -> Result<()> {
        self.write_mail(
            Method::Patch,
            &urls::mail_message_item(message_id),
            Some(json!({"isRead": read})),
        )
        .await?;
        Ok(())
    }

    pub async fn set_mail_flagged(&self, message_id: &str, flagged: bool) -> Result<()> {
        self.write_mail(
            Method::Patch,
            &urls::mail_message_item(message_id),
            Some(flag_body(flagged)),
        )
        .await?;
        Ok(())
    }

    /// The moved mail gets a new id, which is the answer; the old one is gone.
    pub async fn move_mail(&self, message_id: &str, folder_id: &str) -> Result<Option<String>> {
        let moved = self
            .write_mail(
                Method::Post,
                &urls::mail_message_action(message_id, "move"),
                Some(json!({"destinationId": folder_id})),
            )
            .await?;
        Ok(text_field(&moved, "id"))
    }

    /// Puts a new mail into Drafts. Nothing is sent.
    pub async fn create_mail(&self, content: &MailContent) -> Result<MailMessage> {
        let draft = self
            .write_mail(Method::Post, &urls::mail_drafts(), Some(content.to_json()))
            .await?;
        Ok(serde_json::from_value(draft)?)
    }

    /// Puts a draft with the quoted mail into Drafts, in the conversation of `message_id`.
    /// Nothing is sent.
    pub async fn create_mail_reply(
        &self,
        message_id: &str,
        reply: MailReply,
    ) -> Result<MailMessage> {
        let url = urls::mail_message_action(message_id, reply.action());
        let draft: MailMessage =
            serde_json::from_value(self.write_mail(Method::Post, &url, None).await?)?;
        if draft.body.is_some() {
            return Ok(draft);
        }
        self.mail_message(&draft.id).await
    }

    pub async fn update_mail(&self, message_id: &str, content: &MailContent) -> Result<()> {
        self.write_mail(
            Method::Patch,
            &urls::mail_message_item(message_id),
            Some(content.to_json()),
        )
        .await?;
        Ok(())
    }

    /// Whether the mail is still a draft. Not when it is gone, as after it was sent or moved.
    pub async fn mail_is_draft(&self, message_id: &str) -> Result<bool> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct DraftState {
            is_draft: bool,
        }
        let scope = Scope::graph(MAIL_SCOPE);
        match self.get(&urls::mail_is_draft(message_id), &scope).await {
            Ok(body) => Ok(serde_json::from_value::<DraftState>(body)?.is_draft),
            Err(error) if error.is_not_found() => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub(crate) async fn write_mail(
        &self,
        method: Method,
        url: &str,
        body: Option<Value>,
    ) -> Result<Value> {
        let answer = self
            .session()
            .request(method, url, &Scope::graph(MAIL_WRITE_SCOPE), body)
            .await?;
        Ok(answer.body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn folder_shape_from_graph_parses() {
        let folder: MailFolder = serde_json::from_value(json!({
            "id": "AAMkAD==",
            "displayName": "Inbox",
            "parentFolderId": null,
            "childFolderCount": 2,
            "unreadItemCount": 4,
            "totalItemCount": 12
        }))
        .unwrap();
        assert_eq!(folder.name(), "Inbox");
        assert_eq!(folder.unread_item_count, 4);
        assert!(!folder.is_child());
    }

    #[test]
    fn message_shape_from_graph_parses() {
        let message: MailMessage = serde_json::from_value(json!({
            "id": "AAMkAGI=",
            "conversationId": "conv-1",
            "subject": "Release plan",
            "bodyPreview": "Short preview",
            "from": {"emailAddress": {"name": "Mara Lindqvist", "address": "mara@example.test"}},
            "toRecipients": [{"emailAddress": {"name": "Dana Demo", "address": "dana@example.test"}}],
            "ccRecipients": [],
            "receivedDateTime": "2026-12-15T10:15:30Z",
            "isRead": false,
            "hasAttachments": true,
            "importance": "high",
            "webLink": "https://outlook.office.com/mail/deeplink/read/example"
        }))
        .unwrap();
        assert_eq!(message.sender_label(), "Mara Lindqvist");
        assert_eq!(
            message.to_recipients[0].address(),
            Some("dana@example.test")
        );
        assert_eq!(
            message.received_at().unwrap().to_rfc3339(),
            "2026-12-15T10:15:30+00:00"
        );
        assert!(message.has_attachments);
        assert!(message.is_high_importance());
        assert!(!message.is_read);
    }

    #[test]
    fn empty_sender_falls_back_to_address_and_never_renders_empty_label() {
        let recipient = MailRecipient {
            email_address: Some(MailAddress {
                name: Some(" ".into()),
                address: Some("ada@example.test".into()),
            }),
        };
        assert_eq!(recipient.label(), "ada@example.test");
        assert_eq!(MailRecipient::default().label(), "");
    }

    #[test]
    fn the_flag_is_set_only_for_flagged_mail() {
        let flagged = |flag: Value| -> bool {
            let message: MailMessage =
                serde_json::from_value(json!({"id": "a", "flag": flag})).unwrap();
            message.is_flagged()
        };
        assert!(flagged(json!({"flagStatus": "flagged"})));
        assert!(!flagged(json!({"flagStatus": "notFlagged"})));
        assert!(!flagged(json!({"flagStatus": "complete"})));
        assert!(!flagged(Value::Null));
        assert_eq!(flag_body(true), json!({"flag": {"flagStatus": "flagged"}}));
        assert_eq!(
            flag_body(false),
            json!({"flag": {"flagStatus": "notFlagged"}})
        );
    }

    #[test]
    fn a_read_receipt_is_wanted_only_when_graph_says_so() {
        let wanted = |requested: Value| -> bool {
            let message: MailMessage =
                serde_json::from_value(json!({"id": "a", "isReadReceiptRequested": requested}))
                    .unwrap();
            message.wants_read_receipt()
        };
        assert!(wanted(json!(true)));
        assert!(!wanted(json!(false)));
        assert!(!wanted(Value::Null));
        assert!(!MailMessage::default().wants_read_receipt());
    }

    #[test]
    fn a_draft_is_saved_with_all_its_fields() {
        let content = MailContent {
            to: vec![MailAddress {
                name: Some("Mara Lindqvist".into()),
                address: Some("mara@example.test".into()),
            }],
            cc: vec![MailAddress {
                name: None,
                address: Some("ada@example.test".into()),
            }],
            bcc: Vec::new(),
            subject: "Release plan".into(),
            body: MailBody::html("<div>Hi</div>".into()),
        };
        assert_eq!(
            content.to_json(),
            json!({
                "subject": "Release plan",
                "body": {"contentType": "html", "content": "<div>Hi</div>"},
                "toRecipients": [{"emailAddress": {"name": "Mara Lindqvist", "address": "mara@example.test"}}],
                "ccRecipients": [{"emailAddress": {"address": "ada@example.test"}}],
                "bccRecipients": [],
            })
        );
    }

    #[test]
    fn an_answer_without_the_field_is_no_error() {
        assert_eq!(
            text_field(&json!({"id": "AAMk="}), "id").as_deref(),
            Some("AAMk=")
        );
        assert_eq!(text_field(&json!({"id": ""}), "id"), None);
        assert_eq!(text_field(&Value::Null, "id"), None);
    }

    #[test]
    fn body_marks_plain_text_and_html() {
        let mut message = MailMessage::default();
        message.body = Some(MailBody {
            content_type: Some("html".into()),
            content: Some("<p>Hello</p>".into()),
        });
        assert_eq!(message.body_html(), Some("<p>Hello</p>"));
        assert!(!message.body_is_plain_text());
        message.body.as_mut().unwrap().content_type = Some("text".into());
        assert!(message.body_is_plain_text());
    }
}
