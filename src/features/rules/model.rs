// SPDX-License-Identifier: GPL-3.0-only

use crate::fl;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use uuid::Uuid;

/// Every account's rules, in the order they run.
pub type RuleSet = BTreeMap<Uuid, Vec<Rule>>;

/// Sorts an account's new Inbox mail: what to look for, and what to do with
/// the messages that match.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub id: Uuid,
    pub name: String,
    pub enabled: bool,
    pub join: Join,
    pub conditions: Vec<Condition>,
    /// Where matching messages are moved, if anywhere.
    pub destination: Option<Destination>,
    pub mark_read: bool,
    pub star: bool,
}

/// Whether every condition must hold, or only one of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Join {
    #[default]
    All,
    Any,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Condition {
    Text {
        field: Field,
        operator: Operator,
        value: String,
    },
    /// The message has attachments, or has none.
    Attachments(bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Field {
    From,
    /// To or Cc.
    Recipients,
    Subject,
    Body,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Operator {
    Contains,
    DoesNotContain,
    Is,
    StartsWith,
    EndsWith,
}

/// Where a rule moves mail. Saved with the settings, so a custom folder is
/// kept by its server path rather than its [`CustomId`], which only means
/// something while the app runs.
///
/// [`CustomId`]: crate::features::mailbox::Folder
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Destination {
    Archive,
    Junk,
    Trash,
    Folder { path: String, label: String },
}

impl Rule {
    pub fn new() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: String::new(),
            enabled: true,
            join: Join::default(),
            conditions: vec![Condition::text(Field::From, Operator::Contains, "")],
            destination: None,
            mark_read: false,
            star: false,
        }
    }

    /// Whether the rule says both what to match and what to do. An empty
    /// text would match every message, so it counts as incomplete.
    pub fn is_complete(&self) -> bool {
        !self.conditions.is_empty()
            && self.conditions.iter().all(|condition| match condition {
                Condition::Text { value, .. } => !value.trim().is_empty(),
                Condition::Attachments(_) => true,
            })
            && (self.destination.is_some() || self.mark_read || self.star)
    }

    /// Whether the rule can act on mail.
    pub fn is_active(&self) -> bool {
        self.enabled && self.is_complete()
    }

    /// The rule in a line, such as "From contains “shop” → Receipts".
    pub fn summary(&self) -> String {
        let separator = match self.join {
            Join::All => fl!("rule-summary-and"),
            Join::Any => fl!("rule-summary-or"),
        };
        let conditions = self
            .conditions
            .iter()
            .map(|condition| match condition {
                Condition::Text {
                    field,
                    operator,
                    value,
                } => fl!(
                    "rule-summary-text",
                    field = field.label(),
                    operator = operator.label(),
                    value = value.trim()
                ),
                Condition::Attachments(true) => fl!("rule-summary-attachments"),
                Condition::Attachments(false) => fl!("rule-summary-no-attachments"),
            })
            .collect::<Vec<_>>()
            .join(&format!(" {separator} "));
        let actions = self
            .destination
            .as_ref()
            .map(Destination::label)
            .into_iter()
            .chain(self.mark_read.then(|| fl!("mark-message-read")))
            .chain(self.star.then(|| fl!("star-message")))
            .collect::<Vec<_>>()
            .join(", ");
        format!("{conditions} → {actions}")
    }
}

impl Condition {
    pub fn text(field: Field, operator: Operator, value: impl Into<String>) -> Self {
        Self::Text {
            field,
            operator,
            value: value.into(),
        }
    }
}

impl Field {
    pub const ALL: [Self; 4] = [Self::From, Self::Recipients, Self::Subject, Self::Body];

    pub fn label(self) -> String {
        match self {
            Self::From => fl!("compose-from"),
            Self::Recipients => fl!("rule-field-recipients"),
            Self::Subject => fl!("subject"),
            Self::Body => fl!("rule-field-body"),
        }
    }
}

impl Operator {
    pub const ALL: [Self; 5] = [
        Self::Contains,
        Self::DoesNotContain,
        Self::Is,
        Self::StartsWith,
        Self::EndsWith,
    ];

    pub fn label(self) -> String {
        match self {
            Self::Contains => fl!("rule-contains"),
            Self::DoesNotContain => fl!("rule-does-not-contain"),
            Self::Is => fl!("rule-is"),
            Self::StartsWith => fl!("rule-starts-with"),
            Self::EndsWith => fl!("rule-ends-with"),
        }
    }
}

impl Destination {
    pub fn label(&self) -> String {
        match self {
            Self::Archive => fl!("archive-folder"),
            Self::Junk => fl!("junk-folder"),
            Self::Trash => fl!("trash-folder"),
            Self::Folder { label, .. } => label.clone(),
        }
    }

    /// Whether mail sent here is out of the way, so it isn't announced as
    /// new mail.
    pub fn is_quiet(&self) -> bool {
        matches!(self, Self::Junk | Self::Trash)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use cosmic::cosmic_config::{self, CosmicConfigEntry};

    #[test]
    fn rules_survive_saving_and_loading() {
        let dir = tempfile::tempdir().unwrap();
        let handler = cosmic_config::Config::with_custom_path(
            "rules-test",
            Config::VERSION,
            dir.path().to_owned(),
        )
        .unwrap();
        let rule = Rule {
            name: "Räkningar \"2026\"".into(),
            join: Join::Any,
            conditions: vec![
                Condition::text(Field::From, Operator::EndsWith, "@shop.example"),
                Condition::text(Field::Body, Operator::DoesNotContain, "line\nbreak"),
                Condition::Attachments(true),
            ],
            destination: Some(Destination::Folder {
                path: "Kvitton/&AMU-r".into(),
                label: "Kvitton / År".into(),
            }),
            mark_read: true,
            ..Rule::new()
        };
        let rules = RuleSet::from([(Uuid::new_v4(), vec![rule, Rule::new()])]);
        Config::default()
            .set_rules(&handler, rules.clone())
            .unwrap();
        // Settings saved before rules existed have no such entry; the rest
        // must load without an error, as they do here.
        assert_eq!(Config::get_entry(&handler).unwrap().rules, rules);
    }
}
