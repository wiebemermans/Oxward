//! Things at fixed places, for the screens that are read at a glance. egui's own
//! rows are at least 20 points high, which is too much for some of them, and
//! numbers only line up when their places are fixed.

use eframe::egui::{
    self, Align, Color32, Label, Layout, Rect, Response, Ui, UiBuilder, WidgetText,
};

/// A block of known height that things are placed in, in points from its top
/// left corner.
#[derive(Clone, Copy)]
pub struct Block(pub Rect);

impl Block {
    pub fn allocate(ui: &mut Ui, width: f32, height: f32) -> Self {
        let size = egui::vec2(width, height);
        Self(ui.allocate_exact_size(size, egui::Sense::hover()).0)
    }

    /// From `left` to `right`, and `height` high.
    pub fn rect(self, left: f32, right: f32, top: f32, height: f32) -> Rect {
        let min = self.0.min + egui::vec2(left, top);
        Rect::from_min_size(min, egui::vec2((right - left).max(0.0), height))
    }
}

/// A child `Ui` that fills `rect`, without moving the parent's cursor.
pub fn child(ui: &mut Ui, rect: Rect, align: Align) -> Ui {
    let layout = if align == Align::Max {
        Layout::right_to_left(Align::Center)
    } else {
        Layout::left_to_right(Align::Center)
    };
    ui.new_child(UiBuilder::new().max_rect(rect).layout(layout))
}

/// Text on the left of `rect`, cut off with `…` when it doesn't fit.
pub fn text(ui: &mut Ui, rect: Rect, text: impl Into<WidgetText>) -> Response {
    child(ui, rect, Align::Min).add(Label::new(text).truncate())
}

/// For the numbers: brighter than plain text, to be readable from a distance,
/// but not as bright as the names of the champions.
pub fn number_color(ui: &Ui) -> Color32 {
    ui.visuals().widgets.inactive.text_color()
}

/// A number, or another short text, against the right edge of `rect`. Never
/// cut off: a long one reaches into the gap beside its column.
pub fn number(ui: &mut Ui, rect: Rect, text: impl Into<WidgetText>) -> Response {
    child(ui, rect, Align::Max).add(Label::new(text).extend())
}
