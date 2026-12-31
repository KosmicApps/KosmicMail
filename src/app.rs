// SPDX-License-Identifier: GPL-3.0-only

use crate::config::Config;
use crate::features::{
    accounts::{self, Accounts},
    avatars::Avatars,
    composer::{self, Composer},
    mailbox::{self, Mailbox},
    reader::{self, Reader},
    rules::{self, Rules},
    search::{self, Search},
};
use crate::fl;
use bulk::BulkAction;
use chrome::WindowAction;
use cosmic::Application;
use cosmic::app::Task;
use cosmic::cosmic_config::{self, CosmicConfigEntry};
use cosmic::iced::{Length, Subscription, window};
use cosmic::prelude::*;
use cosmic::widget::{self, about::About, menu, nav_bar, pane_grid};
use style::Palette;

mod bulk;
pub mod chrome;
mod shortcuts;
mod sidebar;
pub mod style;
#[cfg(target_os = "linux")]
mod tray;

const SIDEBAR_COLLAPSE_WIDTH: f32 = 900.0;
const SINGLE_PANE_WIDTH: f32 = 720.0;
const MIN_LIST_WIDTH: f32 = 280.0;
/// Enough for the reader's toolbar, which has the window buttons.
const MIN_READER_WIDTH: f32 = 400.0;
/// The panel's distance from the window's edges.
const MARGIN: f32 = 8.0;
const PANEL_RADIUS: f32 = 14.0;
/// The space the folders take beside the panel.
const SIDEBAR_WIDTH: f32 = 232.0;
/// The width of the message list until its divider is dragged.
const LIST_WIDTH: f32 = 384.0;
/// The height of the reader's toolbar, which the side drawer leaves free so
/// that the window buttons can always be reached.
const TOOLBAR_HEIGHT: f32 = 56.0;
/// How far the side drawer covers the strip that draws its edge.
const DRAWER_OVERLAP: f32 = 16.0;
/// How long quitting waits for the server to answer.
const QUIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

#[derive(Clone, Copy)]
enum Pane {
    Messages,
    Reader,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContextPage {
    Settings,
    Accounts,
    About,
    Shortcuts,
    /// One account's rules.
    Rules,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MenuAction {
    Open(ContextPage),
    /// Opens one account's settings page.
    AccountSettings(uuid::Uuid),
    /// Opens one account's rules.
    Rules(uuid::Uuid),
    ToggleFolders,
    Refresh,
    Sort(mailbox::SortOrder),
    Quit,
}

impl menu::Action for MenuAction {
    type Message = Message;

    fn message(&self) -> Message {
        match self {
            Self::Open(page) => Message::ToggleContextPage(*page),
            Self::AccountSettings(id) => Message::OpenAccountSettings(*id),
            Self::Rules(id) => Message::OpenRules(*id),
            Self::ToggleFolders => Message::ToggleFolders,
            Self::Refresh => Message::List(mailbox::Message::Refresh),
            Self::Sort(order) => Message::List(mailbox::Message::Sort(*order)),
            Self::Quit => Message::ExitRequested,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Message {
    Accounts(accounts::Message),
    AccountsAvailability(Result<Vec<uuid::Uuid>, accounts::Error>),
    AccountsChanged,
    Search(search::Message),
    Shortcut(shortcuts::Action),
    List(mailbox::Message),
    Reader(reader::Message),
    CloseToast(widget::ToastId),
    ResolvePermanentDelete(bool),
    /// Ctrl, Shift, Alt or Super were pressed or released.
    Modifiers(cosmic::iced::keyboard::Modifiers),
    /// An action on every checked message, from the bulk actions pane.
    Bulk(BulkAction),
    /// Dragged messages entered a folder that takes them, or left it.
    DropHover(Option<mailbox::Place>),
    /// Dragged messages were dropped on a folder.
    DropOn(mailbox::Place),
    /// A folder row was clicked: open it as the sidebar does.
    OpenFolder(nav_bar::Id),
    /// "Delete folder" was chosen: ask to confirm.
    RequestDeleteFolder(mailbox::Place),
    FolderMessageCount(mailbox::Place, Option<u32>),
    ResolveDeleteFolder(bool),
    FolderDeleted(mailbox::Place, Result<(), mailbox::remote::Error>),
    MenuSurface(cosmic::surface::Action<Message>),
    OpenAccountSettings(uuid::Uuid),
    OpenRules(uuid::Uuid),
    Rules(rules::Message),
    RowComposeLoaded {
        request: uuid::Uuid,
        action: mailbox::ComposeAction,
        mail: Box<mailbox::Mail>,
        result: Result<reader::ComposeDetails, mailbox::remote::Error>,
    },
    Composer(composer::Message),
    ResizePanes(pane_grid::ResizeEvent),
    ToggleContextPage(ContextPage),
    CloseContext,
    ExitRequested,
    /// The server took too long to answer; quit without waiting for it.
    ExitNow,
    /// The top of the main window was used as a title bar, or a window
    /// button was pressed.
    Window(WindowAction),
    ToggleFolders,
    CloseWindow,
    ComposerOpened(window::Id),
    ComposerResized(window::Id),
    ComposerMaximized(bool),
    /// A message was sent, so the Sent folder has changed.
    SyncSent,
    WindowOpened,
    WindowFocused(window::Id),
    WindowClosed(window::Id),
    CheckInbox,
    InboxChecked(mailbox::remote::InboxCheck),
    WindowCloseRequested(window::Id),
    LaunchUrl(String),
    SetLoadRemoteImages(bool),
    SetShowSenderPictures(bool),
    SetFetchSenderPhotos(bool),
    SenderPhoto(String, Option<cosmic::iced::widget::image::Handle>),
    CustomFolders(Vec<mailbox::CustomFolder>),
    SendAsInput(uuid::Uuid, String),
    SendAsSave(uuid::Uuid),
    ConfigUpdated(Config),
    #[cfg(target_os = "linux")]
    Tray(tray::Event),
    UnreadCounts(Vec<(uuid::Uuid, Vec<(mailbox::Folder, u32)>)>),
}

pub struct AppModel {
    core: cosmic::Core,
    about: About,
    context_page: ContextPage,
    config: Config,
    config_handler: Option<cosmic_config::Config>,
    config_error: bool,
    accounts: Accounts,
    mailbox: Mailbox,
    avatars: Avatars,
    reader: Reader,
    rules: Rules,
    toasts: widget::Toasts<Message>,
    row_compose_request: Option<uuid::Uuid>,
    /// Messages in Trash waiting for permanent deletion to be confirmed.
    permanent_delete: Option<Vec<mailbox::MailId>>,
    /// The folder that dragged messages are over, to highlight it.
    drop_hover: Option<mailbox::Place>,
    /// The keyboard modifiers held, so a click can extend the selection.
    modifiers: cosmic::iced::keyboard::Modifiers,
    /// A folder waiting for its deletion to be confirmed, with its number
    /// of messages once the server reports it.
    folder_delete: Option<(mailbox::Place, Option<u32>)>,
    search: Search,
    composer: Composer,
    /// Unsaved send-as text per account, and whether it failed to validate.
    send_as_inputs: std::collections::BTreeMap<uuid::Uuid, (String, bool)>,
    /// The composer's window, while it has one.
    composer_window: Option<window::Id>,
    composer_maximized: bool,
    /// Waiting for the server to answer before quitting.
    quitting: bool,
    panes: pane_grid::State<Pane>,
    divider: pane_grid::Split,
    /// The width of the message list, which stays the same as the window
    /// is resized.
    list_width: f32,
    window_width: f32,
    narrow: bool,
    compact_sidebar: bool,
    checking_inbox: bool,
    inbox_check_failed: bool,
    inbox_retry_at: tokio::time::Instant,
    /// Unread counts are being fetched.
    counting_unread: bool,
    /// Something changed while they were fetched; fetch them again after.
    unread_stale: bool,
}

pub struct Flags;

impl cosmic::app::CosmicFlags for Flags {
    type SubCommand = String;
    type Args = Vec<String>;
}

impl cosmic::Application for AppModel {
    type Executor = cosmic::executor::Default;
    type Flags = Flags;
    type Message = Message;

    const APP_ID: &'static str = crate::config::APP_ID;

    fn core(&self) -> &cosmic::Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut cosmic::Core {
        &mut self.core
    }

    fn init(mut core: cosmic::Core, _: Flags) -> (Self, Task<Message>) {
        // The app draws its own window buttons; see `chrome`.
        core.window.show_headerbar = false;
        core.window.border_padding = Some(0);
        let (mut panes, list) = pane_grid::State::new(Pane::Messages);
        let (_, divider) = panes
            .split(pane_grid::Axis::Vertical, list, Pane::Reader)
            .expect("the message list pane exists");

        let config_handler = cosmic_config::Config::new(Self::APP_ID, Config::VERSION).ok();
        let (config, config_error) = match config_handler.as_ref().map(Config::get_entry) {
            Some(Ok(config)) => (config, false),
            Some(Err((_, config))) => (config, true),
            None => (Config::default(), true),
        };

        let mut composer = Composer::default();
        composer.set_send_as(config.send_as.clone());

        let mut app = Self {
            core,
            about: About::default()
                .name(fl!("app-title"))
                .comments(fl!("about-description"))
                .author("KirkDiamond")
                .icon(widget::icon::from_svg_bytes(include_bytes!(
                    "../resources/icons/hicolor/scalable/apps/icon.svg"
                )))
                .version(env!("CARGO_PKG_VERSION"))
                .license(env!("CARGO_PKG_LICENSE"))
                .license_url("https://www.gnu.org/licenses/gpl-3.0.html")
                .links([
                    (fl!("repository"), env!("CARGO_PKG_REPOSITORY")),
                    (
                        fl!("about-releases"),
                        concat!(env!("CARGO_PKG_REPOSITORY"), "/releases"),
                    ),
                    (
                        fl!("about-report-issue"),
                        concat!(env!("CARGO_PKG_REPOSITORY"), "/issues"),
                    ),
                    (
                        fl!("about-developer", name = "KirkDiamond"),
                        "https://github.com/KirkDiamond",
                    ),
                ]),
            context_page: ContextPage::Settings,
            config,
            config_handler,
            config_error,
            accounts: Accounts::new(),
            mailbox: Mailbox::new(),
            avatars: Avatars::default(),
            reader: Reader::new(),
            rules: Rules::default(),
            toasts: widget::Toasts::new(Message::CloseToast),
            row_compose_request: None,
            permanent_delete: None,
            modifiers: cosmic::iced::keyboard::Modifiers::empty(),
            drop_hover: None,
            folder_delete: None,
            search: Search::new(),
            composer,
            send_as_inputs: Default::default(),
            composer_window: None,
            composer_maximized: false,
            quitting: false,
            panes,
            divider,
            list_width: LIST_WIDTH,
            window_width: 1400.0,
            narrow: false,
            compact_sidebar: false,
            checking_inbox: false,
            inbox_check_failed: false,
            inbox_retry_at: tokio::time::Instant::now(),
            counting_unread: false,
            unread_stale: false,
        };
        app.fit_panes();
        app.mailbox.set_rules(app.config.rules.clone());
        let open = app.open_window();
        let load = app.reload_mail();
        // Load the saved accounts themselves, not only which ones are
        // enabled: without the list, startup showed no accounts until the
        // manager next reported a change.
        let discover = app.update(Message::Accounts(accounts::Message::Discover));
        let availability = Task::perform(accounts::enabled_ids(), |result| {
            Message::AccountsAvailability(result).into()
        });
        (app, Task::batch([open, load, discover, availability]))
    }

    fn nav_model(&self) -> Option<&nav_bar::Model> {
        Some(self.mailbox.nav_model())
    }

    fn nav_bar(&self) -> Option<Element<'_, cosmic::Action<Message>>> {
        if !self.core.nav_bar_active() {
            return None;
        }
        Some(self.sidebar())
    }

    fn on_nav_select(&mut self, id: nav_bar::Id) -> Task<Message> {
        if !self.mailbox.select_folder(id) {
            return Task::none();
        }
        self.search.clear();
        self.reload_mail()
    }

    fn on_window_resize(&mut self, id: window::Id, width: f32, _: f32) {
        if !self.core.main_window_is(id) {
            return;
        }
        let compact = width < SIDEBAR_COLLAPSE_WIDTH;
        if compact != self.compact_sidebar {
            self.core.nav_bar_set_toggled(!compact);
            self.compact_sidebar = compact;
        }
        self.narrow = width < SINGLE_PANE_WIDTH;
        self.window_width = width;
        self.fit_panes();
    }

    fn subscription(&self) -> Subscription<Message> {
        let photos = self
            .sender_photos()
            .map_or_else(Subscription::none, |avatars| {
                avatars
                    .subscription(self.mailbox.visible_sender_addresses(
                        self.search.query(),
                        self.composer.draft_count(self.mailbox.account()),
                    ))
                    .map(|(address, photo)| Message::SenderPhoto(address, photo))
            });
        Subscription::batch([
            photos,
            accounts::changes().map(|()| Message::AccountsChanged),
            self.composer
                .subscription(self.composer_window)
                .map(Message::Composer),
            cosmic::iced::time::every(std::time::Duration::from_secs(60))
                .map(|_| Message::CheckInbox),
            cosmic::iced::window::close_requests().map(Message::WindowCloseRequested),
            cosmic::iced::window::resize_events().map(|(id, _)| Message::ComposerResized(id)),
            cosmic::iced::event::listen_with(|event, _, id| {
                matches!(event, cosmic::iced::Event::Window(window::Event::Focused))
                    .then_some(Message::WindowFocused(id))
            }),
            cosmic::iced::event::listen_with(|event, _, _| match event {
                cosmic::iced::Event::Keyboard(cosmic::iced::keyboard::Event::ModifiersChanged(
                    modifiers,
                )) => Some(Message::Modifiers(modifiers)),
                _ => None,
            }),
            self.reader.subscription().map(Message::Reader),
            #[cfg(target_os = "linux")]
            tray::subscription().map(Message::Tray),
            shortcuts::subscription(
                self.core.main_window_id(),
                if self.core.window.show_context
                    && self.context_page == ContextPage::Accounts
                    && self.accounts.is_editing()
                    || self.is_editing_rule()
                {
                    shortcuts::Scope::Account
                } else {
                    shortcuts::Scope::Mail
                },
            )
            .map(Message::Shortcut),
            // Without this check it would listen to no window in particular.
            if self.composer_window.is_some() {
                shortcuts::subscription(self.composer_window, shortcuts::Scope::Composer)
                    .map(Message::Shortcut)
            } else {
                Subscription::none()
            },
            self.watch_config(Self::APP_ID)
                .map(|update| Message::ConfigUpdated(update.config)),
        ])
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Accounts(accounts::Message::Notify(message)) => {
                return self.mail_action_error(message);
            }
            Message::Accounts(message) => {
                let add = matches!(
                    &message,
                    accounts::Message::AddOnlineOpen
                        | accounts::Message::AddCustomImapSmtp
                        | accounts::Message::AddProvider(_)
                        | accounts::Message::Reconnect(_)
                );
                let reload = matches!(
                    &message,
                    accounts::Message::CustomImapSmtpAdded(Ok(_))
                        | accounts::Message::AuthCompleted(Ok(_))
                        | accounts::Message::RemovedOnline(Ok(()))
                        | accounts::Message::ToggleFinished(Ok(_))
                );
                let before = self.accounts.usable_ids();
                let update = self
                    .accounts
                    .update(message)
                    .map(|message| Message::Accounts(message).into());
                if add {
                    self.context_page = ContextPage::Accounts;
                    self.set_show_context(true);
                    return update;
                }
                // Discovering the saved accounts can change which accounts
                // are usable; load their mail and folders as soon as it does.
                let changed = self.accounts.usable_ids() != before;
                return if reload {
                    Task::batch([update, self.reload_mail()])
                } else if changed {
                    Task::batch([update, self.reload_mail(), self.discover_folders()])
                } else {
                    update
                };
            }
            Message::AccountsChanged => {
                return Task::batch([
                    Task::perform(accounts::enabled_ids(), |result| {
                        Message::AccountsAvailability(result).into()
                    }),
                    self.update(Message::Accounts(accounts::Message::Discover)),
                ]);
            }
            Message::AccountsAvailability(result) => {
                let before: std::collections::HashSet<_> =
                    self.accounts.usable_ids().into_iter().collect();
                if let Ok(ids) = result {
                    self.accounts.set_usable_online(ids);
                }
                let after: std::collections::HashSet<_> =
                    self.accounts.usable_ids().into_iter().collect();
                return if before == after {
                    Task::none()
                } else {
                    Task::batch([
                        self.reload_mail(),
                        self.discover_folders(),
                        self.refresh_unread(),
                    ])
                };
            }
            Message::Search(message) => return self.update_search(message),
            Message::Shortcut(action) => return self.update_shortcut(action),
            Message::List(message) => return self.update_list(message),
            Message::Reader(message) => return self.update_reader(message),
            Message::RowComposeLoaded {
                request,
                action,
                mail,
                result,
            } => {
                if self.row_compose_request != Some(request) || self.core.main_window_id().is_none()
                {
                    return Task::none();
                }
                self.row_compose_request = None;
                let details = match result {
                    Ok(details) => details,
                    Err(error) => return self.mail_action_error(error.text()),
                };
                let task = match action {
                    mailbox::ComposeAction::Reply => {
                        let address = details.reply_address.as_deref().unwrap_or(&mail.address);
                        if address.is_empty() {
                            return self.mail_action_error(fl!("mail-no-reply-address"));
                        }
                        self.composer.reply(
                            &mail,
                            address,
                            details.message_id.as_deref(),
                            &details.text,
                            &details.addressed_to,
                        )
                    }
                    mailbox::ComposeAction::Forward => {
                        self.composer
                            .forward(&mail, &details.text, &details.addressed_to)
                    }
                };
                return self.show_composer(task);
            }
            Message::ResolvePermanentDelete(confirmed) => {
                if let Some(ids) = self.permanent_delete.take()
                    && confirmed
                    && self.mailbox.folder() == mailbox::Folder::Trash
                {
                    self.mailbox.clear_checked();
                    return self.change_all(&ids, mailbox::Change::DeletePermanently);
                }
            }
            Message::Modifiers(modifiers) => self.modifiers = modifiers,
            Message::Bulk(action) => return self.bulk(action),
            Message::DropHover(place) => self.drop_hover = place,
            Message::DropOn(place) => {
                self.drop_hover = None;
                let ids = self.mailbox.end_drag();
                if ids.is_empty() || !self.mailbox.accepts_drop(place) {
                    return Task::none();
                }
                if ids.len() > 1 {
                    self.mailbox.clear_checked();
                }
                return self.change_mail(&ids, mailbox::Change::Move(place.folder));
            }
            Message::OpenFolder(id) => {
                return Task::done(cosmic::Action::Cosmic(cosmic::app::Action::NavBar(id)));
            }
            Message::RequestDeleteFolder(place) => {
                let Some(account) = self.usable_account(place.account) else {
                    return Task::none();
                };
                self.folder_delete = Some((place, None));
                return Task::perform(
                    mailbox::remote::folder_message_count(account, place.folder),
                    move |count| Message::FolderMessageCount(place, count).into(),
                );
            }
            Message::FolderMessageCount(place, count) => {
                if let Some((pending, known)) = &mut self.folder_delete
                    && *pending == place
                {
                    *known = count;
                }
            }
            Message::ResolveDeleteFolder(confirmed) => {
                let Some((place, _)) = self.folder_delete.take() else {
                    return Task::none();
                };
                let Some(account) = self.usable_account(place.account).filter(|_| confirmed) else {
                    return Task::none();
                };
                return Task::perform(
                    mailbox::remote::delete_folder(account, place.folder),
                    move |result| Message::FolderDeleted(place, result).into(),
                );
            }
            Message::FolderDeleted(place, result) => {
                if let Err(error) = result {
                    return self
                        .mail_action_error(fl!("folder-delete-failed", error = error.text()));
                }
                // Leave the deleted folder for its account's Inbox, rather
                // than the first account's, before the folder list changes.
                let was_open = self.mailbox.account() == Some(place.account)
                    && self.mailbox.folder() == place.folder;
                let reopen = if was_open && self.mailbox.open_inbox(place.account) {
                    self.search.clear();
                    self.reload_mail()
                } else {
                    Task::none()
                };
                return Task::batch([reopen, self.discover_folders(), self.refresh_unread()]);
            }
            Message::CloseToast(id) => self.toasts.remove(id),
            Message::MenuSurface(action) => return cosmic::surface::surface_task(action),
            Message::Composer(composer::Message::Window(action)) => {
                return match (self.composer_window, action) {
                    (Some(_), WindowAction::Close) => {
                        self.update(Message::Composer(composer::Message::Close))
                    }
                    (Some(id), action) => self.window_action(id, action),
                    (None, _) => Task::none(),
                };
            }
            Message::Composer(message) => {
                let opens = matches!(
                    message,
                    composer::Message::Open | composer::Message::OpenDraft(_)
                );
                if opens {
                    self.row_compose_request = None;
                }
                // A new message is sent from the account open in the sidebar.
                let message = match message {
                    composer::Message::Open => composer::Message::OpenFrom(self.mailbox.account()),
                    message => message,
                };
                let sent = matches!(message, composer::Message::Sent(_, Ok(())));
                let task = self
                    .composer
                    .update(message, &self.accounts.usable().unwrap_or_default());
                if opens {
                    return self.show_composer(task);
                }
                let task = task.map(|message| Message::Composer(message).into());
                // Servers save a copy in Sent shortly after sending.
                let sync = if sent {
                    Task::perform(
                        tokio::time::sleep(std::time::Duration::from_secs(3)),
                        |()| Message::SyncSent.into(),
                    )
                } else {
                    Task::none()
                };
                return Task::batch([task, sync, self.close_composer_window()]);
            }
            Message::ComposerOpened(id) => {
                let title = self.set_window_title(fl!("new-message"), id);
                return Task::batch([title, self.focus_composer()]);
            }
            Message::ComposerResized(id) => {
                if self.composer_window == Some(id) {
                    return window::is_maximized(id)
                        .map(|maximized| Message::ComposerMaximized(maximized).into());
                }
            }
            Message::ComposerMaximized(maximized) => self.composer_maximized = maximized,
            Message::SyncSent => return self.sync_sent(),
            Message::Window(WindowAction::Close) => return self.update(Message::CloseWindow),
            Message::Window(action) => {
                if let Some(id) = self.core.main_window_id() {
                    return self.window_action(id, action);
                }
            }
            Message::ToggleFolders => {
                if self.core.is_condensed() {
                    self.core.nav_bar_toggle_condensed();
                } else {
                    self.core.nav_bar_toggle();
                }
                self.fit_panes();
            }
            Message::ResizePanes(event) => {
                self.list_width = event.ratio * self.panel_width();
                self.fit_panes();
            }
            Message::ToggleContextPage(page) => {
                let show = self.context_page != page || !self.core.window.show_context;
                self.context_page = page;
                self.set_show_context(show);
                if show && page == ContextPage::Accounts {
                    // The app menu opens the list of accounts, not the page
                    // of whichever account was open last.
                    let _ = self.accounts.update(accounts::Message::CloseAccount);
                    return self.update(Message::Accounts(accounts::Message::Discover));
                }
            }
            Message::OpenAccountSettings(id) => {
                self.context_page = ContextPage::Accounts;
                self.set_show_context(true);
                return Task::batch([
                    self.update(Message::Accounts(accounts::Message::OpenAccount(id))),
                    self.update(Message::Accounts(accounts::Message::Discover)),
                ]);
            }
            Message::OpenRules(id) => {
                self.rules.open(id);
                self.context_page = ContextPage::Rules;
                self.set_show_context(true);
            }
            Message::Rules(message) => return self.update_rules(message),
            Message::WindowFocused(id) => {
                if self.core.main_window_is(id)
                    && self.core.window.show_context
                    && self.context_page == ContextPage::Accounts
                {
                    return self.update(Message::Accounts(accounts::Message::Discover));
                }
            }
            Message::CloseContext => self.set_show_context(false),
            Message::WindowCloseRequested(id) => {
                if self.core.main_window_is(id) {
                    return self.update(Message::CloseWindow);
                }
                if self.composer_window == Some(id) {
                    return self.update(Message::Composer(composer::Message::Close));
                }
            }
            Message::CloseWindow => {
                // The composer has a window of its own, which stays open.
                if let Some(id) = self.core.main_window_id() {
                    return Task::batch([self.release_moves(), window::close(id)]);
                }
            }
            Message::WindowClosed(id) => {
                if self.composer_window == Some(id) {
                    self.composer_window = None;
                    return self.update(Message::Composer(composer::Message::Close));
                }
                if self.core.main_window_is(id) {
                    self.core.set_main_window_id(None);
                    self.reader.release_window();
                    self.permanent_delete = None;
                    self.folder_delete = None;
                    self.rules.close_dialog();
                    self.row_compose_request = None;
                    self.mailbox.cancel_sync();
                    if self.quitting {
                        return Task::none();
                    }
                    return self.check_inbox();
                }
            }
            Message::WindowOpened => {
                let Some(id) = self.core.main_window_id() else {
                    return Task::none();
                };
                let title = self.set_window_title(fl!("app-title"), id);
                let refresh = self
                    .mailbox
                    .refresh(&self.accounts)
                    .map(|message| Message::List(message).into());
                return Task::batch([title, refresh, self.load_body(), self.sync_sent()]);
            }
            Message::CheckInbox => {
                return Task::batch([
                    self.check_inbox(),
                    self.refresh_unread(),
                    Task::perform(accounts::enabled_ids(), |result| {
                        Message::AccountsAvailability(result).into()
                    }),
                ]);
            }
            Message::UnreadCounts(counts) => {
                self.counting_unread = false;
                self.mailbox.set_unread(counts);
                if std::mem::take(&mut self.unread_stale) {
                    return self.refresh_unread();
                }
            }
            Message::InboxChecked(check) => {
                self.checking_inbox = false;
                self.inbox_check_failed = !check.succeeded;
                if !check.succeeded {
                    self.inbox_retry_at =
                        tokio::time::Instant::now() + std::time::Duration::from_secs(120);
                }
                if check.sorted {
                    return self.refresh_unread();
                }
            }
            #[cfg(target_os = "linux")]
            Message::Tray(tray::Event::Open) => return self.open_window(),
            #[cfg(target_os = "linux")]
            Message::Tray(tray::Event::Quit) => return self.update(Message::ExitRequested),
            Message::ExitRequested => {
                if !self.composer.prepare_to_exit() {
                    return Task::none();
                }
                self.mailbox.cancel_sync();
                let release = self.release_moves();
                if !self.mailbox.has_pending_changes() {
                    return cosmic::iced::exit();
                }
                // Finish in the background what the server still has to be
                // told, but not forever.
                self.quitting = true;
                let windows = [self.core.main_window_id(), self.composer_window.take()];
                let close = windows.into_iter().flatten().map(window::close);
                return Task::batch(close.chain([
                    release,
                    Task::perform(tokio::time::sleep(QUIT_TIMEOUT), |()| {
                        Message::ExitNow.into()
                    }),
                ]));
            }
            Message::ExitNow => {
                eprintln!("mail: quit before the server confirmed every change");
                return cosmic::iced::exit();
            }
            Message::LaunchUrl(url) => {
                let _ = open::that_detached(url);
            }
            Message::SetLoadRemoteImages(_)
            | Message::SetShowSenderPictures(_)
            | Message::SetFetchSenderPhotos(_) => {
                let Some(handler) = &self.config_handler else {
                    return Task::none();
                };
                let mut config = self.config.clone();
                let result = match message {
                    Message::SetLoadRemoteImages(enabled) => {
                        config.set_load_remote_images(handler, enabled)
                    }
                    Message::SetShowSenderPictures(enabled) => {
                        config.set_show_recipient_pictures(handler, enabled)
                    }
                    Message::SetFetchSenderPhotos(enabled) => {
                        config.set_fetch_sender_photos(handler, enabled)
                    }
                    _ => unreachable!(),
                };
                self.config_error = result.is_err();
                if !self.config_error {
                    self.apply_config(config);
                }
            }
            Message::CustomFolders(mut folders) => {
                // Drop folders of accounts removed while they were listed.
                let usable = self.accounts.usable_vec();
                folders.retain(|folder| usable.iter().any(|a| a.id == folder.account));
                let accounts_changed = self.mailbox.set_accounts(&usable);
                let reload = if self.mailbox.set_custom_folders(folders) || accounts_changed {
                    self.reload_mail()
                } else {
                    Task::none()
                };
                return Task::batch([reload, self.refresh_unread()]);
            }
            Message::SendAsInput(account, text) => {
                self.send_as_inputs.insert(account, (text, false));
            }
            Message::SendAsSave(account) => {
                let Some(handler) = &self.config_handler else {
                    return Task::none();
                };
                let Some((text, invalid)) = self.send_as_inputs.get_mut(&account) else {
                    return Task::none();
                };
                let Some(addresses) = parse_send_as(text) else {
                    *invalid = true;
                    return Task::none();
                };
                let mut send_as = self.config.send_as.clone();
                if addresses.is_empty() {
                    send_as.remove(&account);
                } else {
                    send_as.insert(account, addresses);
                }
                let mut config = self.config.clone();
                self.config_error = config.set_send_as(handler, send_as).is_err();
                if !self.config_error {
                    self.send_as_inputs.remove(&account);
                    self.apply_config(config);
                }
            }
            Message::ConfigUpdated(config) => self.apply_config(config),
            Message::SenderPhoto(address, photo) => {
                if self.sender_photos().is_some() {
                    self.avatars.save(address, photo);
                }
            }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let reader = || {
            if self.mailbox.has_multiple_checked() {
                self.bulk_pane()
            } else {
                self.reader.view(self.shown()).map(Message::Reader)
            }
        };
        let content: Element<_> = if self.narrow {
            if self.reader.is_open() || self.mailbox.has_multiple_checked() {
                reader()
            } else {
                self.list_pane()
            }
        } else {
            pane_grid::PaneGrid::new(&self.panes, |_, pane, _| {
                pane_grid::Content::new(match pane {
                    Pane::Messages => self.list_pane(),
                    Pane::Reader => widget::row::with_capacity(2)
                        .push(
                            widget::container(widget::space::vertical())
                                .width(1)
                                .height(Length::Fill)
                                .class(style::surface(|_| [0.0; 4], |palette| palette.line)),
                        )
                        .push(reader())
                        .into(),
                })
            })
            .width(Length::Fill)
            .height(Length::Fill)
            .spacing(0)
            .min_size(MIN_LIST_WIDTH)
            .on_resize(8, Message::ResizePanes)
            .into()
        };
        let mut panel = cosmic::iced::widget::Stack::new().push(content);
        if let Some(drawer) = self.side_drawer() {
            panel = panel.push(
                widget::column::with_capacity(2)
                    .push(widget::space::vertical().height(TOOLBAR_HEIGHT))
                    .push(drawer),
            );
        }
        let panel = widget::container(panel)
            .width(Length::Fill)
            .height(Length::Fill)
            .class(style::surface(
                |theme| [style::corner(theme, PANEL_RADIUS); 4],
                |palette| palette.panel,
            ));
        let left = if self.core.nav_bar_active() {
            0.0
        } else {
            MARGIN
        };
        let content = widget::container(panel).padding([MARGIN, MARGIN, MARGIN, left]);

        if self.core.window.show_context {
            content.into()
        } else {
            widget::toaster(&self.toasts, content).into()
        }
    }

    fn view_window(&self, id: window::Id) -> Element<'_, Message> {
        if self.composer_window != Some(id) {
            return widget::space::horizontal().into();
        }
        let accounts = self.accounts.usable().unwrap_or_default();
        let maximized = self.composer_maximized;
        let content = self
            .composer
            .view(&accounts, maximized, self.sender_photos())
            .map(Message::Composer);
        widget::container(content)
            .width(Length::Fill)
            .height(Length::Fill)
            .class(cosmic::theme::Container::custom(move |theme| {
                let palette = Palette::of(theme);
                // See-through if the desktop is set to frosted windows.
                let background: cosmic::iced::Color =
                    theme.cosmic().background(theme.transparent).base.into();
                // The same corners as libcosmic gives the main window.
                let radius = theme.cosmic().radius_s();
                let radius = if maximized {
                    [0.0; 4]
                } else {
                    radius.map(|radius| if radius < 4.0 { radius } else { radius + 4.0 })
                };
                cosmic::iced::widget::container::Style {
                    background: Some(background.into()),
                    text_color: Some(palette.ink),
                    icon_color: Some(palette.ink),
                    border: cosmic::iced::Border {
                        color: theme.cosmic().bg_divider().into(),
                        width: if maximized { 0.0 } else { 1.0 },
                        radius: radius.into(),
                    },
                    ..Default::default()
                }
            }))
            .into()
    }

    fn on_app_exit(&mut self) -> Option<Message> {
        Some(Message::CloseWindow)
    }

    fn on_close_requested(&self, id: window::Id) -> Option<Message> {
        (self.core.main_window_is(id) || self.composer_window == Some(id))
            .then_some(Message::WindowClosed(id))
    }

    #[cfg(target_os = "linux")]
    fn dbus_activation(&mut self, message: cosmic::dbus_activation::Message) -> Task<Message> {
        if let cosmic::dbus_activation::Details::ActivateAction { action, .. } = message.msg
            && action == "quit"
        {
            return self.update(Message::ExitRequested);
        }
        self.open_window()
    }

    fn on_escape(&mut self) -> Task<Message> {
        if self.composer_window.is_some() && self.core.focused_window() == self.composer_window {
            return self.update(Message::Composer(if self.composer.confirms_discard() {
                composer::Message::ConfirmDiscard(false)
            } else {
                composer::Message::Close
            }));
        }
        if self.permanent_delete.take().is_some()
            || self.folder_delete.take().is_some()
            || self.rules.close_dialog()
        {
            return Task::none();
        }
        if self.is_editing_rule() {
            return self.update_rules(rules::Message::CloseEditor);
        }
        if self.core.window.show_context
            && self.context_page == ContextPage::Accounts
            && self.accounts.is_editing()
        {
            return self.update(Message::Accounts(accounts::Message::CancelCustomForm));
        }
        if self.core.window.show_context
            && self.context_page == ContextPage::Accounts
            && self.accounts.is_adding_online()
        {
            return self.update(Message::Accounts(accounts::Message::AddOnlineClose));
        }
        if self.core.window.show_context {
            self.set_show_context(false);
            return Task::none();
        }
        if self.search.is_open() {
            self.search.clear();
            return self.refresh_list();
        }
        if self.mailbox.clear_checked() {
            return Task::none();
        }
        self.update_reader(reader::Message::BackToList)
    }

    fn dialog(&self) -> Option<Element<'_, Message>> {
        if self.permanent_delete.is_some() {
            return Some(
                widget::dialog()
                    .title(fl!("mail-delete-permanently"))
                    .control(widget::text::body(match self.permanent_delete.as_deref() {
                        Some([_]) | None => fl!("mail-delete-permanently-confirm"),
                        Some(ids) => fl!("mail-delete-permanently-confirm-many", count = ids.len()),
                    }))
                    .secondary_action(
                        widget::button::standard(fl!("compose-cancel"))
                            .on_press(Message::ResolvePermanentDelete(false)),
                    )
                    .primary_action(
                        widget::button::destructive(fl!("mail-delete-permanently"))
                            .on_press(Message::ResolvePermanentDelete(true)),
                    )
                    .into(),
            );
        }
        if let Some((place, count)) = &self.folder_delete {
            let name = place.folder.label();
            let body = match count {
                Some(count) => fl!("folder-delete-confirm", name = name, count = count),
                None => fl!("folder-delete-confirm-unknown", name = name),
            };
            return Some(
                widget::dialog()
                    .title(fl!("folder-delete-title"))
                    .control(widget::text::body(body))
                    .secondary_action(
                        widget::button::standard(fl!("compose-cancel"))
                            .on_press(Message::ResolveDeleteFolder(false)),
                    )
                    .primary_action(
                        widget::button::destructive(fl!("folder-delete"))
                            .on_press(Message::ResolveDeleteFolder(true)),
                    )
                    .into(),
            );
        }
        self.rules
            .dialog(self.account_rules())
            .map(|dialog| dialog.map(Message::Rules))
    }
}

impl AppModel {
    /// The settings, accounts and other pages that slide over the panel.
    fn side_drawer(&self) -> Option<Element<'_, Message>> {
        if !self.core.window.show_context {
            return None;
        }
        let (title, content) = match self.context_page {
            ContextPage::Settings => (fl!("settings"), self.settings()),
            ContextPage::Accounts => (fl!("accounts"), self.accounts_page()),
            ContextPage::Rules => (fl!("rules"), self.rules_page()),
            ContextPage::Shortcuts => (fl!("keyboard-shortcuts"), shortcuts::view()),
            ContextPage::About => (
                fl!("about"),
                widget::about(&self.about, |url| Message::LaunchUrl(url.to_owned())),
            ),
        };
        let width = (self.panel_width() - 136.0).clamp(344.0, 480.0);
        let drawer = widget::context_drawer(
            Some(title.into()),
            None,
            None,
            None,
            Message::CloseContext,
            widget::container(widget::space::horizontal())
                .width(Length::Fill)
                .height(Length::Fill),
            widget::toaster(&self.toasts, content),
            width,
        );
        // The drawer has the panel's colour, so a line marks its edge. The line's strip carries on
        // under the drawer, or rounding could leave a gap between them that shows the message.
        let edge = widget::row::with_capacity(3)
            .push(widget::space::horizontal())
            .push(
                widget::container(
                    widget::container(widget::space::vertical())
                        .width(1)
                        .height(Length::Fill)
                        .class(style::surface(|_| [0.0; 4], |palette| palette.line)),
                )
                .width(1.0 + DRAWER_OVERLAP)
                .height(Length::Fill)
                .class(style::surface(|_| [0.0; 4], |palette| palette.panel)),
            )
            .push(widget::space::horizontal().width(width - DRAWER_OVERLAP));
        Some(
            cosmic::iced::widget::Stack::new()
                .push(edge)
                .push(drawer)
                .into(),
        )
    }

    /// The width of the panel with the list and the reader.
    fn panel_width(&self) -> f32 {
        let left = if self.core.nav_bar_active() {
            SIDEBAR_WIDTH
        } else {
            MARGIN
        };
        (self.window_width - left - MARGIN).max(1.0)
    }

    /// Keeps the list as wide as it was when the panel's width changes.
    fn fit_panes(&mut self) {
        let panel = self.panel_width();
        let most = (panel - MIN_READER_WIDTH).max(MIN_LIST_WIDTH);
        let width = self.list_width.clamp(MIN_LIST_WIDTH, most);
        self.panes
            .resize(self.divider, (width / panel).clamp(0.1, 0.9));
    }

    fn window_action(&self, id: window::Id, action: WindowAction) -> Task<Message> {
        match action {
            WindowAction::Drag => self.core.drag(Some(id)),
            WindowAction::Maximize => self.core.toggle_maximize(Some(id)),
            WindowAction::Minimize => self.core.minimize(Some(id)),
            WindowAction::Close => window::close(id),
            WindowAction::Menu => window::show_system_menu(id),
        }
    }

    /// The reader's own addresses: every account's, and their aliases.
    fn own_addresses(&self) -> Vec<String> {
        let aliases = self.config.send_as.values().flatten().cloned();
        let accounts = self.accounts.usable_vec().into_iter();
        accounts
            .map(|account| account.email)
            .chain(aliases)
            .collect()
    }

    fn shown(&self) -> reader::Shown<'_> {
        reader::Shown {
            conversation: self.mailbox.conversation(),
            current: self.mailbox.current(),
            folder: self.mailbox.folder(),
            own: self.own_addresses(),
            narrow: self.narrow,
            maximized: self.core.window.is_maximized,
            pictures: self.config.show_recipient_pictures,
            photos: self.sender_photos(),
        }
    }

    /// Runs a task that starts a message, and shows the composer's window.
    fn show_composer(&mut self, task: cosmic::Task<composer::Message>) -> Task<Message> {
        let task = task.map(|message| Message::Composer(message).into());
        if !self.composer.is_open() {
            return task;
        }
        if let Some(id) = self.composer_window {
            return Task::batch([task, window::gain_focus(id), self.focus_composer()]);
        }
        let (id, open) = window::open(window::Settings {
            size: cosmic::iced::Size::new(760.0, 600.0),
            min_size: Some(cosmic::iced::Size::new(420.0, 380.0)),
            ..window_settings()
        });
        self.composer_window = Some(id);
        self.composer_maximized = false;
        Task::batch([task, open.map(|id| Message::ComposerOpened(id).into())])
    }

    fn focus_composer(&self) -> Task<Message> {
        self.composer
            .focus()
            .map(|message| Message::Composer(message).into())
    }

    /// Closes the composer's window once its message is sent or put away.
    fn close_composer_window(&mut self) -> Task<Message> {
        if self.composer.is_open() {
            return Task::none();
        }
        self.composer_window
            .take()
            .map_or_else(Task::none, window::close)
    }

    /// Tells the server about a move that could still be undone.
    fn release_moves(&mut self) -> Task<Message> {
        self.mailbox
            .release_now(&self.accounts)
            .map(|message| Message::List(message).into())
    }

    fn sync_sent(&self) -> Task<Message> {
        self.mailbox
            .sync_sent(&self.accounts)
            .map(|message| Message::List(message).into())
    }

    fn sender_photos(&self) -> Option<&Avatars> {
        (self.core.main_window_id().is_some()
            && self.config.show_recipient_pictures
            && self.config.fetch_sender_photos)
            .then_some(&self.avatars)
    }

    fn settings(&self) -> Element<'_, Message> {
        let mut preferences = widget::settings::section().title(fl!("mail-display")).add(
            widget::settings::item::builder(fl!("mail-show-remote-images")).control(
                widget::toggler(self.config.load_remote_images).on_toggle_maybe(
                    self.config_handler
                        .as_ref()
                        .map(|_| Message::SetLoadRemoteImages),
                ),
            ),
        );
        preferences = preferences.add(
            widget::settings::item::builder(fl!("show-sender-pictures")).control(
                widget::toggler(self.config.show_recipient_pictures).on_toggle_maybe(
                    self.config_handler
                        .as_ref()
                        .map(|_| Message::SetShowSenderPictures),
                ),
            ),
        );
        preferences = preferences
            .add(
                widget::settings::item::builder(fl!("fetch-sender-photos")).control(
                    widget::toggler(self.config.fetch_sender_photos).on_toggle_maybe(
                        self.config_handler
                            .as_ref()
                            .map(|_| Message::SetFetchSenderPhotos),
                    ),
                ),
            )
            .add(widget::text::caption(fl!(
                "fetch-sender-photos-description"
            )));
        if self.config_error {
            preferences = preferences.add(widget::text::body(fl!("settings-error")));
        }

        let accounts = widget::settings::section().title(fl!("accounts")).add(
            widget::settings::item::builder(fl!("manage-accounts"))
                .description(fl!("accounts-add-description"))
                .control(
                    widget::button::standard(fl!("open"))
                        .on_press(Message::ToggleContextPage(ContextPage::Accounts)),
                ),
        );

        widget::column::with_capacity(2)
            .spacing(cosmic::theme::spacing().space_m)
            .push(preferences)
            .push(accounts)
            .into()
    }

    /// The accounts drawer: the account list, one account's page, or the
    /// library's panel for adding an account or finishing a sign-in.
    fn accounts_page(&self) -> Element<'_, Message> {
        match accounts::page(&self.accounts) {
            accounts::Page::Library => accounts::view(&self.accounts).map(Message::Accounts),
            accounts::Page::Overview => accounts::overview(&self.accounts).map(Message::Accounts),
            accounts::Page::Account(id) => widget::column::with_capacity(4)
                .spacing(cosmic::theme::spacing().space_m)
                .push(accounts::account_header(&self.accounts, id).map(Message::Accounts))
                .push(self.send_as_section(id))
                .push(accounts::account_connection(&self.accounts, id).map(Message::Accounts))
                .push(accounts::account_remove(&self.accounts, id).map(Message::Accounts))
                .into(),
        }
    }

    /// The saved rules of the account whose Rules page is open.
    fn account_rules(&self) -> &[rules::Rule] {
        self.rules
            .account()
            .and_then(|account| self.config.rules.get(&account))
            .map_or(&[], Vec::as_slice)
    }

    fn is_editing_rule(&self) -> bool {
        self.core.window.show_context
            && self.context_page == ContextPage::Rules
            && self.rules.is_editing()
    }

    fn rules_page(&self) -> Element<'_, Message> {
        let account = self.rules.account();
        let folders: Vec<_> = account.map_or_else(Vec::new, |account| {
            self.mailbox.account_folders(account).collect()
        });
        let email = account
            .and_then(|id| {
                let accounts = self.accounts.usable().unwrap_or_default();
                accounts.iter().find(|account| account.id == id)
            })
            .map_or("", |account| account.email.as_str());
        self.rules
            .view(
                email,
                self.account_rules(),
                &folders,
                self.config_handler.is_some(),
            )
            .map(Message::Rules)
    }

    fn update_rules(&mut self, message: rules::Message) -> Task<Message> {
        use rules::Effect;

        let saved = self.account_rules().to_vec();
        match self.rules.update(message, &saved) {
            Effect::None => Task::none(),
            Effect::Save(account, rules) => {
                let mut all = self.config.rules.clone();
                if rules.is_empty() {
                    all.remove(&account);
                } else {
                    all.insert(account, rules);
                }
                let mut config = self.config.clone();
                let stored = self
                    .config_handler
                    .as_ref()
                    .is_some_and(|handler| config.set_rules(handler, all).is_ok());
                self.config_error = !stored;
                if !stored {
                    // The editor stays open, so nothing typed is lost.
                    return self.mail_action_error(fl!("settings-error"));
                }
                self.apply_config(config);
                self.rules.open(account);
                Task::none()
            }
            Effect::Find(id) => {
                let Some(account) = self.usable_account(id) else {
                    return self.update_rules(rules::Message::Found(
                        id,
                        Err(mailbox::remote::Error::MessageUnavailable),
                    ));
                };
                Task::perform(
                    mailbox::remote::find_matches(account, saved),
                    move |result| Message::Rules(rules::Message::Found(id, result)).into(),
                )
            }
            Effect::Apply(id, matches) => {
                let Some(account) = self.usable_account(id) else {
                    return self.update_rules(rules::Message::Ran(Err(
                        mailbox::remote::Error::MessageUnavailable,
                    )));
                };
                Task::perform(mailbox::remote::apply_matches(account, matches), |result| {
                    Message::Rules(rules::Message::Ran(result)).into()
                })
            }
            Effect::NoMatches => self.mail_action_error(fl!("rules-run-none")),
            Effect::Finished(left) => {
                let toast = if left > 0 {
                    self.mail_action_error(fl!("rules-run-left", count = left))
                } else {
                    Task::none()
                };
                let refresh = self
                    .mailbox
                    .refresh_after_change(&self.accounts)
                    .map(|message| Message::List(message).into());
                Task::batch([toast, refresh, self.refresh_unread()])
            }
            Effect::Failed(error) => self.mail_action_error(error.text()),
        }
    }

    /// The extra From addresses of one account.
    fn send_as_section(&self, id: uuid::Uuid) -> Element<'_, Message> {
        let (text, invalid) = match self.send_as_inputs.get(&id) {
            Some((text, invalid)) => (text.clone(), *invalid),
            None => (
                self.config
                    .send_as
                    .get(&id)
                    .map(|addresses| addresses.join(", "))
                    .unwrap_or_default(),
                false,
            ),
        };
        let saving = self.config_handler.is_some();
        let mut input = widget::text_input("alias@example.com", text)
            .on_input(move |text| Message::SendAsInput(id, text));
        if saving {
            input = input.on_submit(move |_| Message::SendAsSave(id));
        }
        let mut item = widget::settings::item::builder(fl!("send-as-addresses"))
            .description(fl!("send-as-description"));
        if invalid {
            item = item.description(fl!("send-as-invalid"));
        }
        let changed = self.send_as_inputs.contains_key(&id);
        widget::settings::section()
            .title(fl!("send-as"))
            .add(item.flex_control(input))
            .add(
                widget::row::with_capacity(2)
                    .push(widget::space::horizontal())
                    .push(
                        widget::button::standard(fl!("account-save-changes"))
                            .on_press_maybe((saving && changed).then_some(Message::SendAsSave(id))),
                    ),
            )
            .into()
    }

    fn apply_config(&mut self, config: Config) {
        self.composer.set_send_as(config.send_as.clone());
        self.mailbox.set_rules(config.rules.clone());
        if self.config.load_remote_images != config.load_remote_images {
            self.reader.set_remote_images(config.load_remote_images);
        }
        self.config = config;
    }

    fn update_shortcut(&mut self, action: shortcuts::Action) -> Task<Message> {
        use mailbox::{ComposeAction, RowAction};
        use shortcuts::Action;

        if self.permanent_delete.is_some()
            || self.folder_delete.is_some()
            || self.rules.has_dialog()
        {
            return Task::none();
        }
        let message = match action {
            Action::Menu(action) => menu::Action::message(&action),
            Action::NewMessage => Message::Composer(composer::Message::Open),
            Action::Search => Message::Search(search::Message::Focus),
            Action::CloseWindow => Message::CloseWindow,
            Action::Folder(folder) => {
                return self
                    .mailbox
                    .folder_id(folder)
                    .map_or_else(Task::none, |id| self.on_nav_select(id));
            }
            Action::Step(direction) => Message::List(mailbox::Message::Step(direction)),
            Action::OpenMessage => Message::List(mailbox::Message::OpenSelected),
            Action::Send => Message::Composer(composer::Message::Send),
            Action::Attach => Message::Composer(composer::Message::Attach),
            Action::SaveDraft => Message::Composer(composer::Message::Autosave),
            Action::DiscardDraft => Message::Composer(composer::Message::ConfirmDiscard(true)),
            Action::CloseDialog => return self.on_escape(),
            Action::TestAccount => return Task::none(),
            Action::SaveAccount if self.is_editing_rule() => Message::Rules(rules::Message::Save),
            Action::SaveAccount if self.accounts.is_editing() => {
                Message::Accounts(accounts::Message::SubmitCustomImapSmtp)
            }
            Action::SaveAccount => return Task::none(),
            Action::SelectAll => {
                self.mailbox.check_all(self.search.query());
                return Task::none();
            }
            action if self.mailbox.has_multiple_checked() => {
                let bulk = match action {
                    Action::ToggleRead => BulkAction::ToggleRead,
                    Action::ToggleStar => BulkAction::ToggleStar,
                    Action::Move(folder) => BulkAction::Move(folder),
                    _ => return Task::none(),
                };
                return self.bulk(bulk);
            }
            action => {
                let Some(mail) = self.mailbox.current() else {
                    return Task::none();
                };
                // A sent reply in the conversation isn't in this folder, so
                // only the reader can act on it.
                if self.mailbox.message(&mail.id).is_none() {
                    match action {
                        Action::Reply => return self.update_reader(reader::Message::Reply),
                        Action::Forward => return self.update_reader(reader::Message::Forward),
                        Action::CopySender => {
                            return cosmic::iced::clipboard::write(mail.address.clone());
                        }
                        _ => {}
                    }
                }
                let row = self.mailbox.selected().unwrap_or(mail);
                let id = match action {
                    Action::Reply | Action::Forward | Action::CopySender => mail.id.clone(),
                    _ => row.id.clone(),
                };
                let row_action = match action {
                    Action::Reply => RowAction::Compose(ComposeAction::Reply),
                    Action::Forward => RowAction::Compose(ComposeAction::Forward),
                    Action::CopySender if !mail.address.is_empty() => RowAction::CopySender,
                    Action::ToggleRead => {
                        RowAction::Change(mailbox::Change::Seen(self.is_unread(&id)))
                    }
                    Action::ToggleStar => {
                        RowAction::Change(mailbox::Change::Flagged(!self.is_starred(&id)))
                    }
                    Action::Move(mailbox::Folder::Trash)
                        if self.mailbox.folder() == mailbox::Folder::Trash =>
                    {
                        RowAction::ConfirmPermanentDelete
                    }
                    Action::Move(folder) if self.mailbox.folder() != folder => {
                        RowAction::Change(mailbox::Change::Move(folder))
                    }
                    _ => return Task::none(),
                };
                return self.update_row(id, row_action);
            }
        };
        self.update(message)
    }

    fn update_search(&mut self, message: search::Message) -> Task<Message> {
        match message {
            search::Message::Changed(query) => {
                self.search.set_query(query);
                self.refresh_list()
            }
            search::Message::Toggle if self.search.is_open() => {
                self.search.clear();
                self.refresh_list()
            }
            search::Message::Focus | search::Message::Toggle => self
                .search
                .focus()
                .map(|message| Message::Search(message).into()),
            search::Message::Submit => self.open_selected(),
        }
    }

    fn update_list(&mut self, message: mailbox::Message) -> Task<Message> {
        match message {
            mailbox::Message::DragStart(id) => {
                self.mailbox.start_drag(&id);
                return Task::none();
            }
            mailbox::Message::DragCancel => {
                self.drop_hover = None;
                self.mailbox.end_drag();
                return Task::none();
            }
            mailbox::Message::Changed(folder, id, change, result) => {
                let outcome =
                    self.mailbox
                        .complete_change(&self.accounts, folder, id, change, result);
                let toast = outcome
                    .error
                    .map_or_else(Task::none, |error| self.mail_action_error(error.text()));
                if self.quitting && !self.mailbox.has_pending_changes() {
                    return cosmic::iced::exit();
                }
                let reader = if outcome.reload_reader {
                    self.reader.set_open(true);
                    self.load_body()
                } else {
                    Task::none()
                };
                return Task::batch([
                    outcome.task.map(|message| Message::List(message).into()),
                    toast,
                    reader,
                    self.refresh_unread(),
                ]);
            }
            mailbox::Message::RowAction(id, action) => return self.update_row(id, action),
            mailbox::Message::MenuSurface(action) => {
                return cosmic::surface::surface_task(action.map(Message::List));
            }
            mailbox::Message::Release(batch) => {
                return self
                    .mailbox
                    .release(&self.accounts, batch)
                    .map(|message| Message::List(message).into());
            }
            mailbox::Message::Undo => {
                if self.mailbox.undo() {
                    self.reader.set_open(true);
                    return self.load_body();
                }
            }
            mailbox::Message::Sent(account, contents) => {
                self.mailbox.set_sent(account, contents);
                return self.load_summaries();
            }
            mailbox::Message::Summarised(id, summary) => self.mailbox.summarise(&id, &summary),
            mailbox::Message::Select(id) => {
                let extend = if self.modifiers.control() {
                    Some(mailbox::Extend::Toggle)
                } else if self.modifiers.shift() {
                    Some(mailbox::Extend::Range)
                } else {
                    None
                };
                if let Some(extend) = extend {
                    self.mailbox
                        .extend_selection(&id, extend, self.search.query());
                    return Task::none();
                }
                self.mailbox.clear_checked();
                let Some(index) = self.mailbox.message_index(&id) else {
                    return Task::none();
                };
                let task = self.select(Some(index));
                return Task::batch([task, self.open_selected()]);
            }
            mailbox::Message::Step(direction) => {
                let (selection, scroll) = self.mailbox.step_selection(
                    self.search.query(),
                    self.composer.draft_count(self.mailbox.account()),
                    direction,
                );
                let task = Task::batch([
                    self.select(selection),
                    scroll.map(|message| Message::List(message).into()),
                ]);
                return if self.narrow {
                    task
                } else {
                    Task::batch([task, self.open_selected()])
                };
            }
            mailbox::Message::TurnPage(direction) => {
                let Some(scroll) = self.mailbox.turn_page(
                    self.search.query(),
                    self.composer.draft_count(self.mailbox.account()),
                    direction,
                ) else {
                    return Task::none();
                };
                self.reader.set_open(false);
                return Task::batch([
                    self.select(self.mailbox.selection_for(
                        self.search.query(),
                        self.composer.draft_count(self.mailbox.account()),
                    )),
                    scroll.map(|message| Message::List(message).into()),
                ]);
            }
            mailbox::Message::OpenSelected => return self.open_selected(),
            mailbox::Message::Scrolled(offset) => self.mailbox.remember_scroll(offset),
            mailbox::Message::ResumeDraft(id) => {
                return self.update(Message::Composer(composer::Message::OpenDraft(id)));
            }
            mailbox::Message::Refresh => {
                let refresh = self
                    .mailbox
                    .refresh(&self.accounts)
                    .map(|message| Message::List(message).into());
                return Task::batch([refresh, self.discover_folders(), self.sync_sent()]);
            }
            mailbox::Message::Sort(order) => {
                let scroll = self.mailbox.set_sort_order(order);
                return Task::batch([
                    self.select(self.mailbox.selection_for(
                        self.search.query(),
                        self.composer.draft_count(self.mailbox.account()),
                    )),
                    scroll.map(|message| Message::List(message).into()),
                ]);
            }
            mailbox::Message::ToggleUnreadOnly => {
                let scroll = self.mailbox.set_unread_only(!self.mailbox.unread_only());
                return Task::batch([
                    self.select(self.mailbox.selection_for(
                        self.search.query(),
                        self.composer.draft_count(self.mailbox.account()),
                    )),
                    scroll.map(|message| Message::List(message).into()),
                ]);
            }
            mailbox::Message::AddAccount => {
                return self.update(Message::Accounts(accounts::Message::AddOnlineOpen));
            }
            mailbox::Message::Download(
                request,
                Some(mailbox::remote::DownloadEvent::HeadersReady(batch)),
            ) => {
                if let Some(selection_removed) = self.mailbox.apply_header_batch(request, batch) {
                    let selection = self.mailbox.selection_for(
                        self.search.query(),
                        self.composer.draft_count(self.mailbox.account()),
                    );
                    if selection_removed && selection.is_none() {
                        self.reader.set_open(false);
                        return self.load_body();
                    }
                    return self.select(selection);
                }
            }
            mailbox::Message::Download(request, event) => {
                self.mailbox.update_download(request, event)
            }
            mailbox::Message::Cached(request, contents) => {
                if self.mailbox.finish_load(request, contents, false).is_some() {
                    return self.select(self.mailbox.selection_for(
                        self.search.query(),
                        self.composer.draft_count(self.mailbox.account()),
                    ));
                }
            }
            mailbox::Message::Loaded(request, contents) => {
                let counts = if contents.sorted > 0 {
                    self.refresh_unread()
                } else {
                    Task::none()
                };
                if self.mailbox.is_current_request(request)
                    && self.mailbox.folder() == mailbox::Folder::Inbox
                {
                    self.inbox_check_failed = !contents.failures.is_empty();
                    if self.inbox_check_failed {
                        self.inbox_retry_at =
                            tokio::time::Instant::now() + std::time::Duration::from_secs(120);
                    }
                }
                if let Some(selection_removed) =
                    self.mailbox.finish_load(request, Some(contents), true)
                {
                    let selection = self.mailbox.selection_for(
                        self.search.query(),
                        self.composer.draft_count(self.mailbox.account()),
                    );
                    if selection_removed && selection.is_none() {
                        self.reader.set_open(false);
                        return Task::batch([counts, self.load_body()]);
                    }
                    return Task::batch([counts, self.select(selection)]);
                }
                return counts;
            }
        }
        Task::none()
    }

    fn update_row(&mut self, id: mailbox::MailId, action: mailbox::RowAction) -> Task<Message> {
        use mailbox::RowAction;

        let Some(mail) = self.mailbox.message(&id) else {
            return self.mail_action_error(fl!("mail-unavailable"));
        };
        match action {
            RowAction::Open => {
                let task = self.select(self.mailbox.message_index(&id));
                Task::batch([task, self.open_selected()])
            }
            RowAction::Change(change) => self.change_mail(&[id], change),
            RowAction::ConfirmPermanentDelete => {
                if self.mailbox.folder() == mailbox::Folder::Trash {
                    self.permanent_delete = Some(self.mailbox.conversation_ids(&id));
                }
                Task::none()
            }
            RowAction::CopySender => cosmic::iced::clipboard::write(mail.address.clone()),
            RowAction::CreateRule => {
                self.rules
                    .open_for_sender(id.account, &mail.sender, &mail.address);
                self.context_page = ContextPage::Rules;
                self.set_show_context(true);
                Task::none()
            }
            RowAction::ComposeToSender => {
                self.row_compose_request = None;
                let task = self
                    .composer
                    .compose_to(mail.address.clone(), Some(id.account));
                self.show_composer(task)
            }
            RowAction::Compose(action) => {
                let Some(account) = self
                    .accounts
                    .usable_vec()
                    .into_iter()
                    .find(|account| account.id == id.account)
                else {
                    return self.mail_action_error(fl!("mail-unavailable"));
                };
                let mail = Box::new(mail.clone());
                let request = uuid::Uuid::new_v4();
                self.row_compose_request = Some(request);
                Task::perform(
                    async move {
                        let bytes = mailbox::remote::body(account, id).await?;
                        tokio::task::spawn_blocking(move || reader::ComposeDetails::parse(&bytes))
                            .await
                            .map_err(|_| mailbox::remote::Error::Fetch)
                    },
                    move |result| {
                        Message::RowComposeLoaded {
                            request,
                            action,
                            mail,
                            result,
                        }
                        .into()
                    },
                )
            }
        }
    }

    fn update_reader(&mut self, message: reader::Message) -> Task<Message> {
        match message {
            reader::Message::Wake => {}
            reader::Message::BackToList => {
                self.reader.set_open(false);
                return self
                    .mailbox
                    .restore_list_position(
                        self.search.query(),
                        self.composer.draft_count(self.mailbox.account()),
                    )
                    .map(|message| Message::List(message).into());
            }
            reader::Message::ShowRemoteImages => self.reader.set_remote_images(true),
            reader::Message::SetTheme(id, dark) => self.reader.set_theme(id, dark),
            reader::Message::SaveAttachment(request, index) => {
                return self
                    .reader
                    .save_attachment(request, index)
                    .map(|message| Message::Reader(message).into());
            }
            reader::Message::AttachmentSaved(Err(())) => {
                return self.mail_action_error(fl!("mail-save-attachment-failed"));
            }
            reader::Message::AttachmentSaved(Ok(())) => {}
            reader::Message::Retry => return self.load_body(),
            reader::Message::Loaded(request, result) => {
                if let Some((id, summary)) =
                    self.reader
                        .finish_load(request, result, self.config.load_remote_images)
                {
                    self.mailbox.summarise(&id, &summary);
                }
            }
            reader::Message::Unfold(id) => {
                self.mailbox.open_message(id);
                return self.load_body();
            }
            reader::Message::UnfoldAll => self.reader.set_unfolded(true),
            reader::Message::Window(action) => return self.update(Message::Window(action)),
            reader::Message::Reply => {
                self.row_compose_request = None;
                if let Some(mail) = self.mailbox.current() {
                    let own = self.own_addresses();
                    let task = self.composer.reply(
                        mail,
                        self.reader.reply_address(mail, &own),
                        self.reader.message_id(),
                        self.reader.forward_text(),
                        self.reader.addressed_to(),
                    );
                    return self.show_composer(task);
                }
            }
            reader::Message::Forward => {
                self.row_compose_request = None;
                if let Some(mail) = self.mailbox.current() {
                    let task = self.composer.forward(
                        mail,
                        self.reader.forward_text(),
                        self.reader.addressed_to(),
                    );
                    return self.show_composer(task);
                }
            }
            reader::Message::CopyAddress(address) => {
                return cosmic::iced::clipboard::write(address);
            }
            reader::Message::OpenMailto(url) => {
                let account = self.mailbox.selected().map(|mail| mail.id.account);
                let task = self
                    .composer
                    .compose_mailto(&url, account, self.reader.addressed_to());
                return self.show_composer(task);
            }
            reader::Message::ComposeTo(address) => {
                let account = self.mailbox.selected().map(|mail| mail.id.account);
                let task = self.composer.compose_to(address, account);
                return self.show_composer(task);
            }
            reader::Message::ConfirmPermanentDelete => {
                if let Some(mail) = self.mailbox.selected() {
                    return self
                        .update_row(mail.id.clone(), mailbox::RowAction::ConfirmPermanentDelete);
                }
            }
            reader::Message::Change(change) => return self.change_selected(change),
        }
        Task::none()
    }

    fn open_window(&mut self) -> Task<Message> {
        if let Some(id) = self.core.main_window_id() {
            return window::gain_focus(id);
        }
        let (id, open) = window::open(window::Settings {
            size: cosmic::iced::Size::new(1400.0, 900.0),
            min_size: Some(cosmic::iced::Size::new(360.0, 180.0)),
            ..window_settings()
        });
        self.core.set_main_window_id(Some(id));
        open.map(|_| Message::WindowOpened.into())
    }

    fn check_inbox(&mut self) -> Task<Message> {
        if self.checking_inbox || tokio::time::Instant::now() < self.inbox_retry_at {
            return Task::none();
        }
        // An open inbox is refreshed in place; every other account's inbox
        // is still checked, so new mail is noticed and notified for all.
        let open_inbox = (self.mailbox.folder() == mailbox::Folder::Inbox)
            .then(|| self.mailbox.account())
            .flatten();
        let refresh = if open_inbox.is_some() {
            self.mailbox
                .poll_inbox(&self.accounts, self.core.main_window_id().is_some())
                .map(|message| Message::List(message).into())
        } else {
            Task::none()
        };
        let others: Vec<_> = self
            .accounts
            .usable_vec()
            .into_iter()
            .filter(|account| Some(account.id) != open_inbox)
            .collect();
        if others.is_empty() {
            return refresh;
        }
        self.checking_inbox = true;
        Task::batch([
            refresh,
            Task::perform(
                mailbox::remote::poll_inbox(others, self.mailbox.rules()),
                |check| Message::InboxChecked(check).into(),
            ),
        ])
    }

    /// Fetches the unread count of every folder that shows one. If a fetch
    /// is already running, fetches again once it finishes.
    fn refresh_unread(&mut self) -> Task<Message> {
        if self.counting_unread {
            self.unread_stale = true;
            return Task::none();
        }
        let targets: Vec<_> = self
            .accounts
            .usable_vec()
            .into_iter()
            .map(|account| {
                let folders = self.mailbox.unread_folders(account.id);
                (account, folders)
            })
            .collect();
        if targets.is_empty() {
            // Drops the counts of removed accounts.
            self.mailbox.set_unread(Vec::new());
            return Task::none();
        }
        self.counting_unread = true;
        Task::perform(mailbox::remote::unread_counts(targets), |counts| {
            Message::UnreadCounts(counts).into()
        })
    }

    fn discover_folders(&self) -> Task<Message> {
        Task::perform(
            mailbox::custom_folders(self.accounts.usable_vec()),
            |folders| Message::CustomFolders(folders).into(),
        )
    }

    fn reload_mail(&mut self) -> Task<Message> {
        self.mailbox.set_accounts(&self.accounts.usable_vec());
        let reload = self.mailbox.reload(&self.accounts);
        self.reader.set_open(false);
        let sent = if self.mailbox.lacks_sent() {
            self.sync_sent()
        } else {
            Task::none()
        };
        Task::batch([
            reload.map(|message| Message::List(message).into()),
            sent,
            self.load_body(),
            self.mailbox
                .scroll_to(0.0)
                .map(|message| Message::List(message).into()),
        ])
    }

    fn refresh_list(&mut self) -> Task<Message> {
        self.reader.set_open(false);
        let scroll = self.mailbox.reset_page();
        Task::batch([
            self.select(self.mailbox.selection_for(
                self.search.query(),
                self.composer.draft_count(self.mailbox.account()),
            )),
            scroll.map(|message| Message::List(message).into()),
        ])
    }

    fn select(&mut self, selection: Option<usize>) -> Task<Message> {
        if self.mailbox.set_selection(selection) {
            self.load_body()
        } else {
            Task::none()
        }
    }

    fn load_body(&mut self) -> Task<Message> {
        if self.core.main_window_id().is_none() {
            return Task::none();
        }
        let current = self.mailbox.current();
        // Another message of the same conversation keeps it unfolded.
        let same = self.reader.mail().is_some_and(|open| {
            let mut conversation = self.mailbox.conversation().into_iter();
            conversation.any(|mail| mail.id == *open)
        });
        if !same {
            self.reader.set_unfolded(false);
        }
        let load = self
            .reader
            .load(current, &self.accounts)
            .map(|message| Message::Reader(message).into());
        Task::batch([load, self.load_summaries()])
    }

    /// Reads the first line of the open conversation's other messages, for
    /// those that aren't known yet.
    fn load_summaries(&self) -> Task<Message> {
        /// Enough to fill the reader; the rest are folded away.
        const MOST: usize = 12;

        if self.core.main_window_id().is_none() {
            return Task::none();
        }
        let open = self.reader.mail();
        let missing = self.mailbox.conversation().into_iter().rev();
        let tasks = missing
            .filter(|mail| mail.preview.is_none() && open != Some(&mail.id))
            .take(MOST)
            .filter_map(|mail| {
                let account = self.usable_account(mail.id.account)?;
                let id = mail.id.clone();
                let load = mailbox::remote::summary(account, id.clone());
                Some(Task::perform(load, move |result| match result {
                    Ok(summary) => {
                        Message::List(mailbox::Message::Summarised(id.clone(), summary)).into()
                    }
                    Err(_) => cosmic::Action::None,
                }))
            });
        Task::batch(tasks)
    }

    fn open_selected(&mut self) -> Task<Message> {
        let Some(id) = self.mailbox.selected().map(|mail| mail.id.clone()) else {
            return Task::none();
        };
        self.reader.set_open(true);
        if self.is_unread(&id) {
            self.change_mail(&[id], mailbox::Change::Seen(true))
        } else {
            Task::none()
        }
    }

    fn change_selected(&mut self, change: mailbox::Change) -> Task<Message> {
        match self.mailbox.selected().map(|mail| mail.id.clone()) {
            Some(id) => self.change_mail(&[id], change),
            None => Task::none(),
        }
    }

    /// Whether any message in the conversation of `id` is unread.
    fn is_unread(&self, id: &mailbox::MailId) -> bool {
        self.any_in_conversation(id, |mail| mail.unread)
    }

    fn is_starred(&self, id: &mailbox::MailId) -> bool {
        self.any_in_conversation(id, |mail| mail.flagged)
    }

    fn any_in_conversation(
        &self,
        id: &mailbox::MailId,
        test: impl Fn(&mailbox::Mail) -> bool,
    ) -> bool {
        let ids = self.mailbox.conversation_ids(id);
        ids.iter()
            .filter_map(|id| self.mailbox.message(id))
            .any(test)
    }

    /// Makes a change to the conversations of `ids`.
    fn change_mail(&mut self, ids: &[mailbox::MailId], change: mailbox::Change) -> Task<Message> {
        let mut targets = Vec::new();
        for id in ids {
            for target in self.mailbox.change_targets(id, change) {
                if !targets.contains(&target) {
                    targets.push(target);
                }
            }
        }
        self.change_all(&targets, change)
    }

    /// Makes a change to exactly these messages.
    fn change_all(&mut self, ids: &[mailbox::MailId], change: mailbox::Change) -> Task<Message> {
        let (request, closes_reader) = self.mailbox.request_changes(&self.accounts, ids, change);
        let request = request.map(|message| Message::List(message).into());
        if closes_reader {
            self.reader.set_open(false);
            return Task::batch([request, self.load_body()]);
        }
        request
    }

    /// The usable account with `id`, if it still exists.
    fn usable_account(&self, id: uuid::Uuid) -> Option<accounts::Account> {
        self.accounts
            .usable_vec()
            .into_iter()
            .find(|account| account.id == id)
    }

    fn mail_action_error(&mut self, error: String) -> Task<Message> {
        self.toasts
            .push(widget::Toast::new(error))
            .map(cosmic::action::app)
    }
}

/// The settings the app's windows share.
fn window_settings() -> window::Settings {
    window::Settings {
        decorations: false,
        transparent: true,
        exit_on_close_request: false,
        #[cfg(target_os = "linux")]
        platform_specific: window::settings::PlatformSpecific {
            application_id: AppModel::APP_ID.to_owned(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// Parses comma- or whitespace-separated send-as addresses, or `None` if any
/// of them is not a valid email address.
fn parse_send_as(text: &str) -> Option<Vec<String>> {
    let mut addresses: Vec<String> = Vec::new();
    for address in text
        .split([',', ';', ' ', '\n'])
        .map(str::trim)
        .filter(|a| !a.is_empty())
    {
        address.parse::<lettre::Address>().ok()?;
        if !addresses
            .iter()
            .any(|known| known.eq_ignore_ascii_case(address))
        {
            addresses.push(address.to_owned());
        }
    }
    Some(addresses)
}

#[cfg(test)]
mod tests {
    use super::parse_send_as;

    #[test]
    fn send_as_addresses_are_split_deduplicated_and_validated() {
        assert_eq!(
            parse_send_as(" a@icloud.com, b@example.com;A@icloud.com \n"),
            Some(vec!["a@icloud.com".into(), "b@example.com".into()])
        );
        assert_eq!(parse_send_as(""), Some(Vec::new()));
        assert_eq!(parse_send_as("a@icloud.com, not-an-address"), None);
    }
}
