//! The changes that are on their way to Graph, so that the tab ends up showing what was saved.

use std::collections::HashMap;

use tokio::sync::oneshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Field {
    Read,
    Flagged,
}

/// A read state or flag with at least one unanswered write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Edit {
    /// The folder whose counts changed with it.
    pub folder_id: String,
    pub saved: bool,
    pub shown: bool,
    in_flight: usize,
}

#[derive(Debug, Default)]
pub(super) struct Writes {
    /// Closes when the newest write is done.
    last: Option<oneshot::Receiver<()>>,
    in_flight: usize,
    finished: u64,
    counts_doubtful: bool,
    edits: HashMap<(String, Field), Edit>,
}

/// A write's place in the queue. Dropping it lets the next write go.
pub(super) struct Turn {
    previous: Option<oneshot::Receiver<()>>,
    _done: oneshot::Sender<()>,
}

impl Turn {
    pub(super) async fn wait(&mut self) {
        if let Some(previous) = self.previous.take() {
            // The sender never sends: an error means that the previous write is done.
            let _ = previous.await;
        }
    }
}

impl Writes {
    /// Graph gets the changes in the order the user made them.
    pub(super) fn queue(&mut self) -> Turn {
        let (done, finished) = oneshot::channel();
        self.in_flight += 1;
        Turn {
            previous: self.last.replace(finished),
            _done: done,
        }
    }

    /// Returns whether the folder counts must be read again.
    pub(super) fn finish(&mut self, failed: bool) -> bool {
        self.in_flight = self.in_flight.saturating_sub(1);
        self.finished += 1;
        self.counts_doubtful |= failed;
        self.in_flight == 0 && std::mem::take(&mut self.counts_doubtful)
    }

    /// To compare with later: see [`Writes::outdated`].
    pub(super) fn mark(&self) -> u64 {
        self.finished
    }

    /// Whether an answer asked for at `mark` may miss a write that is done by now.
    pub(super) fn outdated(&self, mark: u64) -> bool {
        self.in_flight == 0 && self.finished != mark
    }

    /// Counts that arrive during a write are read again after it.
    pub(super) fn note_counts(&mut self) {
        self.counts_doubtful |= self.in_flight > 0;
    }

    pub(super) fn busy(&self) -> bool {
        self.in_flight > 0
    }

    pub(super) fn begin_edit(
        &mut self,
        message_id: &str,
        field: Field,
        folder_id: &str,
        value: bool,
    ) {
        let edit = self
            .edits
            .entry((message_id.to_owned(), field))
            .or_insert_with(|| Edit {
                folder_id: folder_id.to_owned(),
                saved: !value,
                shown: value,
                in_flight: 0,
            });
        edit.shown = value;
        edit.in_flight += 1;
    }

    /// The edit once its last write is answered.
    pub(super) fn end_edit(
        &mut self,
        message_id: &str,
        field: Field,
        value: bool,
        saved: bool,
    ) -> Option<Edit> {
        let key = (message_id.to_owned(), field);
        let edit = self.edits.get_mut(&key)?;
        edit.in_flight -= 1;
        if saved {
            edit.saved = value;
        }
        (edit.in_flight == 0)
            .then(|| self.edits.remove(&key))
            .flatten()
    }

    pub(super) fn shown_edits(&self) -> Vec<(String, Field, bool)> {
        self.edits
            .iter()
            .map(|((message_id, field), edit)| (message_id.clone(), *field, edit.shown))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::{Field, Writes};

    #[tokio::test]
    async fn writes_go_in_the_order_they_were_queued() {
        let mut writes = Writes::default();
        let order = Arc::new(Mutex::new(Vec::new()));
        let turns: Vec<_> = (0..3).map(|index| (index, writes.queue())).collect();
        let tasks: Vec<_> = turns
            .into_iter()
            .rev()
            .map(|(index, mut turn)| {
                let order = order.clone();
                tokio::spawn(async move {
                    turn.wait().await;
                    order.lock().unwrap().push(index);
                })
            })
            .collect();
        for task in tasks {
            task.await.unwrap();
        }
        assert_eq!(*order.lock().unwrap(), [0, 1, 2]);
    }

    #[test]
    fn an_edit_settles_on_the_last_value_that_was_saved() {
        let mut writes = Writes::default();
        writes.begin_edit("a", Field::Read, "inbox", true);
        writes.begin_edit("a", Field::Read, "inbox", false);
        assert_eq!(writes.end_edit("a", Field::Read, true, true), None);
        let edit = writes.end_edit("a", Field::Read, false, false).unwrap();
        assert!(edit.saved);
        assert!(!edit.shown);

        writes.begin_edit("a", Field::Read, "inbox", true);
        writes.begin_edit("a", Field::Read, "inbox", false);
        writes.end_edit("a", Field::Read, true, false);
        let edit = writes.end_edit("a", Field::Read, false, false).unwrap();
        assert!(!edit.saved && !edit.shown);
    }

    #[test]
    fn counts_are_read_again_after_a_failure_or_an_overlap() {
        let mut writes = Writes::default();
        let _first = writes.queue();
        assert!(!writes.finish(false));
        let _second = writes.queue();
        assert!(writes.finish(true));

        let mark = writes.mark();
        let _third = writes.queue();
        writes.note_counts();
        assert!(!writes.outdated(mark));
        assert!(writes.finish(false));
        assert!(writes.outdated(mark));
        assert!(!writes.outdated(writes.mark()));
    }
}
