// SPDX-License-Identifier: GPL-3.0-only

//! The reader: a slim toolbar, the subject, then the conversation from the
//! oldest message to the newest. One message is open, and the others are
//! folded to a line each.

use super::{Body, Message, Reader};
use crate::app::chrome::{title_bar, window_buttons};
use crate::app::style::{self, Palette, Tone};
use crate::features::avatars::Avatars;
use crate::features::mailbox::{Change, Contact, Folder, Mail, without_reply_prefix};
use crate::fl;
use cosmic::iced::{Alignment, Length, Padding, Size};
use cosmic::{Element, widget, widget::menu};
use kosmicmail::Colours;

/// Below this width the text starts at the edge, not beside the picture.
const WIDE: f32 = 520.0;
const PICTURE: f32 = 36.0;
/// The space between a picture and the text beside it.
const GAP: f32 = 14.0;

/// What the app knows about the conversation to show.
#[derive(Clone)]
pub struct Shown<'a> {
    /// Oldest first.
    pub conversation: Vec<&'a Mail>,
    /// The open message.
    pub current: Option<&'a Mail>,
    pub folder: Folder,
    /// The addresses that are the reader's own.
    pub own: Vec<String>,
    pub narrow: bool,
    pub maximized: bool,
    pub pictures: bool,
    pub photos: Option<&'a Avatars>,
}

impl Shown<'_> {
    fn is_own(&self, address: &str) -> bool {
        self.own.iter().any(|own| own.eq_ignore_ascii_case(address))
    }

    fn name(&self, name: &str, address: &str) -> String {
        if self.is_own(address) {
            fl!("you")
        } else if name.is_empty() {
            address.to_owned()
        } else {
            name.to_owned()
        }
    }

    /// The people in the conversation other than the reader, in the order
    /// they joined it.
    fn others(&self) -> Vec<&str> {
        let mut others: Vec<&str> = Vec::new();
        for mail in &self.conversation {
            if !self.is_own(&mail.address) && !others.contains(&mail.sender.as_str()) {
                others.push(&mail.sender);
            }
        }
        others
    }

    fn picture(&self, mail: &Mail) -> Option<Element<'static, Message>> {
        self.pictures.then(|| {
            let photo = self.photos.and_then(|photos| photos.get(&mail.address));
            mail.sender_picture(PICTURE, photo)
        })
    }
}

/// Which messages show around the open one when some are folded away: the
/// first, and those next to the open message and to the end.
fn folded_away(count: usize, open: usize) -> std::ops::Range<usize> {
    let hidden = 1..open.saturating_sub(1);
    // One line saying "1 more message" would take as much room as the
    // message itself.
    if count > 4 && hidden.len() > 1 {
        hidden
    } else {
        0..0
    }
}

impl Reader {
    pub fn view<'a>(&'a self, shown: Shown<'a>) -> Element<'a, Message> {
        let toolbar = self.toolbar(&shown);
        let page: Element<_> = if shown.current.is_some() {
            widget::responsive(move |size| self.page(shown.clone(), size)).into()
        } else {
            let palette = Palette::active();
            widget::container(style::text(fl!("select-message"), 14.0, 20.0, palette.low))
                .center(Length::Fill)
                .into()
        };
        widget::column::with_capacity(2)
            .push(toolbar)
            .push(page)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }

    fn toolbar(&self, shown: &Shown<'_>) -> Element<'static, Message> {
        let folder = shown.folder;
        let current = shown.current;
        let button =
            |icon, label, message| style::icon_button(icon, label, 36.0, Tone::Quiet, message);
        let when = |message: Message| current.map(|_| message);
        let move_to = |destination| {
            when(Message::Change(Change::Move(destination))).filter(|_| folder != destination)
        };
        let flagged = shown.conversation.iter().any(|mail| mail.flagged);
        let (star, star_label) = if flagged {
            (style::STARRED, fl!("unstar-message"))
        } else {
            (style::STAR, fl!("star-message"))
        };
        let (delete, delete_label) = if folder == Folder::Trash {
            (
                when(Message::ConfirmPermanentDelete),
                fl!("mail-delete-permanently"),
            )
        } else {
            (move_to(Folder::Trash), fl!("delete-message"))
        };
        let row = widget::row::with_capacity(11)
            .push_maybe(shown.narrow.then(|| {
                button(
                    "go-previous-symbolic",
                    fl!("back-to-list"),
                    Some(Message::BackToList),
                )
            }))
            .push(button(
                "mail-reply-all-symbolic",
                fl!("reply"),
                when(Message::Reply),
            ))
            .push(button(
                "mail-forward-symbolic",
                fl!("forward"),
                when(Message::Forward).filter(|_| matches!(self.body, Body::Ready)),
            ))
            .push(widget::space::horizontal().width(if shown.narrow { 2 } else { 12 }))
            .push(button(
                "mail-archive-symbolic",
                fl!("archive-message"),
                move_to(Folder::Archive),
            ))
            .push(button("user-trash-symbolic", delete_label, delete))
            .push(button(
                star,
                star_label,
                when(Message::Change(Change::Flagged(!flagged))),
            ))
            .push_maybe(current.map(|mail| self.more_menu(shown, mail)))
            .push(widget::space::horizontal())
            .push(window_buttons(shown.maximized, Message::Window))
            .align_y(Alignment::Center)
            .spacing(2)
            .padding([10, 10, 10, if shown.narrow { 8 } else { 28 }]);
        title_bar(row, Message::Window)
    }

    fn page<'a>(&'a self, shown: Shown<'a>, size: Size) -> Element<'a, Message> {
        let palette = Palette::active();
        let Some(current) = shown.current else {
            return widget::space::horizontal().into();
        };
        let wide = size.width >= WIDE;
        let (left, right) = if wide { (36.0, 40.0) } else { (16.0, 16.0) };
        let indent = if wide && shown.pictures {
            PICTURE + GAP
        } else {
            0.0
        };
        let sides = |indent: f32| Padding {
            top: 0.0,
            right,
            bottom: 0.0,
            left: left + indent,
        };

        let count = shown.conversation.len();
        let subject = shown
            .conversation
            .first()
            .map_or(current.subject.as_str(), |mail| mail.subject.as_str());
        let subject = if count > 1 {
            without_reply_prefix(subject)
        } else {
            subject
        };
        let title = style::text(subject, 26.0, 34.0, palette.ink)
            .font(cosmic::font::bold())
            .wrapping(cosmic::iced::widget::text::Wrapping::WordOrGlyph)
            .ellipsize(cosmic::iced::core::text::Ellipsize::End(
                cosmic::iced::core::text::EllipsizeHeightLimit::Lines(3),
            ));
        let who = (count > 1).then(|| {
            let others = shown.others();
            let text = if others.is_empty() {
                fl!("list-messages", count = count)
            } else {
                fl!("conversation-with", count = count, names = names(&others))
            };
            style::one_line(style::text(text, 14.0, 20.0, palette.low))
        });
        let heading = widget::column::with_capacity(2)
            .push(title)
            .push_maybe(who)
            .spacing(4)
            .padding(Padding {
                top: 18.0,
                bottom: 20.0,
                ..sides(0.0)
            });

        let open = shown
            .conversation
            .iter()
            .position(|mail| mail.id == current.id)
            .unwrap_or(0);
        let hidden = if self.unfolded {
            0..0
        } else {
            folded_away(count, open)
        };
        let mut before = widget::column::with_capacity(4);
        for (index, mail) in shown.conversation.iter().enumerate().take(open) {
            if index == hidden.start && !hidden.is_empty() {
                before = before.push(more_messages(hidden.len(), &palette));
            }
            if !hidden.contains(&index) {
                before = before.push(folded(&shown, mail, &palette));
            }
        }
        let mut after = widget::column::with_capacity(count - open);
        for mail in shown.conversation.iter().skip(open + 1) {
            after = after.push(folded(&shown, mail, &palette));
        }
        let has_after = open + 1 < count;

        // The open message gets at least a third of the space.
        let room = (size.height * 0.67 - 200.0).max(77.0);
        let folded_list = |list: widget::Column<'a, Message, cosmic::Theme>, room: f32| {
            widget::container(
                widget::scrollable(widget::container(list).padding(sides(0.0)))
                    .class(cosmic::style::iced::Scrollable::Minimal)
                    .height(Length::Shrink),
            )
            .max_height(room)
        };
        let share = if open > 0 && has_after { 0.5 } else { 1.0 };

        let mut page = widget::column::with_capacity(6).push(heading);
        if open > 0 {
            page = page.push(folded_list(before, room * share));
        }
        page = page
            .push(
                widget::container(self.open_header(&shown, current, indent, &palette))
                    .padding(sides(0.0)),
            )
            .push(
                widget::container(self.body(current, &palette))
                    .padding(sides(indent))
                    .width(Length::Fill)
                    .height(Length::Fill),
            );
        if has_after {
            page = page.push(folded_list(after, room * share));
        }
        let reply = Message::Reply;
        let to = shown.name(&self.reply_name(&shown, current), "");
        page.push(
            widget::container(
                widget::button::custom(
                    widget::container(style::one_line(style::text(
                        fl!("reply-to", name = to),
                        14.0,
                        20.0,
                        palette.mid,
                    )))
                    .center_y(Length::Fill),
                )
                .width(Length::Fill)
                .height(44)
                .padding([0, 18])
                .class(style::field())
                .on_press(reply),
            )
            .padding(Padding {
                top: 12.0,
                bottom: if wide { 24.0 } else { 16.0 },
                ..sides(indent)
            }),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    /// The first name of whoever a reply goes to.
    fn reply_name(&self, shown: &Shown<'_>, mail: &Mail) -> String {
        let name = if shown.is_own(&mail.address) {
            self.recipients(mail)
                .iter()
                .find(|contact| !shown.is_own(&contact.address))
                .map(|contact| shown.name(&contact.name, &contact.address))
                .unwrap_or_default()
        } else {
            mail.sender.clone()
        };
        name.split([' ', ',']).next().unwrap_or_default().to_owned()
    }

    fn recipients<'a>(&'a self, mail: &'a Mail) -> &'a [Contact] {
        mail.recipients.as_deref().unwrap_or(&self.recipients)
    }

    /// Who sent the open message, when and to whom, with its attachments.
    fn open_header(
        &self,
        shown: &Shown<'_>,
        mail: &Mail,
        indent: f32,
        palette: &Palette,
    ) -> Element<'static, Message> {
        let sender = style::one_line(style::text(
            shown.name(&mail.sender, &mail.address),
            15.0,
            22.0,
            palette.ink,
        ))
        .font(cosmic::font::bold());
        let sender = person_menu(sender.into(), &[(mail.sender.as_str(), &mail.address)]);
        let recipients = self.recipients(mail);
        let labels: Vec<String> = recipients
            .iter()
            .map(|contact| shown.name(&contact.name, &contact.address))
            .collect();
        let to = (!labels.is_empty()).then(|| {
            // In a sentence "you" has no capital.
            let labels: Vec<String> = labels
                .iter()
                .zip(recipients)
                .map(|(label, contact)| {
                    if shown.is_own(&contact.address) {
                        fl!("you-in-a-sentence")
                    } else {
                        label.clone()
                    }
                })
                .collect();
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            let text = style::one_line(style::text(
                fl!("sent-to", names = names(&labels)),
                13.0,
                18.0,
                palette.low,
            ));
            let people: Vec<_> = recipients
                .iter()
                .map(|contact| (contact.name.as_str(), contact.address.as_str()))
                .collect();
            person_menu(text.into(), &people)
        });
        let details = widget::column::with_capacity(2)
            .push(
                widget::row::with_capacity(3)
                    .push(sender)
                    .push(widget::space::horizontal())
                    .push(
                        style::text(mail.reader_date(), 13.0, 18.0, palette.low)
                            .wrapping(cosmic::iced::widget::text::Wrapping::None),
                    )
                    .align_y(Alignment::Center)
                    .spacing(8)
                    .height(22),
            )
            .push_maybe(to)
            .width(Length::Fill);
        let mut header = widget::column::with_capacity(3).push(style::line()).push(
            widget::row::with_capacity(2)
                .push_maybe(shown.picture(mail))
                .push(details)
                .spacing(GAP)
                .padding([16, 0, 12, 0]),
        );
        if !self.attachments.is_empty() {
            let mut files = widget::row::with_capacity(self.attachments.len()).spacing(6);
            for (index, file) in self.attachments.iter().enumerate() {
                let size = fl!(
                    "attachment-size",
                    size = format!("{:.1}", file.size as f64 / 1024.0)
                );
                files = files.push(widget::tooltip(
                    style::label_button(
                        Some("mail-attachment-symbolic"),
                        fl!(
                            "mail-attachment-label",
                            name = file.name.as_str(),
                            size = size.as_str()
                        ),
                        32.0,
                        Tone::Card,
                        Some(Message::SaveAttachment(self.request, index)),
                    ),
                    widget::text(fl!("mail-save-attachment")),
                    widget::tooltip::Position::Bottom,
                ));
            }
            header = header.push(
                widget::container(widget::scrollable(files.wrap()).height(Length::Shrink))
                    .max_height(112)
                    .padding(Padding {
                        bottom: 12.0,
                        left: indent,
                        ..Padding::ZERO
                    }),
            );
        }
        header.into()
    }

    fn body<'a>(&'a self, mail: &'a Mail, palette: &Palette) -> Element<'a, Message> {
        match &self.body {
            Body::Ready => self
                .email
                .as_ref()
                .expect("ready email view")
                .view_themed(self.colours(mail), Message::OpenMailto),
            Body::Failed(error) => widget::column::with_capacity(2)
                .spacing(12)
                .push(style::text(
                    fl!("preview-failed", error = error.as_str()),
                    14.0,
                    21.0,
                    palette.mid,
                ))
                .push(style::label_button(
                    None,
                    fl!("mail-retry"),
                    32.0,
                    Tone::Card,
                    Some(Message::Retry),
                ))
                .into(),
            Body::Empty | Body::Loading => {
                style::text(fl!("mail-body-loading"), 14.0, 21.0, palette.low).into()
            }
        }
    }

    fn colours(&self, mail: &Mail) -> Colours {
        let ours = app_colours();
        match self.theme_overrides.get(&mail.id) {
            Some(true) if !ours.dark => Colours::DARK,
            Some(false) if ours.dark => Colours::LIGHT,
            _ => ours,
        }
    }

    fn more_menu(&self, shown: &Shown<'_>, mail: &Mail) -> Element<'static, Message> {
        let unread = shown.conversation.iter().any(|mail| mail.unread);
        let mut items = vec![(
            if unread {
                fl!("mark-message-read")
            } else {
                fl!("mark-message-unread")
            },
            Some(Message::Change(Change::Seen(unread))),
        )];
        if matches!(shown.folder, Folder::Archive | Folder::Junk | Folder::Trash) {
            items.push((
                fl!("mail-move-to-inbox"),
                Some(Message::Change(Change::Move(Folder::Inbox))),
            ));
        }
        if shown.folder != Folder::Junk {
            items.push((
                fl!("spam-message"),
                Some(Message::Change(Change::Move(Folder::Junk))),
            ));
        }
        if matches!(self.body, Body::Ready) {
            if self
                .email
                .as_ref()
                .is_some_and(|view| !view.remote_images_enabled())
            {
                items.push((
                    fl!("mail-show-remote-images"),
                    Some(Message::ShowRemoteImages),
                ));
            }
            let theme_override = self.theme_overrides.get(&mail.id).copied();
            let is_dark = theme_override.unwrap_or_else(cosmic::theme::is_dark);
            items.push((
                if is_dark {
                    fl!("mail-use-light-theme")
                } else {
                    fl!("mail-use-dark-theme")
                },
                Some(Message::SetTheme(mail.id.clone(), Some(!is_dark))),
            ));
            if theme_override.is_some() {
                items.push((
                    fl!("mail-use-desktop-theme"),
                    Some(Message::SetTheme(mail.id.clone(), None)),
                ));
            }
        }
        let root = style::round_button(
            style::icon("view-more-symbolic", 16),
            fl!("more-message-actions"),
            36.0,
            Tone::Quiet,
        )
        .force_enabled(true);
        dropdown_menu(root.into(), items)
    }
}

/// The colours of the panel, for a message that doesn't set its own.
pub(super) fn app_colours() -> Colours {
    let palette = Palette::active();
    let rgb = |colour: cosmic::iced::Color| {
        let [r, g, b, _] = colour.into_rgba8();
        [r, g, b]
    };
    Colours {
        dark: cosmic::theme::is_dark(),
        background: rgb(palette.panel),
        text: rgb(palette.ink),
        link: rgb(palette.accent),
    }
}

/// "Maya", "Maya and Tom" or "Maya, Tom and 3 others".
fn names(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => (*one).to_owned(),
        &[one, two] => fl!("names-two", first = one, second = two),
        &[one, two, ref others @ ..] => fl!(
            "names-many",
            first = one,
            second = two,
            count = others.len()
        ),
    }
}

/// A message folded to its first line. Clicking it opens it.
fn folded<'a>(shown: &Shown<'a>, mail: &'a Mail, palette: &Palette) -> Element<'a, Message> {
    let name = shown.name(&mail.sender, &mail.address);
    let details = widget::column::with_capacity(2)
        .push(
            widget::row::with_capacity(2)
                .push(
                    style::one_line(style::text(name, 15.0, 22.0, palette.ink))
                        .font(cosmic::font::bold())
                        .width(Length::Fill),
                )
                .push(
                    style::text(mail.reader_date(), 13.0, 18.0, palette.low)
                        .wrapping(cosmic::iced::widget::text::Wrapping::None),
                )
                .align_y(Alignment::Center)
                .spacing(8)
                .height(22),
        )
        .push(style::one_line(style::text(
            mail.preview.as_deref().unwrap_or_default(),
            14.0,
            22.0,
            palette.mid,
        )))
        .width(Length::Fill);
    let content = widget::row::with_capacity(2)
        .push_maybe(shown.picture(mail))
        .push(details)
        .spacing(GAP);
    widget::column::with_capacity(2)
        .push(style::line())
        .push(
            widget::button::custom(content)
                .width(Length::Fill)
                .padding([16, 0])
                .class(style::plain())
                .on_press(Message::Unfold(mail.id.clone())),
        )
        .into()
}

fn more_messages(count: usize, palette: &Palette) -> Element<'static, Message> {
    widget::column::with_capacity(2)
        .push(style::line())
        .push(
            widget::button::custom(
                style::text(fl!("more-messages", count = count), 13.0, 18.0, palette.low)
                    .font(cosmic::font::semibold()),
            )
            .width(Length::Fill)
            .padding([10, 0])
            .class(style::plain())
            .on_press(Message::UnfoldAll),
        )
        .into()
}

/// Turns names into a button with a menu to copy or write to each address.
fn person_menu(
    label: Element<'static, Message>,
    people: &[(&str, &str)],
) -> Element<'static, Message> {
    let mut items = Vec::new();
    for &(name, address) in people.iter().filter(|(_, address)| !address.is_empty()) {
        // One person's menu has the plain actions under their address; with
        // several, each action has to say whose it is.
        if people.len() == 1 {
            items.push((address.to_owned(), None));
            items.push((
                fl!("copy-email-address"),
                Some(Message::CopyAddress(address.to_owned())),
            ));
            items.push((
                fl!("compose-to-address"),
                Some(Message::ComposeTo(address.to_owned())),
            ));
        } else {
            let who = if name.is_empty() || name == address {
                address.to_owned()
            } else {
                format!("{name} <{address}>")
            };
            items.push((
                fl!("copy-address-of", who = who),
                Some(Message::CopyAddress(address.to_owned())),
            ));
        }
    }
    if items.is_empty() {
        return label;
    }
    let root = widget::button::custom(label)
        .class(style::plain())
        .padding(0)
        .force_enabled(true);
    dropdown_menu(root.into(), items)
}

fn dropdown_menu(
    root: Element<'static, Message>,
    items: Vec<(String, Option<Message>)>,
) -> Element<'static, Message> {
    let children = items
        .into_iter()
        .map(|(label, message)| {
            menu::Tree::new(Element::from(
                menu::menu_button(vec![style::one_line(widget::text(label)).into()])
                    .on_press_maybe(message),
            ))
        })
        .collect();
    menu::bar(vec![menu::Tree::with_children(root, children)])
        .item_width(menu::ItemWidth::Uniform(280))
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_conversations_fold_their_middle() {
        assert_eq!(folded_away(3, 2), 0..0, "three fit");
        // The first, the one before the open one, and the open one stay.
        assert_eq!(folded_away(15, 14), 1..13);
        assert_eq!(folded_away(15, 0), 0..0, "the rest follow the open one");
        assert_eq!(folded_away(5, 3), 0..0, "never one alone");
    }
}
