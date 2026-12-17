//! The tray icon, where closing the window sends it. Left click shows the
//! window; the right-click menu has "Show Oxward" and "Quit".
//!
//! This module only turns clicks into calls. What showing and quitting mean
//! is up to the window, which also owns the [`Tray`]: dropping it takes the
//! icon away.

use std::error::Error;
use std::sync::Arc;

use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::icon;

/// Size of the icon we hand Windows, which scales it to the tray's.
const ICON_SIZE: u32 = 32;

pub struct Tray {
    /// Kept only to keep the icon alive.
    _icon: TrayIcon,
}

/// What a click on the tray asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Click {
    Show,
    Quit,
}

impl Tray {
    /// Adds the icon. Must run on the thread that runs the window's event
    /// loop: that loop delivers the clicks, and the handlers run on it too, so
    /// they must not block. `on_show` and `on_quit` are called from them.
    pub fn new(
        on_show: impl Fn() + Send + Sync + 'static,
        on_quit: impl Fn() + Send + Sync + 'static,
    ) -> Result<Self, Box<dyn Error>> {
        let show = MenuItem::new("Show Oxward", true, None);
        let quit = MenuItem::new("Quit", true, None);
        let menu = Menu::new();
        menu.append_items(&[&show, &PredefinedMenuItem::separator(), &quit])?;
        let icon = Icon::from_rgba(icon::rgba(ICON_SIZE), ICON_SIZE, ICON_SIZE)?;
        let tray = TrayIconBuilder::new()
            .with_icon(icon)
            .with_tooltip("Oxward")
            .with_menu(Box::new(menu))
            // A left click would open the menu in a loop of its own, which
            // stops the window's event loop until the menu is closed.
            .with_menu_on_left_click(false)
            .build()?;

        // One handler for the whole process: with none, the events pile up in
        // a channel nobody reads.
        let on_show = Arc::new(on_show);
        let on_left_click = Arc::clone(&on_show);
        TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
            if is_left_click(&event) {
                on_left_click();
            }
        }));
        let (show_id, quit_id) = (show.id().clone(), quit.id().clone());
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            match menu_click(&event.id, &show_id, &quit_id) {
                Some(Click::Show) => on_show(),
                Some(Click::Quit) => on_quit(),
                None => {}
            }
        })));
        Ok(Self { _icon: tray })
    }
}

/// The button coming back up, so that a press that moves off the icon before
/// it's released doesn't count.
fn is_left_click(event: &TrayIconEvent) -> bool {
    matches!(
        event,
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        }
    )
}

fn menu_click(clicked: &MenuId, show: &MenuId, quit: &MenuId) -> Option<Click> {
    if clicked == show {
        Some(Click::Show)
    } else if clicked == quit {
        Some(Click::Quit)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use tray_icon::dpi::PhysicalPosition;
    use tray_icon::{Rect, TrayIconId};

    use super::*;

    fn click(button: MouseButton, button_state: MouseButtonState) -> TrayIconEvent {
        TrayIconEvent::Click {
            id: TrayIconId::new("tray"),
            position: PhysicalPosition::new(0.0, 0.0),
            rect: Rect::default(),
            button,
            button_state,
        }
    }

    #[test]
    fn only_a_released_left_button_shows_the_window() {
        assert!(is_left_click(&click(
            MouseButton::Left,
            MouseButtonState::Up
        )));
        assert!(!is_left_click(&click(
            MouseButton::Left,
            MouseButtonState::Down
        )));
        assert!(!is_left_click(&click(
            MouseButton::Right,
            MouseButtonState::Up
        )));
    }

    #[test]
    fn menu_items_map_to_their_clicks() {
        let (show, quit) = (MenuId::new("show"), MenuId::new("quit"));
        assert_eq!(menu_click(&show, &show, &quit), Some(Click::Show));
        assert_eq!(menu_click(&quit, &show, &quit), Some(Click::Quit));
        assert_eq!(menu_click(&MenuId::new("other"), &show, &quit), None);
    }
}
