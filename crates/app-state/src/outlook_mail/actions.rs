//! Commands that change the mailbox. The list changes at once and goes back when Graph refuses.

use std::sync::Arc;

use app_base::ui_locale::{tr, tr_with};
use gpui_kit::Context;
use graph::Graph;

use super::set_field;
use super::writes::Field;
use crate::app_state::{AppEvent, AppState};
use crate::backend::Engine;
use crate::notice::{NoticeAction, short_error};

/// Where a mail goes: to the mailbox, or in demo mode nowhere.
pub(super) enum Writer {
    Mailbox(Arc<Engine>),
    Demo,
}

/// A write stopped before it had an answer.
pub(super) struct Cancelled;

impl From<Cancelled> for String {
    fn from(_: Cancelled) -> Self {
        tr("state.cancelled")
    }
}

fn graph_of(engine: &Engine) -> Graph {
    Graph::new(engine.remote().session().clone())
}

impl AppState {
    pub fn set_outlook_read(&mut self, message_id: &str, read: bool, cx: &mut Context<Self>) {
        if self.outlook.selected_message_id.as_deref() == Some(message_id) {
            // The mail may still be loading. What the user says now stands when it shows.
            self.outlook.read_once_shown = false;
        }
        self.edit_outlook_message(message_id, Field::Read, read, cx);
    }

    pub(super) fn read_open_outlook_message(&mut self, cx: &mut Context<Self>) {
        // Checked here because a command would say that the mailbox is read-only.
        if let Some(message_id) = self.outlook.take_read_by_opening()
            && !self.mode.read_only
        {
            self.edit_outlook_message(&message_id, Field::Read, true, cx);
        }
    }

    pub fn set_outlook_flagged(&mut self, message_id: &str, flagged: bool, cx: &mut Context<Self>) {
        self.edit_outlook_message(message_id, Field::Flagged, flagged, cx);
    }

    fn edit_outlook_message(
        &mut self,
        message_id: &str,
        field: Field,
        value: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(writer) = self.outlook_writer(cx) else {
            return;
        };
        if !self.outlook.change(message_id, field, value) {
            return;
        }
        self.outlook_changed(cx);
        let id = message_id.to_owned();
        let Writer::Mailbox(engine) = writer else {
            self.outlook.demo_mailbox().edit(&id, |message| {
                set_field(message, field, value);
            });
            return;
        };
        self.outlook.begin_edit(&id, field, value);
        let sent_id = id.clone();
        self.run_mail_write(
            tr(match (field, value) {
                (Field::Read, true) => "outlook.mark_read",
                (Field::Read, false) => "outlook.mark_unread",
                (Field::Flagged, true) => "outlook.flag",
                (Field::Flagged, false) => "outlook.clear_flag",
            }),
            async move {
                let graph = graph_of(&engine);
                match field {
                    Field::Read => graph.set_mail_read(&sent_id, value).await,
                    Field::Flagged => graph.set_mail_flagged(&sent_id, value).await,
                }
            },
            move |state, done, _| {
                state.outlook.end_edit(&id, field, value, done.is_some());
            },
            cx,
        );
    }

    pub fn delete_outlook_message(&mut self, message_id: &str, cx: &mut Context<Self>) {
        if let Some(folder_id) = self.outlook.default_folders.deleted.clone() {
            self.move_outlook_message(message_id, &folder_id, cx);
        }
    }

    pub fn archive_outlook_message(&mut self, message_id: &str, cx: &mut Context<Self>) {
        if let Some(folder_id) = self.outlook.default_folders.archive.clone() {
            self.move_outlook_message(message_id, &folder_id, cx);
        }
    }

    pub fn move_outlook_message(
        &mut self,
        message_id: &str,
        folder_id: &str,
        cx: &mut Context<Self>,
    ) {
        if self.outlook.folder_of(message_id).as_deref() == Some(folder_id) {
            return;
        }
        let Some(writer) = self.outlook_writer(cx) else {
            return;
        };
        self.leave_outlook_compose_of(message_id, cx);
        let was_open = self.outlook.selected_message_id.as_deref() == Some(message_id);
        let Some(taken) = self.outlook.take_message(message_id, folder_id) else {
            return;
        };
        if was_open {
            match taken.next.clone() {
                Some(next) => self.select_outlook_message(&next, cx),
                None => self.clear_outlook_message(cx),
            }
        }
        self.outlook_changed(cx);
        let (id, folder_id) = (message_id.to_owned(), folder_id.to_owned());
        match writer {
            Writer::Demo => {
                // Demo ids survive a move, so the mail may come back under the same one.
                self.outlook.moved_away.remove(&id);
                self.outlook.demo_mailbox().move_to(&id, &folder_id);
                self.confirm_outlook_move(Some(id), taken.from, &folder_id, cx);
            }
            Writer::Mailbox(engine) => {
                let destination = folder_id.clone();
                self.run_mail_write(
                    tr("outlook.move"),
                    async move { graph_of(&engine).move_mail(&id, &destination).await },
                    move |state, moved, cx| match moved {
                        Some(new_id) => {
                            if state.outlook.search.is_none()
                                && state.outlook.selected_folder_id.as_ref() == Some(&folder_id)
                            {
                                state.load_outlook_messages(cx);
                            }
                            state.confirm_outlook_move(new_id, taken.from, &folder_id, cx);
                        }
                        None => state.outlook.put_back(taken),
                    },
                    cx,
                );
            }
        }
    }

    /// `message_id` is the mail's id in its new folder. Without one there is nothing to undo with.
    fn confirm_outlook_move(
        &mut self,
        message_id: Option<String>,
        from: String,
        to: &str,
        cx: &mut Context<Self>,
    ) {
        let folder = self
            .outlook
            .folder(to)
            .map(|folder| folder.name().to_owned())
            .unwrap_or_default();
        let undo = message_id.map(|message_id| {
            NoticeAction::new(&tr("state.label.undo"), move |state, cx| {
                state.undo_outlook_move(&message_id, &from, cx);
            })
        });
        self.raise_notice(tr_with("outlook.moved", &[("folder", &folder)]), undo, cx);
    }

    fn undo_outlook_move(&mut self, message_id: &str, folder_id: &str, cx: &mut Context<Self>) {
        let Some(writer) = self.outlook_writer(cx) else {
            return;
        };
        let (id, folder_id) = (message_id.to_owned(), folder_id.to_owned());
        match writer {
            Writer::Demo => {
                self.outlook.demo_mailbox().move_to(&id, &folder_id);
                self.refresh_outlook_mail(cx);
            }
            Writer::Mailbox(engine) => self.run_mail_write(
                tr("state.label.undo"),
                async move { graph_of(&engine).move_mail(&id, &folder_id).await },
                |state, moved, cx| {
                    let Some(new_id) = moved else {
                        return;
                    };
                    if let Some(new_id) = new_id {
                        state.outlook.moved_away.remove(&new_id);
                    }
                    state.refresh_outlook_mail(cx);
                },
                cx,
            ),
        }
    }

    pub(super) fn outlook_writer(&mut self, cx: &mut Context<Self>) -> Option<Writer> {
        if !self.outlook_available() {
            return None;
        }
        if self.mode.read_only {
            self.raise_notice(tr("outlook.read_only"), None, cx);
            return None;
        }
        match self.engine.clone() {
            Some(engine) => Some(Writer::Mailbox(engine)),
            None => self.mode.demo.then_some(Writer::Demo),
        }
    }

    pub(super) fn outlook_changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(AppEvent::Outlook);
        cx.notify();
    }

    /// `finish` gets `None` when the call failed; the notice about it is raised here.
    fn run_mail_write<T: Send + 'static>(
        &mut self,
        label: String,
        call: impl Future<Output = graph::Result<T>> + Send + 'static,
        finish: impl FnOnce(&mut Self, Option<T>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.queue_mail_write(
            async move { call.await.map_err(|error| short_error(&error)) },
            move |state, result: Result<T, String>, cx| match result {
                Ok(value) => finish(state, Some(value), cx),
                Err(reason) => {
                    finish(state, None, cx);
                    state.raise_notice(
                        tr_with(
                            "state.action_failed",
                            &[("label", &label), ("reason", &reason)],
                        ),
                        None,
                        cx,
                    );
                }
            },
            cx,
        );
    }

    /// Runs `call` after the writes before it, then `finish` with its answer.
    pub(super) fn queue_mail_write<T: Send + 'static, E: From<Cancelled> + Send + 'static>(
        &mut self,
        call: impl Future<Output = Result<T, E>> + Send + 'static,
        finish: impl FnOnce(&mut Self, Result<T, E>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let mut turn = self.outlook.writes.queue();
        let receiver = crate::runtime::spawn(async move {
            turn.wait().await;
            call.await
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await.unwrap_or_else(|_| Err(E::from(Cancelled)));
            this.update(cx, |state, cx| {
                let recount = state.outlook.writes.finish(result.is_err());
                finish(state, result, cx);
                if recount {
                    state.refresh_outlook_counts(cx);
                }
                state.outlook_changed(cx);
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use gpui_kit::{AppContext as _, Entity, TestAppContext};
    use graph::MailReply;

    use crate::app_state::{AppState, Mode};

    fn demo_app(read_only: bool, cx: &mut TestAppContext) -> Entity<AppState> {
        cx.update(gpui_kit::init);
        let store = Arc::new(store::Store::open_in_memory().unwrap());
        let app = cx.update(|cx| {
            cx.new(|_| {
                AppState::new(
                    store,
                    Mode {
                        demo: true,
                        read_only,
                        ..Default::default()
                    },
                )
            })
        });
        cx.update(|cx| app.update(cx, |state, cx| state.open_outlook_mail(cx)));
        app
    }

    fn unread_and_total(state: &AppState, folder_id: &str) -> (u32, u32) {
        let folder = state.outlook.folder(folder_id).unwrap();
        (folder.unread_item_count, folder.total_item_count)
    }

    #[gpui_kit::test]
    fn deleting_opens_the_next_mail_and_undo_brings_it_back(cx: &mut TestAppContext) {
        let app = demo_app(false, cx);
        cx.update(|cx| {
            app.update(cx, |state, cx| {
                state.select_outlook_message("demo-mail-1", cx);
                state.delete_outlook_message("demo-mail-1", cx);
                assert_eq!(
                    state.outlook.selected_message_id.as_deref(),
                    Some("demo-mail-2")
                );
                assert_eq!(unread_and_total(state, "demo-inbox"), (0, 3));
                assert_eq!(unread_and_total(state, "demo-deleted"), (0, 1));

                state.refresh_outlook_mail(cx);
                assert_eq!(state.outlook.messages.len(), 3);

                state.run_notice_action(cx);
                assert_eq!(state.outlook.messages[0].id, "demo-mail-1");
                assert_eq!(unread_and_total(state, "demo-inbox"), (0, 4));
                assert_eq!(unread_and_total(state, "demo-deleted"), (0, 0));
            })
        });
    }

    #[gpui_kit::test]
    fn archiving_and_moving_put_the_mail_into_the_folder(cx: &mut TestAppContext) {
        let app = demo_app(false, cx);
        cx.update(|cx| {
            app.update(cx, |state, cx| {
                state.archive_outlook_message("demo-mail-3", cx);
                state.move_outlook_message("demo-mail-4", "demo-junk", cx);
                assert!(state.outlook.selected_message_id.is_none());
                state.select_outlook_folder("demo-archive", cx);
                assert_eq!(state.outlook.messages[0].id, "demo-mail-3");
                state.select_outlook_folder("demo-junk", cx);
                assert_eq!(state.outlook.messages[0].id, "demo-mail-4");
            })
        });
    }

    #[gpui_kit::test]
    fn read_state_and_flag_survive_a_refresh(cx: &mut TestAppContext) {
        let app = demo_app(false, cx);
        cx.update(|cx| {
            app.update(cx, |state, cx| {
                state.set_outlook_read("demo-mail-1", true, cx);
                state.set_outlook_flagged("demo-mail-1", true, cx);
                state.refresh_outlook_mail(cx);
                let mail = &state.outlook.messages[0];
                assert!(mail.is_read && mail.is_flagged());
                assert_eq!(unread_and_total(state, "demo-inbox"), (1, 4));
            })
        });
    }

    #[gpui_kit::test]
    fn opening_a_mail_reads_it_until_the_user_says_otherwise(cx: &mut TestAppContext) {
        let app = demo_app(false, cx);
        cx.update(|cx| {
            app.update(cx, |state, cx| {
                state.select_outlook_message("demo-mail-1", cx);
                assert!(state.outlook.messages[0].is_read);
                assert!(state.outlook.open_message.as_ref().unwrap().is_read);
                assert!(!state.outlook.messages[1].is_read);
                assert_eq!(unread_and_total(state, "demo-inbox"), (1, 4));

                state.set_outlook_read("demo-mail-1", false, cx);
                state.select_outlook_message("demo-mail-1", cx);
                state.refresh_outlook_mail(cx);
                assert!(!state.outlook.messages[0].is_read);
                assert!(!state.outlook.open_message.as_ref().unwrap().is_read);
                assert_eq!(unread_and_total(state, "demo-inbox"), (2, 4));

                state.select_outlook_message("demo-mail-3", cx);
                assert_eq!(unread_and_total(state, "demo-inbox"), (2, 4));
                state.select_outlook_message("demo-mail-1", cx);
                assert!(state.outlook.messages[0].is_read);
                assert!(state.notice.is_none());
            })
        });
    }

    #[gpui_kit::test]
    fn a_mail_that_wants_a_read_receipt_waits_for_the_command(cx: &mut TestAppContext) {
        let app = demo_app(false, cx);
        cx.update(|cx| {
            app.update(cx, |state, cx| {
                state.outlook.messages[0].is_read_receipt_requested = Some(true);
                state.select_outlook_message("demo-mail-1", cx);
                assert!(!state.outlook.messages[0].is_read);
                state.set_outlook_read("demo-mail-1", true, cx);
                assert!(state.outlook.messages[0].is_read);
            })
        });
    }

    #[gpui_kit::test]
    fn a_read_state_set_while_the_mail_loads_stands(cx: &mut TestAppContext) {
        let app = demo_app(false, cx);
        cx.update(|cx| {
            app.update(cx, |state, cx| {
                // As a mailbox leaves it until the mail has loaded.
                state.outlook.selected_message_id = Some("demo-mail-1".to_owned());
                state.outlook.read_once_shown = true;
                state.set_outlook_read("demo-mail-1", true, cx);
                state.set_outlook_read("demo-mail-1", false, cx);
                state.outlook.open_message = Some(state.outlook.messages[0].clone());
                state.read_open_outlook_message(cx);
                assert!(!state.outlook.messages[0].is_read);
                assert_eq!(unread_and_total(state, "demo-inbox"), (2, 4));
            })
        });
    }

    #[gpui_kit::test]
    fn a_mail_that_loads_behind_another_tab_is_read_when_the_user_is_back(cx: &mut TestAppContext) {
        let app = demo_app(false, cx);
        cx.update(|cx| {
            app.update(cx, |state, cx| {
                state.close_outlook_mail();
                state.select_outlook_message("demo-mail-1", cx);
                assert!(!state.outlook.messages[0].is_read);
                state.open_outlook_mail(cx);
                assert!(state.outlook.messages[0].is_read);
            })
        });
    }

    #[gpui_kit::test]
    fn opening_a_mail_in_read_only_mode_neither_reads_it_nor_complains(cx: &mut TestAppContext) {
        let app = demo_app(true, cx);
        cx.update(|cx| {
            app.update(cx, |state, cx| {
                state.select_outlook_message("demo-mail-1", cx);
                assert!(state.outlook.open_message.is_some());
                assert!(!state.outlook.messages[0].is_read);
                assert!(state.notice.is_none());
            })
        });
    }

    #[gpui_kit::test]
    fn read_only_mode_changes_nothing(cx: &mut TestAppContext) {
        let app = demo_app(true, cx);
        cx.update(|cx| {
            app.update(cx, |state, cx| {
                state.delete_outlook_message("demo-mail-1", cx);
                state.set_outlook_read("demo-mail-1", true, cx);
                state.set_outlook_flagged("demo-mail-1", true, cx);
                state.reply_to_outlook_message("demo-mail-1", MailReply::Forward, cx);
                state.compose_outlook_mail(cx);
                assert!(state.outlook.compose.is_none());
                assert!(state.notice.is_some());
                let mail = &state.outlook.messages[0];
                assert_eq!(mail.id, "demo-mail-1");
                assert!(!mail.is_read && !mail.is_flagged());
                assert_eq!(unread_and_total(state, "demo-drafts"), (0, 1));
            })
        });
    }
}
