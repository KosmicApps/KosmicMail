// SPDX-License-Identifier: GPL-3.0-only

use super::Attachment;
use crate::features::mailbox::{Contact, Summary};
use kosmicmail::PreparedEmail;
use mail_parser::{MessageParser, decoders::html::html_to_text};
use std::borrow::Cow;
use std::sync::Arc;

#[derive(Clone, Debug, Default)]
pub struct ComposeDetails {
    pub reply_address: Option<String>,
    pub message_id: Option<String>,
    pub text: String,
    /// Every address the message was delivered to (To, Cc, Delivered-To and
    /// X-Original-To), used to reply from the alias it was sent to.
    pub addressed_to: Vec<String>,
}

impl ComposeDetails {
    pub fn parse(bytes: &[u8]) -> Self {
        Self::from_message(MessageParser::new().parse(bytes).as_ref())
    }

    fn from_message(message: Option<&mail_parser::Message<'_>>) -> Self {
        Self {
            reply_address: message
                .and_then(|message| message.reply_to())
                .and_then(|addresses| addresses.first())
                .and_then(|mailbox| mailbox.address())
                .map(str::to_owned),
            message_id: message
                .and_then(|message| message.message_id())
                .map(str::to_owned),
            text: message
                .and_then(|message| message.body_text(0))
                .map_or_else(String::new, std::borrow::Cow::into_owned),
            addressed_to: message.map_or_else(Vec::new, addressed_to),
        }
    }
}

/// How much of a message the list and folded messages show.
const PREVIEW_CHARS: usize = 200;

/// What a downloaded message says, for the list.
pub fn summary(source: &[u8]) -> Summary {
    let message = MessageParser::new().parse(source);
    message.as_ref().map_or_else(Summary::default, summarise)
}

fn summarise(message: &mail_parser::Message<'_>) -> Summary {
    Summary {
        preview: message
            .body_text(0)
            .map_or_else(String::new, |text| one_line(&text)),
        has_attachment: message.attachments().any(|part| !part.is_inline()),
    }
}

/// The start of a message's text as one line, without quoted text, web
/// addresses or the invisible characters newsletters pad theirs with.
pub fn one_line(text: &str) -> String {
    let invisible = |c: char| {
        matches!(
            c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2060}' | '\u{feff}'
        )
    };
    let is_address = |word: &str| {
        let word = word.trim_start_matches(['<', '(', '[']);
        word.starts_with("http://") || word.starts_with("https://")
    };
    let is_quote = |line: &str| line.trim_start().starts_with('>');

    let mut preview = String::new();
    let mut length = 0;
    let mut lines = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .peekable();
    while let Some(line) = lines.next() {
        // "Maya wrote:" goes with the quote it introduces.
        let introduces =
            line.trim_end().ends_with(':') && lines.peek().is_some_and(|l| is_quote(l));
        if is_quote(line) || introduces {
            continue;
        }
        let line: String = line.chars().filter(|&c| !invisible(c)).collect();
        for word in line.split_whitespace().filter(|word| !is_address(word)) {
            // Some senders write "Name<https://…>".
            let word = word.split_once("<http").map_or(word, |(name, _)| name);
            // Some leave HTML's codes in their plain text, such as "&pound;5".
            let word = if word.contains('&') && word.contains(';') && !word.contains('<') {
                Cow::Owned(html_to_text(word))
            } else {
                Cow::Borrowed(word)
            };
            let word = word.trim();
            if word.is_empty() {
                continue;
            }
            if !preview.is_empty() {
                preview.push(' ');
                length += 1;
            }
            for c in word.chars().filter(|c| !c.is_control()) {
                if length == PREVIEW_CHARS {
                    return preview;
                }
                preview.push(c);
                length += 1;
            }
        }
    }
    preview
}

fn addressed_to(message: &mail_parser::Message<'_>) -> Vec<String> {
    let listed = [message.to(), message.cc()]
        .into_iter()
        .flatten()
        .flat_map(|list| list.mailboxes())
        .filter_map(|mailbox| mailbox.address())
        .map(str::to_owned);
    let headers = message.headers();
    let delivered = ["Delivered-To", "X-Original-To"]
        .into_iter()
        .filter_map(|name| headers.value(name))
        .filter_map(|value| {
            value
                .as_address()
                .and_then(|list| list.first())
                .and_then(|mailbox| mailbox.address())
                .or_else(|| value.as_text())
        })
        .map(|value| value.trim().trim_matches(['<', '>']).to_owned());
    listed
        .chain(delivered)
        .filter(|address| !address.is_empty())
        .collect()
}

#[derive(Debug, Clone)]
pub struct PreparedMessage {
    pub(super) summary: Summary,
    pub(super) details: ComposeDetails,
    pub(super) recipients: Vec<Contact>,
    pub(super) attachments: Vec<Attachment>,
    pub(super) attachment_source: Option<Arc<[u8]>>,
    pub(super) body: Result<PreparedEmail, String>,
}

impl PreparedMessage {
    pub(super) fn parse(source: Arc<[u8]>) -> Self {
        let message = MessageParser::new().parse(&source);
        let details = ComposeDetails::from_message(message.as_ref());
        let summary = message.as_ref().map_or_else(Summary::default, summarise);
        let recipients = message
            .as_ref()
            .and_then(|message| message.to())
            .map_or_else(Vec::new, Contact::from_list);
        let attachments = message.as_ref().map_or_else(Vec::new, Attachment::list);
        let body = message
            .as_ref()
            .ok_or_else(|| "Could not parse the MIME message".to_owned())
            .and_then(PreparedEmail::from_message);
        let attachment_source = (!attachments.is_empty()).then_some(source);
        Self {
            summary,
            details,
            recipients,
            attachments,
            attachment_source,
            body,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_are_one_clean_line() {
        assert_eq!(
            one_line("Hi  Robin,\r\n\r\nsee https://example.com/a?b=1 for\tmore.\n"),
            "Hi Robin, see for more."
        );
        assert_eq!(
            one_line("Yes, both of us.\n\nOn Monday, Maya wrote:\n> Are you free?\n>> No\n"),
            "Yes, both of us."
        );
        assert_eq!(
            one_line("Long\u{200c}\u{34f} \u{200c} \u{feff}evenings"),
            "Long evenings"
        );
        assert_eq!(one_line(&"ä".repeat(500)).chars().count(), PREVIEW_CHARS);
        assert_eq!(one_line(" \n> only a quote"), "");
        assert_eq!(
            one_line("Your bill for &pound;0.00 &amp; more at Shop<https://example.com/a>"),
            "Your bill for £0.00 & more at Shop"
        );
        assert_eq!(one_line("Fish & chips; R&D"), "Fish & chips; R&D");

        let html = b"Content-Type: text/html; charset=utf-8\r\n\r\n\
            <html><head><style>p { color: red }</style><title>News</title></head>\
            <body><p>Twelve &amp; more</p><p>books</p></body></html>";
        assert_eq!(summary(html).preview, "Twelve & more books");
    }

    #[test]
    fn addressed_to_collects_to_cc_and_delivery_headers() {
        let raw = b"From: a@example.com\r\nTo: Me <me@icloud.com>\r\nCc: alias@icloud.com\r\nDelivered-To: other@icloud.com\r\nSubject: hi\r\n\r\nbody";
        let details = ComposeDetails::parse(raw);
        assert_eq!(
            details.addressed_to,
            ["me@icloud.com", "alias@icloud.com", "other@icloud.com"]
        );
    }
}
