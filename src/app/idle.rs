//! Hides the panels while playing once the mouse rests, unless it is over one of them.

use dioxus::prelude::*;

use crate::hooks::{hovering_panel, now_ms, sleep};
use crate::player::Player;

/// How long the panels stay after the last mouse move or key press, in milliseconds.
const IDLE_DELAY: f64 = 2500.0;

/// How often the panels check whether to hide, in milliseconds.
const IDLE_CHECK: i32 = 250;

/// Whether the panels are hidden, when the mouse or a key last moved, and the call that shows the panels again and starts that wait over.
pub(super) fn use_idle(
    player: Player,
    dragging: Signal<bool>,
) -> (Signal<bool>, CopyValue<f64>, impl FnMut() + Copy + 'static) {
    let mut idle = use_signal(|| false);
    let mut last_activity = use_hook(|| CopyValue::new(now_ms()));
    #[cfg(feature = "desktop")]
    let idle_wake = use_hook(|| CopyValue::new(std::sync::Arc::new(tokio::sync::Notify::new())));
    let wake = move || {
        last_activity.set(now_ms());
        if *idle.peek() {
            idle.set(false);
        }
        #[cfg(feature = "desktop")]
        idle_wake.peek().notify_one();
    };
    #[cfg(feature = "desktop")]
    use_effect(move || {
        let _ = (
            (player.paused)(),
            (player.locked)(),
            player.playlist.read().is_empty(),
        );
        idle_wake.peek().notify_one();
    });
    use_future(move || async move {
        loop {
            #[cfg(feature = "desktop")]
            {
                let parked = *idle.peek()
                    || (!*player.locked.peek()
                        && (*player.paused.peek() || player.playlist.peek().is_empty()));
                if parked {
                    if !*player.locked.peek()
                        && *idle.peek()
                        && (*player.paused.peek() || player.playlist.peek().is_empty())
                    {
                        idle.set(false);
                    }
                    let notify = idle_wake.peek().clone();
                    notify.notified().await;
                    continue;
                }
                let notify = idle_wake.peek().clone();
                tokio::select! {
                    () = sleep(IDLE_CHECK) => {}
                    () = notify.notified() => {}
                }
            }
            #[cfg(feature = "web")]
            sleep(IDLE_CHECK).await;
            // While locked, the panels stay hidden anyway, and the lock buttons hide too.
            let keep = !*player.locked.peek()
                && (*player.paused.peek()
                    || player.playlist.peek().is_empty()
                    || player.menu.peek().is_some()
                    || player.dragged_row.peek().is_some()
                    || player.scrubbing.peek().is_some()
                    || *dragging.peek()
                    || hovering_panel().await);
            let hide = !keep && now_ms() - last_activity() > IDLE_DELAY;
            if hide != *idle.peek() {
                idle.set(hide);
            }
        }
    });
    (idle, last_activity, wake)
}

#[cfg(test)]
#[cfg(feature = "desktop")]
mod tests {
    use std::cell::RefCell;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::player::tests::Harness;

    thread_local! {
        /// The call that the view got to show the panels again.
        static WAKE: RefCell<Option<Box<dyn FnMut()>>> = RefCell::new(None);
    }

    /// Shows whether the panels are hidden.
    fn view() -> Element {
        let player = use_context::<Player>();
        let dragging = use_signal(|| false);
        let (idle, _, wake) = use_idle(player, dragging);
        WAKE.with(|w| *w.borrow_mut() = Some(Box::new(wake)));
        rsx! { "hidden: {idle}" }
    }

    /// Runs the app until it shows `text`, for at most 10 s.
    fn shows(h: &mut Harness, text: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !h.html().contains(text) {
            assert!(Instant::now() < deadline, "never showed {text}");
            h.run_for(50);
        }
    }

    #[test]
    fn the_panels_hide_while_playing_once_the_mouse_rests() {
        // The wait starts when the view does, as at the start of the app.
        let start = Instant::now();
        let mut h = Harness::showing(view);
        shows(&mut h, "hidden: false");
        let tone = h.media.tone("tone.wav", 8.0);
        h.add(vec![tone]);
        shows(&mut h, "hidden: true");
        assert!(start.elapsed().as_secs_f64() * 1000.0 >= IDLE_DELAY - 100.0);

        // A move of the mouse shows them, and a pause keeps them.
        h.act(|_| WAKE.with(|w| w.borrow_mut().as_mut().map(|wake| wake())));
        shows(&mut h, "hidden: false");
        h.act(|p| p.toggle_pause());
        h.run_for(u64::try_from(IDLE_DELAY as i64).unwrap() + 300);
        assert!(h.html().contains("hidden: false"));
    }
}
