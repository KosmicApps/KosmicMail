// SPDX-License-Identifier: GPL-3.0-only

use super::{Condition, Destination, Field, Join, Message, Operator, Rule, Rules};
use crate::{
    features::mailbox::{CustomFolder, destination_missing},
    fl,
};
use cosmic::iced::{Alignment, Length};
use cosmic::{Element, theme, widget};
use uuid::Uuid;

impl Rules {
    /// The editor if it is open, and otherwise the list of rules.
    /// `folders` are the account's custom folders.
    pub fn view<'a>(
        &'a self,
        email: &'a str,
        rules: &'a [Rule],
        folders: &[&CustomFolder],
        can_save: bool,
    ) -> Element<'a, Message> {
        match (&self.editor, self.account) {
            (Some(rule), _) => editor(rule, folders, can_save),
            (None, Some(account)) => self.list(account, email, rules, folders, can_save),
            (None, None) => widget::space::horizontal().width(Length::Shrink).into(),
        }
    }

    fn list<'a>(
        &self,
        account: Uuid,
        email: &'a str,
        rules: &'a [Rule],
        folders: &[&CustomFolder],
        can_save: bool,
    ) -> Element<'a, Message> {
        let spacing = theme::spacing();
        let mut page = widget::column::with_capacity(rules.len() + 3)
            .spacing(spacing.space_m)
            .push(
                widget::column::with_capacity(2)
                    .spacing(spacing.space_xxs)
                    .push(widget::text::heading(email))
                    .push(widget::text::caption(fl!("rules-description"))),
            );
        if rules.is_empty() {
            page = page.push(widget::text::body(fl!("rules-empty")));
        }
        for (index, rule) in rules.iter().enumerate() {
            let missing = rule
                .destination
                .as_ref()
                .is_some_and(|destination| is_missing(account, destination, folders));
            let details = widget::column::with_capacity(3)
                .spacing(spacing.space_xxxs)
                .width(Length::Fill)
                .push(widget::text::body(rule.name.as_str()))
                .push(widget::text::caption(rule.summary()))
                .push_maybe(missing.then(|| warning(fl!("rule-folder-missing"))));
            let id = rule.id;
            let action = |icon, tooltip: String, message: Message| {
                widget::button::icon(widget::icon::from_name(icon))
                    .tooltip(tooltip)
                    .on_press_maybe(can_save.then_some(message))
            };
            page = page.push(
                widget::settings::section()
                    .add(
                        widget::row::with_capacity(2)
                            .spacing(spacing.space_s)
                            .align_y(Alignment::Center)
                            .push(details)
                            .push(widget::toggler(rule.enabled).on_toggle_maybe(
                                can_save.then_some(move |on| Message::Toggle(id, on)),
                            )),
                    )
                    .add(
                        widget::row::with_capacity(5)
                            .spacing(spacing.space_xxs)
                            .push_maybe((index > 0).then(|| {
                                action(
                                    "go-up-symbolic",
                                    fl!("rule-move-up"),
                                    Message::Shift(id, -1),
                                )
                            }))
                            .push_maybe((index + 1 < rules.len()).then(|| {
                                action(
                                    "go-down-symbolic",
                                    fl!("rule-move-down"),
                                    Message::Shift(id, 1),
                                )
                            }))
                            .push(widget::space::horizontal())
                            .push(action("edit-symbolic", fl!("rule-edit"), Message::Edit(id)))
                            .push(action(
                                "user-trash-symbolic",
                                fl!("rule-delete"),
                                Message::Delete(id),
                            )),
                    ),
            );
        }
        let run = if self.running {
            fl!("rules-running")
        } else {
            fl!("rules-run")
        };
        page.push(
            widget::row::with_capacity(2)
                .spacing(spacing.space_xs)
                .push(
                    widget::button::suggested(fl!("rule-add"))
                        .leading_icon(widget::icon::from_name("list-add-symbolic"))
                        .on_press_maybe(can_save.then_some(Message::Add)),
                )
                .push(widget::button::standard(run).on_press_maybe(
                    (!self.running && rules.iter().any(Rule::is_active)).then_some(Message::Find),
                )),
        )
        .into()
    }

    /// The question waiting for an answer, if there is one.
    pub fn dialog(&self, rules: &[Rule]) -> Option<Element<'_, Message>> {
        if let Some(id) = self.deleting {
            let name = rules
                .iter()
                .find(|rule| rule.id == id)
                .map_or("", |rule| rule.name.as_str());
            return Some(question(
                fl!("rule-delete-title"),
                fl!("rule-delete-confirm", name = name),
                widget::button::destructive(fl!("rule-delete"))
                    .on_press(Message::ResolveDelete(true))
                    .into(),
                Message::ResolveDelete(false),
            ));
        }
        let (_, matches) = self.matches.as_ref()?;
        Some(question(
            fl!("rules-run-title"),
            fl!("rules-run-confirm", count = matches.len()),
            widget::button::suggested(fl!("rules-run-apply"))
                .on_press(Message::ResolveRun(true))
                .into(),
            Message::ResolveRun(false),
        ))
    }
}

fn question(
    title: String,
    body: String,
    confirm: Element<'static, Message>,
    cancel: Message,
) -> Element<'static, Message> {
    widget::dialog()
        .title(title)
        .control(widget::text::body(body))
        .secondary_action(widget::button::standard(fl!("compose-cancel")).on_press(cancel))
        .primary_action(confirm)
        .into()
}

fn editor<'a>(rule: &'a Rule, folders: &[&CustomFolder], can_save: bool) -> Element<'a, Message> {
    let spacing = theme::spacing();
    let joins = [Join::All, Join::Any];
    let mut conditions = widget::settings::section().title(fl!("rule-when"));
    if rule.conditions.len() > 1 {
        conditions = conditions.add(widget::dropdown(
            vec![fl!("rule-match-all"), fl!("rule-match-any")],
            joins.iter().position(|join| *join == rule.join),
            move |index| Message::Join(joins[index]),
        ));
    }
    for (index, condition) in rule.conditions.iter().enumerate() {
        conditions = conditions.add(condition_row(index, condition, rule.conditions.len() > 1));
    }
    let conditions = conditions.add(
        widget::button::text(fl!("rule-add-condition"))
            .leading_icon(widget::icon::from_name("list-add-symbolic"))
            .on_press(Message::AddCondition),
    );

    let (labels, choices) = destinations(rule.destination.as_ref(), folders);
    let selected = choices
        .iter()
        .position(|choice| same_place(choice.as_ref(), rule.destination.as_ref()));
    let actions = widget::settings::section()
        .title(fl!("rule-then"))
        .add(
            widget::settings::item::builder(fl!("rule-move-to")).control(widget::dropdown(
                labels,
                selected,
                move |index| Message::Destination(choices[index].clone()),
            )),
        )
        .add(
            widget::settings::item::builder(fl!("mark-message-read"))
                .control(widget::toggler(rule.mark_read).on_toggle(Message::MarkRead)),
        )
        .add(
            widget::settings::item::builder(fl!("star-message"))
                .control(widget::toggler(rule.star).on_toggle(Message::Star)),
        );

    let complete = rule.is_complete();
    widget::column::with_capacity(6)
        .spacing(spacing.space_m)
        .push(
            widget::button::text(fl!("rules"))
                .leading_icon(widget::icon::from_name("go-previous-symbolic"))
                .on_press(Message::CloseEditor),
        )
        .push(
            widget::text_input(fl!("rule-name-placeholder"), rule.name.as_str())
                .label(fl!("rule-name"))
                .on_input(Message::Name),
        )
        .push(conditions)
        .push(actions)
        .push(
            widget::row::with_capacity(3)
                .spacing(spacing.space_xs)
                .push(widget::space::horizontal())
                .push(
                    widget::button::standard(fl!("compose-cancel")).on_press(Message::CloseEditor),
                )
                .push(
                    widget::button::suggested(fl!("rule-save"))
                        .on_press_maybe((complete && can_save).then_some(Message::Save)),
                ),
        )
        // Below the buttons, so they don't move when it goes.
        .push_maybe((!complete).then(|| widget::text::caption(fl!("rule-incomplete"))))
        .into()
}

/// A condition: what it looks at and how, then the text to look for.
fn condition_row(index: usize, condition: &Condition, removable: bool) -> Element<'_, Message> {
    let spacing = theme::spacing();
    let mut fields = Field::ALL.map(Field::label).to_vec();
    fields.push(fl!("mail-attachments"));
    let field = match condition {
        Condition::Text { field, .. } => Field::ALL.iter().position(|known| known == field),
        Condition::Attachments(_) => Some(Field::ALL.len()),
    };
    let test: Element<_> = match condition {
        Condition::Text { operator, .. } => widget::dropdown(
            Operator::ALL.map(Operator::label).to_vec(),
            Operator::ALL.iter().position(|known| known == operator),
            move |choice| Message::Operator(index, Operator::ALL[choice]),
        )
        .into(),
        Condition::Attachments(has) => widget::dropdown(
            vec![fl!("rule-attachments-some"), fl!("rule-attachments-none")],
            Some(usize::from(!has)),
            move |choice| Message::Attachments(index, choice == 0),
        )
        .into(),
    };
    let top = widget::row::with_capacity(4)
        .spacing(spacing.space_xxs)
        .align_y(Alignment::Center)
        .push(widget::dropdown(fields, field, move |choice| {
            Message::Field(index, Field::ALL.get(choice).copied())
        }))
        .push(test)
        .push(widget::space::horizontal())
        .push_maybe(removable.then(|| {
            widget::button::icon(widget::icon::from_name("list-remove-symbolic"))
                .tooltip(fl!("rule-remove-condition"))
                .on_press(Message::RemoveCondition(index))
        }));
    let input = match condition {
        Condition::Text { value, .. } => Some(
            widget::text_input(fl!("rule-value-placeholder"), value.as_str())
                .on_input(move |text| Message::Text(index, text)),
        ),
        Condition::Attachments(_) => None,
    };
    widget::column::with_capacity(2)
        .spacing(spacing.space_xxs)
        .push(top)
        .push_maybe(input)
        .into()
}

/// The places a rule can move mail to, with their labels. A folder that is
/// no longer listed stays in the choices, so opening the editor doesn't
/// silently change the rule.
fn destinations(
    current: Option<&Destination>,
    folders: &[&CustomFolder],
) -> (Vec<String>, Vec<Option<Destination>>) {
    let mut choices = vec![
        None,
        Some(Destination::Archive),
        Some(Destination::Junk),
        Some(Destination::Trash),
    ];
    choices.extend(folders.iter().map(|folder| {
        Some(Destination::Folder {
            path: folder.path.clone(),
            label: folder.label.clone(),
        })
    }));
    if !choices
        .iter()
        .any(|choice| same_place(choice.as_ref(), current))
    {
        choices.push(current.cloned());
    }
    let labels = choices
        .iter()
        .map(|choice| match choice {
            None => fl!("rule-move-nowhere"),
            Some(Destination::Trash) => fl!("rule-move-trash"),
            Some(destination) => destination.label(),
        })
        .collect();
    (labels, choices)
}

/// Whether two destinations are the same, whatever a folder was called when
/// the rule was made.
fn same_place(a: Option<&Destination>, b: Option<&Destination>) -> bool {
    match (a, b) {
        (Some(Destination::Folder { path: a, .. }), Some(Destination::Folder { path: b, .. })) => {
            a == b
        }
        (a, b) => a == b,
    }
}

/// Whether a rule's folder is gone. No folders at all more likely means the
/// account couldn't be reached than that every one was deleted.
fn is_missing(account: Uuid, destination: &Destination, folders: &[&CustomFolder]) -> bool {
    let unlisted = match destination {
        Destination::Folder { path, .. } => {
            !folders.is_empty() && !folders.iter().any(|folder| folder.path == *path)
        }
        _ => false,
    };
    unlisted || destination_missing(account, destination)
}

fn warning<'a>(text: String) -> Element<'a, Message> {
    widget::text::caption(text)
        .class(theme::Text::Custom(|theme| {
            cosmic::iced::widget::text::Style {
                color: Some(theme.cosmic().warning_text_color().into()),
                ..Default::default()
            }
        }))
        .into()
}
