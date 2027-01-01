---
status: proposed
date: 2026-12-15
superseded-by:
---

# ADR 0153: Outlook mail is a native Graph tab

## Context

People who live in Teams also need their mailbox. The left rail has Activity,
Chat, Teams, Calendar and Calls, and the Calendar already reads the Outlook
mailbox. An Outlook tab could embed Outlook on the web in a webview, scrape the
OWA service, or read mail natively through Graph. The app has no cross-platform
embedded webview for arbitrary sites, OWA uses its own MSAL client id and
`service.svc` framing, and `GUARDRAILS.md` prefers Microsoft Graph where it can
serve the same data.

## Decision

Add a native Outlook mail tab next to Calendar. It reads folders,
message lists and message bodies through Microsoft Graph `Mail.Read` using the
existing Teams web session, which already grants `Mail.Read` and
`Mail.ReadWrite`. It is a work org surface, hidden for guest orgs and the
personal path. `Open in Outlook` opens the message's `webLink` in
the external browser for what the tab cannot do.

The tab deletes, archives, moves, flags and marks mail as read through
`Mail.ReadWrite`. Delete moves the mail to Deleted Items, so it can be undone;
the tab never deletes for good. A change shows at once and goes back when Graph
refuses it.

The tab writes mail in a compose pane: new mail, Reply, Reply all, Forward and
the mails in Drafts. Graph keeps the draft (`POST /me/messages`, `createReply`,
`createReplyAll`, `createForward`, then `PATCH`) from the first pause in typing,
as Outlook does. Discard moves it to Deleted Items.

The Teams session's Graph token has no `Mail.Send`, but its token for
`https://outlook.office.com` does
(`crates/graph/examples/mail_scope_probe.rs` checks both). So one request leaves
Graph: `POST outlook.office.com/api/v2.0/me/messages/{id}/send` for a draft that
Graph made (`crates/chatsvc/src/outlook_mail.rs`). Both services use the same
ids. A second sign-in with an own app registration would reach `Mail.Send` in
Graph, but many organizations only allow that after an admin approves the app.

A mail goes out at most once. Every attempt sends the same draft, and a sent
draft is gone, so a repeated request finds nothing. Once a send was tried, a
missing draft counts as sent and is never created again. When an answer is lost,
the app asks Graph whether the draft is still there before it says "Sent" or
"Not sent".

Files go on the draft in Graph (`/me/messages/{id}/attachments`). A file under
3 MB goes up in one request, a larger one, up to 150 MB, in parts through an
upload session. The session's signed address is on `outlook.office.com` and gets
no token. Uploads wait in the same queue as every other change to the mailbox.
Send is off until every file is on the draft. Before a send the app lists the
draft's files: when they are not the ones in the pane, nothing goes out and the
pane shows what the draft holds.

Graph announces new mail only to a public web address, which a desktop app does
not have. So the tab reads the open folder and the folder counts again every 30
seconds while it is open, and when the user comes back to the tab or the window.
An answer that is older than a change by the user is dropped. The message list
has a button that loads everything again.

The tab copies the layout, sizes and colours of Outlook on the web instead of
the app theme (`outlook_view/skin.rs`), in dark and light. High contrast keeps
the app's palette. The command bar holds only commands that work.

## Consequences

- Graph does not expose favourite folders, so Favourites shows Outlook's
  defaults: Inbox, Sent Items and Deleted Items.
- The app's colour schemes do not change this tab.
- No extra sign-in, hidden Outlook tab or OWA service requests are needed.
- The mailbox is readable natively on all desktop platforms, with demo data.
- The link that opens a draft for editing
  (`outlook.office.com/mail/deeplink/compose/{ItemID}`) comes from Microsoft
  staff in forum answers, not from the Graph documentation. It can change.
- Opening a mail marks it as read once it shows, also when deleting or archiving
  opens the next one. `Mark as unread` on the open mail stands until it is opened
  again.
- A mail whose sender asked for a read receipt stays unread until the user marks
  it. The Graph documentation does not say whether `PATCH isRead` sends the
  receipt, and `GUARDRAILS.md` lets nothing be sent automatically.
- Microsoft retired the Outlook REST API v2.0 and can switch it off. The pane
  then says "Not sent" and keeps the draft, and `Open in Outlook` still opens it
  on the web, where it can be sent.
- The pane edits plain text. A draft with formatting, pictures or links opens
  for reading, with `Open in Outlook` to edit it, so nothing in it is lost.
- Mail from the tab has no signature: Outlook on the web adds it in its own
  editor, and the Teams session cannot read it.
- The check for new mail pauses while a file uploads, and the changes made
  meanwhile wait for it.
- The organization sets the largest mail it accepts, 35 MB by default in Exchange
  Online. Graph takes a larger file, and the send is then refused.
- Received attachments are listed under the recipients and saved into Downloads
  with a click (`/attachments/{id}/$value`), then shown in their folder, as
  files in chats are. An attached mail is saved as `.eml`. A cloud file link has
  no contents in Graph, so it opens the mail in Outlook on the web. Pictures
  inside the text are not listed, as in Outlook, and the plain text does not
  show them.
- The open folder shows as selected in Favourites or in the folder list,
  wherever the user chose it, as in Outlook on the web.
- Only work orgs see the tab; guest orgs keep no Outlook tab as before.
- Ctrl+1 to Ctrl+9 count the tabs of Teams and the pinned apps, as in Teams. Outlook is not
  counted and has the next free key, Ctrl+7 without pinned apps. With nine or more tabs and
  apps in the bar it has none.
- With several accounts in one window ([ADR 0133](0133-several-accounts-in-one-window.md))
  each account has its own Outlook tab and mailbox.
- New mail in the Inbox brings a notification, as new chat messages do, also while
  another tab is open (`outlook_mail/new_mail.rs`). The ten newest Inbox mails are read
  every 30 seconds from the start of the app. Unread mail that came in since the last
  check notifies once; mail from before the start, mail read elsewhere and mail moved
  back into the Inbox do not. It follows the app's notification settings: Do not
  disturb, quiet times, paused notifications, banners and sound, and the message preview
  setting, which hides the subject. One toast collects the new mail of an account and
  opens the newest one in the Inbox, switching the window to that account first. It stays
  quiet while the Outlook tab of the account is in front. Mail in other folders, such as one an Outlook rule sorts into, does
  not notify.
