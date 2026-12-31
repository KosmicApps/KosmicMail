// SPDX-License-Identifier: GPL-3.0-only

//! Runs an account's rules on its Inbox. The rules decide in
//! `rules::engine`; a [`Server`] reads messages and carries out the changes
//! over IMAP or Microsoft Graph.

use super::Mail;
use crate::{
    features::rules::{
        Destination, Rule,
        engine::{self, Content, Incoming, Outcome},
    },
    fl,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    sync::{Arc, LazyLock, PoisonError, RwLock},
};
use uuid::Uuid;

/// How many sorted messages an account remembers.
const REMEMBERED: usize = 5000;

/// The mail an account's rules have already dealt with. Moving a message
/// back to the Inbox gives it a new ID on the server, so messages are known
/// by their Message-ID; without this, a rule would keep taking it away.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct SortRecord {
    /// Mail that arrived before this is never sorted.
    since: i64,
    /// Message-IDs dealt with, and when each message arrived.
    handled: BTreeMap<String, i64>,
}

impl SortRecord {
    /// Starts from now: the messages already in the Inbox are left alone.
    pub fn starting(messages: &[Mail], now: i64) -> Self {
        let mut record = Self {
            since: messages
                .iter()
                .map(|mail| mail.timestamp)
                .max()
                .filter(|&newest| newest > i64::MIN)
                // A message dated in the future would hold up all sorting.
                .map_or(now, |newest| newest.min(now)),
            handled: BTreeMap::new(),
        };
        for mail in messages {
            record.remember(mail);
        }
        record
    }

    /// Whether rules have yet to look at the message.
    pub fn is_new(&self, mail: &Mail) -> bool {
        mail.timestamp >= self.since && !self.handled.contains_key(&key(mail))
    }

    pub fn remember(&mut self, mail: &Mail) {
        if mail.timestamp < self.since {
            return;
        }
        self.handled.insert(key(mail), mail.timestamp);
        if self.handled.len() > REMEMBERED {
            // Everything as old as what is forgotten counts as sorted.
            let mut times: Vec<_> = self.handled.values().copied().collect();
            times.sort_unstable();
            self.since = times[times.len() - REMEMBERED] + 1;
            let since = self.since;
            self.handled.retain(|_, time| *time >= since);
        }
    }
}

fn key(mail: &Mail) -> String {
    mail.thread
        .as_ref()
        .and_then(|thread| thread.message_id.clone())
        .or_else(|| mail.id.graph_id.clone())
        .unwrap_or_else(|| format!("{}:{}", mail.id.uid_validity, mail.id.uid))
}

/// Why a message couldn't be read or changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    /// The server refused; other messages may still work.
    Refused,
    /// The rule's folder doesn't exist. Everything else was done.
    MissingDestination,
    /// The server can't be reached.
    Disconnected,
}

pub(super) trait Server {
    /// The whole message, or `None` if it is too large to read.
    fn read(&mut self, mail: &Mail) -> Result<Option<Arc<[u8]>>, Failure>;
    fn apply(&mut self, mail: &Mail, outcome: &Outcome) -> Result<(), Failure>;
}

/// What sorting did.
#[derive(Default)]
pub(super) struct Sorted {
    /// How many messages were changed.
    pub changed: usize,
    /// Messages moved somewhere that still deserves a notification.
    pub announce: Vec<Mail>,
}

/// Sorts the messages the rules haven't seen, taking the ones that are
/// moved out of `messages`. A message that fails is left for next time.
pub(super) fn sort_new(
    server: &mut impl Server,
    rules: &[Rule],
    record: &mut SortRecord,
    messages: &mut Vec<Mail>,
) -> Sorted {
    let new: Vec<_> = messages
        .iter()
        .filter(|mail| record.is_new(mail))
        .cloned()
        .collect();
    let mut decided = Vec::with_capacity(new.len());
    let mut disconnected = false;
    for mail in new {
        match decide(server, rules, &mail) {
            Ok(outcome) => decided.push((mail, outcome)),
            Err(Failure::Disconnected) => {
                disconnected = true;
                break;
            }
            Err(_) => {}
        }
    }
    if disconnected {
        // Nothing can be changed now, but mail no rule wants is settled.
        for (mail, _) in decided.iter().filter(|(_, outcome)| outcome.is_empty()) {
            record.remember(mail);
        }
        return Sorted::default();
    }
    carry_out(server, decided, record, messages)
}

/// What the rules would do with each message, leaving out those they
/// wouldn't change.
pub(super) fn find(
    server: &mut impl Server,
    rules: &[Rule],
    messages: Vec<Mail>,
) -> Result<Vec<(Mail, Outcome)>, Failure> {
    let mut found = Vec::new();
    for mail in messages {
        match decide(server, rules, &mail) {
            Ok(outcome) if outcome.is_empty() => {}
            Ok(outcome) => found.push((mail, outcome)),
            Err(Failure::Disconnected) => return Err(Failure::Disconnected),
            Err(_) => {}
        }
    }
    Ok(found)
}

/// Makes the decided changes on the server, then in `messages`.
pub(super) fn carry_out(
    server: &mut impl Server,
    decided: Vec<(Mail, Outcome)>,
    record: &mut SortRecord,
    messages: &mut Vec<Mail>,
) -> Sorted {
    let mut sorted = Sorted::default();
    let mut gone = HashSet::new();
    for (mut mail, outcome) in decided {
        if outcome.is_empty() {
            record.remember(&mail);
            continue;
        }
        let missing = match server.apply(&mail, &outcome) {
            Ok(()) => false,
            Err(Failure::MissingDestination) => true,
            Err(Failure::Refused) => continue,
            Err(Failure::Disconnected) => break,
        };
        if let Some(destination) = &outcome.destination {
            note_missing(mail.id.account, destination, missing);
        }
        record.remember(&mail);
        sorted.changed += usize::from(!missing);
        mail.unread &= !outcome.mark_read;
        mail.flagged |= outcome.star;
        match &outcome.destination {
            Some(destination) if !missing => {
                gone.insert(mail.id.clone());
                if !destination.is_quiet() {
                    sorted.announce.push(mail);
                }
            }
            _ => {
                if let Some(listed) = messages.iter_mut().find(|listed| listed.id == mail.id) {
                    *listed = mail;
                }
            }
        }
    }
    messages.retain(|mail| !gone.contains(&mail.id));
    sorted
}

/// What the rules do with one message, without changes it already has.
fn decide(server: &mut impl Server, rules: &[Rule], mail: &Mail) -> Result<Outcome, Failure> {
    let content = if engine::needs_content(rules) {
        server.read(mail)?.as_deref().and_then(Content::parse)
    } else {
        None
    };
    // The list shows a stand-in when a message has no sender or subject.
    let given =
        |text: &'_ str, stand_in: String| if text == stand_in { "" } else { text }.to_owned();
    let mut outcome = engine::evaluate(
        rules,
        &Incoming {
            sender: &given(&mail.sender, fl!("mail-unknown-sender")),
            address: &mail.address,
            subject: &given(&mail.subject, fl!("mail-no-subject")),
            content,
        },
    );
    outcome.mark_read &= mail.unread;
    outcome.star &= !mail.flagged;
    Ok(outcome)
}

/// Destinations the server said don't exist, so their rules can say so.
static MISSING: LazyLock<RwLock<HashSet<(Uuid, Destination)>>> = LazyLock::new(RwLock::default);

fn note_missing(account: Uuid, destination: &Destination, missing: bool) {
    let entry = (account, destination.clone());
    let mut known = MISSING.write().unwrap_or_else(PoisonError::into_inner);
    if missing {
        known.insert(entry);
    } else {
        known.remove(&entry);
    }
}

/// Whether mail couldn't be moved to `destination` because it doesn't exist.
pub fn destination_missing(account: Uuid, destination: &Destination) -> bool {
    MISSING
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&(account, destination.clone()))
}

/// Matches found by "Run on Inbox now", waiting to be confirmed.
#[derive(Clone, Debug, Default)]
pub struct Matches(pub(super) Vec<(Mail, Outcome)>);

impl Matches {
    pub fn len(&self) -> usize {
        self.0.len()
    }
}
