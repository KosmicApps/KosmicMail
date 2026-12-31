// SPDX-License-Identifier: GPL-3.0-only

//! Rules that sort an account's new Inbox mail: what they are (`model`),
//! how they decide (`engine`), and the page that edits them. The mailbox
//! runs them while it syncs.

pub mod engine;
mod model;
mod view;

pub use model::{Condition, Destination, Field, Join, Operator, Rule, RuleSet};

use crate::features::mailbox::{Matches, remote};
use uuid::Uuid;

#[derive(Clone, Debug)]
pub enum Message {
    Add,
    Edit(Uuid),
    CloseEditor,
    Name(String),
    Join(Join),
    AddCondition,
    RemoveCondition(usize),
    /// What a condition looks at; `None` for attachments.
    Field(usize, Option<Field>),
    Operator(usize, Operator),
    Attachments(usize, bool),
    Text(usize, String),
    Destination(Option<Destination>),
    MarkRead(bool),
    Star(bool),
    Save,
    Toggle(Uuid, bool),
    /// Moves a rule up (-1) or down (1) the list.
    Shift(Uuid, isize),
    Delete(Uuid),
    ResolveDelete(bool),
    /// "Run on Inbox now": look for matches first.
    Find,
    Found(Uuid, Result<Matches, remote::Error>),
    ResolveRun(bool),
    Ran(Result<usize, remote::Error>),
}

/// What the app has to do after an update.
#[derive(Debug)]
pub enum Effect {
    None,
    Save(Uuid, Vec<Rule>),
    Find(Uuid),
    /// Nothing in the Inbox matches.
    NoMatches,
    Apply(Uuid, Matches),
    /// The run finished, leaving this many messages as they were.
    Finished(usize),
    Failed(remote::Error),
}

/// The Rules page of one account.
#[derive(Default)]
pub struct Rules {
    account: Option<Uuid>,
    editor: Option<Rule>,
    /// A rule waiting for its deletion to be confirmed.
    deleting: Option<Uuid>,
    /// Matches waiting to be confirmed.
    matches: Option<(Uuid, Matches)>,
    running: bool,
}

impl Rules {
    pub fn account(&self) -> Option<Uuid> {
        self.account
    }

    /// Shows an account's list of rules.
    pub fn open(&mut self, account: Uuid) {
        self.account = Some(account);
        self.editor = None;
    }

    /// Opens the editor on a new rule for mail from `address`.
    pub fn open_for_sender(&mut self, account: Uuid, sender: &str, address: &str) {
        self.open(account);
        self.editor = Some(Rule {
            name: sender.to_owned(),
            conditions: vec![Condition::text(Field::From, Operator::Is, address)],
            ..Rule::new()
        });
    }

    pub fn is_editing(&self) -> bool {
        self.editor.is_some()
    }

    pub fn has_dialog(&self) -> bool {
        self.deleting.is_some() || self.matches.is_some()
    }

    /// Closes a question that is waiting for an answer. Returns whether
    /// there was one.
    pub fn close_dialog(&mut self) -> bool {
        let open = self.has_dialog();
        self.deleting = None;
        self.matches = None;
        open
    }

    /// Applies `message`, given the account's saved `rules`.
    pub fn update(&mut self, message: Message, rules: &[Rule]) -> Effect {
        let Some(account) = self.account else {
            return Effect::None;
        };
        match message {
            Message::Add => self.editor = Some(Rule::new()),
            Message::Edit(id) => self.editor = rules.iter().find(|rule| rule.id == id).cloned(),
            Message::CloseEditor => self.editor = None,
            Message::Save => {
                let Some(mut rule) = self.editor.clone().filter(Rule::is_complete) else {
                    return Effect::None;
                };
                if rule.name.trim().is_empty() {
                    rule.name = crate::fl!("rule-untitled");
                }
                let mut rules = rules.to_vec();
                match rules.iter_mut().find(|known| known.id == rule.id) {
                    Some(known) => *known = rule,
                    None => rules.push(rule),
                }
                return Effect::Save(account, rules);
            }
            Message::Toggle(id, enabled) => {
                let mut rules = rules.to_vec();
                if let Some(rule) = rules.iter_mut().find(|rule| rule.id == id) {
                    rule.enabled = enabled;
                    return Effect::Save(account, rules);
                }
            }
            Message::Shift(id, by) => {
                let mut rules = rules.to_vec();
                if let Some(from) = rules.iter().position(|rule| rule.id == id)
                    && let Some(to) = from.checked_add_signed(by).filter(|to| *to < rules.len())
                {
                    rules.swap(from, to);
                    return Effect::Save(account, rules);
                }
            }
            Message::Delete(id) => self.deleting = Some(id),
            Message::ResolveDelete(confirmed) => {
                if let Some(id) = self.deleting.take().filter(|_| confirmed) {
                    let mut rules = rules.to_vec();
                    rules.retain(|rule| rule.id != id);
                    return Effect::Save(account, rules);
                }
            }
            Message::Find if !self.running => {
                self.running = true;
                return Effect::Find(account);
            }
            Message::Find => {}
            Message::Found(account, result) => {
                self.running = false;
                match result {
                    Ok(matches) if matches.len() == 0 => return Effect::NoMatches,
                    Ok(matches) => self.matches = Some((account, matches)),
                    Err(error) => return Effect::Failed(error),
                }
            }
            Message::ResolveRun(confirmed) => {
                if let Some((account, matches)) = self.matches.take().filter(|_| confirmed) {
                    self.running = true;
                    return Effect::Apply(account, matches);
                }
            }
            Message::Ran(result) => {
                self.running = false;
                return match result {
                    Ok(left) => Effect::Finished(left),
                    Err(error) => Effect::Failed(error),
                };
            }
            message => self.edit(message),
        }
        Effect::None
    }

    /// Changes the rule in the editor.
    fn edit(&mut self, message: Message) {
        let Some(rule) = &mut self.editor else {
            return;
        };
        match message {
            Message::Name(name) => rule.name = name,
            Message::Join(join) => rule.join = join,
            Message::AddCondition => {
                rule.conditions
                    .push(Condition::text(Field::Subject, Operator::Contains, ""));
            }
            Message::RemoveCondition(index) if index < rule.conditions.len() => {
                rule.conditions.remove(index);
            }
            Message::Destination(destination) => rule.destination = destination,
            Message::MarkRead(on) => rule.mark_read = on,
            Message::Star(on) => rule.star = on,
            Message::Attachments(index, has) => {
                if let Some(condition) = rule.conditions.get_mut(index) {
                    *condition = Condition::Attachments(has);
                }
            }
            Message::Field(index, choice) => match (rule.conditions.get_mut(index), choice) {
                (Some(Condition::Text { field, .. }), Some(choice)) => *field = choice,
                (Some(condition), Some(choice)) => {
                    *condition = Condition::text(choice, Operator::Contains, "");
                }
                (Some(condition), None) => *condition = Condition::Attachments(true),
                (None, _) => {}
            },
            Message::Operator(index, choice) => {
                if let Some(Condition::Text { operator, .. }) = rule.conditions.get_mut(index) {
                    *operator = choice;
                }
            }
            Message::Text(index, text) => {
                if let Some(Condition::Text { value, .. }) = rule.conditions.get_mut(index) {
                    *value = text;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved(effect: Effect) -> Vec<Rule> {
        match effect {
            Effect::Save(_, rules) => rules,
            other => panic!("expected the rules to be saved, got {other:?}"),
        }
    }

    #[test]
    fn a_rule_from_a_message_is_saved_once_it_does_something() {
        let mut page = Rules::default();
        page.open_for_sender(Uuid::new_v4(), "Fjord Shop", "orders@shop.example");
        assert!(matches!(page.update(Message::Save, &[]), Effect::None));

        page.update(Message::Destination(Some(Destination::Archive)), &[]);
        let rules = saved(page.update(Message::Save, &[]));
        assert_eq!(rules[0].name, "Fjord Shop");
        assert_eq!(
            rules[0].conditions,
            [Condition::text(
                Field::From,
                Operator::Is,
                "orders@shop.example"
            )]
        );

        // Editing replaces the rule rather than adding another.
        page.update(Message::Edit(rules[0].id), &rules);
        page.update(Message::Star(true), &rules);
        let edited = saved(page.update(Message::Save, &rules));
        assert_eq!(edited.len(), 1);
        assert!(edited[0].star);
    }

    #[test]
    fn rules_are_reordered_within_the_list_and_deleted_once_confirmed() {
        let mut page = Rules::default();
        page.open(Uuid::new_v4());
        let rules = vec![Rule::new(), Rule::new()];
        let (first, second) = (rules[0].id, rules[1].id);

        let moved = saved(page.update(Message::Shift(second, -1), &rules));
        assert_eq!([moved[0].id, moved[1].id], [second, first]);
        for (id, by) in [(first, -1), (second, 1)] {
            assert!(matches!(
                page.update(Message::Shift(id, by), &rules),
                Effect::None
            ));
        }

        page.update(Message::Delete(first), &rules);
        assert!(matches!(
            page.update(Message::ResolveDelete(false), &rules),
            Effect::None
        ));
        page.update(Message::Delete(first), &rules);
        let left = saved(page.update(Message::ResolveDelete(true), &rules));
        assert_eq!(left, rules[1..]);
    }
}
