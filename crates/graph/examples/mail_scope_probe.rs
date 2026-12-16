//! Which mail permissions the Teams web session has in Graph and in Outlook's own service. Only
//! reads the Inbox's folder id, once per permission, and prints whether a token was granted: no
//! mail, address or token is printed.

use session::{DEFAULT_ENDPOINT, Method, Scope, Session};

const GRAPH: &str = "https://graph.microsoft.com";
const GRAPH_INBOX: &str = "https://graph.microsoft.com/v1.0/me/mailFolders/inbox?$select=id";
const OUTLOOK: &str = "https://outlook.office.com";
const OUTLOOK_INBOX: &str = "https://outlook.office.com/api/v2.0/me/mailFolders/inbox?$select=Id";

#[tokio::main]
async fn main() {
    let endpoint = std::env::var("CDP_ENDPOINT").unwrap_or_else(|_| DEFAULT_ENDPOINT.to_owned());
    let session = Session::connect(&endpoint).await.expect("browser");
    for (service, inbox) in [(GRAPH, GRAPH_INBOX), (OUTLOOK, OUTLOOK_INBOX)] {
        for name in ["Mail.Read", "Mail.ReadWrite", "Mail.Send"] {
            match session
                .request(Method::Get, inbox, &Scope::new(service, name), None)
                .await
            {
                Ok(answer) => println!("{service} {name}: granted (HTTP {})", answer.status),
                Err(error) => println!(
                    "{service} {name}: {}",
                    error.to_string().chars().take(240).collect::<String>()
                ),
            }
        }
    }
}
