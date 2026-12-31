// SPDX-License-Identifier: GPL-3.0-only

//! Changes to messages. They show in the list at once, and roll back if the
//! server refuses.
//!
//! A move waits [`UNDO_TIME`] before the server is told, so undoing it only
//! means forgetting it. Moving it back later would be harder: a moved
//! message gets a new ID, so it would have to be found again first.

use super::{Folder, Mail, MailId, Mailbox, Message, remote};
use crate::features::accounts::Accounts;
use cosmic::Task;
use std::time::Duration;

/// How long a move can be undone.
const UNDO_TIME: Duration = Duration::from_secs(6);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Move(Folder),
    DeletePermanently,
    Seen(bool),
    Flagged(bool),
}

impl Change {
    pub fn removes_message(self) -> bool {
        matches!(self, Self::Move(_) | Self::DeletePermanently)
    }

    pub(super) fn affects(self, mail: &Mail) -> bool {
        match self {
            Self::Move(_) | Self::DeletePermanently => true,
            Self::Seen(seen) => mail.unread == seen,
            Self::Flagged(flagged) => mail.flagged != flagged,
        }
    }

    pub(super) fn apply(self, messages: &mut Vec<Mail>, id: &MailId) {
        let Some(index) = messages.iter().position(|mail| mail.id == *id) else {
            return;
        };
        match self {
            Self::Move(_) | Self::DeletePermanently => {
                messages.remove(index);
            }
            Self::Seen(seen) => messages[index].unread = !seen,
            Self::Flagged(flagged) => messages[index].flagged = flagged,
        }
    }
}

pub(super) struct PendingChange {
    pub(super) folder: Folder,
    original: Mail,
    change: Change,
    queued: Vec<Change>,
    was_selected: bool,
}

impl PendingChange {
    pub(super) fn apply(&self, messages: &mut Vec<Mail>) {
        if let Some(mail) = messages.iter_mut().find(|mail| mail.id == self.original.id) {
            mail.unread = self.original.unread;
            mail.flagged = self.original.flagged;
        }
        for change in std::iter::once(self.change).chain(self.queued.iter().copied()) {
            change.apply(messages, &self.original.id);
        }
    }
}

/// The latest move, while it can still be undone.
pub(super) struct HeldMove {
    batch: u64,
    destination: Folder,
    ids: Vec<MailId>,
}

/// A change to send to the server, and the folder it was made in.
type Request = (Folder, MailId, Change);

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ChangeStart {
    Send,
    Queued,
    Unavailable,
}

#[derive(Default)]
pub(super) struct ChangeCompletion {
    pub restored_selection: bool,
    pub next: Option<Change>,
}

impl PendingChange {
    pub(super) fn removes_selection(&self, folder: Folder) -> bool {
        self.folder == folder
            && self.was_selected
            && (self.change.removes_message()
                || self.queued.iter().any(|change| change.removes_message()))
    }
}

pub struct ActionOutcome {
    pub task: Task<Message>,
    pub error: Option<remote::Error>,
    pub reload_reader: bool,
}

impl Mailbox {
    pub(super) fn begin_change(&mut self, id: &MailId, change: Change) -> ChangeStart {
        let Some(index) = self.message_index(id) else {
            return ChangeStart::Unavailable;
        };
        let original = &self.contents.messages[index];
        if !change.affects(original) {
            return ChangeStart::Unavailable;
        }
        let previous = self
            .pending_changes
            .iter_mut()
            .find(|pending| pending.original.id == *id);
        let was_selected = self.selected == Some(index);
        let moving = change.removes_message();
        let start = if let Some(pending) = previous {
            pending
                .queued
                .retain(|queued| std::mem::discriminant(queued) != std::mem::discriminant(&change));
            pending.queued.push(change);
            if moving {
                pending.was_selected = was_selected;
            }
            ChangeStart::Queued
        } else {
            self.pending_changes.push(PendingChange {
                folder: self.folder(),
                original: original.clone(),
                change,
                queued: Vec::new(),
                was_selected: moving && was_selected,
            });
            ChangeStart::Send
        };

        change.apply(&mut self.contents.messages, id);
        if moving {
            self.invalidate_threads();
            self.selected = self
                .selected
                .and_then(|selection| match selection.cmp(&index) {
                    std::cmp::Ordering::Less => Some(selection),
                    std::cmp::Ordering::Equal => None,
                    std::cmp::Ordering::Greater => Some(selection - 1),
                });
        }
        start
    }

    pub(super) fn finish_change(&mut self, id: &MailId, succeeded: bool) -> ChangeCompletion {
        let Some(index) = self
            .pending_changes
            .iter()
            .position(|pending| pending.original.id == *id)
        else {
            return ChangeCompletion::default();
        };
        let mut pending = self.pending_changes.remove(index);
        let move_failed = pending.change.removes_message() && !succeeded;
        if succeeded {
            match pending.change {
                Change::Seen(seen) => pending.original.unread = !seen,
                Change::Flagged(flagged) => pending.original.flagged = flagged,
                Change::Move(_) | Change::DeletePermanently => return ChangeCompletion::default(),
            }
        }

        let next = pending
            .queued
            .iter()
            .position(|change| change.affects(&pending.original))
            .map(|index| {
                pending
                    .queued
                    .drain(..=index)
                    .last()
                    .expect("queued change")
            });
        if let Some(change) = next {
            pending.change = change;
        }

        let mut restored_selection = false;
        if pending.folder == self.folder() {
            let selection = self.selected().map(|mail| mail.id.clone());
            if let Some(index) = self.message_index(id) {
                let mail = &mut self.contents.messages[index];
                mail.unread = pending.original.unread;
                mail.flagged = pending.original.flagged;
            } else if move_failed {
                self.contents.messages.push(pending.original.clone());
                self.contents.sort();
                self.invalidate_threads();
            }

            if next.is_some() {
                let before = self.contents.messages.len();
                pending.apply(&mut self.contents.messages);
                if self.contents.messages.len() != before {
                    self.invalidate_threads();
                }
            }
            let restore = move_failed && pending.was_selected && selection.is_none();
            let selected = selection.as_ref().or(restore.then_some(id));
            self.selected = selected.and_then(|id| self.message_index(id));
            restored_selection = restore && self.selected.is_some();
        }
        if next.is_some() {
            self.pending_changes.push(pending);
        }
        ChangeCompletion {
            restored_selection,
            next,
        }
    }

    /// The messages a change to `id`'s row is for. Moving, deleting and
    /// marking read act on the whole conversation. Marking unread and
    /// starring need only its newest message, and unstarring every star.
    pub fn change_targets(&self, id: &MailId, change: Change) -> Vec<MailId> {
        if matches!(change, Change::Seen(false) | Change::Flagged(true)) {
            return vec![id.clone()];
        }
        self.conversation_ids(id)
    }

    /// Makes a change to several messages. Returns the task that tells the
    /// server, and whether the open message left the list.
    pub fn request_changes(
        &mut self,
        accounts: &Accounts,
        ids: &[MailId],
        change: Change,
    ) -> (Task<Message>, bool) {
        let was_open = self.selected.is_some();
        let (requests, held) = self.start_changes(ids, change);
        let mut tasks = Self::send(accounts, requests);
        if let Some(batch) = held {
            tasks.push(Task::perform(tokio::time::sleep(UNDO_TIME), move |()| {
                Message::Release(batch)
            }));
        }
        (Task::batch(tasks), was_open && self.selected.is_none())
    }

    /// Applies a change to the list. Returns the changes to send now, and
    /// the batch to release later if these are held.
    fn start_changes(&mut self, ids: &[MailId], change: Change) -> (Vec<Request>, Option<u64>) {
        let folder = self.folder();
        let Change::Move(destination) = change else {
            let requests = ids
                .iter()
                .filter(|id| self.begin_change(id, change) == ChangeStart::Send)
                .map(|id| (folder, id.clone(), change))
                .collect();
            return (requests, None);
        };
        let moved: Vec<_> = ids
            .iter()
            .filter(|id| self.begin_change(id, change) != ChangeStart::Unavailable)
            .cloned()
            .collect();
        if moved.is_empty() {
            return (Vec::new(), None);
        }
        // Only the latest move can be undone, so the one before it can go.
        let requests = self.release_held();
        self.held_batch += 1;
        self.held = Some(HeldMove {
            batch: self.held_batch,
            destination,
            ids: moved,
        });
        (requests, Some(self.held_batch))
    }

    /// The folder the latest move went to, while it can be undone.
    pub fn undoable(&self) -> Option<Folder> {
        self.held.as_ref().map(|held| held.destination)
    }

    /// Whether the server still has to be told about a change.
    pub fn has_pending_changes(&self) -> bool {
        !self.pending_changes.is_empty()
    }

    /// Sends a held move once its time to undo is over.
    pub fn release(&mut self, accounts: &Accounts, batch: u64) -> Task<Message> {
        if self.held.as_ref().is_none_or(|held| held.batch != batch) {
            return Task::none();
        }
        self.release_now(accounts)
    }

    /// Sends a held move without waiting, as when the app quits.
    pub fn release_now(&mut self, accounts: &Accounts) -> Task<Message> {
        let requests = self.release_held();
        Task::batch(Self::send(accounts, requests))
    }

    fn release_held(&mut self) -> Vec<Request> {
        let Some(held) = self.held.take() else {
            return Vec::new();
        };
        // A message whose earlier change is still on its way to the server
        // is moved when that finishes; see `complete_change`.
        self.pending_changes
            .iter()
            .filter(|pending| {
                pending.change.removes_message() && held.ids.contains(&pending.original.id)
            })
            .map(|pending| (pending.folder, pending.original.id.clone(), pending.change))
            .collect()
    }

    /// Takes back the latest move. Returns whether the open message came
    /// back with it.
    pub fn undo(&mut self) -> bool {
        let Some(held) = self.held.take() else {
            return false;
        };
        let folder = self.folder();
        let selection = self.selected().map(|mail| mail.id.clone());
        let mut reopen = None;
        for id in held.ids {
            let Some(index) = self
                .pending_changes
                .iter()
                .position(|pending| pending.original.id == id)
            else {
                continue;
            };
            let mut pending = self.pending_changes.remove(index);
            pending.queued.retain(|change| !change.removes_message());
            if pending.folder == folder {
                let mut restored = vec![pending.original.clone()];
                if !pending.change.removes_message() {
                    pending.apply(&mut restored);
                }
                if self.message_index(&id).is_none() {
                    self.contents.messages.append(&mut restored);
                }
                if pending.was_selected {
                    reopen = Some(id);
                }
            }
            if !pending.change.removes_message() {
                pending.was_selected = false;
                self.pending_changes.push(pending);
            }
        }
        self.contents.sort();
        self.invalidate_threads();
        let reopened = selection.is_none() && reopen.is_some();
        self.selected = selection.or(reopen).and_then(|id| self.message_index(&id));
        reopened && self.selected.is_some()
    }

    pub fn complete_change(
        &mut self,
        accounts: &Accounts,
        folder: Folder,
        id: MailId,
        change: Change,
        result: Result<(), remote::Error>,
    ) -> ActionOutcome {
        let completion = self.finish_change(&id, result.is_ok());
        let error = result.err();
        let held = |held: &HeldMove| held.ids.contains(&id);
        let task = if let Some(next) = completion.next {
            if next.removes_message() && self.held.as_ref().is_some_and(held) {
                Task::none()
            } else {
                Self::send_change(accounts, folder, id, next)
            }
        } else if error.is_none()
            && (self.folder() == folder
                || matches!(change, Change::Move(destination) if self.folder() == destination))
        {
            self.refresh_after_change(accounts)
        } else {
            Task::none()
        };
        ActionOutcome {
            task,
            error,
            reload_reader: completion.restored_selection,
        }
    }

    fn send(accounts: &Accounts, requests: Vec<Request>) -> Vec<Task<Message>> {
        requests
            .into_iter()
            .map(|(folder, id, change)| Self::send_change(accounts, folder, id, change))
            .collect()
    }

    fn send_change(
        accounts: &Accounts,
        folder: Folder,
        id: MailId,
        change: Change,
    ) -> Task<Message> {
        let account = accounts
            .usable_vec()
            .into_iter()
            .find(|account| account.id == id.account);
        let Some(account) = account else {
            return Task::done(Message::Changed(
                folder,
                id,
                change,
                Err(remote::Error::MessageUnavailable),
            ));
        };
        Task::perform(
            remote::change(account, folder, id.clone(), change),
            move |result| Message::Changed(folder, id, change, result),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::mailbox::Status;

    /// A loaded Inbox: a two-message conversation (3 and 1), and 2.
    fn inbox() -> (Mailbox, Vec<MailId>) {
        let mut mailbox = Mailbox::new();
        mailbox.status = Status::Loaded;
        mailbox.contents.messages = [(3, "a@x"), (2, "b@x"), (1, "a@x")]
            .map(|(uid, reference)| Mail {
                id: MailId {
                    folder: "INBOX".into(),
                    uid_validity: 1,
                    uid,
                    ..MailId::default()
                },
                unread: uid == 3,
                timestamp: i64::from(uid),
                thread: Some(crate::features::mailbox::threads::ThreadHeaders {
                    message_id: Some(format!("{uid}@x")),
                    references: vec![reference.into()],
                }),
                ..Mail::default()
            })
            .into();
        let ids = mailbox.contents.messages.iter().map(|mail| mail.id.clone());
        let ids = ids.collect();
        (mailbox, ids)
    }

    fn uids(mailbox: &Mailbox) -> Vec<u32> {
        let messages = mailbox.contents.messages.iter();
        messages.map(|mail| mail.id.uid).collect()
    }

    fn sent(requests: &[Request]) -> Vec<u32> {
        requests.iter().map(|(_, id, _)| id.uid).collect()
    }

    const ARCHIVE: Change = Change::Move(Folder::Archive);

    #[test]
    fn undo_restores_every_message_and_sends_nothing() {
        let (mut mailbox, ids) = inbox();
        assert!(mailbox.set_selection(Some(0)));
        // Opening the conversation marked it read, which is still being sent.
        let (requests, held) = mailbox.start_changes(&ids[..1], Change::Seen(true));
        assert_eq!((sent(&requests), held), (vec![3], None));

        let targets = mailbox.change_targets(&ids[0], ARCHIVE);
        assert_eq!(targets, [ids[0].clone(), ids[2].clone()]);
        let (requests, held) = mailbox.start_changes(&targets, ARCHIVE);
        assert!(requests.is_empty() && held.is_some());
        assert_eq!(uids(&mailbox), [2]);
        assert!(matches!(mailbox.undoable(), Some(Folder::Archive)));

        // Marking it read finishes; the move must keep waiting.
        assert!(mailbox.finish_change(&ids[0], true).next.is_some());
        assert_eq!(uids(&mailbox), [2]);

        assert!(mailbox.undo(), "the open message comes back open");
        assert_eq!(uids(&mailbox), [3, 2, 1]);
        assert_eq!(mailbox.selected().unwrap().id, ids[0]);
        assert!(!mailbox.selected().unwrap().unread, "it stays read");
        assert!(mailbox.undoable().is_none());
        assert!(!mailbox.has_pending_changes());
        assert!(mailbox.release_held().is_empty());
        assert!(!mailbox.undo());
    }

    #[test]
    fn waiting_changes_are_sent_after_the_delay_or_on_quit() {
        let (mut mailbox, ids) = inbox();
        let accounts = Accounts::new();
        let (_, first) = mailbox.start_changes(&ids[..1], ARCHIVE);
        // A second move sends the first, which can no longer be undone.
        let (requests, second) = mailbox.start_changes(&ids[1..2], ARCHIVE);
        assert_eq!(sent(&requests), [3]);
        assert_ne!(first, second);

        // The first one's timer doesn't cut the second one's time short.
        let _ = mailbox.release(&accounts, first.unwrap());
        assert!(mailbox.undoable().is_some());
        let _ = mailbox.release(&accounts, second.unwrap());
        assert!(mailbox.undoable().is_none());
        assert!(mailbox.has_pending_changes(), "until the server answers");

        // Quitting sends what is waiting, except a message whose earlier
        // change is still on its way: that one follows it.
        let (mut mailbox, ids) = inbox();
        mailbox.start_changes(&ids[..1], Change::Seen(true));
        mailbox.start_changes(&ids, ARCHIVE);
        assert_eq!(sent(&mailbox.release_held()), [2, 1]);
        assert!(matches!(
            mailbox.finish_change(&ids[0], true).next,
            Some(ARCHIVE)
        ));
    }

    #[test]
    fn permanent_deletion_is_never_delayed() {
        let (mut mailbox, ids) = inbox();
        let (requests, held) = mailbox.start_changes(&ids, Change::DeletePermanently);
        assert_eq!((sent(&requests), held), (vec![3, 2, 1], None));
        assert!(mailbox.undoable().is_none());
    }
}
