// SPDX-License-Identifier: GPL-3.0-only

//! Decides what an account's rules do with a message. Nothing here touches
//! the network; `mailbox::sorting` carries the decisions out.

use super::model::{Condition, Destination, Field, Join, Operator, Rule};
use mail_parser::MessageParser;

/// What the rules read of a message. The parts that need the whole message
/// are `None` when it can't be read.
#[derive(Default)]
pub struct Incoming<'a> {
    pub sender: &'a str,
    pub address: &'a str,
    pub subject: &'a str,
    pub content: Option<Content>,
}

/// The parts of a message that aren't known from the message list.
#[derive(Default)]
pub struct Content {
    recipients: Vec<String>,
    text: String,
    attachments: bool,
}

/// What to do with one message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub mark_read: bool,
    pub star: bool,
    pub destination: Option<Destination>,
}

impl Outcome {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

impl Content {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let message = MessageParser::new().parse(bytes)?;
        let recipients = [message.to(), message.cc()]
            .into_iter()
            .flatten()
            .flat_map(|list| list.mailboxes())
            .flat_map(|mailbox| [mailbox.name(), mailbox.address()])
            .flatten()
            .filter(|text| !text.is_empty())
            .map(normalise)
            .collect();
        let text = message.text_bodies().collect::<Vec<_>>().join("\n");
        Some(Self {
            recipients,
            text: normalise(&text),
            attachments: message.attachments().any(|part| !part.is_inline()),
        })
    }
}

/// Whether any active rule reads more than the sender and subject, so the
/// whole message has to be downloaded.
pub fn needs_content(rules: &[Rule]) -> bool {
    rules
        .iter()
        .any(|rule| rule.is_active() && reads_content(rule))
}

fn reads_content(rule: &Rule) -> bool {
    rule.conditions.iter().any(|condition| {
        matches!(
            condition,
            Condition::Attachments(_)
                | Condition::Text {
                    field: Field::Recipients | Field::Body,
                    ..
                }
        )
    })
}

/// Runs the rules in order. The first one that moves the message is the
/// last to run on it.
pub fn evaluate(rules: &[Rule], message: &Incoming<'_>) -> Outcome {
    let mut outcome = Outcome::default();
    for rule in rules.iter().filter(|rule| matches(rule, message)) {
        outcome.mark_read |= rule.mark_read;
        outcome.star |= rule.star;
        if rule.destination.is_some() {
            outcome.destination.clone_from(&rule.destination);
            break;
        }
    }
    outcome
}

fn matches(rule: &Rule, message: &Incoming<'_>) -> bool {
    // A rule never acts on what it couldn't read; otherwise "doesn't
    // contain" would match every message too large to download.
    if !rule.is_active() || (message.content.is_none() && reads_content(rule)) {
        return false;
    }
    let mut results = rule
        .conditions
        .iter()
        .map(|condition| holds(condition, message));
    match rule.join {
        Join::All => results.all(|holds| holds),
        Join::Any => results.any(|holds| holds),
    }
}

fn holds(condition: &Condition, message: &Incoming<'_>) -> bool {
    let content = message.content.as_ref();
    match condition {
        Condition::Attachments(expected) => {
            content.is_some_and(|content| content.attachments == *expected)
        }
        Condition::Text {
            field,
            operator,
            value,
        } => {
            let value = normalise(value);
            match field {
                Field::From => compare(
                    *operator,
                    &[normalise(message.sender), normalise(message.address)],
                    &value,
                ),
                Field::Subject => compare(*operator, &[normalise(message.subject)], &value),
                Field::Recipients => {
                    content.is_some_and(|content| compare(*operator, &content.recipients, &value))
                }
                Field::Body => content.is_some_and(|content| {
                    compare(*operator, std::slice::from_ref(&content.text), &value)
                }),
            }
        }
    }
}

/// Whether one of `texts` passes, or for "doesn't contain", all of them.
fn compare(operator: Operator, texts: &[String], value: &str) -> bool {
    match operator {
        Operator::Contains => texts.iter().any(|text| text.contains(value)),
        Operator::DoesNotContain => !texts.iter().any(|text| text.contains(value)),
        Operator::Is => texts.iter().any(|text| text == value),
        Operator::StartsWith => texts.iter().any(|text| text.starts_with(value)),
        Operator::EndsWith => texts.iter().any(|text| text.ends_with(value)),
    }
}

/// Lower case, with every run of spaces and line breaks as one space, so a
/// phrase still matches where the message wraps it.
fn normalise(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAW: &[u8] = b"From: Fjord Shop <orders@shop.example>\r\n\
        To: Robin Ellis <robin@ellis.example>\r\n\
        Cc: accounts@northlight.example\r\n\
        Subject: Your Receipt\r\n\
        MIME-Version: 1.0\r\n\
        Content-Type: multipart/mixed; boundary=b\r\n\r\n\
        --b\r\nContent-Type: text/html\r\n\r\n<p>Thank you for\r\n<b>your order</b></p>\r\n\
        --b\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=a.pdf\r\n\r\nx\r\n\
        --b--\r\n";

    fn message(content: Option<Content>) -> Incoming<'static> {
        Incoming {
            sender: "Fjord Shop",
            address: "orders@shop.example",
            subject: "Your Receipt",
            content,
        }
    }

    fn rule(conditions: Vec<Condition>) -> Rule {
        Rule {
            conditions,
            destination: Some(Destination::Archive),
            ..Rule::new()
        }
    }

    fn matches_text(field: Field, operator: Operator, value: &str) -> bool {
        matches(
            &rule(vec![Condition::text(field, operator, value)]),
            &message(Content::parse(RAW)),
        )
    }

    #[test]
    fn each_field_and_operator_matches_ignoring_case() {
        use Field::{Body, From, Recipients, Subject};
        use Operator::{Contains, DoesNotContain, EndsWith, Is, StartsWith};

        assert!(matches_text(From, Contains, "fjord"));
        assert!(matches_text(From, Is, "ORDERS@shop.example"));
        assert!(matches_text(From, EndsWith, "@shop.example"));
        assert!(!matches_text(From, Is, "shop.example"));
        assert!(matches_text(Subject, StartsWith, "your rec"));
        assert!(!matches_text(Subject, StartsWith, "receipt"));
        assert!(matches_text(Recipients, Is, "robin ellis"));
        assert!(matches_text(Recipients, Contains, "accounts@"));
        assert!(!matches_text(Recipients, DoesNotContain, "robin"));
        assert!(matches_text(Recipients, DoesNotContain, "maya"));
        // The text of an HTML message, across a line break and a tag.
        assert!(matches_text(Body, Contains, "for your order"));
        assert!(matches_text(Body, DoesNotContain, "<b>"));

        let has = |expected| {
            matches(
                &rule(vec![Condition::Attachments(expected)]),
                &message(Content::parse(RAW)),
            )
        };
        assert!(has(true));
        assert!(!has(false));
    }

    #[test]
    fn all_and_any_combine_conditions() {
        let mut rule = rule(vec![
            Condition::text(Field::From, Operator::Contains, "fjord"),
            Condition::text(Field::Subject, Operator::Contains, "invoice"),
        ]);
        assert!(!matches(&rule, &message(None)));
        rule.join = Join::Any;
        assert!(matches(&rule, &message(None)));
    }

    #[test]
    fn rules_stop_after_the_first_move() {
        let any = || vec![Condition::text(Field::From, Operator::Contains, "fjord")];
        let star = Rule {
            conditions: any(),
            star: true,
            ..Rule::new()
        };
        let archive = rule(any());
        let delete = Rule {
            destination: Some(Destination::Trash),
            mark_read: true,
            ..rule(any())
        };
        assert_eq!(
            evaluate(&[star, archive, delete], &message(None)),
            Outcome {
                star: true,
                mark_read: false,
                destination: Some(Destination::Archive),
            }
        );
    }

    #[test]
    fn empty_and_disabled_rules_never_match() {
        let blank = rule(vec![Condition::text(Field::From, Operator::Contains, "  ")]);
        let unconditional = rule(Vec::new());
        let disabled = Rule {
            enabled: false,
            ..rule(vec![Condition::text(
                Field::From,
                Operator::Contains,
                "fjord",
            )])
        };
        let idle = Rule {
            destination: None,
            ..rule(vec![Condition::text(
                Field::From,
                Operator::Contains,
                "fjord",
            )])
        };
        assert!(evaluate(&[blank, unconditional, disabled, idle], &message(None)).is_empty());
    }

    #[test]
    fn unreadable_text_never_matches() {
        for condition in [
            Condition::text(Field::Body, Operator::DoesNotContain, "unsubscribe"),
            Condition::text(Field::Recipients, Operator::DoesNotContain, "robin"),
            Condition::Attachments(false),
        ] {
            assert!(!matches(&rule(vec![condition]), &message(None)));
        }
    }

    #[test]
    fn body_is_needed_only_for_text_recipients_and_attachments() {
        let with = |condition| [rule(vec![condition])];
        let text = |field| Condition::text(field, Operator::Contains, "x");
        assert!(!needs_content(&with(text(Field::From))));
        assert!(!needs_content(&with(text(Field::Subject))));
        assert!(needs_content(&with(text(Field::Recipients))));
        assert!(needs_content(&with(text(Field::Body))));
        assert!(needs_content(&with(Condition::Attachments(true))));
        let mut off = with(text(Field::Body));
        off[0].enabled = false;
        assert!(!needs_content(&off));
    }
}
