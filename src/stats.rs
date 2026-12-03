//! The statistics panel that the backtick key shows over the stage; see
//! [`Player::stats`](crate::player::Player::stats) for what it says.

use dioxus::prelude::*;

use crate::hooks::sleep;
use crate::i18n::t;
use crate::keys;
use crate::page;
use crate::player::Player;

/// How often the panel updates, in milliseconds.
const PERIOD_MS: i32 = 250;

#[component]
pub fn Stats() -> Element {
    let player = use_context::<Player>();
    // What the page measured last; each update also renders the engine's numbers anew, except
    // while text of the panel is chosen, which new text in its place would let go of.
    let mut page_stats = use_signal(String::new);
    use_future(move || async move {
        loop {
            let mut reply = page::listen("pageStats", &[]);
            if let Some(text) = reply.next().await
                && !text.split_whitespace().any(|pair| pair == "selecting=1")
            {
                page_stats.set(text);
            }
            sleep(PERIOD_MS).await;
        }
    });
    let sections = player.stats(&page_stats.read());
    rsx! {
        section {
            class: "stats",
            "aria-label": t!("Statistics"),
            "aria-keyshortcuts": keys::STATS.aria,
            header {
                h2 { {t!("Statistics")} }
                span { class: "stats-key",
                    kbd { "`" }
                    {t!("hides")}
                }
            }
            for section in sections {
                h3 { {section.title} }
                div { class: "lines",
                    for line in section.lines {
                        div { "{line}" }
                    }
                }
            }
        }
    }
}
