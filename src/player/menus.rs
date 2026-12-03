//! Opening and closing menus, by hover, click, or key, and locking the screen.

use dioxus::core::spawn_forever;
use dioxus::prelude::*;

use super::{Menu, Player};
use crate::hooks::sleep;
use crate::i18n::t;

/// How long a menu that the mouse opened stays after the mouse leaves, in milliseconds;
/// long enough to cross the gap between a button and its menu.
const MENU_CLOSE_DELAY: i32 = 250;

impl Player {
    /// Opens `menu` as the mouse moves onto its button; it closes again when the mouse
    /// leaves, unless a click pinned it.
    pub fn hover_menu(mut self, menu: Menu) {
        self.menu_hovers += 1;
        if *self.menu.peek() != Some(menu) {
            self.menu.set(Some(menu));
            self.menu_pinned.set(false);
        }
    }

    /// Closes `menu` shortly after the mouse leaves it, unless it was pinned or the mouse
    /// came back.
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

    /// Pins `menu` open on a click; a click on a pinned menu's button closes it. A click
    /// never closes a menu that the mouse just opened.
    pub fn click_menu(self, menu: Menu) {
        if *self.menu.peek() == Some(menu) && *self.menu_pinned.peek() {
            self.close_menu();
        } else {
            self.open_menu(menu);
        }
    }

    /// Opens `menu` pinned, or closes it, as its key does.
    pub fn toggle_menu(self, menu: Menu) {
        if *self.menu.peek() == Some(menu) {
            self.close_menu();
        } else {
            self.open_menu(menu);
        }
    }

    /// Opens `menu` in place of the open one; it stays open when the mouse leaves it.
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

    /// Locks the screen against touches and clicks, or unlocks it; see [`Player::locked`].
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
