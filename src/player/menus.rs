use dioxus::core::spawn_forever;
use dioxus::prelude::*;

use super::{Menu, Player};
use crate::hooks::sleep;
use crate::i18n::t;

/// How long a menu that the mouse opened stays after the mouse leaves, in milliseconds; long enough to cross the gap between a button and its menu.
const MENU_CLOSE_DELAY: i32 = 250;

impl Player {
    /// Opens `menu` as the mouse moves onto its button; it closes again when the mouse leaves, unless a click pinned it.
    pub fn hover_menu(mut self, menu: Menu) {
        self.menu_hovers += 1;
        if *self.menu.peek() != Some(menu) {
            self.menu.set(Some(menu));
            self.menu_pinned.set(false);
        }
    }

    pub fn leave_menu(self, menu: Menu) {
        if *self.menu.peek() != Some(menu) || *self.menu_pinned.peek() {
            return;
        }
        let hovers = *self.menu_hovers.peek();
        spawn_forever(async move {
            sleep(MENU_CLOSE_DELAY).await;
            if *self.menu_hovers.peek() == hovers
                && *self.menu.peek() == Some(menu)
                && !*self.menu_pinned.peek()
            {
                self.close_menu();
            }
        });
    }

    /// Pins `menu` open on a click; a click on a pinned menu's button closes it. A click never closes a menu that the mouse just opened.
    pub fn click_menu(self, menu: Menu) {
        if *self.menu.peek() == Some(menu) && *self.menu_pinned.peek() {
            self.close_menu();
        } else {
            self.open_menu(menu);
        }
    }

    pub fn toggle_menu(self, menu: Menu) {
        if *self.menu.peek() == Some(menu) {
            self.close_menu();
        } else {
            self.open_menu(menu);
        }
    }

    pub fn open_menu(mut self, menu: Menu) {
        self.menu.set(Some(menu));
        self.menu_pinned.set(true);
    }

    pub fn close_menu(mut self) {
        if self.menu.peek().is_some() {
            self.menu.set(None);
        }
        self.menu_pinned.set(false);
    }

    #[cfg_attr(not(feature = "web"), allow(dead_code))]
    pub fn toggle_lock(mut self) {
        let locked = !*self.locked.peek();
        if locked {
            self.close_menu();
        }
        self.locked.set(locked);
        self.say(if locked {
            t!("screen locked: tap the lock to unlock")
        } else {
            t!("screen unlocked")
        });
    }
}
