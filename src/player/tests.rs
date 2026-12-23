//! A player in an app without a window, with a muted engine, and settings in a folder of its own, under a view that tests render as HTML.

mod captions;
mod cli;
mod keys;
mod library;
mod playback;
mod remote;
mod views;
mod visuals;

use std::time::{Duration, Instant};

use dioxus::dioxus_core::NoOpMutations;

use super::*;
use crate::test_media::TestMedia;

pub(crate) struct Harness {
    dom: VirtualDom,
    runtime: tokio::runtime::Runtime,
    player: Player,
    /// The folder that stands for the configuration folder, and holds the media of the test.
    pub(crate) media: TestMedia,
}

/// What the root of the app in a test shows.
#[derive(Clone)]
struct RootProps {
    view: fn() -> Element,
}

/// The root is given its props once, when the app starts, so they never change.
impl PartialEq for RootProps {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// The root of the app in a test: it gives the player to the components of its view, as the app does.
#[allow(non_snake_case, reason = "components are named as types")]
fn Root(props: RootProps) -> Element {
    use_context_provider(Player::new);
    (props.view)()
}

impl Harness {
    pub(crate) fn new() -> Self {
        Self::showing(|| rsx! {})
    }

    /// Starts a player under `view`.
    pub(crate) fn showing(view: fn() -> Element) -> Self {
        let harness = Self::mount(view);
        harness.act(|player| {
            spawn(player.poll_engine());
        });
        harness
    }

    fn mount(view: fn() -> Element) -> Self {
        let media = TestMedia::new("player");
        // SAFETY: `cargo nextest` runs each test in a process of its own, before any other thread reads the environment.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", media.path("config")) };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let mut dom = VirtualDom::new_with_props(Root, RootProps { view });
        let player = {
            let _entered = runtime.enter();
            dom.rebuild_in_place();
            dom.in_scope(ScopeId::APP, consume_context::<Player>)
        };
        let harness = Self {
            dom,
            runtime,
            player,
            media,
        };
        harness.act(|mut player| {
            let engine = Engine::start().unwrap();
            engine.set_muted(true);
            player.engine.set(Some(Arc::new(engine)));
        });
        harness
    }

    #[cfg(target_os = "linux")]
    fn minimized() -> Self {
        Self::mount(|| {
            let player = use_context::<Player>();
            player.use_engine_poll();
            rsx! { "{player.position}" }
        })
    }

    /// WebKit has stopped acknowledging edits. Only the native main loop runs.
    #[cfg(target_os = "linux")]
    fn run_minimized_until(&self, what: &str, done: impl Fn(Player) -> bool) {
        let context = gio::glib::MainContext::default();
        let _entered = self.runtime.enter();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !self.act(&done) {
            assert!(Instant::now() < deadline, "{what}");
            context.iteration(false);
            self.runtime
                .block_on(tokio::time::sleep(Duration::from_millis(10)));
        }
    }

    /// Runs `action` on the player in the scope of the app.
    pub(crate) fn act<T>(&self, action: impl FnOnce(Player) -> T) -> T {
        let _entered = self.runtime.enter();
        self.dom.in_scope(ScopeId::APP, || action(self.player))
    }

    /// Runs the app's tasks until `done` holds, for at most 10 s.
    pub(crate) fn run_until(&mut self, what: &str, done: impl Fn(Player) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.act(&done) {
            assert!(Instant::now() < deadline, "{what}");
            self.work(Duration::from_millis(20));
        }
    }

    /// Runs the app's tasks for `ms` milliseconds.
    pub(crate) fn run_for(&mut self, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < end {
            self.work(Duration::from_millis(20));
        }
    }

    /// Runs the app's tasks for at most `time`, and renders the components that changed, as the app does between them.
    fn work(&mut self, time: Duration) {
        let dom = &mut self.dom;
        self.runtime
            .block_on(async { tokio::time::timeout(time, dom.wait_for_work()).await })
            .ok();
        let _entered = self.runtime.enter();
        self.dom.render_immediate(&mut NoOpMutations);
    }

    /// Renders what the view shows now, as HTML.
    pub(crate) fn html(&mut self) -> String {
        let _entered = self.runtime.enter();
        self.dom.render_immediate(&mut NoOpMutations);
        dioxus_ssr::render(&self.dom)
    }

    /// Returns the text of the latest notice.
    pub(crate) fn notice(&self) -> String {
        self.act(|p| {
            p.notice
                .peek()
                .as_ref()
                .map(|n| n.text.clone())
                .unwrap_or_default()
        })
    }

    /// Adds `paths` as the file picker would.
    pub(crate) fn add(&self, paths: Vec<std::path::PathBuf>) {
        let (picked, skipped) = crate::files::from_paths(paths);
        self.act(|p| p.add_picked(picked, skipped));
    }
}
