// What the DOM does faster than a round trip to Rust, for both targets (see src/page.rs). The
// page loads this file as a classic script before the app starts, and the app calls its
// functions through `window.__ffplayxUi(name, args)`: the release page's content security
// policy forbids evaluating strings. The desktop window runs it from its <head>, so it holds no
// closing script tag. Functions that report back take `send`, last, which takes a string.
(() => {
	const FUNCTIONS = {
		watchActivity,
		nudgePopup,
		watchMarquee,
		watchSliders,
		watchScrub,
	};

	// public/panel.js and public/stage.js, which the page loads next, add their functions to these.
	window.__ffplayxFunctions = FUNCTIONS;

	/** Calls the function `name` of this file, public/panel.js, or public/stage.js with `args`. */
	window.__ffplayxUi = (name, args) => FUNCTIONS[name](...args);

	// Calls `send` when the pointer moves, at most every 250 ms, or at once while the player is
	// idle.
	function watchActivity(send) {
		if (!window.__ffplayxWakeInstalled) {
			window.__ffplayxWakeInstalled = true;
			let lastSent = 0;
			document.addEventListener(
				"mousemove",
				() => {
					const now = performance.now();
					const player = document.querySelector(".player");
					const isIdle = player?.classList.contains("idle");
					if (isIdle || now - lastSent >= 250) {
						lastSent = now;
						send("move");
					}
				},
				{ passive: true },
			);
		}
	}

	// Keeps the popup `id` at least `margin` pixels inside the window, as `--nudge`, on every
	// resize.
	function nudgePopup(id, margin) {
		const el = document.getElementById(id);
		if (el && !el.__ffplayxPopup) {
			el.__ffplayxPopup = true;
			const update = () => {
				if (!el.isConnected) {
					ro.disconnect();
					window.removeEventListener("resize", update);
					return;
				}
				const width =
					document.documentElement.clientWidth || window.innerWidth || 0;
				const rect = el.getBoundingClientRect();
				const cur = parseFloat(el.style.getPropertyValue("--nudge")) || 0;
				const left = rect.left - cur;
				const right = rect.right - cur;
				let next = 0;
				if (left < margin) {
					next = margin - left;
				} else if (right > width - margin) {
					next = Math.max(width - margin - right, margin - left);
				}
				el.style.setProperty("--nudge", `${next}px`);
				el.classList.remove("measuring");
			};
			const ro = new ResizeObserver(update);
			ro.observe(el);
			window.addEventListener("resize", update);
			update();
		}
	}

	// Scrolls the text of the marquee `id` at `speed` pixels a second, with `spacing` pixels
	// between copies, while it is wider than its box.
	function watchMarquee(id, spacing, speed) {
		const outer = document.getElementById(id);
		const item = outer?.querySelector(".marquee-item");
		if (outer && item && !outer.__ffplayxMarquee) {
			outer.__ffplayxMarquee = true;
			const update = () => {
				if (!outer.isConnected) {
					ro.disconnect();
					return;
				}
				const cs = getComputedStyle(outer);
				const pad =
					(parseFloat(cs.paddingLeft) || 0) +
					(parseFloat(cs.paddingRight) || 0);
				const available = Math.max(0, outer.clientWidth - pad);
				const scrolling = outer.classList.contains("scrolling");
				const itemStyle = getComputedStyle(item);
				const gap = scrolling ? parseFloat(itemStyle.paddingRight) || 0 : 0;
				const textWidth = Math.max(0, item.offsetWidth - gap);
				if (textWidth > available + 1) {
					if (!scrolling) {
						const seconds = Math.max((textWidth + spacing) / speed / 0.9, 3.0);
						outer.style.setProperty("--duration", `${seconds.toFixed(1)}s`);
						outer.classList.add("scrolling");
					}
				} else if (scrolling) {
					outer.classList.remove("scrolling");
					outer.style.removeProperty("--duration");
				}
			};
			const ro = new ResizeObserver(update);
			ro.observe(outer);
			update();
		}
	}

	// Marks a slider box `near-thumb` while the pointer is near its thumb or drags it.
	function watchSliders() {
		if (!window.__ffplayxSliderProximity) {
			window.__ffplayxSliderProximity = true;
			let hoveredBox = null;
			let draggingBox = null;
			const updateProximity = (box, clientX) => {
				const input = box.querySelector("input.slider");
				if (!input || input.disabled) {
					box.classList.remove("near-thumb");
					return;
				}
				const min = Number(input.min) || 0;
				const max = Number(input.max);
				const val = Number(input.value);
				if (!Number.isFinite(max) || max <= min) {
					box.classList.remove("near-thumb");
					return;
				}
				const rect = input.getBoundingClientRect();
				const frac = Math.min(Math.max((val - min) / (max - min), 0), 1);
				const thumbX = rect.left + frac * rect.width;
				const reach = Math.min(20, Math.max(12, rect.width * 0.18));
				box.classList.toggle("near-thumb", Math.abs(clientX - thumbX) <= reach);
			};
			document.addEventListener(
				"pointermove",
				(e) => {
					const box = e.target?.closest
						? e.target.closest(".slider-box")
						: null;
					if (hoveredBox && hoveredBox !== box) {
						hoveredBox.classList.remove("near-thumb");
					}
					hoveredBox = box;
					if (box) {
						updateProximity(box, e.clientX);
					}
				},
				{ passive: true },
			);
			document.addEventListener(
				"pointerdown",
				(e) => {
					if (e.button !== 0) return;
					const input = e.target?.closest
						? e.target.closest(".slider-box input.slider")
						: null;
					if (!input || input.disabled) return;
					draggingBox = input.closest(".slider-box");
					if (draggingBox) {
						draggingBox.classList.add("dragging-slider");
					}
				},
				true,
			);
			const clearDrag = () => {
				if (draggingBox) {
					draggingBox.classList.remove("dragging-slider");
					draggingBox = null;
				}
			};
			document.addEventListener("pointerup", clearDrag, true);
			document.addEventListener("pointercancel", clearDrag, true);
			document.addEventListener("mouseleave", () => {
				if (hoveredBox) {
					hoveredBox.classList.remove("near-thumb");
					hoveredBox = null;
				}
			});
		}
	}

	// Sends "cancel" when a right click or the system cancels a drag of the progress slider, and
	// "commit" when the drag ends.
	function watchScrub(send) {
		if (!window.__ffplayxScrubBridge) {
			window.__ffplayxScrubBridge = true;
			let active = false;
			let cancelled = false;
			document.addEventListener(
				"pointerdown",
				(e) => {
					if (
						e.button === 0 &&
						e.target &&
						e.target.classList &&
						e.target.classList.contains("progress")
					) {
						active = true;
						cancelled = false;
					} else if (active && e.button === 2) {
						e.preventDefault();
						e.stopPropagation();
						if (!cancelled) {
							cancelled = true;
							send("cancel");
						}
					}
				},
				true,
			);
			document.addEventListener(
				"contextmenu",
				(e) => {
					if (active || cancelled) {
						e.preventDefault();
						e.stopPropagation();
						if (active && !cancelled) {
							cancelled = true;
							send("cancel");
						}
					}
				},
				true,
			);
			document.addEventListener(
				"pointerup",
				(e) => {
					if (active && e.button === 0) {
						const wasCancelled = cancelled;
						active = false;
						cancelled = false;
						if (!wasCancelled) {
							send("commit");
						}
					}
				},
				true,
			);
			document.addEventListener(
				"pointercancel",
				() => {
					if (active) {
						active = false;
						cancelled = false;
						send("cancel");
					}
				},
				true,
			);
		}
	}
})();
