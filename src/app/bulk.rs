// SPDX-License-Identifier: GPL-3.0-only

//! Actions on every checked message at once, and the pane that offers them
//! in place of the reader while several messages are checked.

use super::style::{self, Palette, Tone};
use super::{AppModel, Message, Task, chrome};
use crate::features::mailbox::{Change, Folder};
use crate::fl;
use cosmic::iced::{Alignment, Length};
use cosmic::{Element, widget};

#[derive(Clone, Copy, Debug)]
pub enum BulkAction {
    /// Move to a folder. Moving to Trash from Trash deletes permanently,
    /// after asking.
    Move(Folder),
    /// Mark all read, or all unread if they already are read.
    ToggleRead,
    /// Star all, or unstar all if they already are starred.
    ToggleStar,
    /// Uncheck them.
    Clear,
}

impl AppModel {
    pub(super) fn bulk(&mut self, action: BulkAction) -> Task<Message> {
        let checked = self.mailbox.checked();
        let ids: Vec<_> = checked.iter().map(|mail| mail.id.clone()).collect();
        let change = match action {
            BulkAction::Clear => {
                self.mailbox.clear_checked();
                return Task::none();
            }
            BulkAction::Move(Folder::Trash) if self.mailbox.folder() == Folder::Trash => {
                let whole = ids.iter().flat_map(|id| self.mailbox.conversation_ids(id));
                self.permanent_delete = Some(whole.collect());
                return Task::none();
            }
            BulkAction::Move(folder) if folder == self.mailbox.folder() => return Task::none(),
            BulkAction::Move(folder) => Change::Move(folder),
            BulkAction::ToggleRead => Change::Seen(checked.iter().any(|mail| mail.unread)),
            BulkAction::ToggleStar => Change::Flagged(checked.iter().any(|mail| !mail.flagged)),
        };
        if change.removes_message() {
            self.mailbox.clear_checked();
        }
        self.change_mail(&ids, change)
    }

    /// Shown in place of the reader while several messages are checked.
    pub(super) fn bulk_pane(&self) -> Element<'_, Message> {
        let checked = self.mailbox.checked();
        let folder = self.mailbox.folder();
        let any_unread = checked.iter().any(|mail| mail.unread);
        let any_unstarred = checked.iter().any(|mail| !mail.flagged);
        let action = |icon: &'static str, label: String, action: BulkAction| {
            style::label_button(
                Some(icon),
                label,
                36.0,
                Tone::Card,
                Some(Message::Bulk(action)),
            )
        };

        let mut moves = widget::row::with_capacity(4).spacing(8);
        if matches!(folder, Folder::Archive | Folder::Junk | Folder::Trash) {
            moves = moves.push(action(
                "mail-folder-inbox-symbolic",
                fl!("mail-move-to-inbox"),
                BulkAction::Move(Folder::Inbox),
            ));
        }
        if folder != Folder::Archive {
            moves = moves.push(action(
                "mail-archive-symbolic",
                fl!("archive-message"),
                BulkAction::Move(Folder::Archive),
            ));
        }
        if folder != Folder::Junk {
            moves = moves.push(action(
                "mail-mark-junk-symbolic",
                fl!("spam-message"),
                BulkAction::Move(Folder::Junk),
            ));
        }
        let delete_label = if folder == Folder::Trash {
            fl!("mail-delete-permanently")
        } else {
            fl!("delete-message")
        };
        moves = moves.push(action(
            "user-trash-symbolic",
            delete_label,
            BulkAction::Move(Folder::Trash),
        ));

        let marks = widget::row::with_capacity(2)
            .spacing(8)
            .push(action(
                if any_unread {
                    "mail-read-symbolic"
                } else {
                    "mail-unread-symbolic"
                },
                if any_unread {
                    fl!("mark-message-read")
                } else {
                    fl!("mark-message-unread")
                },
                BulkAction::ToggleRead,
            ))
            .push(action(
                if any_unstarred {
                    style::STAR
                } else {
                    style::STARRED
                },
                if any_unstarred {
                    fl!("star-message")
                } else {
                    fl!("unstar-message")
                },
                BulkAction::ToggleStar,
            ));

        let content = widget::column::with_capacity(5)
            .spacing(16)
            .align_x(Alignment::Center)
            .push(
                style::text(
                    fl!("bulk-selected", count = checked.len()),
                    22.0,
                    28.0,
                    Palette::active().ink,
                )
                .font(cosmic::font::bold()),
            )
            .push(moves.wrap())
            .push(marks.wrap())
            .push(style::label_button(
                None,
                fl!("bulk-clear"),
                36.0,
                Tone::Quiet,
                Some(Message::Bulk(BulkAction::Clear)),
            ));
        let top = widget::row::with_capacity(2)
            .push(widget::space::horizontal())
            .push(self.main_window_buttons())
            .align_y(Alignment::Center)
            .height(36);
        widget::column::with_capacity(2)
            .push(chrome::title_bar(
                widget::container(top).padding(10),
                Message::Window,
            ))
            .push(
                widget::container(content)
                    .center(Length::Fill)
                    .padding([0, 24, 56, 24]),
            )
            .into()
    }
}
