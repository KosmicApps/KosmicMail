// SPDX-License-Identifier: GPL-3.0-only

use super::{Composer, Delivery, Draft, Message, Session};
use crate::app::chrome::{title_bar, window_buttons};
use crate::app::style::{self, Palette, Tone};
use crate::{
    features::{accounts::Account, avatars::Avatars, mailbox::picture},
    fl,
};
use cosmic::{
    Element,
    iced::{Alignment, Border, Color, Length, core::text::LineHeight, widget::text_editor},
    widget,
};
use lettre::message::Mailbox;
use std::sync::LazyLock;
use uuid::Uuid;

impl Composer {
    /// Drafts shown in `account`'s Drafts folder: its own, plus drafts not
    /// tied to an account, so those are never hidden.
    fn drafts_for(&self, account: Option<Uuid>) -> impl Iterator<Item = &Draft> {
        self.drafts
            .iter()
            .filter(move |draft| draft.account.is_none() || draft.account == account)
    }

    pub fn draft_count(&self, account: Option<Uuid>) -> usize {
        self.drafts_for(account).count()
    }

    pub fn draft_rows(&self, account: Option<Uuid>) -> Vec<(Uuid, String)> {
        self.drafts_for(account)
            .map(|draft| {
                let label = if draft.subject.trim().is_empty() {
                    fl!("mail-no-subject")
                } else {
                    draft.subject.clone()
                };
                (draft.id, label)
            })
            .collect()
    }

    pub fn draft_read_error(&self) -> bool {
        self.storage_error
    }

    /// The composer's window.
    pub fn view(
        &self,
        accounts: &[Account],
        maximized: bool,
        photos: Option<&Avatars>,
    ) -> Element<'_, Message> {
        let palette = Palette::active();
        let header = widget::row::with_capacity(2)
            .push(
                style::text(fl!("new-message"), 15.0, 22.0, palette.ink)
                    .font(cosmic::font::bold())
                    .width(Length::Fill),
            )
            .push(window_buttons(maximized, Message::Window))
            .align_y(Alignment::Center)
            .padding([4, 4, 10, 12]);
        let page = widget::container(self.page(accounts, photos, &palette))
            .width(Length::Fill)
            .height(Length::Fill)
            .padding([8, 28])
            .class(style::surface(
                |theme| [style::corner(theme, 14.0); 4],
                |palette| palette.panel,
            ));
        widget::column::with_capacity(2)
            .push(title_bar(header, Message::Window))
            .push(page)
            .padding(8)
            .into()
    }

    fn page<'a>(
        &'a self,
        accounts: &[Account],
        photos: Option<&Avatars>,
        palette: &Palette,
    ) -> Element<'a, Message> {
        let Some(session) = self.active.as_ref() else {
            return widget::space::horizontal().into();
        };
        let draft = &session.draft;
        let editable = session.editable();

        let copies = style::label_button(
            None,
            if session.extra_recipients {
                fl!("hide-cc-bcc")
            } else {
                fl!("show-cc-bcc")
            },
            32.0,
            Tone::Quiet,
            editable.then_some(Message::ToggleRecipients),
        );
        let mut fields = widget::column::with_capacity(6).push(address_field(
            session,
            0,
            fl!("recipient"),
            photos,
            Some(copies.into()),
            palette,
        ));
        if session.extra_recipients {
            fields = fields
                .push(address_field(
                    session,
                    1,
                    fl!("compose-cc"),
                    photos,
                    None,
                    palette,
                ))
                .push(address_field(
                    session,
                    2,
                    fl!("compose-bcc"),
                    photos,
                    None,
                    palette,
                ));
        }
        let subject = widget::text_input(String::new(), draft.subject.as_str())
            .size(15)
            .padding(0)
            .width(Length::Fill)
            .style(style::bare_input())
            .editing(editable)
            .on_input(Message::SubjectChanged);
        for row in self.sender(session, accounts, palette) {
            fields = fields.push(row);
        }
        fields = fields.push(field(fl!("subject"), subject.into(), palette));

        let mut editor = widget::TextEditor::new(&session.body)
            .id(body_id())
            .height(Length::Fill)
            .size(16)
            .line_height(LineHeight::Absolute(26.0.into()))
            .padding([22, 0, 8, 0])
            .style(|theme, _| {
                let palette = Palette::of(theme);
                text_editor::Style {
                    background: Color::TRANSPARENT.into(),
                    border: Border::default(),
                    value: palette.ink,
                    placeholder: palette.low,
                    selection: palette.selected,
                }
            });
        if editable {
            editor = editor.on_action(Message::BodyChanged);
        }

        let mut page = widget::column::with_capacity(5)
            .width(Length::Fill)
            .height(Length::Fill)
            .push(
                widget::container(
                    widget::scrollable(fields)
                        .class(cosmic::style::iced::Scrollable::Minimal)
                        .height(Length::Shrink),
                )
                .max_height(320),
            )
            .push(editor);
        if !draft.attachments.is_empty() {
            let mut files = widget::row::with_capacity(draft.attachments.len()).spacing(6);
            for file in &draft.attachments {
                let size = fl!(
                    "attachment-size",
                    size = format!("{:.1}", file.size as f64 / 1024.0)
                );
                let label = fl!(
                    "mail-attachment-label",
                    name = file.name.as_str(),
                    size = size.as_str()
                );
                files = files.push(widget::tooltip(
                    style::label_button(
                        Some("mail-attachment-symbolic"),
                        label,
                        32.0,
                        Tone::Card,
                        editable.then_some(Message::RemoveAttachment(file.id)),
                    ),
                    widget::text(fl!("remove-attachment")),
                    widget::tooltip::Position::Top,
                ));
            }
            page = page.push(
                widget::container(widget::scrollable(files.wrap()).height(Length::Shrink))
                    .padding([8, 0, 0, 0])
                    .max_height(112),
            );
        }
        page.push(self.bottom_bar(session, !accounts.is_empty(), palette))
            .into()
    }

    /// The rows for who the message is from. An account with aliases gets a row of its own above the
    /// address; otherwise the account is the address.
    fn sender(
        &self,
        session: &Session,
        accounts: &[Account],
        palette: &Palette,
    ) -> Vec<Element<'static, Message>> {
        let draft = &session.draft;
        let editable = session.editable();
        let text = |text: String| style::one_line(style::text(text, 14.0, 20.0, palette.ink));
        if accounts.is_empty() {
            let none = text(fl!("compose-no-accounts")).into();
            return vec![field(fl!("compose-from"), none, palette)];
        }
        let selected = draft
            .account
            .and_then(|id| accounts.iter().position(|account| account.id == id));
        let own = selected.map_or_else(String::new, |index| accounts[index].email.clone());
        let addresses = selected
            .map(|index| super::addresses(&accounts[index], &self.send_as))
            .unwrap_or_default();
        let has_aliases = addresses.len() > 1;

        let account_label = if has_aliases {
            fl!("compose-account")
        } else {
            fl!("compose-from")
        };
        let account = if editable && accounts.len() > 1 {
            let labels: Vec<String> = accounts
                .iter()
                .map(|account| account.email.clone())
                .collect();
            let accounts = widget::dropdown(labels, selected, Message::SetAccount)
                .placeholder(fl!("compose-select-account"));
            choice_field(account_label, accounts.into(), palette)
        } else if has_aliases {
            field(account_label, text(own.clone()).into(), palette)
        } else {
            let from = draft.from.clone().unwrap_or_else(|| own.clone());
            field(account_label, text(from).into(), palette)
        };
        if !has_aliases {
            return vec![account];
        }
        let from = if editable {
            let selected = match &draft.from {
                Some(from) => addresses
                    .iter()
                    .position(|address| address.eq_ignore_ascii_case(from)),
                None => Some(0),
            };
            let addresses = widget::dropdown(addresses, selected, Message::SetFrom);
            choice_field(fl!("compose-from"), addresses.into(), palette)
        } else {
            let from = draft.from.clone().unwrap_or(own);
            field(fl!("compose-from"), text(from).into(), palette)
        };
        vec![account, from]
    }

    /// Attach, Discard and Send, with how the message is doing in between.
    fn bottom_bar(
        &self,
        session: &Session,
        has_account: bool,
        palette: &Palette,
    ) -> Element<'static, Message> {
        let draft = &session.draft;
        let editable = session.editable();
        let status = |text: String, urgent: bool| {
            let colour = if urgent { palette.ink } else { palette.low };
            widget::container(style::text(text, 13.0, 18.0, colour))
                .padding([0, 8])
                .width(Length::Fill)
        };
        let bar = widget::row::with_capacity(5)
            .align_y(Alignment::Center)
            .spacing(4)
            .padding([8, 0, 10, 0]);
        if session.confirm_discard {
            return bar
                .push(status(fl!("discard-draft-confirm"), true))
                .push(style::label_button(
                    None,
                    fl!("compose-cancel"),
                    36.0,
                    Tone::Card,
                    Some(Message::ConfirmDiscard(false)),
                ))
                .push(style::label_button(
                    None,
                    fl!("discard-draft"),
                    36.0,
                    Tone::Accent,
                    Some(Message::Discard),
                ))
                .into();
        }
        let status = if session.sending {
            status(fl!("message-sending"), false)
        } else if session.importing {
            status(fl!("attachment-working"), false)
        } else if session.invalid_address.is_some() {
            status(fl!("compose-invalid-address"), true)
        } else if let Some(text) = &session.status {
            status(text.clone(), true)
        } else if draft.delivery == Delivery::Uncertain {
            status(fl!("smtp-uncertain"), true)
        } else if self.store.is_none() {
            status(fl!("draft-storage-error"), true)
        } else if !session.dirty && self.drafts.iter().any(|saved| saved.id == draft.id) {
            status(fl!("draft-saved"), false)
        } else {
            status(String::new(), false)
        };
        let send = if draft.delivery == Delivery::Uncertain {
            style::label_button(
                None,
                fl!("smtp-retry"),
                36.0,
                Tone::Accent,
                editable.then_some(Message::Retry),
            )
        } else {
            let ready = editable
                && draft.delivery == Delivery::Ready
                && self.store.is_some()
                && has_account;
            style::label_button(
                Some("mail-send-symbolic"),
                fl!("send-message"),
                36.0,
                Tone::Accent,
                ready.then_some(Message::Send),
            )
        };
        let can_discard = !session.busy() && draft.delivery != Delivery::Sent;
        bar.push(style::icon_button(
            "mail-attachment-symbolic",
            fl!("attach-files"),
            36.0,
            Tone::Quiet,
            editable.then_some(Message::Attach),
        ))
        .push(style::icon_button(
            "user-trash-symbolic",
            fl!("discard-draft"),
            36.0,
            Tone::Quiet,
            can_discard.then_some(Message::ConfirmDiscard(true)),
        ))
        .push(status)
        .push(send)
        .into()
    }
}

/// The recipient fields and the text. They're unique rather than named,
/// because libcosmic's text editor loses its state with a named one.
static IDS: LazyLock<[widget::Id; 4]> =
    LazyLock::new(|| std::array::from_fn(|_| widget::Id::unique()));

pub(super) fn to_id() -> widget::Id {
    IDS[0].clone()
}

pub(super) fn body_id() -> widget::Id {
    IDS[3].clone()
}

/// A labelled row with a line under it.
fn field<'a>(
    label: String,
    content: Element<'a, Message>,
    palette: &Palette,
) -> Element<'a, Message> {
    field_row(label, content, 12.0, palette)
}

/// A field that is a drop-down. Its text is 8 px inside it, so it starts that much sooner to line
/// up with the other fields.
fn choice_field<'a>(
    label: String,
    content: Element<'a, Message>,
    palette: &Palette,
) -> Element<'a, Message> {
    field_row(label, content, 4.0, palette)
}

fn field_row<'a>(
    label: String,
    content: Element<'a, Message>,
    gap: f32,
    palette: &Palette,
) -> Element<'a, Message> {
    // The content is at least 32 high, so this is 48 high or more.
    let row = widget::row::with_capacity(3)
        .push(style::text(label, 14.0, 20.0, palette.low).width(60))
        .push(widget::container(content).width(Length::Fill))
        .push(widget::space::vertical().height(32))
        .spacing(gap)
        .align_y(Alignment::Center);
    widget::column::with_capacity(2)
        .push(widget::container(row).padding([8, 0]))
        .push(style::line())
        .into()
}

fn address_field<'a>(
    session: &'a Session,
    index: usize,
    label: String,
    photos: Option<&Avatars>,
    end: Option<Element<'a, Message>>,
    palette: &Palette,
) -> Element<'a, Message> {
    let editable = session.editable();
    let addresses = &session.draft.recipients[index];
    let chips = addresses.iter().enumerate().map(|(position, text)| {
        let mailbox = text.parse::<Mailbox>().ok();
        let address = mailbox
            .as_ref()
            .map_or_else(|| text.clone(), |mailbox| mailbox.email.to_string());
        let name = mailbox
            .and_then(|mailbox| mailbox.name)
            .unwrap_or_else(|| address.clone());
        let photo = photos.and_then(|photos| photos.get(&address));
        let content = widget::row::with_capacity(2)
            .push(picture(&name, &address, 24.0, photo))
            .push(style::text(name.clone(), 14.0, 20.0, palette.ink))
            .spacing(8)
            .height(Length::Fill)
            .align_y(Alignment::Center);
        let chip = widget::button::custom(content)
            .height(32)
            .padding([0, 12, 0, 4])
            .class(style::pill(Tone::Card))
            .on_press_maybe(editable.then_some(Message::RemoveAddress(index, position)));
        let hint = format!("{address}\n{}", fl!("remove-recipient"));
        Element::from(widget::tooltip(
            chip,
            widget::text(hint),
            widget::tooltip::Position::Bottom,
        ))
    });
    let input = widget::text_input(
        if addresses.is_empty() {
            fl!("compose-email-address")
        } else {
            String::new()
        },
        session.draft.inputs[index].as_str(),
    )
    .id(IDS[index].clone())
    .size(14)
    .padding(0)
    .width(Length::Fill)
    .style(style::bare_input())
    .editing(editable)
    .on_input(move |input| Message::AddressChanged(index, input))
    .on_submit(move |_| Message::AddAddress(index));

    // A few recipients fit beside the input; more get lines of their own.
    let few = addresses.len() <= 2;
    let last = widget::row::with_capacity(4)
        .spacing(8)
        .height(32)
        .align_y(Alignment::Center);
    let content: Element<_> = if few {
        let row = chips.fold(last, widget::Row::push);
        row.push(input).push_maybe(end).into()
    } else {
        let row = widget::row::with_capacity(addresses.len()).spacing(8);
        widget::column::with_capacity(2)
            .push(chips.fold(row, widget::Row::push).wrap())
            .push(last.push(input).push_maybe(end))
            .spacing(4)
            .into()
    };
    field(label, content, palette)
}
