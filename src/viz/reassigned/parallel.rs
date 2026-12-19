//! Run one channel on the drawing thread while the other channels finish on a small pool.
//! All jobs borrow this draw's samples and finish before the scope returns.

#[cfg(not(target_arch = "wasm32"))]
pub(super) use rayon::Scope;
#[cfg(target_arch = "wasm32")]
pub(super) type Scope<'a> = std::marker::PhantomData<&'a ()>;

#[derive(Default)]
pub(super) struct Workers {
    #[cfg(not(target_arch = "wasm32"))]
    pool: std::sync::OnceLock<Option<rayon::ThreadPool>>,
}

impl Workers {
    pub fn run<'s, T>(&self, enabled: bool, run: impl FnOnce(Option<&Scope<'s>>) -> T) -> T {
        #[cfg(not(target_arch = "wasm32"))]
        if enabled
            && let Some(pool) = self.pool.get_or_init(|| {
                // The caller handles one of the four channel/window pairs.
                let threads = std::thread::available_parallelism().ok()?.get().min(4) - 1;
                if threads == 0 {
                    return None;
                }
                rayon::ThreadPoolBuilder::new()
                    .num_threads(threads)
                    .build()
                    .ok()
            })
        {
            return pool.in_place_scope(|scope| run(Some(scope)));
        }
        let _ = enabled;
        run(None)
    }
}

/// Without a pool every job runs inline, including in the browser.
pub(super) fn submit<'s>(scope: Option<&Scope<'s>>, job: impl FnOnce() + Send + 's) {
    #[cfg(not(target_arch = "wasm32"))]
    if let Some(scope) = scope {
        scope.spawn(move |_| job());
        return;
    }
    let _ = scope;
    job();
}

#[cfg(all(test, not(target_arch = "wasm32")))]
impl Workers {
    pub(super) fn serial() -> Self {
        Self {
            pool: std::sync::OnceLock::from(None),
        }
    }
}
