//! The floating playlist: the play queue, drag-to-reorder, delete mode, and playlist files.

use dioxus::prelude::*;

use crate::bar::AddMenu;
use crate::i18n::t;
use crate::icons::{Icon, Svg};
use crate::keys;
use crate::page;
use crate::player::{Media, Menu, Player, Side, format_time, has_subtitles};
use crate::widgets::{FileButton, IconButton, Marquee, MenuAnchor, keep_focus};

/// How far the header must move before a release can change sides, in CSS pixels.
const DRAG_THRESHOLD: f64 = 8.0;

/// How far a track row must move vertically before a click turns into a reorder drag.
const REORDER_THRESHOLD: f64 = 6.0;

/// Fixed height of one `.track` row in CSS pixels, matching `assets/css/panel.css`.
const ROW_HEIGHT: usize = 34;

/// Top and bottom padding of `.tracks` in CSS pixels, matching `assets/css/panel.css`.
const TRACKS_PAD_Y: usize = 4;

/// Playlists larger than this render only the visible window and a few rows around it.
const VIRTUAL_THRESHOLD: usize = 60;

/// Extra rows kept above and below the viewport so fast scrolling never shows gaps.
const OVERSCAN_ROWS: usize = 8;

struct Row {
    index: usize,
    id: u64,
    name: String,
    length: String,
    current: bool,
    missing: bool,
    /// Why the entry could not play, when the playlist skips it.
    broken: Option<String>,
    /// Whether subtitles go with it; see [`has_subtitles`].
    subtitles: bool,
}

#[component]
pub fn PlaylistPanel() -> Element {
    let mut player = use_context::<Player>();
    let mut scroll_window = use_signal(|| (0usize, 20usize));
    // Scrolling changes the visible rows without changing either of these collections.
    let missing = use_memo(move || {
        player
            .playlist
            .read()
            .items()
            .filter(|e| e.media == Media::Missing)
            .count()
    });
    let picked = use_memo(move || player.picked_subtitles());
    let missing = missing();
    let (count, start, end, rows) = {
        let list = player.playlist.read();
        let count = list.len();
        let (start, end) = if count <= VIRTUAL_THRESHOLD {
            (0, count)
        } else {
            let (first, visible) = scroll_window();
            let s = first.saturating_sub(OVERSCAN_ROWS).min(count);
            let e = (first + visible + OVERSCAN_ROWS).min(count);
            (s, e)
        };
        let current = list.position();
        let picked_subtitles = picked.read();
        // The entry that plays may have subtitles inside its file too.
        let current_subtitles = !player.subtitles.read().is_empty();
        let rows: Vec<Row> = list
            .items()
            .enumerate()
            .skip(start)
            .take(end - start)
            .map(|(i, e)| Row {
                index: i,
                id: e.id,
                name: e.name(),
                length: e.duration.map(format_time).unwrap_or_default(),
                current: i == current,
                missing: e.media == Media::Missing,
                broken: e.broken.clone(),
                subtitles: (i == current && current_subtitles)
                    || has_subtitles(e, &picked_subtitles),
            })
            .collect();
        (count, start, end, rows)
    };
    let virtualized = count > VIRTUAL_THRESHOLD;
    let top_spacer = start * ROW_HEIGHT;
    let bottom_spacer = count.saturating_sub(end) * ROW_HEIGHT;
    let side = (player.side)();
    let menu = (player.menu)();
    // In delete mode, the ids chosen for removal.
    let selection = player.selection.read();
    let deleting = selection.is_some();

    rsx! {
        aside {
            class: "panel",
            class: if side == Side::Left { "left" } else { "right" },
            class: if deleting { "deleting" },
            "aria-label": t!("Playlist"),
            onmounted: move |_| {
                // Handle panel side dragging, virtual scroll windowing, and track reordering directly in the DOM so pointer movement stays responsive without HTML5 DnD.
                spawn(async move {
                    let mut messages = page::listen(
                        "watchPanel",
                        &[
                            DRAG_THRESHOLD.into(),
                            REORDER_THRESHOLD.into(),
                            ROW_HEIGHT.into(),
                            TRACKS_PAD_Y.into(),
                            VIRTUAL_THRESHOLD.into(),
                        ],
                    );
                    while let Some(msg) = messages.next().await {
                        if let Some(side) = msg.strip_prefix("side:") {
                            match side {
                                "left" => player.set_side(Side::Left),
                                "right" => player.set_side(Side::Right),
                                _ => {}
                            }
                        } else if let Some(rest) = msg.strip_prefix("window:")
                            && let Some((a, b)) = rest.split_once(':')
                            && let (Ok(first), Ok(visible)) =
                                (a.parse::<usize>(), b.parse::<usize>())
                        {
                            if *scroll_window.peek() != (first, visible) {
                                scroll_window.set((first, visible));
                            }
                        } else if let Some(rest) = msg.strip_prefix("reorder_start:") {
                            if let Ok(idx) = rest.parse::<usize>() {
                                player.dragged_row.set(Some(idx));
                            }
                        } else if msg == "reorder_end" {
                            player.dragged_row.set(None);
                        } else if let Some(rest) = msg.strip_prefix("move:")
                            && let Some((a, b)) = rest.split_once(':')
                            && let (Ok(from), Ok(to)) = (a.parse::<usize>(), b.parse::<usize>())
                        {
                            player.move_item(from, to);
                        }
                    }
                });
            },
            header {
                div {
                    class: "handle",
                    "aria-description": t!("Drag to the left or right side"),
                    span { class: "grip", Svg { icon: Icon::Grip } }
                    h2 { {t!("Playlist")} }
                    span { class: "count", "{count}" }
                }
                div { class: "actions",
                    MenuAnchor { menu: Menu::Add,
                        IconButton {
                            icon: Icon::Plus,
                            label: t!("Add files, a folder, or a playlist"),
                            menu: Menu::Add,
                            onclick: move |_| player.click_menu(Menu::Add),
                        }
                        if menu == Some(Menu::Add) {
                            AddMenu { down: true }
                        }
                    }
                    IconButton {
                        icon: Icon::Download,
                        label: t!("Export as .m3u8"),
                        disabled: count == 0,
                        onclick: move |_| player.export(),
                    }
                    IconButton {
                        icon: Icon::Trash,
                        label: t!("Delete tracks"),
                        pressed: deleting,
                        disabled: count == 0,
                        onclick: move |_| {
                            if deleting {
                                player.stop_deleting();
                            } else {
                                player.start_deleting();
                            }
                        },
                    }
                    IconButton {
                        icon: Icon::ArrowLeftRight,
                        class: "side-toggle",
                        label: t!("Move to the other side"),
                        onclick: move |_| {},
                    }
                    IconButton {
                        icon: Icon::Close,
                        label: t!("Close"),
                        keys: keys::PLAYLIST.aria,
                        onclick: move |_| player.toggle_playlist(),
                    }
                }
            }
            if let Some(chosen) = selection.as_ref() {
                DeleteBar { chosen: chosen.len(), total: count }
            }
            if missing > 0 {
                div { class: "missing-note",
                    span { {t!("Files not found: {count}", count = missing)} }
                    FileButton {
                        icon: Icon::FolderOpen,
                        text: t!("Add their folder"),
                        directory: true,
                        onfiles: move |files| player.add_files(files),
                    }
                }
            }
            if count == 0 {
                p { class: "empty", {t!("Empty")} }
            }
            ol {
                class: "tracks",
                // Check boxes, while deleting, are no list items.
                role: if deleting { "group" },
                "data-count": "{count}",
                if virtualized && top_spacer > 0 {
                    li {
                        class: "track-spacer",
                        style: "height: {top_spacer}px",
                        "aria-hidden": "true",
                    }
                }
                for row in rows {
                    TrackRow {
                        key: "{row.id}",
                        index: row.index,
                        id: row.id,
                        name: row.name,
                        length: row.length,
                        current: row.current,
                        missing: row.missing,
                        broken: row.broken,
                        subtitles: row.subtitles,
                        chosen: selection.as_ref().map(|s| s.contains(&row.id)),
                    }
                }
                if virtualized && bottom_spacer > 0 {
                    li {
                        class: "track-spacer",
                        style: "height: {bottom_spacer}px",
                        "aria-hidden": "true",
                    }
                }
            }
        }
    }
}

#[component]
fn DeleteBar(chosen: usize, total: usize) -> Element {
    let player = use_context::<Player>();
    let (icon, checked) = match chosen {
        0 => (Icon::Square, "false"),
        n if n == total => (Icon::SquareCheck, "true"),
        _ => (Icon::SquareMinus, "mixed"),
    };
    rsx! {
        div { class: "delete-bar",
            button {
                class: "select-all",
                role: "checkbox",
                "aria-checked": checked,
                onmousedown: keep_focus,
                onclick: move |_| player.select_all(chosen < total),
                Svg { icon }
                span { {t!("Select all")} }
            }
            span { class: "chosen-count", {t!("Chosen: {count}", count = chosen)} }
            button {
                class: "text-button danger",
                disabled: chosen == 0,
                onmousedown: keep_focus,
                onclick: move |_| player.delete_selected(),
                Svg { icon: Icon::Check }
                span { {t!("Delete")} }
            }
            button {
                class: "text-button",
                "aria-keyshortcuts": keys::CLOSE.aria,
                onmousedown: keep_focus,
                onclick: move |_| player.stop_deleting(),
                Svg { icon: Icon::Close }
                span { {t!("Cancel")} }
            }
        }
    }
}

/// One playlist row. In delete mode (`chosen` is set) it shows a check box and a click chooses it; otherwise a click plays it, even when it is struck out, and a drag moves it.
#[component]
fn TrackRow(
    index: usize,
    id: u64,
    name: String,
    length: String,
    current: bool,
    missing: bool,
    broken: Option<String>,
    subtitles: bool,
    chosen: Option<bool>,
) -> Element {
    let player = use_context::<Player>();
    let deleting = chosen.is_some();
    let retry = broken.is_some();
    rsx! {
        li {
            class: "track",
            "aria-current": current.then_some("true"),
            class: if missing { "missing" },
            class: if broken.is_some() { "broken" },
            "data-index": "{index}",
            "aria-description": broken.as_ref().map(|reason| t!("skipped: {reason}", reason)),
            role: if deleting { "checkbox" },
            "aria-checked": chosen.map(|c| c.to_string()),
            onclick: move |_| {
                if deleting {
                    player.toggle_selected(id);
                } else if current && !retry && *player.loaded_entry.peek() == Some(id) {
                    // The track playing goes on where it is, as a click near it should not lose the place; a paused one plays, and Home starts it over.
                    player.play();
                } else {
                    player.jump(index);
                }
            },
            span { class: "grip",
                match chosen {
                    Some(true) => rsx! { Svg { icon: Icon::SquareCheck } },
                    Some(false) => rsx! { Svg { icon: Icon::Square } },
                    None => rsx! { Svg { icon: Icon::Grip } },
                }
            }
            span { class: "index", "{index + 1}" }
            if current {
                Marquee { key: "{id}-{name}", class: "name", text: name }
            } else {
                span { class: "name marquee hover-marquee",
                    span { class: "marquee-track", "data-text": "{name}",
                        span { class: "marquee-item", "{name}" }
                    }
                }
            }
            span { class: "length",
                if subtitles {
                    span {
                        class: "subtitles",
                        role: "img",
                        "aria-label": t!("has subtitles"),
                        title: t!("has subtitles"),
                        Svg { icon: Icon::Captions }
                    }
                }
                if missing {
                    {t!("missing")}
                } else {
                    "{length}"
                }
            }
        }
    }
}
