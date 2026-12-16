//! Sends a mail that is already in Drafts, through Outlook's own REST service.
//!
//! Graph wants `Mail.Send` for this, which the Teams web session's Graph token does not carry. Its
//! token for Outlook does, and both services use the same message ids.

use session::{Method, Scope, Session};

use crate::error::{Error, Result};
use crate::messages::encode;

const OUTLOOK: &str = "https://outlook.office.com";
const SEND_SCOPE: &str = "Mail.Send";
const REQUEST_TIMEOUT: u16 = 408;

fn send_url(message_id: &str) -> String {
    format!("{OUTLOOK}/api/v2.0/me/messages/{}/send", encode(message_id))
}

/// Outlook moves the mail from Drafts to Sent Items, where it has another id: a second call for
/// the same draft finds nothing and sends nothing.
pub async fn send_draft(session: &Session, message_id: &str) -> Result<()> {
    session
        .request(
            Method::Post,
            &send_url(message_id),
            &Scope::new(OUTLOOK, SEND_SCOPE),
            None,
        )
        .await?;
    Ok(())
}

/// Whether the mail may have gone out although [`send_draft`] failed: the answer got lost, or it
/// is not a clear refusal.
pub fn may_have_been_sent(error: &Error) -> bool {
    match error {
        Error::Session(session::Error::Api { status, .. }) => {
            *status == REQUEST_TIMEOUT || !(400..500).contains(status)
        }
        Error::Session(
            session::Error::NoBrowser { .. }
            | session::Error::NoAppTab
            | session::Error::LoginRequired(_)
            | session::Error::NoFreshToken { .. },
        ) => false,
        _ => true,
    }
}

/// Outlook has no such draft: it was sent, moved or deleted.
pub fn is_gone(error: &Error) -> bool {
    matches!(
        error,
        Error::Session(session::Error::Api { status: 404, .. })
    )
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn the_message_id_is_one_path_segment() {
        assert_eq!(
            send_url("AAMk+/=="),
            "https://outlook.office.com/api/v2.0/me/messages/AAMk%2B%2F%3D%3D/send"
        );
    }

    #[test]
    fn only_a_clear_refusal_means_that_nothing_was_sent() {
        let api = |status| Error::Session(session::Error::api(status, "u", Value::Null));
        for status in [400, 403, 404, 429] {
            assert!(!may_have_been_sent(&api(status)), "{status}");
        }
        for status in [0, 408, 500, 503, 504] {
            assert!(may_have_been_sent(&api(status)), "{status}");
        }
        assert!(may_have_been_sent(&Error::Session(
            session::Error::WriteInterrupted("tab closed".into())
        )));
        assert!(!may_have_been_sent(&Error::Session(
            session::Error::NoAppTab
        )));
    }
}
