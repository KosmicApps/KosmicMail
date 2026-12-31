// SPDX-License-Identifier: GPL-3.0-only

use crate::fl;
use cosmic::{Element, Task, iced::Length, widget};

#[derive(Clone, Debug)]
pub enum Message {
    Changed(String),
    Focus,
    /// Opens the search field, or closes and clears it.
    Toggle,
    Submit,
}

pub struct Search {
    query: String,
    open: bool,
    id: widget::Id,
}

impl Search {
    pub fn new() -> Self {
        Self {
            query: String::new(),
            open: false,
            id: widget::Id::unique(),
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Closes the field and clears the search. Returns whether it was open.
    pub fn clear(&mut self) -> bool {
        self.query.clear();
        std::mem::take(&mut self.open)
    }

    /// Opens the field, ready to type in.
    pub fn focus(&mut self) -> Task<Message> {
        self.open = true;
        widget::text_input::focus(self.id.clone())
    }

    pub fn view(&self) -> Element<'_, Message> {
        widget::search_input(fl!("search-mail"), self.query.as_str())
            .id(self.id.clone())
            .width(Length::Fill)
            .on_input(Message::Changed)
            .on_submit(|_| Message::Submit)
            .into()
    }
}
