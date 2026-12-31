// SPDX-License-Identifier: GPL-3.0-only

use super::{Mail, SortOrder};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, rc::Rc};

/// Which messages the list shows.
pub struct Filter<'a> {
    /// Search words; each must appear in the sender, address or subject.
    pub query: &'a str,
    /// Only unread messages.
    pub unread_only: bool,
    /// Only starred messages: the Starred view, where unstarring a message
    /// removes it at once.
    pub starred_only: bool,
    /// A message to show even if it no longer matches: the open one, so
    /// reading it with the unread filter on doesn't make it vanish.
    pub keep: Option<usize>,
}

impl Filter<'_> {
    fn shows_all(&self) -> bool {
        !self.unread_only && !self.starred_only && self.query.trim().is_empty()
    }

    fn shows(&self, index: usize, mail: &Mail) -> bool {
        (!self.unread_only || mail.unread || self.keep == Some(index))
            && (!self.starred_only || mail.flagged)
            && mail.matches(self.query)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct ThreadHeaders {
    pub message_id: Option<String>,
    pub references: Vec<String>,
}

impl ThreadHeaders {
    pub(super) fn from_headers(headers: &mail_parser::Message<'_>) -> Self {
        let references = headers
            .references()
            .into_iter()
            .chain(headers.in_reply_to())
            .flat_map(|ids| ids.iter())
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .collect();
        Self {
            message_id: headers
                .message_id()
                .filter(|id| !id.is_empty())
                .map(str::to_owned),
            references,
        }
    }
}

/// The conversations of a folder: its messages grouped by their reply
/// headers, together with the replies sent from the same account.
pub(super) struct Threads {
    groups: Vec<Group>,
    oldest_first: Vec<usize>,
    /// The group each message of the folder is in.
    group_of: Vec<usize>,
}

struct Group {
    /// The folder's messages, newest first.
    members: Rc<[usize]>,
    /// The related messages in Sent.
    sent: Vec<usize>,
}

/// One conversation in the list.
pub(super) struct ThreadRow<'a> {
    /// The message the row shows: the newest one that matches the filter.
    pub index: usize,
    pub mail: &'a Mail,
    /// Every message of the folder in this conversation.
    pub members: Rc<[usize]>,
    /// How many messages the conversation has, sent replies included.
    pub count: usize,
    pub unread: bool,
    pub flagged: bool,
    pub has_attachment: bool,
}

impl ThreadRow<'_> {
    pub fn contains(&self, index: Option<usize>) -> bool {
        index.is_some_and(|index| self.members.contains(&index))
    }
}

impl Threads {
    /// `messages` is the open folder, newest first, and `sent` the Sent
    /// folder, if another folder is open.
    pub fn new(messages: &[Mail], sent: &[Mail]) -> Self {
        let all = || messages.iter().chain(sent);
        let mut links: Vec<_> = (0..messages.len() + sent.len()).collect();
        let mut ids = HashMap::new();
        for (index, mail) in all().enumerate() {
            let Some(headers) = &mail.thread else {
                continue;
            };
            for id in headers.message_id.iter().chain(&headers.references) {
                let previous = *ids.entry((mail.id.account, id.as_str())).or_insert(index);
                let left = root(&mut links, previous);
                let right = root(&mut links, index);
                links[left.max(right)] = left.min(right);
            }
        }

        let mut group_indexes = vec![usize::MAX; messages.len()];
        let mut groups: Vec<(Vec<usize>, Vec<usize>)> = Vec::new();
        let mut group_of = Vec::with_capacity(messages.len());
        for index in 0..messages.len() {
            let group = &mut group_indexes[root(&mut links, index)];
            if *group == usize::MAX {
                *group = groups.len();
                groups.push(Default::default());
            }
            groups[*group].0.push(index);
            group_of.push(*group);
        }
        for (position, mail) in sent.iter().enumerate() {
            // The lowest index is the root, so a sent message that belongs to
            // a conversation in the folder has one of the folder's messages.
            let root = root(&mut links, messages.len() + position);
            let Some(&group) = group_indexes.get(root) else {
                continue;
            };
            let (members, related) = &mut groups[group];
            // Mail sent to yourself is in both folders.
            let id = message_id(mail);
            if id.is_none()
                || members
                    .iter()
                    .all(|&index| message_id(&messages[index]) != id)
            {
                related.push(position);
            }
        }
        let mut oldest_first: Vec<_> = (0..groups.len()).collect();
        oldest_first
            .sort_unstable_by_key(|&group| std::cmp::Reverse(*groups[group].0.last().unwrap()));
        Self {
            groups: groups
                .into_iter()
                .map(|(members, sent)| Group {
                    members: members.into(),
                    sent,
                })
                .collect(),
            oldest_first,
            group_of,
        }
    }

    /// How many of the folder's messages were grouped.
    pub fn message_count(&self) -> usize {
        self.group_of.len()
    }

    /// The folder's messages in the same conversation as `index`.
    pub fn members(&self, index: usize) -> Rc<[usize]> {
        self.group_of
            .get(index)
            .map_or_else(|| Rc::from([]), |&group| self.groups[group].members.clone())
    }

    /// The whole conversation `index` is in, oldest first.
    pub fn conversation<'a>(
        &self,
        messages: &'a [Mail],
        sent: &'a [Mail],
        index: usize,
    ) -> Vec<&'a Mail> {
        let Some(&group) = self.group_of.get(index) else {
            return Vec::new();
        };
        let group = &self.groups[group];
        let received = group
            .members
            .iter()
            .rev()
            .filter_map(|&index| messages.get(index));
        let replies = group.sent.iter().filter_map(|&index| sent.get(index));
        let mut mail: Vec<_> = received.chain(replies).collect();
        // Messages of the same second stay in the order of the list.
        mail.sort_by_key(|mail| mail.timestamp);
        mail
    }

    pub fn rows<'a>(
        &self,
        messages: &'a [Mail],
        order: SortOrder,
        filter: &Filter<'_>,
    ) -> Vec<ThreadRow<'a>> {
        let oldest_first = order == SortOrder::OldestFirst;
        let show_all = filter.shows_all();
        let mut rows = Vec::with_capacity(self.groups.len());
        for position in 0..self.groups.len() {
            let group = &self.groups[if oldest_first {
                self.oldest_first[position]
            } else {
                position
            }];
            let members = &group.members;
            let Some(&index) = members
                .iter()
                .find(|&&index| show_all || filter.shows(index, &messages[index]))
            else {
                continue;
            };
            rows.push(ThreadRow {
                index,
                mail: &messages[index],
                members: members.clone(),
                count: members.len() + group.sent.len(),
                unread: members.iter().any(|&index| messages[index].unread),
                flagged: members.iter().any(|&index| messages[index].flagged),
                has_attachment: members.iter().any(|&index| messages[index].has_attachment),
            });
        }
        rows
    }
}

fn message_id(mail: &Mail) -> Option<&str> {
    mail.thread.as_ref()?.message_id.as_deref()
}

fn root(links: &mut [usize], mut index: usize) -> usize {
    while links[index] != index {
        links[index] = links[links[index]];
        index = links[index];
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::mailbox::MailId;

    fn mail(account: u128, uid: u32, id: &str, reply_to: &[&str]) -> Mail {
        Mail {
            id: MailId {
                account: uuid::Uuid::from_u128(account),
                folder: "INBOX".into(),
                uid_validity: 1,
                uid,
                graph_id: None,
            },
            timestamp: i64::from(uid),
            thread: Some(ThreadHeaders {
                message_id: Some(id.into()),
                references: reply_to.iter().map(|&id| id.into()).collect(),
            }),
            ..Mail::default()
        }
    }

    fn uids(threads: &Threads, messages: &[Mail], sent: &[Mail], index: usize) -> Vec<u32> {
        threads
            .conversation(messages, sent, index)
            .iter()
            .map(|mail| mail.id.uid)
            .collect()
    }

    #[test]
    fn conversations_include_sent_replies_in_order() {
        let inbox = [
            mail(1, 40, "c@x", &["a@x", "b@x"]),
            mail(1, 30, "other@x", &[]),
            mail(1, 10, "a@x", &[]),
        ];
        let mut to_self = mail(1, 41, "c@x", &["a@x"]);
        to_self.id.folder = "Sent".into();
        let sent = [
            to_self,
            mail(1, 25, "new@x", &[]),
            mail(1, 20, "b@x", &["a@x"]),
        ];
        let threads = Threads::new(&inbox, &sent);

        assert_eq!(uids(&threads, &inbox, &sent, 0), [10, 20, 40]);
        assert_eq!(uids(&threads, &inbox, &sent, 2), [10, 20, 40]);
        assert_eq!(uids(&threads, &inbox, &sent, 1), [30]);

        let filter = Filter {
            query: "",
            unread_only: false,
            starred_only: false,
            keep: None,
        };
        let rows = threads.rows(&inbox, SortOrder::NewestFirst, &filter);
        let shown: Vec<_> = rows.iter().map(|row| (row.index, row.count)).collect();
        // Mail that is only in Sent isn't a row of its own.
        assert_eq!(shown, [(0, 3), (1, 1)]);
        assert_eq!(*rows[0].members, [0, 2]);
    }

    #[test]
    fn sent_mail_of_another_account_is_not_mixed_in() {
        let inbox = [mail(1, 10, "a@x", &[])];
        let sent = [mail(2, 20, "b@x", &["a@x"]), mail(1, 30, "c@x", &["a@x"])];
        let threads = Threads::new(&inbox, &sent);
        assert_eq!(uids(&threads, &inbox, &sent, 0), [10, 30]);
    }
}
