// SPDX-License-Identifier: GPL-3.0-only

use super::{Change, DragMessages, Folder, Mailbox, Message, Status, threads::ThreadRow};
use crate::app::style::{self, HoverSwap, Palette, Tone};
use crate::fl;
use cosmic::iced::{Alignment, Length, Padding, window};
use cosmic::widget::menu;
use cosmic::{Element, widget};

#[derive(Clone, Copy, Debug)]
pub enum ComposeAction {
    Reply,
    Forward,
}

#[derive(Clone, Copy, Debug)]
pub enum RowAction {
    Open,
    Compose(ComposeAction),
    CopySender,
    ConfirmPermanentDelete,
    ComposeToSender,
    /// Opens the rule editor with this message's sender filled in.
    CreateRule,
    Change(Change),
}

/// The height of a conversation's row.
const ROW_HEIGHT: f32 = 85.0;
const PICTURE: f32 = 36.0;

impl Mailbox {
    /// The open folder's conversations, without the title above them.
    pub fn view<'a>(
        &'a self,
        query: &'a str,
        drafts: &[(uuid::Uuid, String)],
        draft_read_error: bool,
        show_sender_pictures: bool,
        photos: Option<&crate::features::avatars::Avatars>,
        window_id: Option<window::Id>,
    ) -> Element<'a, Message> {
        let palette = Palette::active();
        let thread_rows = self.thread_rows(query);
        let page = self.page_for(drafts.len(), thread_rows.len());
        let mut rows = widget::column::with_capacity(self.contents.failures.len() + 3).spacing(2);
        let note = |text: String| {
            widget::container(style::text(text, 14.0, 21.0, palette.mid)).padding([8, 14])
        };
        if self.folder() == Folder::Drafts {
            for (id, subject) in &drafts[page.drafts.clone()] {
                rows = rows.push(draft_row(*id, subject.clone(), &palette));
            }
            if draft_read_error {
                rows = rows.push(note(fl!("draft-storage-error")));
            }
        }
        match self.status {
            Status::NoAccounts => {
                rows = rows.push(note(fl!("mail-no-accounts"))).push(
                    widget::container(style::label_button(
                        Some("list-add-symbolic"),
                        fl!("account-add"),
                        36.0,
                        Tone::Accent,
                        Some(Message::AddAccount),
                    ))
                    .padding([4, 14]),
                );
            }
            Status::Loading => rows = rows.push(note(fl!("mail-loading"))),
            Status::SettingsError(error) => rows = rows.push(note(error.text())),
            Status::Loaded => {
                for (email, error) in &self.contents.failures {
                    rows = rows.push(note(fl!(
                        "mail-account-failed",
                        email = email.as_str(),
                        error = error.text()
                    )));
                }
                if page.messages.is_empty()
                    && self.contents.failures.is_empty()
                    && page.drafts.is_empty()
                    && !self.syncing
                {
                    rows = rows.push(note(if !query.trim().is_empty() {
                        fl!("no-results")
                    } else if self.unread_only {
                        fl!("no-unread")
                    } else {
                        fl!("folder-empty")
                    }));
                }
                let mut messages = widget::column::with_capacity(page.messages.len()).spacing(2);
                for (position, row) in thread_rows
                    .into_iter()
                    .skip(page.messages.start)
                    .take(page.messages.len())
                    .enumerate()
                {
                    let picture = show_sender_pictures.then(|| {
                        let photo = photos.and_then(|photos| photos.get(&row.mail.address));
                        row.mail.sender_picture(PICTURE, photo)
                    });
                    messages =
                        messages.push(self.row(&row, position, picture, &palette, window_id));
                }
                rows = rows.push(messages);
            }
        }
        let pagination = (page.count > 1).then(|| {
            let turn = |icon, label, allowed: bool, direction| {
                style::icon_button(
                    icon,
                    label,
                    32.0,
                    Tone::Quiet,
                    allowed.then_some(Message::TurnPage(direction)),
                )
            };
            widget::container(
                widget::row::with_capacity(3)
                    .push(turn(
                        "go-previous-symbolic",
                        fl!("mail-previous-page"),
                        page.index > 0,
                        -1,
                    ))
                    .push(style::text(
                        fl!("mail-page", page = (page.index + 1), total = page.count),
                        13.0,
                        18.0,
                        palette.low,
                    ))
                    .push(turn(
                        "go-next-symbolic",
                        fl!("mail-next-page"),
                        page.index + 1 < page.count,
                        1,
                    ))
                    .align_y(Alignment::Center)
                    .spacing(8),
            )
            .center_x(Length::Fill)
            .padding([6, 0])
        });
        widget::column::with_capacity(2)
            .push(
                // The scroll bar sits in the gap beside the rows.
                widget::scrollable(widget::container(rows).padding([0, 8, 12, 0]))
                    .class(cosmic::style::iced::Scrollable::Minimal)
                    .id(self.list_id.clone())
                    .height(Length::Fill)
                    .on_scroll(|viewport| Message::Scrolled(viewport.absolute_offset().y)),
            )
            .push_maybe(pagination)
            .height(Length::Fill)
            .into()
    }

    /// A conversation: its newest message, how many it has, and the actions
    /// that replace the time while the pointer is over it.
    fn row<'a>(
        &'a self,
        row: &ThreadRow<'a>,
        position: usize,
        picture: Option<Element<'a, Message>>,
        palette: &Palette,
        window_id: Option<window::Id>,
    ) -> Element<'a, Message> {
        let mail = row.mail;
        let checked = row
            .members
            .iter()
            .any(|&index| self.is_checked(&self.contents.messages[index].id));
        let selected = checked || row.contains(self.selected);
        let (quiet, middle) = if selected {
            (palette.ink, palette.ink)
        } else {
            (palette.low, palette.mid)
        };

        let sender = || {
            let font = if row.unread {
                cosmic::font::bold()
            } else {
                cosmic::font::semibold()
            };
            style::one_line(style::text(mail.sender.as_str(), 15.0, 22.0, palette.ink))
                .font(font)
                .width(Length::Fill)
        };
        let mark = |name, colour| style::tinted_icon(name, 13, colour);
        let resting = widget::row::with_capacity(4)
            .push(sender())
            .push_maybe(row.flagged.then(|| mark(style::STARRED, palette.star)))
            .push_maybe(
                row.has_attachment
                    .then(|| mark("mail-attachment-symbolic", quiet)),
            )
            .push(style::text(mail.list_date(), 13.0, 22.0, quiet))
            .align_y(Alignment::Center)
            .spacing(6);
        let hovering = widget::row::with_capacity(2)
            .push(sender())
            .push(self.quick_actions(row))
            .align_y(Alignment::Center)
            .spacing(8);
        let left = if picture.is_some() { 70.0 } else { 26.0 };
        let first_line = HoverSwap::new(
            resting,
            hovering,
            22.0,
            5.0,
            Padding {
                top: 11.0,
                right: 12.0,
                bottom: ROW_HEIGHT - 33.0,
                left,
            },
        )
        .in_button();

        let subject = if row.count > 1 {
            without_reply_prefix(&mail.subject)
        } else {
            &mail.subject
        };
        let subject = style::one_line(style::text(subject, 14.0, 21.0, palette.ink))
            .font(if row.unread {
                cosmic::font::semibold()
            } else {
                cosmic::font::default()
            })
            .width(Length::Fill);
        let count = (row.count > 1).then(|| {
            let colour: fn(&Palette) -> cosmic::iced::Color = if selected {
                |palette| palette.panel
            } else {
                |palette| palette.window
            };
            widget::container(
                style::text(row.count.to_string(), 12.0, 18.0, middle)
                    .font(cosmic::font::semibold()),
            )
            .padding([0, 7])
            .class(style::surface(
                |theme| [style::corner(theme, 9.0); 4],
                colour,
            ))
        });
        let preview = mail.preview.as_deref().unwrap_or_default();
        let text = widget::column::with_capacity(3)
            .push(first_line)
            .push(
                widget::row::with_capacity(2)
                    .push(subject)
                    .push_maybe(count)
                    .align_y(Alignment::Center)
                    .spacing(8)
                    .height(21),
            )
            .push(style::one_line(style::text(preview, 13.0, 20.0, middle)))
            .width(Length::Fill);
        let content = widget::row::with_capacity(2)
            .push(
                widget::row::with_capacity(2)
                    .push(unread_dot(row.unread))
                    .push_maybe(picture)
                    .align_y(Alignment::Center)
                    .height(PICTURE)
                    .spacing(8),
            )
            .push(text)
            .spacing(10);
        let button = widget::button::custom(content)
            .id(self.row_ids[position].clone())
            .class(style::row(selected, 12.0))
            .width(Length::Fill)
            .height(ROW_HEIGHT)
            .padding([11, 12, 11, 8])
            .on_press(Message::Select(mail.id.clone()));

        widget::dnd_source::<_, DragMessages>(self.row_menu(button, row, window_id))
            .action(cosmic::iced::clipboard::dnd::DndAction::Move)
            .drag_content(|| DragMessages)
            .drag_icon({
                // What a drag takes: the checked set if this row is in it, as
                // `Mailbox::start_drag` decides.
                let count = if checked && self.has_multiple_checked() {
                    self.checked().len()
                } else {
                    1
                };
                let sender = mail.sender.clone();
                let subject = mail.subject.clone();
                move |offset| {
                    (
                        drag_image(&sender, &subject, count),
                        cosmic::iced::advanced::widget::tree::State::None,
                        // Keep the point that was grabbed under the pointer.
                        -offset,
                    )
                }
            })
            .on_start(Some(Message::DragStart(mail.id.clone())))
            .on_cancel(Some(Message::DragCancel))
            .into()
    }

    /// Archive, Delete and Star, in place of the time.
    fn quick_actions(&self, row: &ThreadRow<'_>) -> Element<'static, Message> {
        let button = |icon, label, action| {
            style::icon_button(
                icon,
                label,
                32.0,
                Tone::Strong,
                Some(Message::RowAction(row.mail.id.clone(), action)),
            )
        };
        let folder = self.folder();
        let mut buttons = widget::row::with_capacity(3);
        if folder != Folder::Archive {
            buttons = buttons.push(button(
                "mail-archive-symbolic",
                fl!("archive-message"),
                RowAction::Change(Change::Move(Folder::Archive)),
            ));
        }
        buttons = if folder == Folder::Trash {
            buttons.push(button(
                "user-trash-symbolic",
                fl!("mail-delete-permanently"),
                RowAction::ConfirmPermanentDelete,
            ))
        } else {
            buttons.push(button(
                "user-trash-symbolic",
                fl!("delete-message"),
                RowAction::Change(Change::Move(Folder::Trash)),
            ))
        };
        let (icon, label) = if row.flagged {
            (style::STARRED, fl!("unstar-message"))
        } else {
            (style::STAR, fl!("star-message"))
        };
        buttons = buttons.push(button(
            icon,
            label,
            RowAction::Change(Change::Flagged(!row.flagged)),
        ));
        widget::container(buttons)
            .class(style::surface(
                |theme| [style::corner(theme, 16.0); 4],
                |palette| palette.card,
            ))
            .into()
    }

    fn row_menu<'a>(
        &self,
        button: impl Into<Element<'a, Message>>,
        row: &ThreadRow<'_>,
        window_id: Option<window::Id>,
    ) -> Element<'a, Message> {
        use RowAction::{Change, Compose, ComposeToSender, CopySender, CreateRule, Open};

        let mail = row.mail;
        let has_sender = !mail.address.is_empty();
        let item = |label: String, action: RowAction| {
            menu::Tree::new(Element::from(
                menu::menu_button(vec![widget::text(label).into()])
                    .on_press(Message::RowAction(mail.id.clone(), action)),
            ))
        };
        let divider = || menu::Tree::new(Element::from(widget::divider::horizontal::light()));
        let mut items = vec![
            item(fl!("mail-open-message"), Open),
            item(fl!("reply"), Compose(ComposeAction::Reply)),
            item(fl!("forward"), Compose(ComposeAction::Forward)),
        ];
        if has_sender {
            items.extend([
                item(fl!("copy-email-address"), CopySender),
                item(fl!("compose-to-address"), ComposeToSender),
                item(fl!("rule-from-message"), CreateRule),
            ]);
        }
        items.extend([
            divider(),
            item(
                if row.unread {
                    fl!("mark-message-read")
                } else {
                    fl!("mark-message-unread")
                },
                Change(super::Change::Seen(row.unread)),
            ),
            item(
                if row.flagged {
                    fl!("unstar-message")
                } else {
                    fl!("star-message")
                },
                Change(super::Change::Flagged(!row.flagged)),
            ),
            divider(),
        ]);
        if matches!(
            self.folder(),
            Folder::Archive | Folder::Junk | Folder::Trash
        ) {
            items.push(item(
                fl!("mail-move-to-inbox"),
                Change(super::Change::Move(Folder::Inbox)),
            ));
        }
        for (folder, label) in [
            (Folder::Archive, fl!("archive-message")),
            (Folder::Junk, fl!("spam-message")),
            (Folder::Trash, fl!("delete-message")),
        ] {
            if folder != self.folder() {
                items.push(item(label, Change(super::Change::Move(folder))));
            }
        }

        if self.folder() == Folder::Trash {
            items.push(item(
                fl!("mail-delete-permanently"),
                RowAction::ConfirmPermanentDelete,
            ));
        }

        widget::context_menu(button, Some(items))
            .window_id(window_id.unwrap_or(window::Id::NONE))
            .on_surface_action(Message::MenuSurface)
            .into()
    }
}

/// What follows the pointer while cards are dragged: the card, or for
/// several messages a card saying how many.
fn drag_image(sender: &str, subject: &str, count: usize) -> Element<'static, ()> {
    let content: Element<'static, ()> = if count > 1 {
        widget::row::with_capacity(2)
            .spacing(8)
            .align_y(cosmic::iced::Alignment::Center)
            .push(widget::icon::from_name("mail-message-new-symbolic").size(24))
            .push(widget::text::heading(fl!("bulk-dragging", count = count)))
            .into()
    } else {
        widget::column::with_capacity(2)
            .spacing(3)
            .push(widget::text::heading(sender.to_owned()))
            .push(widget::text::body(subject.to_owned()))
            .into()
    };
    widget::container(content)
        .padding(10)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_y(cosmic::iced::Alignment::Center)
        .style(|theme: &cosmic::Theme| {
            use cosmic::iced::widget::container::Catalog as _;

            let mut style = theme.style(&cosmic::theme::Container::Card);
            style.border.color = theme.cosmic().accent_color().into();
            style.border.width = 2.0;
            style
        })
        .into()
}

/// A draft kept on this computer.
fn draft_row(id: uuid::Uuid, subject: String, palette: &Palette) -> Element<'static, Message> {
    widget::button::custom(
        widget::column::with_capacity(2)
            .push(
                style::one_line(style::text(subject, 15.0, 22.0, palette.ink))
                    .font(cosmic::font::semibold()),
            )
            .push(style::text(fl!("resume-draft"), 13.0, 20.0, palette.mid)),
    )
    .class(style::row(false, 12.0))
    .width(Length::Fill)
    .padding([11, 12, 11, 24])
    .on_press(Message::ResumeDraft(id))
    .into()
}

/// A subject without the "Re:" that mail apps put in front, in the
/// languages that are common enough to come across.
pub fn without_reply_prefix(subject: &str) -> &str {
    let mut rest = subject.trim_start();
    while let Some((prefix, after)) = rest.split_once(':')
        && ["re", "sv", "aw", "antw", "vs"]
            .iter()
            .any(|known| prefix.trim_end().eq_ignore_ascii_case(known))
        && !after.trim().is_empty()
    {
        rest = after.trim_start();
    }
    rest
}

/// The accent-coloured dot that marks an unread message, or the space for it.
fn unread_dot<'a>(unread: bool) -> Element<'a, Message> {
    const SIZE: f32 = 8.0;
    let dot = widget::container(widget::space::horizontal().width(SIZE))
        .width(SIZE)
        .height(SIZE);
    if unread {
        dot.class(style::surface(
            |_| [SIZE / 2.0; 4],
            |palette| palette.accent,
        ))
        .into()
    } else {
        dot.into()
    }
}
