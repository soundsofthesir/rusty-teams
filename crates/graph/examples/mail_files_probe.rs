//! Whether files can be put on a draft with the Teams web session: one request for a small file,
//! an upload session for a large one, a forward that keeps its files, then removal. Works on a
//! draft of its own without recipients, sends nothing and deletes the drafts at the end.

use graph::{Graph, MailContent, MailReply, Result};
use session::{DEFAULT_ENDPOINT, Method, Scope, Session};

const SUBJECT: &str = "Rusty Teams attachment test";
const SMALL: usize = 1024;
const LARGE: usize = 3 * 1024 * 1024 + 512 * 1024;
/// Just below the limit for one request.
const EDGE: usize = 3 * 1024 * 1024 - 1;

/// For good. The app has no such command: it moves mail to Deleted Items.
async fn delete(session: &Session, message_id: &str) -> Result<()> {
    let id = message_id
        .replace('/', "%2F")
        .replace('+', "%2B")
        .replace('=', "%3D");
    let url = format!("https://graph.microsoft.com/v1.0/me/messages/{id}");
    let scope = Scope::graph("Mail.ReadWrite");
    session.request(Method::Delete, &url, &scope, None).await?;
    Ok(())
}

async fn probe(graph: &Graph, draft: &str) -> Result<()> {
    for (name, size) in [
        ("small.bin", SMALL),
        ("edge.bin", EDGE),
        ("large.bin", LARGE),
    ] {
        let started = std::time::Instant::now();
        let added = graph
            .add_mail_file(draft, name, &vec![7; size], &|_| true)
            .await;
        println!(
            "{name}: {added:?} after {} ms",
            started.elapsed().as_millis()
        );
    }
    let stopped = graph
        .add_mail_file(draft, "stopped.bin", &vec![7; 2 * LARGE], &|percent| {
            percent < 30
        })
        .await;
    println!("stopped.bin: {stopped:?}");
    let files = graph.mail_files(draft).await?;
    for file in &files {
        println!(
            "listed: {} {} bytes, inline {}",
            file.name, file.size, file.is_inline
        );
    }
    if let Some(first) = files.first() {
        graph.remove_mail_file(draft, &first.id).await?;
        println!(
            "left after removal: {}",
            graph.mail_files(draft).await?.len()
        );
    }
    Ok(())
}

async fn probe_forward(graph: &Graph, session: &Session, draft: &str) -> Result<()> {
    let forward = graph.create_mail_reply(draft, MailReply::Forward).await?;
    let listed = graph.mail_files(&forward.id).await;
    delete(session, &forward.id).await?;
    for file in listed? {
        println!("in the forward: {} {} bytes", file.name, file.size);
    }
    Ok(())
}

/// A deleted draft can land in Deleted Items first.
async fn clear_deleted_items(graph: &Graph, session: &Session) -> Result<usize> {
    let deleted = graph.mail_messages("deleteditems", 50).await?;
    let ours: Vec<_> = deleted
        .iter()
        .filter(|mail| {
            mail.is_draft
                && mail.to_recipients.is_empty()
                && mail
                    .subject
                    .as_deref()
                    .is_some_and(|subject| subject.ends_with(SUBJECT))
        })
        .collect();
    for mail in &ours {
        delete(session, &mail.id).await?;
    }
    Ok(ours.len())
}

#[tokio::main]
async fn main() {
    let endpoint = std::env::var("CDP_ENDPOINT").unwrap_or_else(|_| DEFAULT_ENDPOINT.to_owned());
    let session = Session::connect(&endpoint).await.expect("browser");
    let graph = Graph::new(session.clone());
    let content = MailContent {
        subject: SUBJECT.to_owned(),
        ..MailContent::default()
    };
    let draft = graph.create_mail(&content).await.expect("a draft").id;
    if let Err(error) = probe(&graph, &draft).await {
        println!("stopped early: {error}");
    }
    if let Err(error) = probe_forward(&graph, &session, &draft).await {
        println!("forward: {error}");
    }
    println!("draft deleted: {:?}", delete(&session, &draft).await);
    println!(
        "cleared from Deleted Items: {:?}",
        clear_deleted_items(&graph, &session).await
    );
}
