// SPDX-License-Identifier: GPL-3.0-only

mod html;
mod mime;

use std::{collections::HashMap, sync::Arc};

/// The displayable content of a message, either decoded or as raw MIME bytes.
#[derive(Clone, Copy, Debug)]
pub enum EmailBody<'a> {
    Html(&'a str),
    PlainText(&'a str),
    Mime(&'a [u8]),
}

/// Sanitized message content ready to display in an email preview.
#[derive(Debug, Clone)]
pub struct PreparedEmail {
    pub(super) html: Arc<str>,
    /// It has no layout of its own: plain text, or HTML without tables.
    pub(super) text_only: bool,
}

impl PreparedEmail {
    fn new(html: &str, inline_images: &HashMap<String, String>) -> Result<Self, String> {
        let text_only = !html.to_ascii_lowercase().contains("<table");
        html::prepare(html, inline_images).map(|html| Self {
            html: html.into(),
            text_only,
        })
    }

    /// Prepares an already parsed message, including its inline images.
    pub fn from_message(message: &mail_parser::Message<'_>) -> Result<Self, String> {
        let (html, inline_images) = mime::decode(message);
        Self::new(&html, &inline_images)
    }
}

impl EmailBody<'_> {
    pub(super) fn prepare(self) -> Result<PreparedEmail, String> {
        match self {
            Self::Html(html) => PreparedEmail::new(html, &HashMap::new()),
            Self::PlainText(text) => {
                PreparedEmail::new(&html::plain_text_html(text), &HashMap::new())
            }
            Self::Mime(raw) => {
                let message = mail_parser::MessageParser::new()
                    .parse(raw)
                    .ok_or("Could not parse the MIME message")?;
                PreparedEmail::from_message(&message)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsed_and_raw_mime_use_the_same_sanitized_preview() {
        let raw = b"Content-Type: text/html\r\n\r\n<p>Message</p><script>example()</script>";
        let parsed = mail_parser::MessageParser::new().parse(raw).unwrap();
        let prepared = PreparedEmail::from_message(&parsed).unwrap();
        let direct = EmailBody::Mime(raw).prepare().unwrap();
        assert_eq!(prepared.html, direct.html);
        assert!(prepared.html.contains("<p>Message</p>"));
        assert!(!prepared.html.contains("example()"));
        assert!(prepared.text_only);
        let layout = EmailBody::Html("<TABLE><tr><td>News").prepare().unwrap();
        assert!(!layout.text_only);
    }
}
