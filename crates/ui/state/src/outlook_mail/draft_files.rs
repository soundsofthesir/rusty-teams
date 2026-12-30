//! The files of a draft. The mailbox has the last word: each change answers with what the draft
//! holds after it.

use app_base::ui_locale::tr;
use graph::{MailAttachment, UploadProgress};

use super::draft::{ComposeText, DraftMailbox, DraftPlace, Saved, save};
use crate::notice::short_error;

/// Without the pictures inside the text.
pub(super) async fn list(
    mailbox: &impl DraftMailbox,
    message_id: &str,
) -> graph::Result<Vec<MailAttachment>> {
    let files = mailbox.files(message_id).await?;
    Ok(files.into_iter().filter(|file| !file.is_inline).collect())
}

/// Whether both are the same files. A forward copies the files of its original under new ids.
pub(super) fn same(shown: &[MailAttachment], held: &[MailAttachment]) -> bool {
    let names = |files: &[MailAttachment]| {
        let mut names: Vec<String> = files.iter().map(|file| file.name.clone()).collect();
        names.sort();
        names
    };
    names(shown) == names(held)
}

/// `file` among the ones the draft holds. `None` when two could be meant.
fn find<'a>(held: &'a [MailAttachment], file: &MailAttachment) -> Option<&'a MailAttachment> {
    let named: Vec<_> = held.iter().filter(|held| held.name == file.name).collect();
    held.iter()
        .find(|held| held.id == file.id)
        .or_else(|| named.iter().copied().find(|held| held.size == file.size))
        .or_else(|| named.first().copied().filter(|_| named.len() == 1))
}

/// Saves `text` first, so that there is a draft to put files on. Answers its id.
async fn saved_draft(
    place: &mut DraftPlace,
    mailbox: &impl DraftMailbox,
    text: &ComposeText,
) -> Result<String, String> {
    match save(place, mailbox, text).await {
        Ok(Saved::InDrafts) => {}
        Ok(Saved::Sent | Saved::SentBefore) => return Err(tr("outlook.sent_before")),
        Err(error) => return Err(short_error(&error)),
    }
    let saved = place.saved.as_ref().map(|saved| saved.id.clone());
    saved.ok_or_else(|| tr("state.cancelled"))
}

/// `progress` answers `false` once the user does not want the file any more.
pub(super) async fn attach(
    place: &mut DraftPlace,
    mailbox: &impl DraftMailbox,
    text: &ComposeText,
    (name, bytes): (&str, &[u8]),
    progress: UploadProgress<'_>,
) -> Result<Vec<MailAttachment>, String> {
    let id = saved_draft(place, mailbox, text).await?;
    let before = list(mailbox, &id)
        .await
        .map_err(|error| short_error(&error))?;
    if !progress(0) {
        return Ok(before);
    }
    let added = mailbox.add_file(&id, name, bytes, progress).await;
    let after = list(mailbox, &id).await;
    let new = after.iter().flatten().find(|file| {
        let known = before.iter().any(|known| known.id == file.id);
        !known && file.name == name
    });
    let new = new.cloned();
    if !progress(100) {
        if let Some(new) = &new {
            mailbox
                .remove_file(&id, &new.id)
                .await
                .map_err(|error| short_error(&error))?;
        }
        return Ok(before);
    }
    match (added, after) {
        // The answer to the upload can get lost.
        (Err(_), Ok(after)) if new.is_some() => Ok(after),
        (Err(error), _) => Err(short_error(&error)),
        (Ok(()), Ok(after)) => Ok(after),
        (Ok(()), Err(_)) => {
            let added = MailAttachment {
                name: name.to_owned(),
                size: bytes.len() as u64,
                ..MailAttachment::default()
            };
            Ok(before.into_iter().chain([added]).collect())
        }
    }
}

pub(super) async fn detach(
    place: &mut DraftPlace,
    mailbox: &impl DraftMailbox,
    text: &ComposeText,
    file: &MailAttachment,
) -> Result<Vec<MailAttachment>, String> {
    let id = saved_draft(place, mailbox, text).await?;
    let held = list(mailbox, &id)
        .await
        .map_err(|error| short_error(&error))?;
    let Some(found) = find(&held, file).cloned() else {
        // Gone already, unless two files could be meant: then nothing is removed.
        return Ok(held);
    };
    match mailbox.remove_file(&id, &found.id).await {
        Err(error) if !error.is_not_found() => Err(short_error(&error)),
        _ => Ok(held
            .into_iter()
            .filter(|held| held.id != found.id)
            .collect()),
    }
}

#[cfg(test)]
mod tests {
    use graph::{MailAddress, MailReply};

    use super::super::draft::{DraftSource, SendFailure, send};
    use super::super::fake_mailbox::FakeMailbox;
    use super::*;

    fn text() -> ComposeText {
        ComposeText {
            to: vec![MailAddress {
                name: None,
                address: Some("mara@example.test".to_owned()),
            }],
            text: "hi".to_owned(),
            ..ComposeText::default()
        }
    }

    fn file(id: &str, name: &str, size: u64) -> MailAttachment {
        MailAttachment {
            id: id.to_owned(),
            name: name.to_owned(),
            size,
            ..MailAttachment::default()
        }
    }

    fn names(files: &[MailAttachment]) -> Vec<&str> {
        files.iter().map(|file| file.name.as_str()).collect()
    }

    fn new_mail() -> DraftPlace {
        DraftPlace::new(DraftSource::New)
    }

    async fn add(
        place: &mut DraftPlace,
        mailbox: &FakeMailbox,
        name: &str,
    ) -> Result<Vec<MailAttachment>, String> {
        attach(place, mailbox, &text(), (name, b"abc"), &|_| true).await
    }

    #[tokio::test]
    async fn the_first_file_makes_the_draft_and_goes_out_with_it() {
        let mailbox = FakeMailbox::default();
        let mut place = new_mail();
        add(&mut place, &mailbox, "plan.pdf").await.unwrap();
        let files = add(&mut place, &mailbox, "film.mov").await.unwrap();
        assert_eq!(names(&files), ["plan.pdf", "film.mov"]);
        assert_eq!(mailbox.created.get(), 1);
        send(&mut place, &mailbox, &text(), Some(&files))
            .await
            .unwrap();
        assert_eq!(mailbox.sent.borrow().len(), 1);
    }

    #[tokio::test]
    async fn a_file_whose_answer_got_lost_is_there() {
        for is_there in [true, false] {
            let mailbox = FakeMailbox::default();
            let mut place = new_mail();
            mailbox.add_fails.set(Some((0, is_there)));
            let files = add(&mut place, &mailbox, "plan.pdf").await;
            assert_eq!(files.is_ok(), is_there);
        }
    }

    #[tokio::test]
    async fn a_file_that_was_taken_back_during_the_upload_does_not_stay() {
        for stop_at in [0, 50, 100] {
            let mailbox = FakeMailbox::default();
            let mut place = new_mail();
            let files = attach(
                &mut place,
                &mailbox,
                &text(),
                ("plan.pdf", b"abc"),
                &|percent| percent < stop_at,
            )
            .await
            .unwrap();
            assert!(files.is_empty());
            assert!(mailbox.files("draft-1").await.unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn a_forward_loses_the_file_that_was_removed_before_it_was_saved() {
        let mailbox = FakeMailbox {
            forwarded: vec![file("", "plan.pdf", 10), file("", "film.mov", 20)],
            ..FakeMailbox::default()
        };
        let mut place = DraftPlace::new(DraftSource::Reply {
            message_id: "mail".to_owned(),
            reply: MailReply::Forward,
        });
        let original = file("of-the-original", "plan.pdf", 10);
        let files = detach(&mut place, &mailbox, &text(), &original)
            .await
            .unwrap();
        assert_eq!(names(&files), ["film.mov"]);
        let shown = [file("of-the-original-2", "film.mov", 20)];
        send(&mut place, &mailbox, &text(), Some(&shown))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn nothing_is_sent_while_the_draft_holds_other_files() {
        let mailbox = FakeMailbox::default();
        let mut place = new_mail();
        let files = add(&mut place, &mailbox, "plan.pdf").await.unwrap();
        // Deleted elsewhere: the next save makes a new draft, which has no files.
        mailbox.take("draft-1").unwrap();
        assert_eq!(
            send(&mut place, &mailbox, &text(), Some(&files)).await,
            Err(SendFailure::OtherFiles(Vec::new()))
        );
        assert!(mailbox.sent.borrow().is_empty());
        send(&mut place, &mailbox, &text(), Some(&[]))
            .await
            .unwrap();
        assert_eq!(mailbox.sent.borrow().len(), 1);
    }

    #[tokio::test]
    async fn a_mail_that_went_out_takes_no_more_files() {
        let mailbox = FakeMailbox::default();
        let mut place = new_mail();
        send(&mut place, &mailbox, &text(), None).await.unwrap();
        assert!(add(&mut place, &mailbox, "plan.pdf").await.is_err());
        assert!(mailbox.drafts.borrow().is_empty());
    }

    #[test]
    fn a_file_is_found_by_id_then_by_name_and_size() {
        let held = [
            file("a", "plan.pdf", 10),
            file("b", "plan.pdf", 20),
            file("c", "film.mov", 30),
        ];
        let found = |id: &str, name: &str, size| {
            find(&held, &file(id, name, size)).map(|file| file.id.as_str())
        };
        assert_eq!(found("b", "plan.pdf", 10), Some("b"));
        assert_eq!(found("x", "plan.pdf", 20), Some("b"));
        assert_eq!(found("x", "film.mov", 31), Some("c"));
        assert_eq!(found("x", "plan.pdf", 30), None);
        assert_eq!(found("x", "other.txt", 10), None);
    }

    #[tokio::test]
    async fn pictures_in_the_text_are_not_listed() {
        let mailbox = FakeMailbox::default();
        let mut place = new_mail();
        add(&mut place, &mailbox, "plan.pdf").await.unwrap();
        let picture = MailAttachment {
            is_inline: true,
            ..file("p", "logo.png", 5)
        };
        mailbox
            .files
            .borrow_mut()
            .get_mut("draft-1")
            .unwrap()
            .push(picture);
        let files = list(&mailbox, "draft-1").await.unwrap();
        assert_eq!(names(&files), ["plan.pdf"]);
    }
}
