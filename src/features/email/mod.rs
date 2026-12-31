// SPDX-License-Identifier: GPL-3.0-only

mod body;
mod document;
mod pane;
mod runtime;

pub use body::{EmailBody, PreparedEmail};
use cosmic::iced::advanced::image::{self, Renderer as _};
use cosmic::iced::{Rectangle, Subscription};
use cosmic::{Element, Renderer};
use document::Delegate;
use pane::Pane;
use runtime::Runtime;
use servo::{
    DeviceIntPoint, DeviceIntRect, DeviceIntSize, RenderingContext, SoftwareRenderingContext,
    UserContentManager, WebView, WebViewBuilder, user_contents::UserStyleSheet,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

// Center outer layout boxes while leaving sender-defined styles and nested tables in control.
const READER_STYLES: &str = "
    body > :is(div, main, section):not([align]),
    table:not(table table, [align]) {
        margin-inline: auto;
    }
";

// Mail that is only text, or HTML without a layout, is set like the rest of the app. Anything
// with a table was designed by its sender, whose spacing is kept.
const TEXT_STYLES: &str = "
    body {
        font-size: 16px;
        line-height: 1.625;
        max-width: 580px;
        overflow-wrap: anywhere;
    }
";

/// The colours a message is shown in where it doesn't choose its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Colours {
    /// Adapts the message's own colours to a dark background.
    pub dark: bool,
    pub background: [u8; 3],
    pub text: [u8; 3],
    pub link: [u8; 3],
}

impl Colours {
    /// For a light message in a dark app.
    pub const LIGHT: Self = Self {
        dark: false,
        background: [255, 255, 255],
        text: [24, 24, 27],
        link: [11, 87, 208],
    };
    /// For a dark message in a light app.
    pub const DARK: Self = Self {
        dark: true,
        background: [24, 24, 27],
        text: [247, 247, 248],
        link: [138, 180, 248],
    };

    fn stylesheet(&self, text_only: bool) -> String {
        let css = |[r, g, b]: [u8; 3]| format!("rgb({r}, {g}, {b})");
        format!(
            "html {{
                color-scheme: {scheme};
                background-color: {background};
                color: {text};
                font-family: 'Open Sans', sans-serif;
            }}
            body {{ margin: 0; }}
            a:any-link {{ color: {link}; }}
            {extra}",
            scheme = if self.dark { "dark" } else { "light" },
            background = css(self.background),
            text = css(self.text),
            link = css(self.link),
            extra = if text_only { TEXT_STYLES } else { "" },
        )
    }

    fn servo_theme(&self) -> servo::Theme {
        if self.dark {
            servo::Theme::Dark
        } else {
            servo::Theme::Light
        }
    }
}

// This fixed embedder script runs independently of the message's blocked scripts.
const ADAPT_DARK_MESSAGE: &str = include_str!("dark_reader.js");

fn adapt_dark_message(colours: &Colours) -> String {
    let list = |[r, g, b]: [u8; 3]| format!("[{r}, {g}, {b}]");
    ADAPT_DARK_MESSAGE
        .replace("BACKGROUND_COLOUR", &list(colours.background))
        .replace("TEXT_COLOUR", &list(colours.text))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DarkAdaptation {
    Pending,
    Running,
    Complete,
}

/// A live, read-only COSMIC pane for HTML, plain text, or raw MIME email.
pub struct EmailView {
    webview: WebView,
    runtime: Rc<Runtime>,
    context: Rc<SoftwareRenderingContext>,
    delegate: Rc<Delegate>,
    content_manager: Rc<UserContentManager>,
    colours: Cell<Colours>,
    text_only: Cell<bool>,
    styles: RefCell<Rc<UserStyleSheet>>,
    dark_adaptation: Rc<Cell<DarkAdaptation>>,
    frame: RefCell<Option<image::Allocation>>,
    scale: Cell<f32>,
    focused: Cell<bool>,
    dragging: Cell<bool>,
}

impl EmailView {
    /// Creates a pane on the COSMIC application's UI thread. Panes share one Servo runtime.
    pub fn new(body: EmailBody<'_>) -> Result<Self, String> {
        Self::new_with_remote_images(body, false)
    }

    pub fn new_with_remote_images(
        body: EmailBody<'_>,
        remote_images: bool,
    ) -> Result<Self, String> {
        Self::from_prepared(body.prepare()?, remote_images, Colours::LIGHT)
    }

    /// Creates a preview from content prepared off the UI thread.
    pub fn from_prepared(
        body: PreparedEmail,
        remote_images: bool,
        colours: Colours,
    ) -> Result<Self, String> {
        let PreparedEmail { html, text_only } = body;
        let context = Rc::new(
            SoftwareRenderingContext::new((640_u32, 420_u32).into()).map_err(|error| {
                format!("Could not create Servo's rendering context: {error:?}")
            })?,
        );
        context
            .make_current()
            .map_err(|error| format!("{error:?}"))?;
        let runtime = Runtime::shared();
        let url = runtime.message_url();
        let delegate = Rc::new(Delegate::new(url.clone(), html, remote_images));
        let content_manager = Rc::new(UserContentManager::new(&runtime.servo));
        content_manager.add_stylesheet(Rc::new(UserStyleSheet::new(
            READER_STYLES.into(),
            url.clone(),
        )));
        let styles = Rc::new(UserStyleSheet::new(
            colours.stylesheet(text_only),
            url.clone(),
        ));
        content_manager.add_stylesheet(styles.clone());
        let webview = WebViewBuilder::new(&runtime.servo, context.clone())
            .user_content_manager(content_manager.clone())
            .url(url)
            .delegate(delegate.clone())
            .clipboard_delegate(delegate.clone())
            .build();
        webview.notify_theme_change(colours.servo_theme());
        webview.show();

        Ok(Self {
            webview,
            runtime,
            context,
            delegate,
            content_manager,
            colours: Cell::new(colours),
            text_only: Cell::new(text_only),
            styles: RefCell::new(styles),
            dark_adaptation: Rc::new(Cell::new(DarkAdaptation::Pending)),
            frame: RefCell::new(None),
            scale: Cell::new(1.0),
            focused: Cell::new(false),
            dragging: Cell::new(false),
        })
    }

    /// Replaces the content without restarting Servo. Parse failures leave the current message intact.
    pub fn set_body(&mut self, body: EmailBody<'_>) -> Result<(), String> {
        self.set_body_with_remote_images(body, false)
    }

    pub fn set_body_with_remote_images(
        &mut self,
        body: EmailBody<'_>,
        remote_images: bool,
    ) -> Result<(), String> {
        self.set_prepared(body.prepare()?, remote_images)
    }

    /// Displays previously prepared content in this preview.
    pub fn set_prepared(&mut self, body: PreparedEmail, remote_images: bool) -> Result<(), String> {
        // Until its first page has started loading, Servo drops another one.
        if self.webview.url().is_none() {
            *self = Self::from_prepared(body, remote_images, self.colours.get())?;
            return Ok(());
        }
        let PreparedEmail { html, text_only } = body;
        let url = self.runtime.message_url();
        if self.text_only.replace(text_only) != text_only {
            self.restyle(url.clone());
        }
        self.delegate
            .replace_document(url.clone(), html, remote_images);
        self.load(url);
        Ok(())
    }

    /// Changes the reader's colours without changing the message or image policy.
    fn set_colours(&self, colours: Colours) {
        if self.colours.replace(colours) == colours {
            return;
        }
        let url = self.runtime.message_url();
        self.restyle(url.clone());
        self.webview.notify_theme_change(colours.servo_theme());
        self.delegate
            .reload_at(url.clone(), self.remote_images_enabled());
        self.load(url);
    }

    fn restyle(&self, url: url::Url) {
        let css = self.colours.get().stylesheet(self.text_only.get());
        let styles = Rc::new(UserStyleSheet::new(css, url));
        self.content_manager.add_stylesheet(styles.clone());
        self.content_manager
            .remove_stylesheet(self.styles.replace(styles));
    }

    /// Allows external images for the current message and reloads it.
    pub fn show_remote_images(&mut self) {
        self.set_remote_images(true);
    }

    /// Updates the external image policy and reloads the current message if it changed.
    pub fn set_remote_images(&mut self, enabled: bool) {
        if enabled != self.remote_images_enabled() {
            let url = self.runtime.message_url();
            self.delegate.reload_at(url.clone(), enabled);
            self.load(url);
        }
    }

    pub fn remote_images_enabled(&self) -> bool {
        self.delegate.remote_images_enabled()
    }

    fn load(&self, url: url::Url) {
        self.dark_adaptation.set(DarkAdaptation::Pending);
        self.frame.borrow_mut().take();
        self.dragging.set(false);
        self.webview.load(url);
        self.runtime.wake();
    }

    pub fn view<Message: 'static>(&self) -> Element<'_, Message> {
        Element::new(Pane {
            preview: self,
            appearance: pane::Appearance::Fixed,
            on_mailto: None,
        })
    }

    /// Renders message bodies in the app's colours.
    /// Clicked `mailto:` links are passed to `on_mailto`; web links open in
    /// the desktop's browser.
    pub fn view_themed<'a, Message: 'static>(
        &'a self,
        colours: Colours,
        on_mailto: impl Fn(String) -> Message + 'a,
    ) -> Element<'a, Message> {
        Element::new(Pane {
            preview: self,
            appearance: pane::Appearance::Themed(colours),
            on_mailto: Some(Box::new(on_mailto)),
        })
    }

    /// Map this wake subscription into the host application's message type.
    pub fn subscription(&self) -> Subscription<()> {
        self.runtime.subscription()
    }

    fn prepare_dark_frame(&self) -> bool {
        let colours = self.colours.get();
        if !colours.dark || self.dark_adaptation.get() == DarkAdaptation::Complete {
            return true;
        }
        if self.dark_adaptation.get() == DarkAdaptation::Pending
            && self.webview.load_status() == servo::LoadStatus::Complete
            && let Some(url) = self.webview.url()
        {
            self.dark_adaptation.set(DarkAdaptation::Running);
            let state = Rc::clone(&self.dark_adaptation);
            let delegate = Rc::clone(&self.delegate);
            let runtime = Rc::downgrade(&self.runtime);
            self.webview
                .evaluate_javascript(adapt_dark_message(&colours), move |_| {
                    if delegate.is_current_url(&url) {
                        state.set(DarkAdaptation::Complete);
                        delegate.frame_ready.set(true);
                        if let Some(runtime) = runtime.upgrade() {
                            runtime.wake();
                        }
                    }
                });
        }
        false
    }

    fn update_frame(&self, bounds: Rectangle, renderer: &Renderer) {
        let scale = self.scale.get();
        self.webview
            .set_hidpi_scale_factor(euclid::Scale::new(scale));
        let width = (bounds.width * scale).round().max(1.0) as u32;
        let height = (bounds.height * scale).round().max(1.0) as u32;
        let size = (width, height).into();
        if size != self.context.size() {
            self.delegate.frame_ready.set(false);
            self.webview.resize(size);
        }

        self.runtime.servo.spin_event_loop();
        if self.delegate.frame_ready.replace(false) {
            if !self.delegate.document_is_ready(&self.webview) || !self.prepare_dark_frame() {
                return;
            }
            self.webview.paint();
            let rect = DeviceIntRect::from_origin_and_size(
                DeviceIntPoint::zero(),
                DeviceIntSize::new(width as i32, height as i32),
            );
            if let Some(frame) = self.context.read_to_image(rect) {
                let handle =
                    image::Handle::from_rgba(frame.width(), frame.height(), frame.into_raw());
                // Iced may skip drawing an image until its upload finishes.
                if let Ok(allocation) = renderer.load_image(&handle) {
                    *self.frame.borrow_mut() = Some(allocation);
                }
            }
        }
    }
}
