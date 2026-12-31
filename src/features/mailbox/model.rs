// SPDX-License-Identifier: GPL-3.0-only

use super::threads::ThreadHeaders;
use crate::fl;
use chrono::{DateTime, Datelike, Local, TimeZone};
use cosmic::{Element, widget};
use serde::{Deserialize, Serialize};
use std::sync::{Arc, PoisonError, RwLock};
use uuid::Uuid;

/// A kind of mailbox: one of the standard folders, which every account has,
/// or a custom folder of a single account. The sidebar pairs it with an
/// account (see `Place`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Folder {
    Inbox,
    Drafts,
    Sent,
    Archive,
    Junk,
    Trash,
    /// Every starred message of an account, from all its folders except
    /// Spam and Trash. A view: the messages stay in their own folders.
    Starred,
    Custom(CustomId),
}

/// A server folder that is not one of the standard folders.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CustomFolder {
    pub account: Uuid,
    /// The server's folder name, used to select it.
    pub path: String,
    /// The folder's path for display, with " / " between levels.
    pub label: String,
    /// Whether the folder may be deleted, and if not, why.
    pub removal: Removal,
}

/// Whether a folder may be deleted from the sidebar.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Removal {
    Allowed,
    /// It has subfolders, which deleting it could take along or orphan.
    HasSubfolders,
    /// A standard folder, the Starred view, or one the server marks as
    /// special, such as Gmail's All Mail.
    #[default]
    Protected,
}

/// A handle to a [`CustomFolder`], so [`Folder`] stays `Copy` like the
/// standard folders it is used alongside (in moves, shortcuts and syncs).
/// The same account and path always intern to the same handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CustomId(u32);

static CUSTOM_FOLDERS: RwLock<Vec<Arc<CustomFolder>>> = RwLock::new(Vec::new());

impl CustomFolder {
    pub fn intern(self) -> CustomId {
        let mut folders = CUSTOM_FOLDERS
            .write()
            .unwrap_or_else(PoisonError::into_inner);
        let index = match folders
            .iter()
            .position(|known| known.account == self.account && known.path == self.path)
        {
            Some(index) => {
                if *folders[index] != self {
                    folders[index] = Arc::new(self);
                }
                index
            }
            None => {
                folders.push(Arc::new(self));
                folders.len() - 1
            }
        };
        CustomId(u32::try_from(index).expect("fewer than 2^32 folders"))
    }
}

impl CustomId {
    pub fn get(self) -> Arc<CustomFolder> {
        CUSTOM_FOLDERS
            .read()
            .unwrap_or_else(PoisonError::into_inner)[self.0 as usize]
            .clone()
    }
}

impl Folder {
    pub const ALL: [Self; 6] = [
        Self::Inbox,
        Self::Drafts,
        Self::Sent,
        Self::Archive,
        Self::Junk,
        Self::Trash,
    ];

    /// The standard folders in the order the sidebar lists them.
    pub const SIDEBAR: [Self; 7] = [
        Self::Inbox,
        Self::Starred,
        Self::Drafts,
        Self::Sent,
        Self::Archive,
        Self::Junk,
        Self::Trash,
    ];

    /// Whether the sidebar shows this folder's unread count. Unread mail in
    /// Drafts, Sent and Trash rarely needs attention, so those show none.
    pub fn shows_unread(self) -> bool {
        matches!(
            self,
            Self::Inbox | Self::Archive | Self::Junk | Self::Custom(_)
        )
    }

    pub fn label(self) -> String {
        match self {
            Self::Inbox => fl!("inbox"),
            Self::Drafts => fl!("drafts"),
            Self::Sent => fl!("sent"),
            Self::Archive => fl!("archive-folder"),
            Self::Junk => fl!("junk-folder"),
            Self::Trash => fl!("trash-folder"),
            Self::Starred => fl!("starred-folder"),
            Self::Custom(id) => id.get().label.clone(),
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Inbox => "mail-folder-inbox-symbolic",
            Self::Drafts => "edit-symbolic",
            Self::Sent => "mail-send-symbolic",
            Self::Archive => "mail-archive-symbolic",
            Self::Junk => "mail-mark-junk-symbolic",
            Self::Trash => "user-trash-symbolic",
            Self::Starred => crate::app::style::STAR,
            Self::Custom(_) => "folder-symbolic",
        }
    }

    /// Whether this folder holds mail of `account`: standard folders hold
    /// every account's mail, a custom folder only its own account's.
    pub fn includes(self, account: Uuid) -> bool {
        match self {
            Self::Custom(id) => id.get().account == account,
            _ => true,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct MailId {
    pub account: Uuid,
    pub folder: String,
    pub uid_validity: u32,
    pub uid: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub graph_id: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Mail {
    pub id: MailId,
    pub account_email: String,
    pub unread: bool,
    #[serde(default)]
    pub flagged: bool,
    pub sender: String,
    pub address: String,
    #[serde(default)]
    pub recipients: Option<Vec<Contact>>,
    pub subject: String,
    pub time: String,
    pub timestamp: i64,
    #[serde(default)]
    pub thread: Option<ThreadHeaders>,
    /// The start of the text as one line. Unknown until the body arrives.
    #[serde(default)]
    pub preview: Option<String>,
    #[serde(default)]
    pub has_attachment: bool,
}

/// What the list shows of a message's body.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub preview: String,
    pub has_attachment: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Contact {
    pub name: String,
    pub address: String,
}

impl Contact {
    pub fn from_list(addresses: mail_parser::AddressList<'_>) -> Vec<Self> {
        addresses
            .mailboxes()
            .filter_map(|mailbox| {
                let name = mailbox.name().unwrap_or_default();
                let address = mailbox.address().unwrap_or_default();
                (!name.is_empty() || !address.is_empty()).then(|| Self {
                    name: name.to_owned(),
                    address: address.to_owned(),
                })
            })
            .collect()
    }
}

impl Mail {
    /// The date for the list: a time today, a weekday this week, or a date.
    pub fn list_date(&self) -> String {
        self.local_date()
            .map_or_else(|| self.time.clone(), |date| list_date(date, Local::now()))
    }

    /// The date for the reader, which always has a time.
    pub fn reader_date(&self) -> String {
        self.local_date()
            .map_or_else(|| self.time.clone(), |date| reader_date(date, Local::now()))
    }

    fn local_date(&self) -> Option<DateTime<Local>> {
        Local.timestamp_opt(self.timestamp, 0).single()
    }

    pub fn summarise(&mut self, summary: Summary) {
        self.preview = Some(summary.preview);
        self.has_attachment = summary.has_attachment;
    }

    pub fn sender_picture<'a, Message: 'a>(
        &self,
        size: f32,
        photo: Option<&cosmic::iced::widget::image::Handle>,
    ) -> Element<'a, Message> {
        let name = if self.sender.is_empty() {
            &self.address
        } else {
            &self.sender
        };
        picture(name, &self.address, size, photo)
    }

    pub fn matches(&self, query: &str) -> bool {
        let mut words = query.split_whitespace().peekable();
        if words.peek().is_none() {
            return true;
        }
        let text = format!("{} {} {}", self.sender, self.address, self.subject).to_lowercase();
        words.all(|word| text.contains(&word.to_lowercase()))
    }
}

/// The backgrounds of sender pictures. They're all light, so the same dark
/// initials can be read on each, whatever the theme.
const PICTURE_COLOURS: [u32; 8] = [
    0xff_b59e, 0xa8_dba8, 0x9f_d0ff, 0xe6_c3ff, 0xff_d98a, 0xa5_e3e0, 0xf6_b8cf, 0xc9_d3ff,
];
const PICTURE_TEXT: u32 = 0x1a_2430;

/// Which picture colour an address has. It depends on nothing but the
/// address, so a sender looks the same everywhere and after a restart.
fn picture_colour(address: &str) -> usize {
    let hash = address
        .trim()
        .to_lowercase()
        .bytes()
        .fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
    // The high bits are the best mixed.
    (hash >> 16) as usize % PICTURE_COLOURS.len()
}

/// A round picture of a person: their photo, or their initials.
pub fn picture<'a, Message: 'a>(
    name: &str,
    address: &str,
    size: f32,
    photo: Option<&cosmic::iced::widget::image::Handle>,
) -> Element<'a, Message> {
    if let Some(photo) = photo {
        return cosmic::iced::widget::image(photo.clone())
            .width(size)
            .height(size)
            .border_radius(size / 2.0)
            .into();
    }
    let initials: String = name
        .split_whitespace()
        .filter_map(|word| word.chars().find(|character| character.is_alphanumeric()))
        .take(2)
        .flat_map(char::to_uppercase)
        .collect();
    let label = if initials.is_empty() {
        "?".into()
    } else {
        initials
    };
    let colour = |rgb: u32| {
        let [_, r, g, b] = rgb.to_be_bytes();
        cosmic::iced::Color::from_rgb8(r, g, b)
    };
    let background = colour(PICTURE_COLOURS[picture_colour(address)]);
    let text = widget::text(label)
        .size((size * 0.36).round())
        .font(cosmic::font::bold())
        .class(cosmic::theme::Text::Color(colour(PICTURE_TEXT)));
    widget::container(text)
        .center_x(size)
        .center_y(size)
        .class(cosmic::theme::Container::custom(move |_| {
            cosmic::iced::widget::container::Style {
                background: Some(background.into()),
                border: cosmic::iced::Border::default().rounded(size / 2.0),
                ..Default::default()
            }
        }))
        .into()
}

fn list_date(date: DateTime<Local>, now: DateTime<Local>) -> String {
    if date.date_naive() == now.date_naive() {
        date.format("%H:%M").to_string()
    } else {
        day(date, now)
    }
}

fn reader_date(date: DateTime<Local>, now: DateTime<Local>) -> String {
    let day = if date.date_naive() == now.date_naive() {
        fl!("date-today")
    } else {
        day(date, now)
    };
    fl!(
        "date-with-time",
        day = day,
        time = date.format("%H:%M").to_string()
    )
}

/// "Yesterday", a weekday within the last week, "12 Dec" this year, or
/// "12 Dec 2025".
fn day(date: DateTime<Local>, now: DateTime<Local>) -> String {
    match (now.date_naive() - date.date_naive()).num_days() {
        1 => return fl!("date-yesterday"),
        2..=6 => {
            return match date.weekday() {
                chrono::Weekday::Mon => fl!("date-monday"),
                chrono::Weekday::Tue => fl!("date-tuesday"),
                chrono::Weekday::Wed => fl!("date-wednesday"),
                chrono::Weekday::Thu => fl!("date-thursday"),
                chrono::Weekday::Fri => fl!("date-friday"),
                chrono::Weekday::Sat => fl!("date-saturday"),
                chrono::Weekday::Sun => fl!("date-sunday"),
            };
        }
        _ => {}
    }
    let month = match date.month() {
        1 => fl!("date-jan"),
        2 => fl!("date-feb"),
        3 => fl!("date-mar"),
        4 => fl!("date-apr"),
        5 => fl!("date-may"),
        6 => fl!("date-jun"),
        7 => fl!("date-jul"),
        8 => fl!("date-aug"),
        9 => fl!("date-sep"),
        10 => fl!("date-oct"),
        11 => fl!("date-nov"),
        _ => fl!("date-dec"),
    };
    // As text, so the year isn't written "2,025".
    let (number, year) = (date.day().to_string(), date.year().to_string());
    if date.year() == now.year() {
        fl!("date-day-month", day = number, month = month)
    } else {
        fl!(
            "date-day-month-year",
            day = number,
            month = month,
            year = year
        )
    }
}

/// Drops later copies of a message that appears more than once, as mail
/// with several Gmail labels does in the Starred view. Copies are matched
/// by their Message-ID; messages without one are all kept.
pub fn dedupe_by_message_id(messages: &mut Vec<Mail>) {
    let mut seen = std::collections::HashSet::new();
    messages.retain(|mail| {
        mail.thread
            .as_ref()
            .and_then(|thread| thread.message_id.clone())
            .is_none_or(|id| seen.insert(id))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_read_naturally() {
        let at = |y, m, d, h, min| Local.with_ymd_and_hms(y, m, d, h, min, 0).unwrap();
        // The marks Fluent puts around inserted text don't show.
        let plain = |text: String| text.replace(['\u{2068}', '\u{2069}'], "");
        let now = at(2026, 12, 31, 16, 0);
        let list = |date| plain(list_date(date, now));
        assert_eq!(list(at(2026, 12, 31, 0, 5)), "00:05");
        assert_eq!(list(at(2026, 12, 30, 23, 59)), "Yesterday");
        assert_eq!(list(at(2026, 12, 29, 9, 0)), "Tuesday");
        assert_eq!(list(at(2026, 12, 25, 9, 0)), "Friday");
        // A week ago would be the same weekday as today.
        assert_eq!(list(at(2026, 12, 24, 9, 0)), "24 Dec");
        assert_eq!(list(at(2025, 12, 12, 9, 0)), "12 Dec 2025");
        // The sender's clock can be ahead.
        assert_eq!(list(at(2027, 1, 2, 9, 0)), "2 Jan 2027");

        let reader = |date| plain(reader_date(date, now));
        assert_eq!(reader(at(2026, 12, 31, 15, 20)), "Today, 15:20");
        assert_eq!(reader(at(2026, 12, 28, 18, 42)), "Monday, 18:42");
        assert_eq!(reader(at(2025, 3, 4, 8, 1)), "4 Mar 2025, 08:01");
    }

    #[test]
    fn a_sender_keeps_the_same_colour() {
        assert_eq!(
            picture_colour("Maya@Ellis.example "),
            picture_colour("maya@ellis.example")
        );
        // Fixed values: changing the hash would recolour every sender.
        assert_eq!(picture_colour(""), 0x811c % PICTURE_COLOURS.len());
        let used: std::collections::HashSet<_> = (0..200)
            .map(|n| picture_colour(&format!("person{n}@example.com")))
            .collect();
        assert_eq!(used.len(), PICTURE_COLOURS.len(), "every colour is used");
    }

    #[test]
    fn snapshots_without_previews_still_load() {
        let json = serde_json::json!({
            "id": { "account": Uuid::nil(), "folder": "INBOX", "uid_validity": 1, "uid": 7 },
            "account_email": "a@example.com", "unread": true, "sender": "B",
            "address": "b@example.com", "subject": "Hello", "time": "", "timestamp": 5
        });
        let mail: Mail = serde_json::from_value(json).unwrap();
        assert_eq!(mail.id.uid, 7);
        assert_eq!(mail.preview, None);
        assert!(!mail.has_attachment);
    }
}
