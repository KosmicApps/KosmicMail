// SPDX-License-Identifier: GPL-3.0-only

//! The window without its title bar: its buttons, and the strips along the
//! top that move it. Also the top of the message list, with the app menu
//! while the folders are hidden, and the pill that undoes a move.

use super::style::{self, Palette, Tone};
use super::{AppModel, ContextPage, MenuAction, Message, shortcuts};
use crate::features::mailbox::{self, Activity, FetchActivity, Folder, SortOrder};
use crate::features::{composer, search};
use crate::fl;
use cosmic::Element;
use cosmic::iced::{Alignment, Length, mouse};
use cosmic::widget::{self, menu};

/// What the top of a window does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowAction {
    Drag,
    Maximize,
    Minimize,
    Close,
    /// The compositor's window menu.
    Menu,
}

/// Makes the empty parts of a strip act as a title bar.
pub fn title_bar<'a, Message: Clone + 'static>(
    strip: impl Into<Element<'a, Message>>,
    action: impl Fn(WindowAction) -> Message,
) -> Element<'a, Message> {
    widget::mouse_area(strip)
        .on_drag(action(WindowAction::Drag))
        .on_double_click(action(WindowAction::Maximize))
        .on_right_press(action(WindowAction::Menu))
        .interaction(mouse::Interaction::Idle)
        .into()
}

/// The window's own buttons, as many as the desktop is set to show.
pub fn window_buttons<Message: Clone + 'static>(
    maximized: bool,
    action: impl Fn(WindowAction) -> Message,
) -> Element<'static, Message> {
    let button = |icon, label, window_action| {
        style::icon_button(icon, label, 32.0, Tone::Quiet, Some(action(window_action)))
    };
    let mut buttons = widget::row::with_capacity(3);
    if cosmic::config::show_minimize() {
        buttons = buttons.push(button(
            "window-minimize-symbolic",
            fl!("window-minimize"),
            WindowAction::Minimize,
        ));
    }
    if cosmic::config::show_maximize() {
        let (icon, label) = if maximized {
            ("window-restore-symbolic", fl!("window-restore"))
        } else {
            ("window-maximize-symbolic", fl!("window-maximize"))
        };
        buttons = buttons.push(button(icon, label, WindowAction::Maximize));
    }
    buttons
        .push(button(
            "window-close-symbolic",
            fl!("window-close"),
            WindowAction::Close,
        ))
        .into()
}

impl AppModel {
    /// The app menu's button.
    pub(super) fn app_menu(&self) -> Element<'_, Message> {
        let open = |label, page| menu::Item::Button(label, None, MenuAction::Open(page));
        let sort = |order: SortOrder| {
            menu::Item::CheckBox(
                order.label(),
                None,
                self.mailbox.sort_order() == order,
                MenuAction::Sort(order),
            )
        };
        let items = vec![
            menu::Item::Button(
                if self.core.nav_bar_active() {
                    fl!("hide-folders")
                } else {
                    fl!("show-folders")
                },
                None,
                MenuAction::ToggleFolders,
            ),
            menu::Item::Button(fl!("mail-refresh"), None, MenuAction::Refresh),
            menu::Item::Folder(fl!("sort-by"), SortOrder::ALL.map(sort).into()),
            menu::Item::Divider,
            open(fl!("manage-accounts"), ContextPage::Accounts),
            open(fl!("settings"), ContextPage::Settings),
            open(fl!("keyboard-shortcuts"), ContextPage::Shortcuts),
            open(fl!("about"), ContextPage::About),
            menu::Item::Divider,
            menu::Item::Button(fl!("mail-quit"), None, MenuAction::Quit),
        ];
        let button = style::round_button(
            style::icon("open-menu-symbolic", 16),
            fl!("app-menu"),
            36.0,
            Tone::Quiet,
        )
        .force_enabled(true);
        menu::bar(vec![menu::Tree::with_children(
            Element::from(button),
            menu::items(&shortcuts::menu_bindings(), items),
        )])
        .item_width(menu::ItemWidth::Uniform(280))
        .window_id_maybe(self.core.main_window_id())
        .on_surface_action(Message::MenuSurface)
        .into()
    }

    pub(super) fn new_message_button(&self) -> Element<'_, Message> {
        style::icon_button(
            "mail-message-new-symbolic",
            fl!("new-message"),
            36.0,
            Tone::Accent,
            Some(Message::Composer(composer::Message::Open)),
        )
    }

    pub(super) fn main_window_buttons(&self) -> Element<'static, Message> {
        window_buttons(self.core.window.is_maximized, Message::Window)
    }

    /// The message list under its title, with the pill to undo a move.
    pub(super) fn list_pane(&self) -> Element<'_, Message> {
        let drafts = self.composer.draft_rows(self.mailbox.account());
        let list = self
            .mailbox
            .view(
                self.search.query(),
                &drafts,
                self.composer.draft_read_error(),
                self.config.show_recipient_pictures,
                self.sender_photos(),
                self.core.main_window_id(),
            )
            .map(Message::List);
        let content = widget::column::with_capacity(3)
            .push(self.list_header())
            .push_maybe(self.search.is_open().then(|| {
                widget::container(self.search.view().map(Message::Search)).padding([0, 8, 12, 8])
            }))
            .push(list)
            .padding([12, 0, 0, 8])
            .width(Length::Fill)
            .height(Length::Fill);
        let mut layers = cosmic::iced::widget::Stack::new().push(content);
        if let Some(folder) = self.mailbox.undoable() {
            layers = layers.push(
                widget::container(undo_pill(folder))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Alignment::Center)
                    .align_y(Alignment::End)
                    .padding([0, 0, 18, 0]),
            );
        }
        layers.into()
    }

    fn list_header(&self) -> Element<'_, Message> {
        let palette = Palette::active();
        let title = widget::column::with_capacity(2)
            .push(style::one_line(
                style::text(self.mailbox.folder().label(), 22.0, 28.0, palette.ink)
                    .font(cosmic::font::bold()),
            ))
            .push(style::one_line(style::text(
                self.status_line(),
                13.0,
                18.0,
                palette.low,
            )))
            .width(Length::Fill);
        let folders_hidden = !self.core.nav_bar_active();
        let unread_only = self.mailbox.unread_only();
        let filter = widget::tooltip(
            style::label_button(
                None,
                fl!("filter-unread"),
                32.0,
                if unread_only {
                    Tone::Accent
                } else {
                    Tone::Card
                },
                Some(Message::List(mailbox::Message::ToggleUnreadOnly)),
            ),
            widget::text(fl!("filter-unread-tooltip")),
            widget::tooltip::Position::Bottom,
        );
        let mut row = widget::row::with_capacity(6)
            .align_y(Alignment::Center)
            .padding([4, 16, 14, if folders_hidden { 4 } else { 14 }])
            .push_maybe(
                folders_hidden.then(|| widget::container(self.app_menu()).padding([0, 6, 0, 0])),
            )
            .push(title)
            .push(filter)
            .push(widget::space::horizontal().width(4))
            .push(style::icon_button(
                "system-search-symbolic",
                fl!("search-mail"),
                36.0,
                if self.search.is_open() {
                    Tone::Card
                } else {
                    Tone::Quiet
                },
                Some(Message::Search(search::Message::Toggle)),
            ))
            .push_maybe(folders_hidden.then(|| self.new_message_button()));
        if self.narrow {
            row = row.push(self.main_window_buttons());
        }
        title_bar(row, Message::Window)
    }

    /// The line under the folder's name: what is going on, or how much there
    /// is to read.
    fn status_line(&self) -> String {
        match self.mailbox.activity() {
            _ if self.composer.is_sending() => return fl!("message-sending"),
            Activity::NoAccounts => return fl!("mail-status-no-accounts"),
            Activity::SettingsError => return fl!("account-error-settings"),
            Activity::SyncFailed => return fl!("mail-status-sync-failed"),
            Activity::Idle if self.inbox_check_failed => return fl!("mail-status-inbox-failed"),
            Activity::Idle => {}
        }
        match self.mailbox.fetch_activity() {
            Some(FetchActivity::FetchingHeaders { fetched, total }) => {
                return fl!("mail-header-progress", fetched = fetched, total = total);
            }
            Some(FetchActivity::Downloading { saved, total }) => {
                return fl!("mail-download-progress", saved = saved, total = total);
            }
            Some(FetchActivity::Checking) => return fl!("mail-refresh-syncing"),
            None if self.row_compose_request.is_some() => return fl!("mail-body-loading"),
            None => {}
        }
        let unread = self.mailbox.unread_count();
        if unread > 0 && !matches!(self.mailbox.folder(), Folder::Drafts | Folder::Sent) {
            fl!("list-unread", count = unread)
        } else {
            let drafts = if self.mailbox.folder() == Folder::Drafts {
                self.composer.draft_count(self.mailbox.account())
            } else {
                0
            };
            match self.mailbox.message_count() + drafts {
                0 => fl!("folder-empty"),
                count => fl!("list-messages", count = count),
            }
        }
    }
}

fn undo_pill(folder: Folder) -> Element<'static, Message> {
    let (background, ink, accent) = Palette::active().inverse();
    let undo = widget::button::custom(
        widget::row::with_capacity(2)
            .push(style::icon("edit-undo-symbolic", 16))
            .push(
                widget::text(fl!("undo"))
                    .size(14.0)
                    .font(cosmic::font::bold()),
            )
            .spacing(6)
            .height(Length::Fill)
            .align_y(Alignment::Center),
    )
    .height(32)
    .padding([0, 10])
    .class(style::coloured(accent))
    .on_press(Message::List(mailbox::Message::Undo));
    widget::container(
        widget::row::with_capacity(2)
            .push(style::one_line(style::text(
                fl!("moved-to", folder = folder.label()),
                14.0,
                20.0,
                ink,
            )))
            .push(undo)
            .spacing(14)
            .height(44)
            .align_y(Alignment::Center),
    )
    .padding([0, 8, 0, 18])
    .class(cosmic::theme::Container::custom(move |theme| {
        cosmic::iced::widget::container::Style {
            background: Some(background.into()),
            border: cosmic::iced::Border::default().rounded(style::corner(theme, 22.0)),
            ..Default::default()
        }
    }))
    .into()
}
