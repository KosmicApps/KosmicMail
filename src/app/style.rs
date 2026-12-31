// SPDX-License-Identifier: GPL-3.0-only

//! The app's look: colours, type, buttons and what appears on hover. Every
//! colour comes from the COSMIC theme, so the app follows the desktop's
//! accent, its light or dark mode and its corner style.

use cosmic::iced::advanced::widget::{Operation, Tree, tree};
use cosmic::iced::advanced::{Clipboard, Layout, Shell, Widget, layout, overlay, renderer};
use cosmic::iced::core::text::{Ellipsize, EllipsizeHeightLimit, LineHeight};
use cosmic::iced::widget::{container, text::Wrapping};
use cosmic::iced::{
    Alignment, Background, Border, Color, Event, Length, Padding, Rectangle, Size, Vector, mouse,
};
use cosmic::widget::{self, button};
use cosmic::{Element, Renderer, Theme, theme};
use std::borrow::Cow;

/// The outlined star. COSMIC's icons don't have one that matches the rest.
pub const STAR: &str = "star";
/// The filled star of a starred message.
pub const STARRED: &str = "starred";

/// The colours of the design, from the theme.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    /// The window, under the folders.
    pub window: Color,
    /// The panel with the list and the reader.
    pub panel: Color,
    /// Things that stand out from the panel, such as buttons.
    pub card: Color,
    pub hover: Color,
    pub selected: Color,
    pub line: Color,
    /// Text, from the most to the least important.
    pub ink: Color,
    pub mid: Color,
    pub low: Color,
    pub accent: Color,
    pub on_accent: Color,
    pub star: Color,
}

impl Palette {
    pub fn active() -> Self {
        Self::of(&theme::active())
    }

    pub fn of(theme: &Theme) -> Self {
        let cosmic = theme.cosmic();
        let dark = cosmic.is_dark;
        let primary = cosmic.primary(false);
        let panel: Color = primary.base.into();
        let ink: Color = primary.on.into();
        let accent: Color = cosmic.accent_color().into();
        let shade = |on_dark, on_light| if dark { on_dark } else { on_light };
        Self {
            window: cosmic.background(false).base.into(),
            panel,
            card: primary.component.base.into(),
            hover: mix(panel, ink, 0.06),
            selected: mix(panel, accent, shade(0.24, 0.17)),
            line: mix(panel, ink, 0.12),
            ink,
            mid: mix(panel, ink, shade(0.73, 0.79)),
            low: mix(panel, ink, shade(0.60, 0.70)),
            accent,
            on_accent: cosmic.on_accent_color().into(),
            star: cosmic.palette.accent_yellow.into(),
        }
    }

    /// The colours of something laid over the window that must be noticed:
    /// its background, its text and its accent.
    pub fn inverse(&self) -> (Color, Color, Color) {
        // The accent is chosen to be read on the panel, so it has to move
        // away from it to be read on the opposite.
        let accent = if luminance(self.ink) > luminance(self.panel) {
            mix(self.accent, Color::BLACK, 0.55)
        } else {
            mix(self.accent, Color::WHITE, 0.55)
        };
        (self.ink, self.window, accent)
    }
}

/// `from`, moved towards `to` by `amount`.
fn mix(from: Color, to: Color, amount: f32) -> Color {
    let channel = |from: f32, to: f32| from + (to - from) * amount;
    Color::from_rgb(
        channel(from.r, to.r),
        channel(from.g, to.g),
        channel(from.b, to.b),
    )
}

fn luminance(colour: Color) -> f32 {
    0.2126 * colour.r + 0.7152 * colour.g + 0.0722 * colour.b
}

/// A corner radius, no rounder than the desktop's corner style allows.
pub fn corner(theme: &Theme, radius: f32) -> f32 {
    radius.min(theme.cosmic().radius_xl()[0])
}

pub type Text<'a> = cosmic::iced::widget::Text<'a, Theme, Renderer>;

/// Text with an exact size, line height and colour.
pub fn text<'a>(
    content: impl Into<Cow<'a, str>> + 'a,
    size: f32,
    line: f32,
    colour: Color,
) -> Text<'a> {
    widget::text(content)
        .size(size)
        .line_height(LineHeight::Absolute(line.into()))
        .class(theme::Text::Color(colour))
}

/// Keeps text on one line, ending in "…" when it doesn't fit.
pub fn one_line(text: Text<'_>) -> Text<'_> {
    text.wrapping(Wrapping::None)
        .ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)))
}

/// An icon that takes the colour of the button it's in.
pub fn icon(name: &'static str, size: u16) -> widget::Icon {
    match name {
        STAR | STARRED => {
            let bytes: &'static [u8] = if name == STAR {
                br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path d="M8 1.6l1.95 4.1 4.45.6-3.25 3.1.8 4.45L8 11.7l-3.95 2.15.8-4.45L1.6 6.3l4.45-.6z" fill="none" stroke="#000" stroke-width="1.5" stroke-linejoin="round"/></svg>"##
            } else {
                br##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><path d="M8 1.2l2.1 4.4 4.8.65-3.5 3.35.85 4.8L8 12.1l-4.25 2.3.85-4.8L1.1 6.25l4.8-.65z" fill="#000"/></svg>"##
            };
            widget::icon::from_svg_bytes(bytes)
                .symbolic(true)
                .icon()
                .size(size)
        }
        _ => widget::icon::from_name(name).size(size).icon(),
    }
}

/// An icon in a colour of its own, whatever it's in.
pub fn tinted_icon(name: &'static str, size: u16, colour: Color) -> widget::Icon {
    icon(name, size).class(theme::Svg::Custom(std::rc::Rc::new(move |_| {
        cosmic::iced::widget::svg::Style {
            color: Some(colour),
        }
    })))
}

/// How a button looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Only its content, until the pointer is over it.
    Quiet,
    /// As quiet, with the content in full strength.
    Strong,
    /// On a background of its own.
    Card,
    /// The one thing to do here.
    Accent,
}

/// A button with rounded ends, or a round one.
pub fn pill(tone: Tone) -> theme::Button {
    button_class(move |theme, state| {
        let palette = Palette::of(theme);
        let (background, content) = match tone {
            Tone::Quiet => (None, palette.mid),
            Tone::Strong => (None, palette.ink),
            Tone::Card => (Some(palette.card), palette.ink),
            Tone::Accent => (Some(palette.accent), palette.on_accent),
        };
        let background = match (state, background) {
            (State::Idle | State::Disabled, background) => background,
            (State::Hovered, None) => Some(mix(palette.panel, palette.ink, 0.09)),
            (State::Pressed, None) => Some(mix(palette.panel, palette.ink, 0.15)),
            (State::Hovered, Some(background)) => Some(mix(background, content, 0.08)),
            (State::Pressed, Some(background)) => Some(mix(background, content, 0.16)),
        };
        let content = if matches!(state, State::Disabled) {
            // Icons ignore transparency.
            mix(palette.panel, content, 0.4)
        } else {
            content
        };
        (background, content, corner(theme, 160.0))
    })
}

/// A button of only text or an icon, in one colour.
pub fn coloured(colour: Color) -> theme::Button {
    button_class(move |theme, state| {
        let tint = match state {
            State::Hovered => Some(0.12),
            State::Pressed => Some(0.2),
            State::Idle | State::Disabled => None,
        };
        let background = tint.map(|a| Color { a, ..colour });
        (background, colour, corner(theme, 160.0))
    })
}

/// A row that can be selected, such as a conversation or a folder.
pub fn row(selected: bool, radius: f32) -> theme::Button {
    button_class(move |theme, state| {
        let palette = Palette::of(theme);
        let background = match (selected, state) {
            (true, _) => Some(palette.selected),
            (false, State::Hovered | State::Pressed) => Some(palette.hover),
            (false, _) => None,
        };
        (background, palette.ink, corner(theme, radius))
    })
}

/// Content that can be clicked without looking like a button.
pub fn plain() -> theme::Button {
    button_class(|theme, _| (None, Palette::of(theme).ink, corner(theme, 4.0)))
}

/// A button that looks like a field to type in, with rounded ends.
pub fn field() -> theme::Button {
    let look = |hovered: bool, focused: bool, theme: &Theme| {
        let palette = Palette::of(theme);
        let border = if hovered {
            palette.accent
        } else {
            palette.line
        };
        button::Style {
            shadow_offset: Vector::ZERO,
            background: Some(Background::Color(palette.card)),
            overlay: None,
            border_radius: corner(theme, 22.0).into(),
            border_width: 1.0,
            border_color: border,
            outline_width: if focused { 2.0 } else { 0.0 },
            outline_color: palette.accent,
            icon_color: Some(palette.mid),
            text_color: Some(palette.mid),
        }
    };
    theme::Button::Custom {
        active: Box::new(move |focused, theme| look(false, focused, theme)),
        disabled: Box::new(move |theme| look(false, false, theme)),
        hovered: Box::new(move |focused, theme| look(true, focused, theme)),
        pressed: Box::new(move |focused, theme| look(true, focused, theme)),
    }
}

/// A folder in the sidebar, which is on the window instead of the panel.
pub fn folder(selected: bool) -> theme::Button {
    button_class(move |theme, state| {
        let palette = Palette::of(theme);
        let background = match (selected, state) {
            (true, _) => Some(palette.selected),
            (false, State::Hovered | State::Pressed) => {
                Some(mix(palette.window, palette.ink, 0.07))
            }
            (false, _) => None,
        };
        (background, palette.ink, corner(theme, 18.0))
    })
}

#[derive(Clone, Copy)]
enum State {
    Idle,
    Hovered,
    Pressed,
    Disabled,
}

/// A button class from its background, content colour and corner radius.
fn button_class(
    look: impl Fn(&Theme, State) -> (Option<Color>, Color, f32) + Clone + 'static,
) -> theme::Button {
    let style = move |theme: &Theme, state, focused: bool| {
        let (background, content, radius) = look(theme, state);
        button::Style {
            shadow_offset: Vector::ZERO,
            background: background.map(Background::Color),
            overlay: None,
            border_radius: radius.into(),
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
            outline_width: if focused { 2.0 } else { 0.0 },
            outline_color: Palette::of(theme).accent,
            icon_color: Some(content),
            text_color: Some(content),
        }
    };
    let (active, disabled, hovered, pressed) = (style.clone(), style.clone(), style.clone(), style);
    theme::Button::Custom {
        active: Box::new(move |focused, theme| active(theme, State::Idle, focused)),
        disabled: Box::new(move |theme| disabled(theme, State::Disabled, false)),
        hovered: Box::new(move |focused, theme| hovered(theme, State::Hovered, focused)),
        pressed: Box::new(move |focused, theme| pressed(theme, State::Pressed, focused)),
    }
}

/// A round button with an icon. Without a message it's disabled.
pub fn icon_button<Message: Clone + 'static>(
    name: &'static str,
    label: String,
    size: f32,
    tone: Tone,
    message: Option<Message>,
) -> Element<'static, Message> {
    let button = round_button(icon(name, 16), label.clone(), size, tone).on_press_maybe(message);
    widget::tooltip(
        button,
        widget::text(label),
        widget::tooltip::Position::Bottom,
    )
    .into()
}

/// A round button without a tooltip, for menus, which would cover it.
pub fn round_button<Message: Clone + 'static>(
    icon: widget::Icon,
    label: String,
    size: f32,
    tone: Tone,
) -> widget::Button<'static, Message> {
    widget::button::custom(widget::container(icon).center(size))
        .padding(0)
        .width(size)
        .height(size)
        .name(label)
        .class(pill(tone))
}

/// A button with rounded ends, an optional icon and a label.
pub fn label_button<Message: Clone + 'static>(
    name: Option<&'static str>,
    label: String,
    height: f32,
    tone: Tone,
    message: Option<Message>,
) -> widget::Button<'static, Message> {
    let content = widget::row::with_capacity(2)
        .push_maybe(name.map(|name| icon(name, 16)))
        .push(
            widget::text(label)
                .size(14.0)
                .line_height(LineHeight::Absolute(20.0.into()))
                .font(cosmic::font::semibold()),
        )
        .spacing(8)
        .height(Length::Fill)
        .align_y(Alignment::Center);
    widget::button::custom(content)
        .height(height)
        .padding([0.0, if height < 36.0 { 14.0 } else { 16.0 }])
        .class(pill(tone))
        .on_press_maybe(message)
}

/// A text field without a border or background, for a row that has both.
pub fn bare_input() -> theme::TextInput {
    let look = |theme: &Theme| {
        let palette = Palette::of(theme);
        widget::text_input::Appearance {
            background: Color::TRANSPARENT.into(),
            border_radius: 0.0.into(),
            border_offset: None,
            border_width: 0.0,
            border_color: Color::TRANSPARENT,
            label_color: palette.low,
            placeholder_color: palette.low,
            selected_text_color: palette.ink,
            icon_color: Some(palette.mid),
            text_color: Some(palette.ink),
            selected_fill: palette.selected,
        }
    };
    theme::TextInput::Custom {
        active: Box::new(look),
        error: Box::new(look),
        hovered: Box::new(look),
        focused: Box::new(look),
        disabled: Box::new(look),
    }
}

/// A filled box in one of the design's colours.
pub fn surface(
    radius: impl Fn(&Theme) -> [f32; 4] + 'static,
    colour: fn(&Palette) -> Color,
) -> theme::Container<'static> {
    theme::Container::custom(move |theme| {
        let palette = Palette::of(theme);
        container::Style {
            background: Some(colour(&palette).into()),
            text_color: Some(palette.ink),
            icon_color: Some(palette.ink),
            border: Border {
                radius: radius(theme).into(),
                ..Default::default()
            },
            ..Default::default()
        }
    })
}

/// A 1 px line across the space it's given.
pub fn line<'a, Message: 'a>() -> Element<'a, Message> {
    widget::container(widget::space::horizontal())
        .width(Length::Fill)
        .height(1)
        .class(surface(|_| [0.0; 4], |palette| palette.line))
        .into()
}

/// Shows one of two elements in the same place, depending on whether the
/// pointer is near: over the row this is part of. The app isn't told, so
/// moving over the list doesn't redraw it from scratch.
pub struct HoverSwap<'a, Message> {
    resting: Element<'a, Message>,
    hovering: Element<'a, Message>,
    height: f32,
    /// How far `hovering` may reach above and below.
    bleed: f32,
    /// The space around this that counts as part of it.
    reach: Padding,
    in_button: bool,
}

impl<'a, Message> HoverSwap<'a, Message> {
    pub fn new(
        resting: impl Into<Element<'a, Message>>,
        hovering: impl Into<Element<'a, Message>>,
        height: f32,
        bleed: f32,
        reach: Padding,
    ) -> Self {
        Self {
            resting: resting.into(),
            hovering: hovering.into(),
            height,
            bleed,
            reach,
            in_button: false,
        }
    }

    /// For use in a button that `reach` covers exactly. libcosmic's buttons
    /// move the tooltips in them by the button's own position, which this
    /// takes back.
    pub fn in_button(mut self) -> Self {
        self.in_button = true;
        self
    }

    fn is_near(&self, bounds: Rectangle, cursor: mouse::Cursor) -> bool {
        cursor.is_over(bounds.expand(self.reach))
    }
}

impl<Message> Widget<Message, Theme, Renderer> for HoverSwap<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<bool>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(false)
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.resting), Tree::new(&self.hovering)]
    }

    fn diff(&mut self, tree: &mut Tree) {
        tree.diff_children(&mut [&mut self.resting, &mut self.hovering]);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fixed(self.height))
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let size = limits.resolve(Length::Fill, Length::Fixed(self.height), Size::ZERO);
        let resting = self.resting.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            &layout::Limits::new(Size::ZERO, size),
        );
        let larger = Size::new(size.width, size.height + 2.0 * self.bleed);
        let hovering = self
            .hovering
            .as_widget_mut()
            .layout(
                &mut tree.children[1],
                renderer,
                &layout::Limits::new(Size::ZERO, larger),
            )
            .translate(Vector::new(0.0, -self.bleed));
        layout::Node::with_children(size, vec![resting, hovering])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation<()>,
    ) {
        // What only shows on hover isn't offered to the Tab key: its actions
        // all have shortcuts, and it would be three stops per row.
        if let Some(layout) = layout.children().next() {
            self.resting.as_widget_mut().operate(
                &mut tree.children[0],
                layout,
                renderer,
                operation,
            );
        }
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let near = self.is_near(layout.bounds(), cursor);
        let was_near = tree.state.downcast_mut::<bool>();
        if std::mem::replace(was_near, near) != near {
            shell.request_redraw();
        }
        let children = [&mut self.resting, &mut self.hovering];
        for ((child, tree), child_layout) in children
            .into_iter()
            .zip(&mut tree.children)
            .zip(layout.children())
        {
            child.as_widget_mut().update(
                tree,
                event,
                child_layout.with_virtual_offset(layout.virtual_offset()),
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        layout
            .children()
            .nth(1)
            .map_or_else(mouse::Interaction::default, |child| {
                self.hovering.as_widget().mouse_interaction(
                    &tree.children[1],
                    child.with_virtual_offset(layout.virtual_offset()),
                    cursor,
                    viewport,
                    renderer,
                )
            })
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let near = self.is_near(layout.bounds(), cursor);
        let child = if near { &self.hovering } else { &self.resting };
        let index = usize::from(near);
        if let Some(child_layout) = layout.children().nth(index) {
            child.as_widget().draw(
                &tree.children[index],
                renderer,
                theme,
                style,
                child_layout.with_virtual_offset(layout.virtual_offset()),
                cursor,
                viewport,
            );
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        mut translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        if self.in_button {
            let button = layout.bounds().expand(self.reach);
            translation.x -= button.x;
            translation.y -= button.y;
        }
        let child = layout.children().nth(1)?;
        self.hovering.as_widget_mut().overlay(
            &mut tree.children[1],
            child.with_virtual_offset(layout.virtual_offset()),
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message: 'a> From<HoverSwap<'a, Message>> for Element<'a, Message> {
    fn from(swap: HoverSwap<'a, Message>) -> Self {
        Element::new(swap)
    }
}
