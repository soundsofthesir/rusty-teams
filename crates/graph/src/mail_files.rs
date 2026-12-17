//! Files on a mail draft, through Microsoft Graph with `Mail.ReadWrite`.
//!
//! A small file goes up in one request. Graph wants an upload session for a larger one; its
//! address is signed, so the parts are sent without a token.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde_json::{Value, json};
use session::{Method, Request, Scope};

use crate::client::Graph;
use crate::error::{Error, Result};
use crate::files::{SessionGuard, content_range, next_expected_start, percent_done, resume_offset};
use crate::mail::{MAIL_SCOPE, MAIL_WRITE_SCOPE};
use crate::people::decode_binary;
use crate::urls;

/// Graph takes files "under 3 MB" in one request.
const SINGLE_REQUEST_LIMIT: usize = 3 * 1024 * 1024;
pub const MAX_MAIL_FILE_BYTES: u64 = 150 * 1024 * 1024;
/// Graph asks for less than 4 MB in each part.
const PART_BYTES: u64 = 15 * 256 * 1024;
const MAX_PART_FAILURES: usize = 3;
const PAYLOAD_TOO_LARGE: u16 = 413;
const CREATED: u16 = 201;

#[derive(Debug, Clone, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub struct MailAttachment {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub size: u64,
    /// A picture inside the text.
    #[serde(default)]
    pub is_inline: bool,
    #[serde(rename = "@odata.type", default)]
    pub kind: MailFileKind,
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq, Default)]
pub enum MailFileKind {
    #[default]
    #[serde(rename = "#microsoft.graph.fileAttachment")]
    File,
    /// A mail, contact or event; its contents are a MIME message.
    #[serde(rename = "#microsoft.graph.itemAttachment")]
    Item,
    /// A link to a file in OneDrive or SharePoint. Graph has no contents for it.
    #[serde(rename = "#microsoft.graph.referenceAttachment")]
    Link,
    #[serde(other)]
    Other,
}

/// Hears the percentage that is done and answers whether to go on.
pub type UploadProgress<'a> = &'a (dyn Fn(u8) -> bool + Send + Sync);

fn small_file_body(name: &str, bytes: &[u8]) -> Value {
    json!({
        "@odata.type": "#microsoft.graph.fileAttachment",
        "name": name,
        "contentBytes": STANDARD.encode(bytes),
    })
}

fn upload_session_body(name: &str, size: usize) -> Value {
    json!({"AttachmentItem": {"attachmentType": "file", "name": name, "size": size}})
}

/// First and last byte of the part that starts at `start`.
fn part_range(start: u64, total: u64) -> (u64, u64) {
    (start, (start + PART_BYTES).min(total) - 1)
}

fn part_headers(start: u64, end: u64, total: u64) -> Vec<(String, String)> {
    vec![
        ("Content-Range".to_owned(), content_range(start, end, total)),
        (
            "Content-Type".to_owned(),
            "application/octet-stream".to_owned(),
        ),
    ]
}

impl Graph {
    /// The files of a mail, without their contents.
    pub async fn mail_files(&self, message_id: &str) -> Result<Vec<MailAttachment>> {
        let page = self
            .get_page(
                &urls::mail_files_listed(message_id),
                Scope::graph(MAIL_SCOPE),
            )
            .await?;
        Ok(page.items)
    }

    /// Puts a file on a draft. After an error it may be there all the same: the answer can get
    /// lost, so [`Graph::mail_files`] has the last word.
    pub async fn add_mail_file(
        &self,
        message_id: &str,
        name: &str,
        bytes: &[u8],
        progress: UploadProgress<'_>,
    ) -> Result<()> {
        if bytes.is_empty() {
            return Err(Error::EmptyUpload);
        }
        if bytes.len() < SINGLE_REQUEST_LIMIT {
            let added = self
                .write_mail(
                    Method::Post,
                    &urls::mail_files(message_id),
                    Some(small_file_body(name, bytes)),
                )
                .await;
            match added {
                // The limit is on the request, in which the file is a third larger.
                Err(Error::Session(session::Error::Api {
                    status: PAYLOAD_TOO_LARGE,
                    ..
                })) => {}
                added => return added.map(|_| ()),
            }
        }
        self.upload_mail_file(message_id, name, bytes, progress)
            .await
    }

    async fn upload_mail_file(
        &self,
        message_id: &str,
        name: &str,
        bytes: &[u8],
        progress: UploadProgress<'_>,
    ) -> Result<()> {
        let created = self
            .write_mail(
                Method::Post,
                &urls::mail_upload_session(message_id),
                Some(upload_session_body(name, bytes.len())),
            )
            .await?;
        let upload_url = created
            .get("uploadUrl")
            .and_then(Value::as_str)
            .ok_or_else(|| Error::Upload("no upload URL in the answer".into()))?
            .to_owned();
        let mut guard = SessionGuard::new(self.session().clone(), upload_url.clone());
        let scope = Scope::graph(MAIL_WRITE_SCOPE);
        let total = bytes.len() as u64;
        let mut offset = 0;
        let mut failures = 0;
        while offset < total {
            if !progress(percent_done(offset, total).min(99)) {
                return Err(Error::Upload("stopped".into()));
            }
            let (start, end) = part_range(offset, total);
            let request = Request::anonymous_bytes(
                Method::Put,
                upload_url.clone(),
                part_headers(start, end, total),
                STANDARD.encode(&bytes[start as usize..=end as usize]),
            );
            match self.session().send(request, &scope).await {
                Ok(answer) if answer.status == CREATED => {
                    guard.disarm();
                    return Ok(());
                }
                Ok(answer) => {
                    failures = 0;
                    offset = next_expected_start(&answer.body)
                        .filter(|next| *next > start)
                        .unwrap_or(end + 1);
                }
                Err(error) => {
                    failures += 1;
                    if failures > MAX_PART_FAILURES {
                        return Err(error.into());
                    }
                    // The part may be there, and only its answer lost.
                    if let Some(next) = resume_offset(self.session(), &upload_url, &scope).await {
                        offset = next.min(total);
                    }
                }
            }
        }
        Err(Error::Upload(
            "the last part did not finish the upload".into(),
        ))
    }

    /// The contents of a received file. A mail that is attached comes as a MIME message.
    pub async fn mail_file_bytes(&self, message_id: &str, file_id: &str) -> Result<Vec<u8>> {
        let url = urls::mail_file_value(message_id, file_id);
        let answer = self
            .session()
            .send(Request::binary_get(url.clone()), &Scope::graph(MAIL_SCOPE))
            .await?;
        Ok(decode_binary(&url, answer)?.bytes)
    }

    pub async fn remove_mail_file(&self, message_id: &str, file_id: &str) -> Result<()> {
        self.write_mail(Method::Delete, &urls::mail_file(message_id, file_id), None)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listed_file_parses_without_its_contents() {
        let file: MailAttachment = serde_json::from_value(json!({
            "@odata.type": "#microsoft.graph.fileAttachment",
            "id": "AAMk=",
            "name": "plan.pdf",
            "size": 2048,
            "isInline": false
        }))
        .unwrap();
        assert_eq!((file.name.as_str(), file.size), ("plan.pdf", 2048));
        assert!(!file.is_inline);
        assert_eq!(file.kind, MailFileKind::File);
    }

    #[test]
    fn an_attached_mail_and_a_cloud_link_are_told_apart() {
        let kind = |odata: &str| -> MailFileKind {
            let file: MailAttachment =
                serde_json::from_value(json!({"id": "a", "@odata.type": odata})).unwrap();
            file.kind
        };
        assert_eq!(kind("#microsoft.graph.itemAttachment"), MailFileKind::Item);
        assert_eq!(
            kind("#microsoft.graph.referenceAttachment"),
            MailFileKind::Link
        );
        assert_eq!(kind("#microsoft.graph.somethingNew"), MailFileKind::Other);
        let plain: MailAttachment = serde_json::from_value(json!({"id": "a"})).unwrap();
        assert_eq!(plain.kind, MailFileKind::File);
    }

    #[test]
    fn a_small_file_travels_in_the_request() {
        assert_eq!(
            small_file_body("plan.txt", b"abc"),
            json!({
                "@odata.type": "#microsoft.graph.fileAttachment",
                "name": "plan.txt",
                "contentBytes": "YWJj",
            })
        );
    }

    #[test]
    fn a_large_file_announces_its_size_and_sends_parts() {
        assert_eq!(
            upload_session_body("film.mov", 5_000_000),
            json!({"AttachmentItem": {"attachmentType": "file", "name": "film.mov", "size": 5_000_000}})
        );
        assert_eq!(part_range(0, 5_000_000), (0, PART_BYTES - 1));
        assert_eq!(part_range(PART_BYTES, 5_000_000), (PART_BYTES, 4_999_999));
        const { assert!(PART_BYTES < 4_000_000) };
        let headers = part_headers(0, 9, 20);
        assert_eq!(
            headers[0],
            ("Content-Range".into(), "bytes 0-9/20".to_owned())
        );
        assert_eq!(headers[1].1, "application/octet-stream");
    }
}
