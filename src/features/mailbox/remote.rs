// SPDX-License-Identifier: GPL-3.0-only

use super::{
    Change, Contact, CustomFolder, Folder, Mail, MailId, Removal, Summary,
    cache::{self, Cache, Snapshot},
    sorting::{self, Failure, Matches, SortRecord, Sorted},
};
use crate::{
    features::{
        accounts::{self, Account},
        rules::{Destination, Rule, RuleSet, engine::Outcome},
    },
    fl,
};
use cosmic::iced::futures::{StreamExt, stream};
use imap::types::{Flag, Name, NameAttribute};
use mail_parser::MessageParser;
use std::{cmp::Reverse, collections::HashMap, net::TcpStream, path::PathBuf, sync::Arc};
use tokio::sync::{Semaphore, mpsc, oneshot};

type Session = imap::Session<native_tls::TlsStream<TcpStream>>;

const METADATA_BATCH_SIZE: usize = 500;
const FIRST_HEADER_BATCH_SIZE: usize = 50;
const HEADER_BATCH_SIZE: usize = 250;
const HEADER_UPDATE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(200);
pub(super) const MAX_BODY_BYTES: usize = 25 * 1024 * 1024;
const SMALL_BODY_BYTES: usize = 256 * 1024;
static SYNC_SLOTS: Semaphore = Semaphore::const_new(4);

#[derive(Clone, Copy, Debug)]
pub enum Error {
    Account(accounts::Error),
    Folder,
    Fetch,
    MessageUnavailable,
    MessageTooLarge,
    DestinationUnavailable,
    ChangeFailed,
    PermanentDeleteUnsupported,
}

impl From<accounts::Error> for Error {
    fn from(error: accounts::Error) -> Self {
        Self::Account(error)
    }
}

impl Error {
    pub fn text(self) -> String {
        match self {
            Self::Account(error) => error.text(),
            Self::Folder => fl!("mail-folder-failed"),
            Self::Fetch => fl!("mail-fetch-failed"),
            Self::MessageUnavailable => fl!("mail-unavailable"),
            Self::MessageTooLarge => fl!("mail-too-large"),
            Self::DestinationUnavailable => fl!("mail-destination-unavailable"),
            Self::ChangeFailed => fl!("mail-change-failed"),
            Self::PermanentDeleteUnsupported => fl!("mail-permanent-delete-unsupported"),
        }
    }
}

#[derive(Clone, Default, Debug)]
pub struct FolderContents {
    pub messages: Vec<Mail>,
    pub failures: Vec<(String, Error)>,
    /// How many messages rules changed while this was loaded.
    pub sorted: usize,
}

pub(super) async fn cached(accounts: Vec<Account>, folder: Folder) -> Option<FolderContents> {
    tokio::task::spawn_blocking(move || {
        let mut contents = FolderContents::default();
        let mut found = false;
        for account in accounts.into_iter().filter(|a| folder.includes(a.id)) {
            if let Some(snapshot) =
                Cache::for_account(&account).and_then(|cache| cache.snapshot(folder))
            {
                found = true;
                contents.add(&account.email, snapshot);
            }
        }
        contents.sort();
        found.then_some(contents)
    })
    .await
    .ok()
    .flatten()
}

impl FolderContents {
    fn add(&mut self, email: &str, snapshot: Snapshot) {
        self.sorted += snapshot.sorted;
        self.messages
            .extend(snapshot.messages.into_iter().map(|mut mail| {
                if mail.account_email != email {
                    mail.account_email = email.to_owned();
                }
                mail
            }));
    }

    pub(super) fn sort(&mut self) {
        self.messages.sort_by_key(|mail| {
            (
                Reverse(mail.timestamp),
                mail.id.account,
                Reverse(mail.id.uid),
            )
        });
        self.failures.sort_by(|a, b| a.0.cmp(&b.0));
    }
}

#[derive(Clone, Debug)]
pub enum DownloadEvent {
    HeadersStarted(usize),
    HeadersFetched(usize),
    HeadersReady(Vec<Mail>),
    HeadersFinished,
    Started(usize),
    Saved(usize),
    Finished,
    /// What the downloaded messages say.
    Summaries(Vec<(MailId, Summary)>),
}

/// Which message bodies a sync downloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Prefetch {
    Off,
    /// Those of messages that weren't there at the last sync.
    New,
    All,
}

struct HeaderProgress<'a>(&'a mpsc::UnboundedSender<DownloadEvent>);

impl Drop for HeaderProgress<'_> {
    fn drop(&mut self) {
        let _ = self.0.send(DownloadEvent::HeadersFinished);
    }
}

pub(super) async fn load(
    accounts: Vec<Account>,
    folder: Folder,
    downloads: mpsc::UnboundedSender<DownloadEvent>,
    prefetch: Prefetch,
    stream_headers: bool,
    rules: Arc<RuleSet>,
) -> FolderContents {
    let accounts = accounts.into_iter().filter(|a| folder.includes(a.id));
    let mut results = stream::iter(accounts.map(|account| {
        let downloads = downloads.clone();
        let rules = rules.get(&account.id).cloned().unwrap_or_default();
        async move {
            let email = account.email.clone();
            let synced = sync(
                account.clone(),
                folder,
                downloads,
                prefetch,
                stream_headers,
                rules,
            );
            match synced.await {
                Ok(snapshot) => (email, Some(snapshot), None),
                Err(error) => {
                    let snapshot = tokio::task::spawn_blocking(move || {
                        Cache::for_account(&account).and_then(|cache| cache.snapshot(folder))
                    })
                    .await
                    .ok()
                    .flatten();
                    (email, snapshot, Some(error))
                }
            }
        }
    }))
    .buffer_unordered(4);
    let mut contents = FolderContents::default();
    while let Some((email, snapshot, error)) = results.next().await {
        if let Some(snapshot) = snapshot {
            contents.add(&email, snapshot);
        }
        if let Some(error) = error {
            contents.failures.push((email, error));
        }
    }
    contents.sort();
    contents
}

/// The result of a background Inbox check.
#[derive(Clone, Copy, Debug)]
pub struct InboxCheck {
    pub succeeded: bool,
    /// Rules moved or changed some mail.
    pub sorted: bool,
}

pub(crate) async fn poll_inbox(accounts: Vec<Account>, rules: Arc<RuleSet>) -> InboxCheck {
    let (downloads, _progress) = mpsc::unbounded_channel();
    let contents = load(
        accounts,
        Folder::Inbox,
        downloads,
        Prefetch::Off,
        false,
        rules,
    )
    .await;
    InboxCheck {
        succeeded: contents.failures.is_empty(),
        sorted: contents.sorted > 0,
    }
}

/// Syncs the headers of an account's Sent folder.
pub(super) async fn sent(account: Account) -> Option<FolderContents> {
    let (downloads, _progress) = mpsc::unbounded_channel();
    let contents = load(
        vec![account],
        Folder::Sent,
        downloads,
        Prefetch::Off,
        false,
        Arc::default(),
    )
    .await;
    contents.failures.is_empty().then_some(contents)
}

/// Which headers a sync shows in the list as they arrive.
pub(super) enum Stream<'a> {
    Off,
    All,
    /// All but new mail, which rules may take out of the Inbox.
    ExceptNew(&'a SortRecord),
}

impl<'a> Stream<'a> {
    pub fn new(enabled: bool, rules: &[Rule], record: Option<&'a SortRecord>) -> Self {
        match record {
            _ if !enabled => Self::Off,
            Some(record) if rules.iter().any(Rule::is_active) => Self::ExceptNew(record),
            _ => Self::All,
        }
    }

    pub fn shows(&self, mail: &Mail) -> bool {
        match self {
            Self::Off => false,
            Self::All => true,
            Self::ExceptNew(record) => !record.is_new(mail),
        }
    }
}

async fn sync(
    account: Account,
    folder: Folder,
    downloads: mpsc::UnboundedSender<DownloadEvent>,
    prefetch: Prefetch,
    stream_headers: bool,
    rules: Vec<Rule>,
) -> Result<Snapshot, Error> {
    if folder == Folder::Starred {
        return sync_starred(account).await;
    }
    if account.microsoft_graph {
        let _permit = SYNC_SLOTS
            .acquire()
            .await
            .expect("mail sync semaphore stays open");
        return super::graph::sync(account, folder, downloads, stream_headers, rules).await;
    }
    let (send, receive) = oneshot::channel();
    let mut worker = tokio::spawn(async move {
        let permit = SYNC_SLOTS
            .acquire()
            .await
            .expect("mail sync semaphore stays open");
        if downloads.is_closed() {
            return Ok(());
        }
        accounts::with_imap_session(account.clone(), move |session| -> Result<(), Error> {
            let _permit = permit;
            let cache = Cache::for_account(&account);
            let lock = cache
                .as_ref()
                .and_then(|cache| cache.sync_lock(folder).ok());
            let cache = cache.filter(|_| lock.is_some());
            let previous = cache.as_ref().and_then(|cache| cache.snapshot(folder));
            let last_uid = previous
                .iter()
                .flat_map(|snapshot| &snapshot.messages)
                .map(|mail| mail.id.uid)
                .max();
            let record = cache
                .as_ref()
                .filter(|_| folder == Folder::Inbox)
                .and_then(Cache::sort_record);
            let (mut snapshot, sizes) = sync_headers(
                session,
                &account,
                folder,
                previous,
                cache.as_ref(),
                &downloads,
                &Stream::new(stream_headers, &rules, record.as_ref()),
            )?;
            if downloads.is_closed() {
                return Ok(());
            }
            if let Some(cache) = &cache {
                let mut sorted = Sorted::default();
                if folder == Folder::Inbox {
                    let mut server = ImapServer::new(session, cache, &sizes);
                    sorted = sort_inbox(&mut server, &rules, record, cache, &mut snapshot);
                }
                let _ = cache.save_snapshot(folder, &snapshot);
                if folder == Folder::Inbox
                    && let Ok(count) = new_mail_count(cache, &snapshot, sorted.announce)
                    && count > 0
                {
                    tokio::spawn(super::notifications::new_mail(account.id, count));
                }
            }
            drop(lock);
            let Some(cache) = cache.filter(|_| prefetch != Prefetch::Off && !downloads.is_closed())
            else {
                let _ = send.send(snapshot);
                return Ok(());
            };
            let mut pending = Vec::new();
            let mut unread_bodies = Vec::new();
            for mail in snapshot.messages.iter().rev() {
                if prefetch == Prefetch::New && last_uid.is_some_and(|last| mail.id.uid <= last) {
                    continue;
                }
                let size = sizes
                    .get(&mail.id.uid)
                    .copied()
                    .flatten()
                    .map(|size| size as usize);
                let path = cache.body_path(&mail.id);
                if path.is_file() {
                    if mail.preview.is_none() {
                        unread_bodies.push((mail.id.clone(), path));
                    }
                } else if size.is_none_or(|size| size <= MAX_BODY_BYTES) {
                    pending.push((mail.id.clone(), size, path));
                }
            }
            let _ = send.send(snapshot);
            let mut summaries = Summaries {
                cache: &cache,
                folder,
                downloads: &downloads,
                fresh: Vec::new(),
                unsaved: HashMap::new(),
            };
            for (id, path) in unread_bodies {
                if downloads.is_closed() {
                    break;
                }
                if let Ok(body) = std::fs::read(path) {
                    summaries.add(id, &body);
                }
            }
            summaries.save();
            if !pending.is_empty() {
                let _ = downloads.send(DownloadEvent::Started(pending.len()));
                prefetch_bodies(session, pending, &downloads, &mut summaries);
                let _ = downloads.send(DownloadEvent::Finished);
            }
            summaries.save();
            Ok(())
        })
        .await
    });

    tokio::select! {
        biased;
        Ok(snapshot) = receive => Ok(snapshot),
        result = &mut worker => {
            result.map_err(|_| accounts::Error::ConnectionTask)??;
            Err(Error::Fetch)
        }
    }
}

/// Collects what downloaded messages say, for the list and its snapshot.
struct Summaries<'a> {
    cache: &'a Cache,
    folder: Folder,
    downloads: &'a mpsc::UnboundedSender<DownloadEvent>,
    /// Not yet shown in the list.
    fresh: Vec<(MailId, Summary)>,
    unsaved: HashMap<MailId, Summary>,
}

impl Summaries<'_> {
    fn add(&mut self, id: MailId, body: &[u8]) {
        let summary = crate::features::reader::summary(body);
        self.unsaved.insert(id.clone(), summary.clone());
        self.fresh.push((id, summary));
        if self.fresh.len() >= 25 {
            self.show();
        }
        if self.unsaved.len() >= 500 {
            self.save();
        }
    }

    fn show(&mut self) {
        if !self.fresh.is_empty() {
            let _ = self
                .downloads
                .send(DownloadEvent::Summaries(std::mem::take(&mut self.fresh)));
        }
    }

    /// Adds them to the folder's snapshot, which another sync may have
    /// replaced since.
    fn save(&mut self) {
        self.show();
        if self.unsaved.is_empty() {
            return;
        }
        if let Ok(_lock) = self.cache.sync_lock(self.folder)
            && let Some(mut snapshot) = self.cache.snapshot(self.folder)
        {
            for mail in &mut snapshot.messages {
                if let Some(summary) = self.unsaved.remove(&mail.id) {
                    mail.summarise(summary);
                }
            }
            let _ = self.cache.save_snapshot(self.folder, &snapshot);
        }
        self.unsaved.clear();
    }
}

/// Runs the account's rules on the Inbox's new mail and records that they
/// have. The first time there is nothing to sort, only a record to start.
pub(super) fn sort_inbox(
    server: &mut impl sorting::Server,
    rules: &[Rule],
    record: Option<SortRecord>,
    cache: &Cache,
    snapshot: &mut Snapshot,
) -> Sorted {
    let before = record.clone();
    let mut record = record.unwrap_or_else(|| {
        SortRecord::starting(&snapshot.messages, chrono::Utc::now().timestamp())
    });
    let sorted = sorting::sort_new(server, rules, &mut record, &mut snapshot.messages);
    snapshot.sorted = sorted.changed;
    if before.as_ref() != Some(&record)
        && let Err(error) = cache.save_sort_record(&record)
    {
        eprintln!("mail: could not record sorted mail: {error}");
    }
    sorted
}

/// How many new messages to announce: the unread ones still in the Inbox,
/// and those rules moved somewhere other than Spam or Trash.
fn new_mail_count(
    cache: &Cache,
    snapshot: &Snapshot,
    announce: Vec<Mail>,
) -> std::io::Result<usize> {
    if announce.is_empty() {
        return cache.new_inbox_messages(snapshot);
    }
    let mut messages = snapshot.messages.clone();
    messages.extend(announce);
    cache.new_inbox_messages(&Snapshot {
        messages,
        uid_validity: snapshot.uid_validity,
        sorted: 0,
    })
}

/// Reads and changes Inbox messages for the rules over an IMAP session.
struct ImapServer<'a, T: std::io::Read + std::io::Write> {
    session: &'a mut imap::Session<T>,
    cache: &'a Cache,
    sizes: &'a HashMap<u32, Option<u32>>,
    /// The server's folders, listed when a rule first moves something.
    names: Option<imap::types::ZeroCopy<Vec<Name>>>,
    /// The Inbox is open for changes. Syncing opens it read-only.
    writable: bool,
}

impl<'a, T: std::io::Read + std::io::Write> ImapServer<'a, T> {
    fn new(
        session: &'a mut imap::Session<T>,
        cache: &'a Cache,
        sizes: &'a HashMap<u32, Option<u32>>,
    ) -> Self {
        Self {
            session,
            cache,
            sizes,
            names: None,
            writable: false,
        }
    }
}

/// Whether the server turned a command down or can't be reached.
fn imap_failure(error: imap::error::Error) -> Failure {
    use imap::error::Error;

    let failure = match error {
        Error::No(_) | Error::Bad(_) | Error::Validate(_) => Failure::Refused,
        _ => Failure::Disconnected,
    };
    accounts::logged(failure, "IMAP rules")(error)
}

impl<T: std::io::Read + std::io::Write> sorting::Server for ImapServer<'_, T> {
    fn read(&mut self, mail: &Mail) -> Result<Option<Arc<[u8]>>, Failure> {
        let path = self.cache.body_path(&mail.id);
        if let Ok(bytes) = std::fs::read(&path) {
            return Ok(Some(bytes.into()));
        }
        let size = self.sizes.get(&mail.id.uid).copied().flatten();
        if size.is_some_and(|size| size as usize > MAX_BODY_BYTES) {
            return Ok(None);
        }
        let fetched = self
            .session
            .uid_fetch(
                mail.id.uid.to_string(),
                format!("(UID BODY.PEEK[]<0.{}>)", MAX_BODY_BYTES + 1),
            )
            .map_err(imap_failure)?;
        let body = fetched
            .iter()
            .find(|message| message.uid == Some(mail.id.uid))
            .and_then(|message| message.body())
            .ok_or(Failure::Refused)?;
        if body.len() > MAX_BODY_BYTES {
            return Ok(None);
        }
        let _ = cache::save_body(&path, body);
        Ok(Some(Arc::from(body)))
    }

    fn apply(&mut self, mail: &Mail, outcome: &Outcome) -> Result<(), Failure> {
        if !self.writable {
            let mailbox = self.session.select(&mail.id.folder).map_err(imap_failure)?;
            if mailbox.uid_validity != Some(mail.id.uid_validity) {
                return Err(Failure::Disconnected);
            }
            self.writable = true;
        }
        let uid = mail.id.uid.to_string();
        if outcome.mark_read {
            store_flag(self.session, &uid, "\\Seen", true).map_err(imap_failure)?;
        }
        if outcome.star {
            store_flag(self.session, &uid, "\\Flagged", true).map_err(imap_failure)?;
        }
        let Some(destination) = &outcome.destination else {
            return Ok(());
        };
        if self.names.is_none() {
            let names = self
                .session
                .list(Some(""), Some("*"))
                .map_err(imap_failure)?;
            self.names = Some(names);
        }
        let names = self.names.as_ref().expect("the folders were just listed");
        let path = match destination {
            Destination::Archive => folder_name(names.iter(), Folder::Archive),
            Destination::Junk => folder_name(names.iter(), Folder::Junk),
            Destination::Trash => folder_name(names.iter(), Folder::Trash),
            Destination::Folder { path, .. } => listed_folder(names.iter(), path),
        }
        .filter(|path| *path != mail.id.folder)
        .ok_or(Failure::MissingDestination)?;
        self.session.uid_mv(&uid, path).map_err(imap_failure)
    }
}

/// Finds what an account's rules would do to the mail in its Inbox.
pub(crate) async fn find_matches(account: Account, rules: Vec<Rule>) -> Result<Matches, Error> {
    if account.microsoft_graph {
        return super::graph::find_matches(account, rules).await;
    }
    accounts::with_imap_session(account.clone(), move |session| {
        let cache = Cache::for_account(&account).ok_or(Error::Fetch)?;
        let _lock = cache.sync_lock(Folder::Inbox).map_err(|_| Error::Fetch)?;
        let (downloads, _progress) = mpsc::unbounded_channel();
        let (snapshot, sizes) = sync_headers(
            session,
            &account,
            Folder::Inbox,
            cache.snapshot(Folder::Inbox),
            None,
            &downloads,
            &Stream::Off,
        )?;
        let mut server = ImapServer::new(session, &cache, &sizes);
        sorting::find(&mut server, &rules, snapshot.messages)
            .map(Matches)
            .map_err(|_| Error::Fetch)
    })
    .await
}

/// Makes the changes [`find_matches`] found. Returns how many messages
/// were left as they were because something went wrong.
pub(crate) async fn apply_matches(account: Account, matches: Matches) -> Result<usize, Error> {
    if account.microsoft_graph {
        return super::graph::apply_matches(account, matches).await;
    }
    accounts::with_imap_session(account.clone(), move |session| {
        let cache = Cache::for_account(&account).ok_or(Error::Fetch)?;
        let _lock = cache.sync_lock(Folder::Inbox).map_err(|_| Error::Fetch)?;
        let sizes = HashMap::new();
        let mut server = ImapServer::new(session, &cache, &sizes);
        Ok(carry_out_matches(&mut server, matches, &cache))
    })
    .await
}

/// Carries out the matches and updates the cached Inbox to agree.
pub(super) fn carry_out_matches(
    server: &mut impl sorting::Server,
    matches: Matches,
    cache: &Cache,
) -> usize {
    let total = matches.len();
    let mut snapshot = cache.snapshot(Folder::Inbox).unwrap_or_default();
    // Without a record, start one from the mail that's there now.
    let mut record = cache.sort_record().unwrap_or_else(|| {
        SortRecord::starting(&snapshot.messages, chrono::Utc::now().timestamp())
    });
    let sorted = sorting::carry_out(server, matches.0, &mut record, &mut snapshot.messages);
    if let Err(error) = cache.save_sort_record(&record) {
        eprintln!("mail: could not record sorted mail: {error}");
    }
    let _ = cache.save_snapshot(Folder::Inbox, &snapshot);
    total - sorted.changed
}

/// Finds the account's starred messages on the server and caches them, so
/// the Starred view opens straight away next time.
async fn sync_starred(account: Account) -> Result<Snapshot, Error> {
    let _permit = SYNC_SLOTS
        .acquire()
        .await
        .expect("mail sync semaphore stays open");
    let cache = Cache::for_account(&account);
    let mut messages = if account.microsoft_graph {
        super::graph::starred(account).await?
    } else {
        accounts::with_imap_session(account.clone(), move |session| {
            starred_headers(session, &account)
        })
        .await?
    };
    super::dedupe_by_message_id(&mut messages);
    let snapshot = Snapshot {
        messages,
        ..Snapshot::default()
    };
    let Some(cache) = cache else {
        return Ok(snapshot);
    };
    tokio::task::spawn_blocking(move || {
        let mut snapshot = snapshot;
        let mut known: HashMap<_, _> = cache
            .snapshot(Folder::Starred)
            .into_iter()
            .flat_map(|snapshot| snapshot.messages)
            .map(|mail| (mail.id.clone(), mail))
            .collect();
        for mail in &mut snapshot.messages {
            if mail.preview.is_some() {
                continue;
            }
            if let Some(known) = known.remove(&mail.id)
                && known.preview.is_some()
            {
                mail.preview = known.preview;
                mail.has_attachment = known.has_attachment;
            } else if let Ok(body) = std::fs::read(cache.body_path(&mail.id)) {
                mail.summarise(crate::features::reader::summary(&body));
            }
        }
        let _ = cache.save_snapshot(Folder::Starred, &snapshot);
        snapshot
    })
    .await
    .map_err(|_| Error::Fetch)
}

/// The starred (`\Flagged`) messages in every folder except Spam and
/// Trash. Gmail's own Starred folder is skipped: it only repeats them.
/// INBOX is searched first, so its copy of a message is the one kept.
fn starred_headers(
    session: &mut imap::Session<impl std::io::Read + std::io::Write>,
    account: &Account,
) -> Result<Vec<Mail>, Error> {
    let names = session
        .list(Some(""), Some("*"))
        .map_err(accounts::logged(Error::Folder, "IMAP folder list"))?;
    let skipped = [
        folder_name(names.iter(), Folder::Junk),
        folder_name(names.iter(), Folder::Trash),
    ];
    let mut paths: Vec<String> = names
        .iter()
        .filter(|name| selectable(name) && !has_attribute(name, "\\Flagged"))
        .map(|name| name.name().to_owned())
        .filter(|path| !skipped.contains(&Some(path.as_str())))
        .collect();
    paths.sort_by_key(|path| !path.eq_ignore_ascii_case("INBOX"));

    let parser = MessageParser::default();
    let mut messages = Vec::new();
    for path in paths {
        let Ok(mailbox) = session.examine(&path) else {
            continue;
        };
        let Some(uid_validity) = mailbox.uid_validity else {
            continue;
        };
        if mailbox.exists == 0 {
            continue;
        }
        let mut uids: Vec<u32> = session
            .uid_search("FLAGGED")
            .map_err(accounts::logged(Error::Fetch, "IMAP"))?
            .into_iter()
            .collect();
        uids.sort_unstable();
        for batch in uids.chunks(HEADER_BATCH_SIZE) {
            let fetched = session
                .uid_fetch(
                    uid_set(batch.iter().copied()),
                    "(UID FLAGS RFC822.SIZE INTERNALDATE BODY.PEEK[HEADER])",
                )
                .map_err(accounts::logged(Error::Fetch, "IMAP"))?;
            for item in &fetched {
                let (Some(uid), Some(bytes)) = (item.uid, item.header()) else {
                    continue;
                };
                if batch.binary_search(&uid).is_ok() {
                    messages.push(header_mail(
                        &parser,
                        item,
                        bytes,
                        uid,
                        account,
                        &path,
                        uid_validity,
                    ));
                }
            }
        }
    }
    Ok(messages)
}

fn sync_headers(
    session: &mut imap::Session<impl std::io::Read + std::io::Write>,
    account: &Account,
    folder: Folder,
    previous: Option<Snapshot>,
    cache: Option<&Cache>,
    downloads: &mpsc::UnboundedSender<DownloadEvent>,
    stream: &Stream<'_>,
) -> Result<(Snapshot, HashMap<u32, Option<u32>>), Error> {
    let path = match folder {
        Folder::Inbox => "INBOX".to_owned(),
        Folder::Custom(id) => id.get().path.clone(),
        _ => {
            let names = session
                .list(Some(""), Some("*"))
                .map_err(accounts::logged(Error::Folder, "IMAP"))?;
            let Some(name) = folder_name(names.iter(), folder) else {
                return Ok(Default::default());
            };
            name.to_owned()
        }
    };
    let mailbox = session
        .examine(&path)
        .map_err(accounts::logged(Error::Folder, "IMAP"))?;
    let uid_validity = mailbox.uid_validity.ok_or(Error::Fetch)?;
    if mailbox.exists == 0 {
        return Ok((
            Snapshot {
                uid_validity: Some(uid_validity),
                ..Snapshot::default()
            },
            HashMap::new(),
        ));
    }
    let mut uids: Vec<_> = session
        .uid_search("ALL")
        .map_err(accounts::logged(Error::Fetch, "IMAP"))?
        .into_iter()
        .collect();
    uids.sort_unstable();
    let mut headers = previous
        .into_iter()
        .flat_map(|snapshot| snapshot.messages)
        .filter(|mail| {
            mail.id.folder == path
                && mail.id.uid_validity == uid_validity
                && uids.binary_search(&mail.id.uid).is_ok()
        })
        .map(|mail| (mail.id.uid, mail))
        .collect::<HashMap<_, _>>();
    let (mut cached, missing): (Vec<_>, Vec<_>) = uids.iter().rev().copied().partition(|uid| {
        headers
            .get(uid)
            .is_some_and(|mail| mail.recipients.is_some() && mail.thread.is_some())
    });
    let mut sizes = HashMap::with_capacity(uids.len());
    let header_progress = (!missing.is_empty()).then(|| {
        let _ = downloads.send(DownloadEvent::HeadersStarted(missing.len()));
        HeaderProgress(downloads)
    });

    let parser = MessageParser::default();
    let mut pending = Vec::new();
    let mut last_update = None;
    let mut fetched_since_checkpoint = false;
    let mut processed = 0;
    let mut next_checkpoint = FIRST_HEADER_BATCH_SIZE;
    let first = missing.len().min(FIRST_HEADER_BATCH_SIZE);
    let batches = [&missing[..first]]
        .into_iter()
        .filter(|batch| !batch.is_empty())
        .chain(missing[first..].chunks(HEADER_BATCH_SIZE));
    for batch in batches {
        let fetched = if downloads.is_closed() {
            Err(Error::Fetch)
        } else {
            session
                .uid_fetch(
                    uid_set(batch.iter().copied()),
                    "(UID FLAGS RFC822.SIZE INTERNALDATE BODY.PEEK[HEADER])",
                )
                .map_err(accounts::logged(Error::Fetch, "IMAP"))
        };
        let fetched = match fetched {
            Ok(fetched) => fetched,
            Err(error) => {
                if fetched_since_checkpoint {
                    save_header_checkpoint(cache, folder, uid_validity, &headers);
                }
                return Err(error);
            }
        };
        for item in fetched.iter() {
            let (Some(uid), Some(bytes)) = (item.uid, item.header()) else {
                continue;
            };
            if batch.binary_search_by(|probe| uid.cmp(probe)).is_err() {
                continue;
            }
            let mail = header_mail(&parser, item, bytes, uid, account, &path, uid_validity);
            if stream.shows(&mail) {
                pending.push(mail.clone());
            }
            sizes.insert(uid, item.size);
            headers.insert(uid, mail);
            fetched_since_checkpoint = true;
        }
        processed += batch.len();
        if !pending.is_empty()
            && last_update
                .is_none_or(|last: std::time::Instant| last.elapsed() >= HEADER_UPDATE_INTERVAL)
        {
            let _ = downloads.send(DownloadEvent::HeadersReady(std::mem::take(&mut pending)));
            last_update = Some(std::time::Instant::now());
        }
        let _ = downloads.send(DownloadEvent::HeadersFetched(batch.len()));

        if fetched_since_checkpoint && processed >= next_checkpoint && processed < missing.len() {
            save_header_checkpoint(cache, folder, uid_validity, &headers);
            fetched_since_checkpoint = false;
            next_checkpoint = processed.saturating_mul(2);
        }
    }
    if !pending.is_empty() {
        let _ = downloads.send(DownloadEvent::HeadersReady(pending));
    }
    drop(header_progress);
    if downloads.is_closed() {
        if fetched_since_checkpoint {
            save_header_checkpoint(cache, folder, uid_validity, &headers);
        }
        return Err(Error::Fetch);
    }
    cached.reverse();
    for batch in cached.chunks(METADATA_BATCH_SIZE) {
        let flags = if downloads.is_closed() {
            Err(Error::Fetch)
        } else {
            session
                .uid_fetch(uid_set(batch.iter().copied()), "(UID FLAGS RFC822.SIZE)")
                .map_err(accounts::logged(Error::Fetch, "IMAP"))
        };
        let flags = match flags {
            Ok(flags) => flags,
            Err(error) => {
                if fetched_since_checkpoint {
                    save_header_checkpoint(cache, folder, uid_validity, &headers);
                }
                return Err(error);
            }
        };
        for item in flags.iter() {
            let Some(uid) = item.uid else { continue };
            if batch.binary_search(&uid).is_err() {
                continue;
            }
            if let Some(mail) = headers.get_mut(&uid) {
                mail.unread = !item.flags().contains(&Flag::Seen);
                mail.flagged = item.flags().contains(&Flag::Flagged);
                sizes.insert(uid, item.size);
            }
        }
    }
    let messages = uids
        .into_iter()
        .filter(|uid| sizes.contains_key(uid))
        .filter_map(|uid| headers.remove(&uid))
        .collect();
    Ok((
        Snapshot {
            messages,
            uid_validity: Some(uid_validity),
            sorted: 0,
        },
        sizes,
    ))
}

/// A message from a fetched header: sender, subject, date, flags and
/// thread headers.
fn header_mail(
    parser: &MessageParser,
    item: &imap::types::Fetch,
    bytes: &[u8],
    uid: u32,
    account: &Account,
    path: &str,
    uid_validity: u32,
) -> Mail {
    let header = parser.parse_headers(bytes);
    let from = header
        .as_ref()
        .and_then(|header| header.from())
        .and_then(|from| from.first());
    let address = from
        .as_ref()
        .and_then(|from| from.address())
        .unwrap_or_default();
    let date = item.internal_date();
    Mail {
        id: MailId {
            account: account.id,
            folder: path.to_owned(),
            uid_validity,
            uid,
            graph_id: None,
        },
        account_email: account.email.clone(),
        unread: !item.flags().contains(&Flag::Seen),
        flagged: item.flags().contains(&Flag::Flagged),
        sender: from
            .as_ref()
            .and_then(|from| from.name())
            .filter(|name| !name.is_empty())
            .or_else(|| (!address.is_empty()).then_some(address))
            .map_or_else(|| fl!("mail-unknown-sender"), str::to_owned),
        address: address.to_owned(),
        recipients: Some(
            header
                .as_ref()
                .and_then(|header| header.to())
                .map(Contact::from_list)
                .unwrap_or_default(),
        ),
        subject: header
            .as_ref()
            .and_then(|header| header.subject())
            .filter(|subject| !subject.is_empty())
            .map_or_else(|| fl!("mail-no-subject"), str::to_owned),
        time: date
            .map(|date| date.format("%Y-%m-%d").to_string())
            .unwrap_or_default(),
        timestamp: date.map_or(i64::MIN, |date| date.timestamp()),
        thread: Some(header.as_ref().map_or_else(
            super::threads::ThreadHeaders::default,
            super::threads::ThreadHeaders::from_headers,
        )),
        preview: None,
        has_attachment: false,
    }
}

fn save_header_checkpoint(
    cache: Option<&Cache>,
    folder: Folder,
    uid_validity: u32,
    headers: &HashMap<u32, Mail>,
) {
    if let Some(cache) = cache {
        let mut messages: Vec<_> = headers.values().cloned().collect();
        messages.sort_unstable_by_key(|mail| mail.id.uid);
        let _ = cache.save_snapshot(
            folder,
            &Snapshot {
                messages,
                uid_validity: Some(uid_validity),
                sorted: 0,
            },
        );
    }
}

fn uid_set(uids: impl Iterator<Item = u32>) -> String {
    use std::fmt::Write;

    let mut uids = uids.peekable();
    let mut set = String::new();
    while let Some(first) = uids.next() {
        let mut last = first;
        while let Some(&next) = uids.peek() {
            if next.abs_diff(last) != 1 || (last != first && (next > last) != (last > first)) {
                break;
            }
            last = uids.next().expect("peeked UID");
        }
        if !set.is_empty() {
            set.push(',');
        }
        if last == first {
            let _ = write!(set, "{first}");
        } else {
            let _ = write!(set, "{}:{}", first.min(last), first.max(last));
        }
    }
    set
}

fn prefetch_bodies(
    session: &mut Session,
    pending: Vec<(MailId, Option<usize>, PathBuf)>,
    downloads: &mpsc::UnboundedSender<DownloadEvent>,
    summaries: &mut Summaries<'_>,
) {
    let (small, large): (Vec<_>, Vec<_>) = pending
        .into_iter()
        .partition(|(_, size, _)| size.is_some_and(|size| size <= SMALL_BODY_BYTES));
    let batches = small
        .chunks(8)
        .map(|batch| (batch, SMALL_BODY_BYTES))
        .chain(large.chunks(1).map(|batch| (batch, MAX_BODY_BYTES)));
    for (batch, limit) in batches {
        if downloads.is_closed() {
            break;
        }
        let missing: Vec<_> = batch
            .iter()
            .filter(|(_, _, path)| !path.is_file())
            .collect();
        let mut saved = batch.len() - missing.len();
        if !missing.is_empty() {
            let Ok(fetched) = session.uid_fetch(
                uid_set(missing.iter().map(|(id, _, _)| id.uid)),
                format!("(UID BODY.PEEK[]<0.{}>)", limit + 1),
            ) else {
                break;
            };
            for (id, size, path) in missing {
                if let Some(body) = fetched
                    .iter()
                    .find(|message| message.uid == Some(id.uid))
                    .and_then(|message| message.body())
                    .filter(|body| {
                        body.len() <= limit && size.is_none_or(|size| size == body.len())
                    })
                    && cache::save_body(path, body).is_ok()
                {
                    summaries.add(id.clone(), body);
                    saved += 1;
                }
            }
        }
        summaries.show();
        if saved > 0 {
            let _ = downloads.send(DownloadEvent::Saved(saved));
        }
    }
}

fn selectable(name: &Name) -> bool {
    !name.attributes().iter().any(|attr| {
        matches!(attr, NameAttribute::NoSelect)
            || matches!(attr, NameAttribute::Custom(value)
                if value.eq_ignore_ascii_case("\\Noselect")
                    || value.eq_ignore_ascii_case("\\NonExistent"))
    })
}

/// Lists each IMAP account's folders other than INBOX and the standard
/// folders. An account that cannot be reached contributes none.
pub(crate) async fn custom_folders(accounts: Vec<Account>) -> Vec<CustomFolder> {
    let lists = stream::iter(
        accounts
            .into_iter()
            .filter(|account| !account.microsoft_graph)
            .map(|account| {
                let id = account.id;
                accounts::with_imap(account, move |session| -> Result<_, Error> {
                    let names = session
                        .list(Some(""), Some("*"))
                        .map_err(accounts::logged(Error::Folder, "IMAP folder list"))?;
                    Ok(custom_folders_in(id, names.iter()))
                })
            }),
    )
    .buffer_unordered(4)
    .collect::<Vec<_>>()
    .await;
    lists.into_iter().flatten().flatten().collect()
}

/// The unread counts of each account's `folders`, fetched with a few
/// accounts at a time. Accounts that cannot be reached are left out, so
/// their last known counts stay.
pub(crate) async fn unread_counts(
    targets: Vec<(Account, Vec<Folder>)>,
) -> Vec<(uuid::Uuid, Vec<(Folder, u32)>)> {
    stream::iter(
        targets
            .into_iter()
            .filter(|(_, folders)| !folders.is_empty())
            .map(|(account, folders)| async move {
                let id = account.id;
                let counts = if account.microsoft_graph {
                    super::graph::unread_counts(id, folders).await
                } else {
                    accounts::with_imap(account, move |session| {
                        imap_unread_counts(session, &folders)
                    })
                    .await
                    .ok()
                };
                counts.map(|counts| (id, counts))
            }),
    )
    .buffer_unordered(4)
    .filter_map(std::future::ready)
    .collect()
    .await
}

/// Asks the server for each folder's number of unseen messages with
/// `STATUS (UNSEEN)`. A folder the server lacks or refuses is left out.
fn imap_unread_counts(
    session: &mut imap::Session<impl std::io::Read + std::io::Write>,
    folders: &[Folder],
) -> Result<Vec<(Folder, u32)>, Error> {
    use imap::types::{StatusAttribute, UnsolicitedResponse};

    let needs_names = folders
        .iter()
        .any(|folder| !matches!(folder, Folder::Inbox | Folder::Custom(_)));
    let names = if needs_names {
        Some(
            session
                .list(Some(""), Some("*"))
                .map_err(accounts::logged(Error::Folder, "IMAP folder list"))?,
        )
    } else {
        None
    };
    let mut counts = Vec::with_capacity(folders.len());
    for &folder in folders {
        let path = match folder {
            Folder::Inbox => "INBOX".to_owned(),
            Folder::Custom(id) => id.get().path.clone(),
            _ => match names
                .as_ref()
                .and_then(|names| folder_name(names.iter(), folder))
            {
                Some(name) => name.to_owned(),
                None => continue,
            },
        };
        // The imap crate hands STATUS replies over as unsolicited responses.
        // Drop any older ones so only this folder's reply is read.
        while session.unsolicited_responses.try_recv().is_ok() {}
        if session.status(&path, "(UNSEEN)").is_err() {
            continue;
        }
        let unseen = std::iter::from_fn(|| session.unsolicited_responses.try_recv().ok())
            .filter_map(|response| match response {
                UnsolicitedResponse::Status { attributes, .. } => {
                    attributes.iter().find_map(|attribute| match attribute {
                        StatusAttribute::Unseen(count) => Some(*count),
                        _ => None,
                    })
                }
                _ => None,
            })
            .last();
        if let Some(unseen) = unseen {
            counts.push((folder, unseen));
        }
    }
    Ok(counts)
}

/// Whether the server marks the folder with `attribute`, such as a
/// special-use flag like `\\Flagged`.
fn has_attribute(name: &Name, attribute: &str) -> bool {
    name.attributes().iter().any(
        |attr| matches!(attr, NameAttribute::Custom(value) if value.eq_ignore_ascii_case(attribute)),
    )
}

fn custom_folders_in<'a>(
    account: uuid::Uuid,
    names: impl Iterator<Item = &'a Name> + Clone,
) -> Vec<CustomFolder> {
    let standard: Vec<&str> = Folder::ALL
        .into_iter()
        .filter_map(|folder| folder_name(names.clone(), folder))
        .collect();
    let all = names.clone();
    let mut folders: Vec<CustomFolder> = names
        .filter(|name| selectable(name))
        // Gmail's Starred folder: the app's own Starred view replaces it.
        .filter(|name| !has_attribute(name, "\\Flagged"))
        .filter(|name| !name.name().eq_ignore_ascii_case("INBOX"))
        .filter(|name| !standard.contains(&name.name()))
        .map(|name| {
            let decoded = decode_folder_name(name.name());
            let label = match name.delimiter() {
                Some(delimiter) if !delimiter.is_empty() => {
                    decoded.split(delimiter).collect::<Vec<_>>().join(" / ")
                }
                _ => decoded,
            };
            CustomFolder {
                account,
                path: name.name().to_owned(),
                label,
                removal: removal(name, all.clone()),
            }
        })
        .collect();
    folders.sort_by_cached_key(|folder| folder.label.to_lowercase());
    folders
}

/// Whether a custom folder may be deleted: not if the server marks it as
/// special (Gmail's All Mail and Important, for example) or if it has
/// subfolders.
fn removal<'a>(name: &Name, mut names: impl Iterator<Item = &'a Name>) -> Removal {
    const SPECIAL_USE: [&str; 8] = [
        "\\All",
        "\\Archive",
        "\\Drafts",
        "\\Flagged",
        "\\Important",
        "\\Junk",
        "\\Sent",
        "\\Trash",
    ];
    if SPECIAL_USE
        .iter()
        .any(|attribute| has_attribute(name, attribute))
    {
        return Removal::Protected;
    }
    let children = name
        .delimiter()
        .filter(|delimiter| !delimiter.is_empty())
        .map(|delimiter| format!("{}{delimiter}", name.name()));
    let has_children = has_attribute(name, "\\HasChildren")
        || children.is_some_and(|prefix| names.any(|other| other.name().starts_with(&prefix)));
    if has_children {
        Removal::HasSubfolders
    } else {
        Removal::Allowed
    }
}

/// How many messages a custom folder holds, for the confirmation before
/// deleting it. `None` if the server can't be asked.
pub(crate) async fn folder_message_count(account: Account, folder: Folder) -> Option<u32> {
    use imap::types::{StatusAttribute, UnsolicitedResponse};

    let Folder::Custom(id) = folder else {
        return None;
    };
    if account.microsoft_graph {
        return None;
    }
    let path = id.get().path.clone();
    accounts::with_imap(account, move |session| -> Result<Option<u32>, Error> {
        while session.unsolicited_responses.try_recv().is_ok() {}
        session
            .status(&path, "(MESSAGES)")
            .map_err(accounts::logged(Error::Folder, "IMAP"))?;
        Ok(
            std::iter::from_fn(|| session.unsolicited_responses.try_recv().ok())
                .filter_map(|response| match response {
                    UnsolicitedResponse::Status { attributes, .. } => {
                        attributes.iter().find_map(|attribute| match attribute {
                            StatusAttribute::Messages(count) => Some(*count),
                            _ => None,
                        })
                    }
                    _ => None,
                })
                .last(),
        )
    })
    .await
    .ok()
    .flatten()
}

/// Deletes a custom folder, and the messages in it, on the server. Only
/// folders whose [`Removal`] allows it are deleted.
pub(crate) async fn delete_folder(account: Account, folder: Folder) -> Result<(), Error> {
    let Folder::Custom(id) = folder else {
        return Err(Error::ChangeFailed);
    };
    let custom = id.get();
    if custom.removal != Removal::Allowed || account.microsoft_graph {
        return Err(Error::ChangeFailed);
    }
    let path = custom.path.clone();
    let cache = Cache::for_account(&account);
    accounts::with_imap(account, move |session| -> Result<(), Error> {
        session
            .delete(&path)
            .map_err(accounts::logged(Error::ChangeFailed, "IMAP folder delete"))?;
        if let Some(cache) = cache {
            cache.remove_snapshot(folder);
        }
        Ok(())
    })
    .await
}

/// Decodes IMAP's modified UTF-7 (RFC 3501 section 5.1.3) for display,
/// keeping the raw name if it is malformed.
fn decode_folder_name(name: &str) -> String {
    use base64::Engine;

    let mut decoded = String::with_capacity(name.len());
    let mut rest = name;
    while let Some(start) = rest.find('&') {
        decoded.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('-').map(|end| start + end) else {
            return name.to_owned();
        };
        let encoded = &rest[start + 1..end];
        if encoded.is_empty() {
            decoded.push('&');
        } else {
            let Ok(bytes) =
                base64::engine::general_purpose::STANDARD_NO_PAD.decode(encoded.replace(',', "/"))
            else {
                return name.to_owned();
            };
            let units: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
                .collect();
            let Ok(text) = String::from_utf16(&units) else {
                return name.to_owned();
            };
            decoded.push_str(&text);
        }
        rest = &rest[end + 1..];
    }
    decoded.push_str(rest);
    decoded
}

/// The server folder a message is moved to: a standard folder found by
/// [`folder_name`], or a custom folder by its path if the server still
/// lists it.
fn move_destination<'a>(
    names: impl Iterator<Item = &'a Name> + Clone,
    folder: Folder,
) -> Option<&'a str> {
    match folder {
        Folder::Custom(id) => listed_folder(names, &id.get().path),
        _ => folder_name(names, folder),
    }
}

/// The folder at `path`, if the server lists it and it can hold messages.
fn listed_folder<'a>(mut names: impl Iterator<Item = &'a Name>, path: &str) -> Option<&'a str> {
    names
        .find(|name| selectable(name) && name.name() == path)
        .map(Name::name)
}

/// Sets or clears a message's flag, such as `\Seen`.
fn store_flag(
    session: &mut imap::Session<impl std::io::Read + std::io::Write>,
    uid: &str,
    flag: &str,
    on: bool,
) -> imap::error::Result<()> {
    let sign = if on { '+' } else { '-' };
    session
        .uid_store(uid, format!("{sign}FLAGS.SILENT ({flag})"))
        .map(|_| ())
}

fn folder_name<'a>(
    names: impl Iterator<Item = &'a Name> + Clone,
    folder: Folder,
) -> Option<&'a str> {
    let (attribute, aliases): (&str, &[&str]) = match folder {
        Folder::Drafts => ("\\Drafts", &["Drafts", "Draft"]),
        Folder::Sent => (
            "\\Sent",
            &["Sent", "Sent Mail", "Sent Items", "Sent Messages"],
        ),
        Folder::Archive => ("\\Archive", &["Archive", "Archives"]),
        Folder::Junk => ("\\Junk", &["Junk", "Spam", "Junk Email"]),
        Folder::Trash => ("\\Trash", &["Trash", "Deleted Items", "Deleted Messages"]),
        Folder::Inbox => return Some("INBOX"),
        Folder::Starred | Folder::Custom(_) => return None,
    };
    let selectable = names.filter(|name| selectable(name));
    selectable
        .clone()
        .find(|name| {
            name.attributes().iter().any(|attr| {
        matches!(attr, NameAttribute::Custom(value) if value.eq_ignore_ascii_case(attribute))
    })
        })
        .or_else(|| {
            selectable
                .filter_map(|name| {
                    let leaf = name
                        .delimiter()
                        .and_then(|delimiter| name.name().rsplit(delimiter).next())
                        .unwrap_or_else(|| name.name());
                    aliases
                        .iter()
                        .position(|alias| leaf.eq_ignore_ascii_case(alias))
                        .map(|priority| ((leaf != name.name(), priority), name))
                })
                .min_by_key(|(rank, _)| *rank)
                .map(|(_, name)| name)
        })
        .map(Name::name)
}

pub(super) async fn change(
    account: Account,
    folder: Folder,
    id: MailId,
    change: Change,
) -> Result<(), Error> {
    if account.microsoft_graph {
        return super::graph::change(account, folder, id, change).await;
    }
    let cache = Cache::for_account(&account);
    accounts::with_imap_session(account, move |session| {
        let cache = cache.as_ref().and_then(|cache| {
            let lock = cache.sync_lock(folder).ok()?;
            Some((cache, lock))
        });
        let mailbox = session
            .select(&id.folder)
            .map_err(accounts::logged(Error::Folder, "IMAP"))?;
        if mailbox.uid_validity != Some(id.uid_validity) {
            return Err(Error::MessageUnavailable);
        }
        let uid = id.uid.to_string();
        match change {
            Change::Move(folder) => {
                let names = session
                    .list(Some(""), Some("*"))
                    .map_err(accounts::logged(Error::DestinationUnavailable, "IMAP"))?;
                let destination = move_destination(names.iter(), folder)
                    .filter(|name| *name != id.folder)
                    .ok_or(Error::DestinationUnavailable)?;
                session
                    .uid_mv(uid, destination)
                    .map_err(accounts::logged(Error::ChangeFailed, "IMAP"))?;
            }
            Change::DeletePermanently => {
                if folder != Folder::Trash {
                    return Err(Error::MessageUnavailable);
                }
                let names = session
                    .list(Some(""), Some("*"))
                    .map_err(accounts::logged(Error::Folder, "IMAP"))?;
                if folder_name(names.iter(), Folder::Trash) != Some(id.folder.as_str()) {
                    return Err(Error::MessageUnavailable);
                }
                let capabilities = session
                    .capabilities()
                    .map_err(accounts::logged(Error::ChangeFailed, "IMAP"))?;
                if !["UIDPLUS", "IMAP4rev2", "IMAP4REV2"]
                    .into_iter()
                    .any(|name| capabilities.has_str(name))
                {
                    return Err(Error::PermanentDeleteUnsupported);
                }
                let flags = session
                    .uid_fetch(&uid, "(UID FLAGS)")
                    .map_err(accounts::logged(Error::ChangeFailed, "IMAP"))?;
                if let Some(message) = flags.iter().find(|message| message.uid == Some(id.uid)) {
                    let already_deleted = message.flags().contains(&imap::types::Flag::Deleted);
                    if !already_deleted {
                        session
                            .uid_store(&uid, "+FLAGS.SILENT (\\Deleted)")
                            .map_err(accounts::logged(Error::ChangeFailed, "IMAP"))?;
                    }
                    if session.uid_expunge(&uid).is_err() {
                        if !already_deleted {
                            let _ = session.uid_store(&uid, "-FLAGS.SILENT (\\Deleted)");
                        }
                        return Err(Error::ChangeFailed);
                    }
                }
                if let Some((cache, _)) = &cache {
                    let _ = std::fs::remove_file(cache.body_path(&id));
                }
            }
            Change::Seen(seen) => {
                store_flag(session, &uid, "\\Seen", seen)
                    .map_err(accounts::logged(Error::ChangeFailed, "IMAP"))?;
            }
            Change::Flagged(flagged) => {
                store_flag(session, &uid, "\\Flagged", flagged)
                    .map_err(accounts::logged(Error::ChangeFailed, "IMAP"))?;
            }
        }
        if let Some((cache, _lock)) = cache
            && let Some(mut snapshot) = cache.snapshot(folder)
        {
            change.apply(&mut snapshot.messages, &id);
            let _ = cache.save_snapshot(folder, &snapshot);
        }
        Ok(())
    })
    .await
}

/// Reads what a message says, downloading it if it isn't saved.
pub async fn summary(account: Account, id: MailId) -> Result<Summary, Error> {
    let body = body(account, id).await?;
    tokio::task::spawn_blocking(move || crate::features::reader::summary(&body))
        .await
        .map_err(|_| Error::Fetch)
}

pub async fn body(account: Account, id: MailId) -> Result<Arc<[u8]>, Error> {
    if account.microsoft_graph {
        return super::graph::body(account, id, MAX_BODY_BYTES).await;
    }
    let path = Cache::for_account(&account).map(|cache| cache.body_path(&id));
    if let Some(path) = &path
        && let Ok(bytes) = tokio::fs::read(path).await
        && bytes.len() <= MAX_BODY_BYTES
    {
        return Ok(bytes.into());
    }
    accounts::with_imap(account, move |session| {
        let mailbox = session
            .examine(&id.folder)
            .map_err(accounts::logged(Error::Folder, "IMAP"))?;
        if mailbox.uid_validity != Some(id.uid_validity) {
            return Err(Error::MessageUnavailable);
        }
        let messages = session
            .uid_fetch(
                id.uid.to_string(),
                format!("(UID BODY.PEEK[]<0.{}>)", MAX_BODY_BYTES + 1),
            )
            .map_err(accounts::logged(Error::Fetch, "IMAP"))?;
        let body = messages
            .iter()
            .find(|message| message.uid == Some(id.uid))
            .and_then(|message| message.body())
            .ok_or(Error::MessageUnavailable)?;
        if body.len() > MAX_BODY_BYTES {
            return Err(Error::MessageTooLarge);
        }
        if let Some(path) = path {
            let _ = cache::save_body(&path, body);
        }
        Ok(Arc::from(body))
    })
    .await
}

#[cfg(test)]
mod header_tests {
    use super::*;

    #[test]
    #[ignore = "requires loopback TCP"]
    fn cold_sync_publishes_recent_headers_before_requesting_older_mail() {
        use std::{
            io::{BufRead, BufReader, Write},
            net::TcpListener,
            time::Duration,
        };

        fn command(socket: &mut BufReader<TcpStream>, expected: &str) -> String {
            let mut line = String::new();
            socket.read_line(&mut line).unwrap();
            let (tag, request) = line.trim_end().split_once(' ').unwrap();
            assert_eq!(request, expected);
            tag.to_owned()
        }

        fn reply_with_headers(
            socket: &mut TcpStream,
            tag: &str,
            uids: std::ops::RangeInclusive<u32>,
        ) {
            for uid in uids {
                let bytes = format!(
                    "From: sender@example.org\r\nTo: inbox@example.org\r\nSubject: Message {uid}\r\n\r\n"
                );
                write!(socket, "* {uid} FETCH (UID {uid} FLAGS () RFC822.SIZE 123 INTERNALDATE \"24-Nov-2026 12:00:00 +0000\" BODY[HEADER] {{{}}}\r\n{bytes})\r\n", bytes.len()).unwrap();
            }
            write!(socket, "{tag} OK fetched\r\n").unwrap();
        }

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let (events, mut received) = mpsc::unbounded_channel();
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut socket = BufReader::new(socket);
            writeln!(socket.get_mut(), "* OK ready\r").unwrap();
            let tag = command(&mut socket, "LOGIN \"test\" \"fixture\"");
            write!(socket.get_mut(), "{tag} OK logged in\r\n").unwrap();
            let tag = command(&mut socket, "EXAMINE \"INBOX\"");
            write!(
                socket.get_mut(),
                "* 52 EXISTS\r\n* OK [UIDVALIDITY 1] ready\r\n{tag} OK examined\r\n"
            )
            .unwrap();
            let tag = command(&mut socket, "UID SEARCH ALL");
            let uids = (1..=52)
                .map(|uid| uid.to_string())
                .collect::<Vec<_>>()
                .join(" ");
            write!(socket.get_mut(), "* SEARCH {uids}\r\n{tag} OK searched\r\n").unwrap();

            let tag = command(
                &mut socket,
                "UID FETCH 3:52 (UID FLAGS RFC822.SIZE INTERNALDATE BODY.PEEK[HEADER])",
            );
            reply_with_headers(socket.get_mut(), &tag, 3..=52);
            let tag = command(
                &mut socket,
                "UID FETCH 1:2 (UID FLAGS RFC822.SIZE INTERNALDATE BODY.PEEK[HEADER])",
            );
            assert!(matches!(
                received.try_recv(),
                Ok(DownloadEvent::HeadersStarted(52))
            ));
            let Ok(DownloadEvent::HeadersReady(recent)) = received.try_recv() else {
                panic!("recent headers were not delivered before older mail was requested");
            };
            assert_eq!(recent.len(), 50);
            assert_eq!(recent.iter().map(|mail| mail.id.uid).max(), Some(52));
            reply_with_headers(socket.get_mut(), &tag, 1..=2);
            received
        });

        let socket = TcpStream::connect(address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut client = imap::Client::new(socket);
        client.read_greeting().unwrap();
        let mut session = client.login("test", "fixture").unwrap();
        let account = Account {
            id: uuid::Uuid::new_v4(),
            email: "inbox@example.org".into(),
            username: "test".into(),
            imap_host: "localhost".into(),
            imap_port: 993,
            online: false,
            microsoft_graph: false,
        };
        let (snapshot, _) = sync_headers(
            &mut session,
            &account,
            Folder::Inbox,
            None,
            None,
            &events,
            &Stream::All,
        )
        .unwrap();
        assert_eq!(snapshot.messages.len(), 52);
        let mut received = server.join().unwrap();
        assert!(
            std::iter::from_fn(|| received.try_recv().ok()).any(|event| {
                matches!(event, DownloadEvent::HeadersReady(older) if older.len() == 2)
            })
        );
    }

    #[test]
    fn compresses_uid_ranges_without_fetching_missing_uids() {
        assert_eq!(uid_set([1, 2, 3, 7, 10, 11].into_iter()), "1:3,7,10:11");
        assert_eq!(uid_set([11, 10, 7, 3, 2, 1].into_iter()), "10:11,7,1:3");
        assert_eq!(
            uid_set([u32::MAX, u32::MAX - 1].into_iter()),
            "4294967294:4294967295"
        );
    }
}

#[cfg(test)]
mod folder_tests {
    use super::*;
    use std::io::{Cursor, Read, Write};

    /// A fake IMAP server that replays a scripted response and ignores
    /// whatever the client sends.
    struct Replay(Cursor<Vec<u8>>);

    impl Read for Replay {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.0.read(buf)
        }
    }

    impl Write for Replay {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn listed(list: &str) -> Vec<CustomFolder> {
        custom_folders_in(uuid::Uuid::nil(), names(list).iter())
    }

    #[test]
    fn lists_only_folders_that_are_not_standard() {
        // Shaped like iCloud's LIST reply: standard folders without
        // special-use flags, plus nested and non-selectable folders.
        let folders = listed(concat!(
            "* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n",
            "* LIST (\\HasNoChildren) \"/\" \"Sent Messages\"\r\n",
            "* LIST (\\HasNoChildren) \"/\" \"Drafts\"\r\n",
            "* LIST (\\HasNoChildren) \"/\" \"Deleted Messages\"\r\n",
            "* LIST (\\HasNoChildren) \"/\" \"Junk\"\r\n",
            "* LIST (\\HasNoChildren) \"/\" \"Archive\"\r\n",
            "* LIST (\\HasChildren) \"/\" \"Projects\"\r\n",
            "* LIST (\\HasNoChildren) \"/\" \"Projects/2026\"\r\n",
            "* LIST (\\Noselect \\HasChildren) \"/\" \"Old\"\r\n",
            "* LIST (\\HasNoChildren) \"/\" \"receipts\"\r\n",
        ));
        let labels: Vec<_> = folders.iter().map(|f| f.label.as_str()).collect();
        assert_eq!(labels, ["Projects", "Projects / 2026", "receipts"]);
        assert_eq!(folders[1].path, "Projects/2026");
    }

    /// The server's folders for a scripted LIST reply.
    fn names(list: &str) -> imap::types::ZeroCopy<Vec<Name>> {
        let script = format!("a1 OK logged in\r\n{list}a2 OK listed\r\n");
        let client = imap::Client::new(Replay(Cursor::new(script.into_bytes())));
        let mut session = client.login("user", "secret").map_err(|(e, _)| e).unwrap();
        session.list(Some(""), Some("*")).unwrap()
    }

    #[test]
    fn custom_folders_resolve_as_move_destinations() {
        let names = names(concat!(
            "* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n",
            "* LIST (\\HasNoChildren \\Archive) \"/\" \"Archive\"\r\n",
            "* LIST (\\HasNoChildren) \"/\" \"Projects/2026\"\r\n",
        ));
        let custom = |path: &str| {
            Folder::Custom(
                CustomFolder {
                    account: uuid::Uuid::nil(),
                    path: path.into(),
                    label: path.into(),
                    ..Default::default()
                }
                .intern(),
            )
        };
        assert_eq!(
            move_destination(names.iter(), custom("Projects/2026")),
            Some("Projects/2026")
        );
        assert_eq!(
            move_destination(names.iter(), Folder::Archive),
            Some("Archive")
        );
        assert_eq!(
            move_destination(names.iter(), custom("Gone")),
            None,
            "a folder deleted on the server is no destination"
        );
    }

    #[test]
    fn special_use_folders_cannot_be_deleted() {
        let folders = listed(concat!(
            "* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n",
            "* LIST (\\HasNoChildren \\All) \"/\" \"[Gmail]/All Mail\"\r\n",
            "* LIST (\\HasNoChildren \\Important) \"/\" \"[Gmail]/Important\"\r\n",
            "* LIST (\\HasChildren) \"/\" \"Projects\"\r\n",
            "* LIST (\\HasNoChildren) \"/\" \"Projects/2026\"\r\n",
            // No \\HasChildren attribute, but a subfolder is listed.
            "* LIST () \"/\" \"Clients\"\r\n",
            "* LIST () \"/\" \"Clients/Acme\"\r\n",
            "* LIST (\\HasNoChildren) \"/\" \"Receipts\"\r\n",
        ));
        let removal: Vec<(&str, Removal)> = folders
            .iter()
            .map(|folder| (folder.path.as_str(), folder.removal))
            .collect();
        assert_eq!(
            removal,
            [
                ("[Gmail]/All Mail", Removal::Protected),
                ("[Gmail]/Important", Removal::Protected),
                ("Clients", Removal::HasSubfolders),
                ("Clients/Acme", Removal::Allowed),
                ("Projects", Removal::HasSubfolders),
                ("Projects/2026", Removal::Allowed),
                ("Receipts", Removal::Allowed),
            ]
        );
    }

    #[test]
    fn gmail_starred_folder_is_hidden() {
        let folders = listed(concat!(
            "* LIST (\\HasNoChildren) \"/\" \"INBOX\"\r\n",
            "* LIST (\\Noselect \\HasChildren) \"/\" \"[Gmail]\"\r\n",
            "* LIST (\\HasNoChildren \\Flagged) \"/\" \"[Gmail]/Starred\"\r\n",
            "* LIST (\\HasNoChildren) \"/\" \"Receipts\"\r\n",
        ));
        let labels: Vec<_> = folders.iter().map(|f| f.label.as_str()).collect();
        assert_eq!(labels, ["Receipts"]);
    }

    #[test]
    fn special_use_flags_mark_standard_folders_under_any_name() {
        let folders = listed(concat!(
            "* LIST (\\HasNoChildren \\Sent) \"/\" \"Skickat\"\r\n",
            "* LIST (\\HasNoChildren) \"/\" \"Family\"\r\n",
        ));
        let labels: Vec<_> = folders.iter().map(|f| f.label.as_str()).collect();
        assert_eq!(labels, ["Family"]);
    }

    #[test]
    fn folder_names_decode_from_modified_utf7() {
        assert_eq!(decode_folder_name("Kvitton/&AMQ-renden"), "Kvitton/Ärenden");
        assert_eq!(decode_folder_name("Tom &- Jerry"), "Tom & Jerry");
        assert_eq!(decode_folder_name("&ZeVnLIqe-"), "日本語");
        assert_eq!(decode_folder_name("plain"), "plain");
        assert_eq!(decode_folder_name("broken&AMQ"), "broken&AMQ");
    }

    #[test]
    fn interning_gives_one_handle_per_account_and_path() {
        let folder = |path: &str| CustomFolder {
            account: uuid::Uuid::nil(),
            path: path.into(),
            label: path.into(),
            ..Default::default()
        };
        let a = folder("Interned/A").intern();
        assert_eq!(a, folder("Interned/A").intern());
        assert_ne!(a, folder("Interned/B").intern());
        assert_eq!(a.get().path, "Interned/A");
    }
}

#[cfg(test)]
mod rule_tests {
    use super::*;
    use crate::features::rules::{Condition, Field, Operator};
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        time::Duration,
    };

    const HEADERS: &str = "(UID FLAGS RFC822.SIZE INTERNALDATE BODY.PEEK[HEADER])";

    /// An IMAP session with a server that expects exactly these commands
    /// and gives these answers, each followed by the given status.
    fn session(
        script: Vec<(String, String, &'static str)>,
    ) -> (imap::Session<TcpStream>, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut socket = BufReader::new(socket);
            write!(socket.get_mut(), "* OK ready\r\n").unwrap();
            let login = ("LOGIN \"test\" \"fixture\"".to_owned(), String::new(), "OK");
            for (expected, answer, status) in std::iter::once(login).chain(script) {
                let mut line = String::new();
                socket.read_line(&mut line).unwrap();
                let (tag, request) = line.trim_end().split_once(' ').unwrap();
                assert_eq!(request, expected);
                write!(socket.get_mut(), "{answer}{tag} {status} done\r\n").unwrap();
            }
        });
        let socket = TcpStream::connect(address).unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut client = imap::Client::new(socket);
        client.read_greeting().unwrap();
        (client.login("test", "fixture").unwrap(), server)
    }

    fn step(command: &str, answer: &str) -> (String, String, &'static str) {
        (command.into(), answer.into(), "OK")
    }

    fn header(uid: u32, sender: &str) -> String {
        let bytes =
            format!("From: {sender}\r\nSubject: Hello\r\nMessage-ID: <{uid}@example.org>\r\n\r\n");
        format!(
            "* {uid} FETCH (UID {uid} FLAGS () RFC822.SIZE 123 INTERNALDATE \"24-Nov-2026 12:00:0{uid} +0000\" BODY[HEADER] {{{}}}\r\n{bytes})\r\n",
            bytes.len()
        )
    }

    fn account() -> Account {
        Account {
            id: uuid::Uuid::new_v4(),
            email: "inbox@example.org".into(),
            username: "test".into(),
            imap_host: "localhost".into(),
            imap_port: 993,
            online: false,
            microsoft_graph: false,
        }
    }

    fn rule(sender: &str, destination: Destination) -> Rule {
        Rule {
            conditions: vec![Condition::text(Field::From, Operator::Is, sender)],
            destination: Some(destination),
            ..Rule::new()
        }
    }

    fn receipts() -> Destination {
        Destination::Folder {
            path: "Receipts".into(),
            label: "Receipts".into(),
        }
    }

    /// Syncs the Inbox as `sync` does, returning what the list was shown
    /// while headers arrived, the final contents and what was sorted.
    fn sync_inbox(
        session: &mut imap::Session<TcpStream>,
        cache: &Cache,
        rules: &[Rule],
    ) -> (Vec<u32>, Snapshot, Sorted) {
        let (events, mut received) = mpsc::unbounded_channel();
        let record = cache.sort_record();
        let (mut snapshot, sizes) = sync_headers(
            session,
            &account(),
            Folder::Inbox,
            None,
            None,
            &events,
            &Stream::new(true, rules, record.as_ref()),
        )
        .unwrap();
        let mut server = ImapServer::new(session, cache, &sizes);
        let sorted = sort_inbox(&mut server, rules, record, cache, &mut snapshot);
        let shown = std::iter::from_fn(|| received.try_recv().ok())
            .filter_map(|event| match event {
                DownloadEvent::HeadersReady(batch) => Some(batch),
                _ => None,
            })
            .flatten()
            .map(|mail| mail.id.uid)
            .collect();
        (shown, snapshot, sorted)
    }

    fn sync_steps(uids: &str, answer: &str) -> Vec<(String, String, &'static str)> {
        let count = uids.split(' ').count();
        let set = uid_set(uids.split(' ').rev().map(|uid| uid.parse().unwrap()));
        vec![
            step(
                "EXAMINE \"INBOX\"",
                &format!("* {count} EXISTS\r\n* OK [UIDVALIDITY 1] ready\r\n"),
            ),
            step("UID SEARCH ALL", &format!("* SEARCH {uids}\r\n")),
            step(&format!("UID FETCH {set} {HEADERS}"), answer),
        ]
    }

    fn uids(snapshot: &Snapshot) -> Vec<u32> {
        snapshot.messages.iter().map(|mail| mail.id.uid).collect()
    }

    const SELECT: &str = "* 3 EXISTS\r\n* OK [UIDVALIDITY 1] ready\r\n";
    const FOLDERS: &str =
        "* LIST () \"/\" INBOX\r\n* LIST () \"/\" Receipts\r\n* LIST (\\Trash) \"/\" Bin\r\n";

    #[test]
    fn rules_move_new_mail_before_it_is_listed() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::at(dir.path());
        let rules = [rule("shop@example.org", receipts())];
        let (first, second) = (header(1, "shop@example.org"), header(2, "shop@example.org"));
        let third = header(3, "maya@example.org");
        let mut script = sync_steps("1", &first);
        script.extend(sync_steps("1 2 3", &format!("{first}{second}{third}")));
        script.extend([
            step("SELECT \"INBOX\"", SELECT),
            step("LIST \"\" *", FOLDERS),
            step("UID MOVE 2 \"Receipts\"", "* 2 EXPUNGE\r\n"),
        ]);
        let (mut session, server) = session(script);

        // The first sync only starts the record: mail already there stays.
        let (shown, snapshot, sorted) = sync_inbox(&mut session, &cache, &rules);
        assert_eq!(
            (shown, uids(&snapshot), sorted.changed),
            (vec![1], vec![1], 0)
        );

        let (shown, snapshot, sorted) = sync_inbox(&mut session, &cache, &rules);
        assert_eq!(shown, [1], "new mail waits for the rules");
        assert_eq!(uids(&snapshot), [1, 3]);
        assert_eq!((sorted.changed, snapshot.sorted), (1, 1));
        server.join().unwrap();
    }

    #[test]
    fn failed_rule_actions_leave_mail_in_the_inbox_and_retry() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::at(dir.path());
        cache
            .save_sort_record(&SortRecord::starting(&[], 0))
            .unwrap();
        let rules = [
            rule("shop@example.org", receipts()),
            rule("gone@example.org", Destination::Archive),
        ];
        let both = header(1, "shop@example.org") + &header(2, "gone@example.org");
        let mut script = sync_steps("1 2", &both);
        script.extend([
            step("SELECT \"INBOX\"", SELECT),
            step("LIST \"\" *", FOLDERS),
            ("UID MOVE 1 \"Receipts\"".into(), String::new(), "NO"),
        ]);
        // The refused move is tried again. The one to a folder that doesn't
        // exist isn't.
        script.extend(sync_steps("1 2", &both));
        script.extend([
            step("SELECT \"INBOX\"", SELECT),
            step("LIST \"\" *", FOLDERS),
            step("UID MOVE 1 \"Receipts\"", "* 1 EXPUNGE\r\n"),
        ]);
        let (mut session, server) = session(script);

        let (_, snapshot, sorted) = sync_inbox(&mut session, &cache, &rules);
        assert_eq!((uids(&snapshot), sorted.changed), (vec![1, 2], 0));
        let (_, snapshot, sorted) = sync_inbox(&mut session, &cache, &rules);
        assert_eq!((uids(&snapshot), sorted.changed), (vec![2], 1));
        server.join().unwrap();
    }

    #[test]
    fn sorted_mail_notifies_unless_deleted_spam_or_read() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::at(dir.path());
        cache
            .save_sort_record(&SortRecord::starting(&[], 0))
            .unwrap();
        // The Inbox has been checked before, up to a message now gone.
        let seen = Snapshot {
            uid_validity: Some(1),
            ..Snapshot::default()
        };
        cache.new_inbox_messages(&seen).unwrap();
        let rules = [
            rule("shop@example.org", receipts()),
            rule("noise@example.org", Destination::Trash),
            Rule {
                mark_read: true,
                ..rule("list@example.org", receipts())
            },
        ];
        let all = ["shop", "noise", "list", "maya"]
            .iter()
            .zip(1..)
            .map(|(name, uid)| header(uid, &format!("{name}@example.org")))
            .collect::<String>();
        let mut script = sync_steps("1 2 3 4", &all);
        script.extend([
            step("SELECT \"INBOX\"", SELECT),
            step("LIST \"\" *", FOLDERS),
            step("UID MOVE 1 \"Receipts\"", ""),
            step("UID MOVE 2 \"Bin\"", ""),
            step("UID STORE 3 +FLAGS.SILENT (\\Seen)", ""),
            step("UID MOVE 3 \"Receipts\"", ""),
        ]);
        let (mut session, server) = session(script);

        let (_, snapshot, sorted) = sync_inbox(&mut session, &cache, &rules);
        assert_eq!(uids(&snapshot), [4]);
        // The one moved to Receipts unread, and the one left in the Inbox.
        assert_eq!(
            new_mail_count(&cache, &snapshot, sorted.announce).unwrap(),
            2
        );
        server.join().unwrap();
    }
}
