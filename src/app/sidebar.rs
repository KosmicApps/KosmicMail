// SPDX-License-Identifier: GPL-3.0-only

//! The sidebar, straight on the window's background: the app menu and "New
//! message", then each account's address with its folders.

use super::style::{self, HoverSwap, Palette, Tone};
use super::{AppModel, MenuAction, Message, chrome};
use crate::features::mailbox::{self, Place, Removal, SidebarRow};
use crate::fl;
use cosmic::Element;
use cosmic::iced::{Alignment, Length, Padding, window};
use cosmic::widget::{self, menu};
use std::collections::HashMap;

/// Width of the sidebar when the window is wide enough to show it beside
/// the mail. The app shell adds 8 px between the two.
const WIDTH: f32 = 224.0;
/// Extra indent per level of a nested folder.
const INDENT: u16 = 16;

impl AppModel {
    pub(super) fn sidebar(&self) -> Element<'_, cosmic::Action<Message>> {
        let condensed = self.core.is_condensed();
        let window_id = self.core.main_window_id();
        let palette = Palette::active();
        let mut top = widget::row::with_capacity(4)
            .push(self.app_menu())
            .push(widget::space::horizontal())
            .push(self.new_message_button())
            .align_y(Alignment::Center)
            .padding([12, if condensed { 12 } else { 4 }, 0, 12]);
        if condensed {
            // The folders fill the window, so nothing else has its buttons.
            top = top.push(self.main_window_buttons()).spacing(4);
        }

        let rows = self.mailbox.sidebar();
        let mut column = widget::column::with_capacity(rows.len());
        for row in rows {
            column = column.push(match row {
                SidebarRow::Account { id, email } => account_row(id, email, window_id, &palette),
                SidebarRow::Folder {
                    id,
                    label,
                    icon,
                    indent,
                    active,
                    unread,
                    place,
                    removal,
                } => {
                    let highlighted = active || self.drop_hover == Some(place);
                    let ink = |rest| if active { palette.ink } else { rest };
                    let label = style::one_line(style::text(label, 14.0, 20.0, palette.ink));
                    let icon_colour = if active { palette.accent } else { palette.mid };
                    let content = widget::row::with_capacity(3)
                        .push(style::tinted_icon(icon, 16, icon_colour))
                        .push(
                            if active {
                                label.font(cosmic::font::bold())
                            } else {
                                label
                            }
                            .width(Length::Fill),
                        )
                        .push_maybe((unread > 0).then(|| {
                            let count = unread.to_string();
                            let count = style::text(count, 13.0, 20.0, ink(palette.low));
                            if active {
                                count.font(cosmic::font::bold())
                            } else {
                                count
                            }
                        }))
                        .align_y(Alignment::Center)
                        .height(Length::Fill)
                        .spacing(12);
                    let button = widget::button::custom(content)
                        .width(Length::Fill)
                        .height(36)
                        .padding([0, 12, 0, 12 + indent * INDENT])
                        .class(style::folder(highlighted))
                        .on_press(Message::OpenFolder(id));
                    let row = folder_menu(button, place, removal, window_id);
                    // Only folders that may take the dragged messages are drop
                    // targets, so the others refuse the drop.
                    if self.mailbox.accepts_drop(place) {
                        widget::dnd_destination(row, vec![mailbox::DRAG_MIME.into()])
                            .on_enter(move |_, _, _| Message::DropHover(Some(place)))
                            .on_leave(|| Message::DropHover(None))
                            .on_finish(move |_, _, _, _, _| Message::DropOn(place))
                            .into()
                    } else {
                        row
                    }
                }
            });
        }

        let list = widget::scrollable(widget::container(column).padding([
            0,
            if condensed { 12 } else { 4 },
            12,
            12,
        ]))
        .class(cosmic::style::iced::Scrollable::Minimal)
        .height(Length::Fill);
        let content = widget::column::with_capacity(2)
            .push(chrome::title_bar(top, Message::Window))
            .push(list)
            .width(if condensed {
                Length::Fill
            } else {
                Length::Fixed(WIDTH)
            })
            .height(Length::Fill);
        Element::from(content).map(cosmic::Action::App)
    }
}

/// An account's address, heading its folders. Its menu opens from the
/// button that appears on hover, or with a right-click.
fn account_row(
    id: uuid::Uuid,
    email: String,
    window_id: Option<window::Id>,
    palette: &Palette,
) -> Element<'static, Message> {
    let address = || {
        style::one_line(style::text(email.clone(), 13.0, 18.0, palette.low))
            .font(cosmic::font::semibold())
            .width(Length::Fill)
    };
    let hovering = widget::row::with_capacity(2)
        .push(address())
        .push(account_menu(id, window_id))
        .align_y(Alignment::Center)
        .spacing(4);
    let reach = Padding {
        top: 18.0,
        right: 12.0,
        bottom: 6.0,
        left: 12.0,
    };
    let row = widget::container(HoverSwap::new(address(), hovering, 18.0, 5.0, reach))
        .padding([18, 12, 6, 12]);
    widget::context_menu(row, Some(account_items(id)))
        .window_id(window_id.unwrap_or(window::Id::NONE))
        .on_surface_action(Message::MenuSurface)
        .into()
}

/// A folder's right-click menu. For now it only deletes the folder, and
/// says why when the folder can't be deleted.
fn folder_menu<'a>(
    row: impl Into<Element<'a, Message>>,
    place: Place,
    removal: Removal,
    window_id: Option<window::Id>,
) -> Element<'a, Message> {
    let item = match removal {
        Removal::Allowed => {
            widget::menu::menu_button(vec![widget::text(fl!("folder-delete")).into()])
                .on_press(Message::RequestDeleteFolder(place))
        }
        Removal::HasSubfolders | Removal::Protected => {
            let reason = if removal == Removal::HasSubfolders {
                fl!("folder-delete-has-subfolders")
            } else {
                fl!("folder-delete-protected")
            };
            // Two lines need more than a menu item's usual height.
            widget::menu::menu_button(vec![
                widget::column::with_capacity(2)
                    .spacing(4)
                    .push(widget::text(fl!("folder-delete")))
                    .push(widget::text::caption(reason))
                    .into(),
            ])
            .height(Length::Fixed(60.0))
            .padding([8, 16])
        }
    };
    widget::context_menu(row, Some(vec![menu::Tree::new(Element::from(item))]))
        .window_id(window_id.unwrap_or(window::Id::NONE))
        .on_surface_action(Message::MenuSurface)
        .into()
}

/// The "⋮" button at the end of an account's row and its menu.
fn account_menu(account: uuid::Uuid, window_id: Option<window::Id>) -> Element<'static, Message> {
    let button = style::round_button(
        style::icon("view-more-symbolic", 16),
        fl!("account-menu"),
        28.0,
        Tone::Quiet,
    )
    .force_enabled(true);
    menu::bar(vec![menu::Tree::with_children(
        Element::from(button),
        account_items(account),
    )])
    .item_width(menu::ItemWidth::Uniform(240))
    .window_id_maybe(window_id)
    .on_surface_action(Message::MenuSurface)
    .into()
}

fn account_items(account: uuid::Uuid) -> Vec<menu::Tree<Message>> {
    menu::items(
        &HashMap::new(),
        vec![
            menu::Item::Button(fl!("account-menu-rules"), None, MenuAction::Rules(account)),
            menu::Item::Divider,
            menu::Item::Button(
                fl!("account-menu-settings"),
                None,
                MenuAction::AccountSettings(account),
            ),
        ],
    )
}
