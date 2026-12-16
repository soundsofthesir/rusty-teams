//! Who gets a reply, and its subject.

use graph::{MailAddress, MailMessage, MailRecipient, MailReply};

pub(super) fn addresses(recipients: &[MailRecipient]) -> Vec<MailAddress> {
    recipients
        .iter()
        .filter(|recipient| recipient.address().is_some())
        .filter_map(|recipient| recipient.email_address.clone())
        .collect()
}

fn is_address(address: &MailAddress, mail: &str) -> bool {
    address
        .address
        .as_deref()
        .is_some_and(|own| own.trim().eq_ignore_ascii_case(mail.trim()))
}

/// To and Cc of a reply, as Outlook fills them.
pub(super) fn reply_recipients(
    message: &MailMessage,
    reply: MailReply,
    own_mail: &str,
) -> (Vec<MailAddress>, Vec<MailAddress>) {
    if reply == MailReply::Forward {
        return (Vec::new(), Vec::new());
    }
    let sender: Vec<MailAddress> = message
        .from
        .as_ref()
        .map(|from| addresses(std::slice::from_ref(from)))
        .unwrap_or_default();
    let from_me = !own_mail.is_empty() && sender.iter().any(|from| is_address(from, own_mail));
    let answer_to = addresses(&message.reply_to);
    let first = match (from_me, answer_to.is_empty()) {
        (true, _) => addresses(&message.to_recipients),
        (false, false) => answer_to,
        (false, true) => sender,
    };
    if reply == MailReply::Reply {
        return (first, Vec::new());
    }
    let mut seen: Vec<String> = vec![own_mail.trim().to_lowercase()];
    let mut others = |list: Vec<MailAddress>| -> Vec<MailAddress> {
        list.into_iter()
            .filter(|address| {
                let mail = address.address.as_deref().unwrap_or_default();
                let mail = mail.trim().to_lowercase();
                let new = !seen.contains(&mail);
                if new {
                    seen.push(mail);
                }
                new
            })
            .collect()
    };
    let to = others(
        first
            .into_iter()
            .chain(addresses(&message.to_recipients))
            .collect(),
    );
    let cc = others(addresses(&message.cc_recipients));
    (to, cc)
}

pub(super) fn reply_subject(subject: &str, reply: MailReply) -> String {
    let (prefix, known): (&str, &[&str]) = match reply {
        MailReply::Reply | MailReply::ReplyAll => ("Re: ", &["re:"]),
        MailReply::Forward => ("Fw: ", &["fw:", "fwd:"]),
    };
    let lower = subject.trim().to_lowercase();
    if known.iter().any(|known| lower.starts_with(known)) {
        return subject.trim().to_owned();
    }
    format!("{prefix}{}", subject.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN_MAIL: &str = "dana.demo@example.com";

    fn recipient(name: &str, mail: &str) -> MailRecipient {
        MailRecipient {
            email_address: Some(MailAddress {
                name: Some(name.to_owned()),
                address: Some(mail.to_owned()),
            }),
        }
    }

    fn mails(addresses: &[MailAddress]) -> Vec<&str> {
        addresses
            .iter()
            .filter_map(|address| address.address.as_deref())
            .collect()
    }

    #[test]
    fn a_reply_to_all_leaves_out_the_own_address_and_doubles() {
        let message = MailMessage {
            from: Some(recipient("Mara", "mara@example.com")),
            to_recipients: vec![
                recipient("Dana", "Dana.Demo@example.com"),
                recipient("Jonas", "jonas@example.com"),
            ],
            cc_recipients: vec![
                recipient("Jonas", "JONAS@example.com"),
                recipient("Lea", "lea@example.com"),
            ],
            ..MailMessage::default()
        };
        let (to, cc) = reply_recipients(&message, MailReply::ReplyAll, OWN_MAIL);
        assert_eq!(mails(&to), ["mara@example.com", "jonas@example.com"]);
        assert_eq!(mails(&cc), ["lea@example.com"]);
        let (to, cc) = reply_recipients(&message, MailReply::Reply, OWN_MAIL);
        assert_eq!(mails(&to), ["mara@example.com"]);
        assert!(cc.is_empty());
        let (to, cc) = reply_recipients(&message, MailReply::Forward, OWN_MAIL);
        assert!(to.is_empty() && cc.is_empty());
    }

    #[test]
    fn an_answer_goes_where_the_sender_wants_it() {
        let mut message = MailMessage {
            from: Some(recipient("News", "news@example.com")),
            reply_to: vec![recipient("Help", "help@example.com")],
            to_recipients: vec![recipient("Dana", OWN_MAIL)],
            ..MailMessage::default()
        };
        let (to, _) = reply_recipients(&message, MailReply::Reply, OWN_MAIL);
        assert_eq!(mails(&to), ["help@example.com"]);

        message.from = Some(recipient("Dana", OWN_MAIL));
        message.to_recipients = vec![recipient("Mara", "mara@example.com")];
        let (to, _) = reply_recipients(&message, MailReply::Reply, OWN_MAIL);
        assert_eq!(mails(&to), ["mara@example.com"]);
    }

    #[test]
    fn a_subject_gets_its_prefix_once() {
        assert_eq!(reply_subject("Plan", MailReply::Reply), "Re: Plan");
        assert_eq!(reply_subject("RE: Plan", MailReply::ReplyAll), "RE: Plan");
        assert_eq!(
            reply_subject("Re: Plan", MailReply::Forward),
            "Fw: Re: Plan"
        );
        assert_eq!(reply_subject("FWD: Plan", MailReply::Forward), "FWD: Plan");
    }
}
