//! Copy the source description only when a track opens and subtitle text only when it changes.

use dioxus::prelude::*;
use ffplayx::engine::{Failure, Snapshot};

use super::{Player, failure_text, warning_text};
use crate::hooks::sleep;
use crate::player::{AbLoop, controls::AB_LOOP_CHECK};

struct Poll {
    track_seq: u64,
    opened: Option<Snapshot>,
    error: Option<(u64, Failure)>,
    paused: bool,
    ended: bool,
    position: f64,
    audio_stream: Option<usize>,
    active_cues: Option<Vec<(usize, String)>>,
}

/// How often the desktop UI polls the engine's playback snapshot, in milliseconds.
const POLL_MS: i32 = 80;

impl Player {
    /// On Linux, WebKit can stop acknowledging DOM edits while minimized, which stalls the futures of `Dioxus`. Let GTK drive playback on the same UI thread even without animation frames.
    pub fn use_engine_poll(self) {
        #[cfg(not(target_os = "linux"))]
        use_future(move || self.poll_engine());

        #[cfg(target_os = "linux")]
        dioxus::core::use_hook_with_cleanup(
            move || {
                let runtime = dioxus::core::Runtime::current();
                let scope = dioxus::core::current_scope_id();
                let mut poll = Box::pin(self.poll_engine());
                let task = gio::glib::MainContext::default().spawn_local(std::future::poll_fn(
                    move |cx| runtime.in_scope(scope, || poll.as_mut().poll(cx)),
                ));
                std::rc::Rc::new(task)
            },
            |task| task.abort(),
        );
    }

    pub async fn poll_engine(mut self) {
        let mut ready_seq = 0u64;
        let mut ended_seq = 0u64;
        let mut error_seq = 0u64;
        let wake = self.poll_wake.peek().clone();
        // Whether the last snapshot came after the engine handled each command; until then, polling goes on even while paused, so what a command did shows.
        let mut caught_up = true;
        loop {
            let idle = self.engine.peek().is_none()
                || *self.active_seq.peek() == 0
                || (*self.paused.peek() && !*self.loading.peek() && caught_up);
            if idle {
                // Sleep without waking while stopped or paused; control actions notify us.
                wake.notified().await;
            } else {
                let interval = if self.ab_loop.peek().and_then(|l| l.end).is_some() {
                    AB_LOOP_CHECK
                } else {
                    POLL_MS
                };
                tokio::select! {
                    () = sleep(interval) => {}
                    () = wake.notified() => {}
                }
            }
            let Some(engine) = self.engine.peek().clone() else {
                continue;
            };
            let active = *self.active_seq.peek();
            if active == 0 {
                continue;
            }
            let seen = engine.is_seen();
            if *self.seen.peek() != seen {
                self.seen.set(seen);
            }
            let current = self.active_cues.peek();
            let snap = engine.read_snapshot(|s| {
                caught_up = engine.caught_up(s);
                Poll {
                    track_seq: s.track_seq,
                    opened: (s.ready && ready_seq != active && s.track_seq == active)
                        .then(|| s.clone()),
                    error: s.error.clone(),
                    paused: s.paused,
                    ended: s.ended,
                    position: s.position,
                    audio_stream: s.audio_stream,
                    active_cues: (*current != s.active_cues).then(|| s.active_cues.clone()),
                }
            });
            drop(current);
            if snap.track_seq != active {
                continue;
            }
            if let Some((seq, ref reason)) = snap.error
                && seq == active
                && error_seq != seq
            {
                error_seq = seq;
                // Bound first: a borrow held through the block would keep `skip_broken` from writing the playlist, a panic that closes the app.
                let entry = self.playlist.peek().current().cloned();
                if let Some(entry) = entry {
                    self.skip_broken(entry.id, &entry.path, &failure_text(reason));
                }
                continue;
            }
            let warnings: Vec<String> = engine
                .take_warnings()
                .into_iter()
                .filter(|(seq, _)| *seq == active)
                .map(|(_, warning)| warning_text(&warning))
                .collect();
            if !warnings.is_empty() {
                self.warn(warnings.join("; "));
            }
            if let Some(opened) = snap.opened {
                ready_seq = active;
                self.on_desktop_ready(opened);
            }
            // Keep A-B playback on the same clock as track changes. Wait for each seek to finish before checking the position again.
            if caught_up
                && !snap.paused
                && let Some(AbLoop {
                    start,
                    end: Some(end),
                }) = *self.ab_loop.peek()
                && snap.position >= end
            {
                engine.seek(start);
                self.position.set(start);
                continue;
            }
            let has_caption = self.caption.peek().is_some();
            let duration = *self.duration.peek();
            // Match HTML5 `<video>` `timeupdate` cadence (~4-5 Hz) unless subtitles are active, avoiding 30 Hz DOM reconciliation churn while keeping the progress bar smooth.
            let pos_step = if has_caption {
                0.08
            } else if duration.is_finite() && duration > 0.0 {
                (duration / 600.0).clamp(0.15, 0.25)
            } else {
                0.2
            };
            // A play or pause that the engine has yet to handle wins over what it said before.
            let paused_changed = caught_up && *self.paused.peek() != snap.paused;
            if paused_changed
                || snap.ended
                || (snap.position - *self.position.peek()).abs() >= pos_step
            {
                self.position.set(snap.position);
            }
            if paused_changed {
                self.paused.set(snap.paused);
            }
            if *self.audio_stream.peek() != snap.audio_stream {
                self.audio_stream.set(snap.audio_stream);
            }
            if let Some(cues) = snap.active_cues {
                self.active_cues.set(cues);
            }
            if snap.ended && ended_seq != active {
                ended_seq = active;
                self.on_ended();
            } else if !snap.ended && ended_seq == active {
                // A seek back from the end, as into the entry that played last, lets the track end again.
                ended_seq = 0;
            }
        }
    }
}
