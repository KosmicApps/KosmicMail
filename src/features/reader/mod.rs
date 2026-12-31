// SPDX-License-Identifier: GPL-3.0-only

use crate::app::chrome::WindowAction;
use crate::features::mailbox::{Change, Contact, Mail, MailId, Summary, remote};
use cosmic::{Task, iced::Subscription};
use kosmicmail::EmailView;
use std::{collections::HashMap, sync::Arc};

mod attachments;
mod message;
mod view;

use attachments::Attachment;
use message::PreparedMessage;
pub use message::{ComposeDetails, one_line, summary};
pub use view::Shown;

#[derive(Clone, Debug)]
pub enum Message {
    Wake,
    BackToList,
    Retry,
    ShowRemoteImages,
    ConfirmPermanentDelete,
    SaveAttachment(u64, usize),
    AttachmentSaved(Result<(), ()>),
    SetTheme(MailId, Option<bool>),
    Loaded(u64, Result<PreparedMessage, remote::Error>),
    Reply,
    Forward,
    CopyAddress(String),
    ComposeTo(String),
    /// A `mailto:` link in the message body was clicked.
    OpenMailto(String),
    /// Acts on the whole conversation.
    Change(Change),
    /// Opens a folded message.
    Unfold(MailId),
    /// Shows every message of a long conversation.
    UnfoldAll,
    Window(WindowAction),
}

pub struct Reader {
    email: Option<EmailView>,
    theme_overrides: HashMap<MailId, bool>,
    body: Body,
    request: u64,
    /// The message that is open, or being opened.
    mail: Option<MailId>,
    unfolded: bool,
    recipients: Vec<Contact>,
    attachments: Vec<Attachment>,
    attachment_source: Option<Arc<[u8]>>,
    forward_text: String,
    addressed_to: Vec<String>,
    reply_address: Option<String>,
    message_id: Option<String>,
    open: bool,
}

enum Body {
    Empty,
    Loading,
    Ready,
    Failed(String),
}

impl Reader {
    pub fn new() -> Self {
        Self {
            email: None,
            theme_overrides: HashMap::new(),
            body: Body::Empty,
            request: 0,
            mail: None,
            unfolded: false,
            recipients: Vec::new(),
            attachments: Vec::new(),
            attachment_source: None,
            forward_text: String::new(),
            addressed_to: Vec::new(),
            reply_address: None,
            message_id: None,
            open: false,
        }
    }

    pub fn release_window(&mut self) {
        self.request += 1;
        self.mail = None;
        self.email = None;
        self.attachments.clear();
        self.attachment_source = None;
        self.body = Body::Empty;
    }

    pub fn load(
        &mut self,
        mail: Option<&Mail>,
        accounts: &crate::features::accounts::Accounts,
    ) -> Task<Message> {
        self.request += 1;
        self.mail = mail.map(|mail| mail.id.clone());
        self.body = Body::Empty;
        self.recipients.clear();
        self.attachments.clear();
        self.attachment_source = None;
        self.forward_text.clear();
        self.addressed_to.clear();
        self.reply_address = None;
        self.message_id = None;
        let Some(mail) = mail else {
            return Task::none();
        };
        let Some(account) = accounts.usable().ok().and_then(|accounts| {
            accounts
                .into_iter()
                .find(|account| account.id == mail.id.account)
        }) else {
            self.body = Body::Failed(remote::Error::MessageUnavailable.text());
            return Task::none();
        };
        self.body = Body::Loading;
        let request = self.request;
        let account = account.clone();
        let id = mail.id.clone();
        Task::perform(
            async move {
                let source = remote::body(account, id).await?;
                tokio::task::spawn_blocking(move || PreparedMessage::parse(source))
                    .await
                    .map_err(|_| remote::Error::Fetch)
            },
            move |result| Message::Loaded(request, result),
        )
    }

    /// The message that is open, or being opened.
    pub fn mail(&self) -> Option<&MailId> {
        self.mail.as_ref()
    }

    /// Shows a downloaded message. Returns what it says, for the list.
    pub fn finish_load(
        &mut self,
        request: u64,
        result: Result<PreparedMessage, remote::Error>,
        load_remote_images: bool,
    ) -> Option<(MailId, Summary)> {
        if request != self.request {
            return None;
        }
        let summary = result
            .as_ref()
            .ok()
            .and_then(|message| Some((self.mail.clone()?, message.summary.clone())));
        let rendered = result.map_err(remote::Error::text).and_then(|message| {
            self.reply_address = message.details.reply_address;
            self.message_id = message.details.message_id;
            self.forward_text = message.details.text;
            self.addressed_to = message.details.addressed_to;
            self.recipients = message.recipients;
            self.attachments = message.attachments;
            self.attachment_source = message.attachment_source;

            let body = message.body?;
            if let Some(view) = &mut self.email {
                view.set_prepared(body, load_remote_images)?;
            } else {
                self.email = Some(EmailView::from_prepared(
                    body,
                    load_remote_images,
                    view::app_colours(),
                )?);
            }
            Ok(())
        });
        self.body = match rendered {
            Ok(()) => Body::Ready,
            Err(error) => Body::Failed(error),
        };
        summary
    }

    /// Whether every message of a long conversation shows.
    pub fn set_unfolded(&mut self, unfolded: bool) {
        self.unfolded = unfolded;
    }

    pub fn set_remote_images(&mut self, enabled: bool) {
        if matches!(self.body, Body::Ready)
            && let Some(view) = &mut self.email
        {
            view.set_remote_images(enabled);
        }
    }

    pub fn set_theme(&mut self, id: MailId, dark: Option<bool>) {
        if let Some(dark) = dark {
            self.theme_overrides.insert(id, dark);
        } else {
            self.theme_overrides.remove(&id);
        }
    }

    /// Who a reply goes to. A reply to one's own message goes to whoever
    /// that was sent to.
    pub fn reply_address<'a>(&'a self, mail: &'a Mail, own: &[String]) -> &'a str {
        let is_own = |address: &str| own.iter().any(|own| own.eq_ignore_ascii_case(address));
        if is_own(&mail.address) {
            let recipients = mail.recipients.as_deref().unwrap_or(&self.recipients);
            let mut addresses = recipients.iter().map(|contact| contact.address.as_str());
            if let Some(other) = addresses.find(|address| !is_own(address)) {
                return other;
            }
        }
        self.reply_address.as_deref().unwrap_or(&mail.address)
    }

    pub fn message_id(&self) -> Option<&str> {
        self.message_id.as_deref()
    }

    pub fn addressed_to(&self) -> &[String] {
        &self.addressed_to
    }

    pub fn forward_text(&self) -> &str {
        &self.forward_text
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }

    pub fn subscription(&self) -> Subscription<Message> {
        self.email.as_ref().map_or_else(Subscription::none, |view| {
            view.subscription().map(|()| Message::Wake)
        })
    }
}
