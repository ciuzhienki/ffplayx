// Asks the engine on each animation frame for what changed, and has `desktop-paint.js`, which comes before in the same script, paint it. Stops once the engine has nothing to draw, until something wakes it.
if (!window.__ffplayxCanvasLoop) {
	window.__ffplayxCanvasLoop = true;
	const stage = document.querySelector(".stage");

	// `pageStats` of public/stage.js reads these and starts them over.
	const stats = {
		fetches: 0,
		draws: 0,
		s204: 0,
		bytes: 0,
		fetchMsSum: 0,
		fetchMsMax: 0,
		paintMsSum: 0,
		paintMsMax: 0,
		mode: "idle",
	};
	const time = (what, ms) => {
		stats[`${what}MsSum`] += ms;
		stats[`${what}MsMax`] = Math.max(stats[`${what}MsMax`], ms);
	};
	window.__ffplayxDrawStats = stats;

	const painter = createPainter(stage, stats);
	// `snapshot` of public/stage.js calls this first, in the same task, as the canvases may hold no picture any more.
	window.__ffplayxRepaint = painter.repaint;

	// A gap between frames after which the canvases may have lost their picture.
	const LONG_GAP_MS = 1000;
	// How long a request may take. A web view can drop one, or its body, as the window goes out of view.
	const REQUEST_MS = 5000;

	// The loop waits for one of these at a time, as a second chain of frames would double the requests.
	let frame = 0;
	let timer = 0;
	let request = null;
	// Something changed during the request, whose answer may not show it.
	let woken = false;
	// The next request asks for the whole picture.
	let whole = false;
	// How many answers in a row brought nothing.
	let empty = 0;
	// When the next draw of the visuals is due, by the clock of the animation frames, as the engine said: a frame before it would ask for nothing, so it passes without asking. 0 asks on the next frame.
	let dueAt = 0;
	let lastFrame = 0;

	// The time between animation frames, from which the page estimates the frame of the display, as FrameClock of src/viz/pacing.rs does: each gap lasts a whole number of frames, as many as it is long against one frame, the middle of the shortest gaps. The engine locks its columns to the frame once the page sends it, and a display whose refresh varies gives none.
	const gaps = [];
	const framePeriod = () => {
		if (gaps.length < 8) return 0;
		const shortest = Math.min(...gaps);
		const single = gaps
			.filter((gap) => gap <= shortest * 1.5)
			.sort((a, b) => a - b);
		const unit = single[Math.floor(single.length / 2)] ?? shortest;
		let ms = 0;
		let frames = 0;
		let steady = 0;
		for (const gap of gaps) {
			const n = Math.round(gap / unit);
			if (n >= 1 && n <= 8 && Math.abs(gap / unit - n) <= 0.25) {
				ms += gap;
				frames += n;
				steady++;
			}
		}
		return steady * 4 >= gaps.length * 3 ? ms / frames : 0;
	};

	// Forgets the frames so far, after a time without any.
	const interrupt = () => {
		gaps.length = 0;
		whole = true;
	};

	const next = (ms) => {
		if (ms > 0) {
			timer = setTimeout(() => {
				timer = 0;
				next(0);
			}, ms);
		} else {
			frame = requestAnimationFrame(draw);
		}
	};

	const wake = () => {
		empty = 0;
		dueAt = 0;
		if (request) {
			woken = true;
			return;
		}
		clearTimeout(timer);
		timer = 0;
		if (!frame) next(0);
	};
	window.__ffplayxWakeDraw = wake;

	// Starts again with the whole picture. A frame, a request, or its body from before the window went out of view may never come, or come late, which then paints nothing.
	const restart = () => {
		if (document.hidden) return;
		cancelAnimationFrame(frame);
		frame = 0;
		request?.abort();
		request = null;
		woken = false;
		lastFrame = 0;
		interrupt();
		wake();
	};

	// What the page asks for at the frame of `now`, or null where nothing shows, or has any area: a minimized window has none on Windows.
	const query = (now) => {
		const picture = document.getElementById("ffplayx-picture");
		const shown = picture?.hidden === false;
		if (
			!shown &&
			!document.querySelector(".visuals:not([hidden]) > canvas:not([hidden])")
		)
			return null;
		const scale = shown ? Math.min(window.devicePixelRatio || 1, 2) : 1;
		const w = Math.round(stage.clientWidth * scale);
		const h = Math.round(stage.clientHeight * scale);
		if (!w || !h) return null;
		const sh = Math.round(window.screen?.height ?? 0);
		let url = `/ffplayx/frame?w=${w}&h=${h}&sh=${sh}&t=${now}`;
		if (shown) url += `&video=1&yuv=${painter.takesPlanes(picture) ? 1 : 0}`;
		const period = framePeriod();
		if (period) url += `&fi=${period.toFixed(3)}`;
		if (document.hidden) url += "&hidden=1";
		if (whole) url += "&repaint=1";
		return url;
	};

	// Only requestAnimationFrame calls it, with the time of the frame, which ticks with the display; the engine steps the visuals by it, rather than by when each request reaches it.
	const draw = async (now) => {
		frame = 0;
		const gap = now - lastFrame;
		// A compositor may stop frames, and start them again, without a focus or visibility event.
		if (lastFrame && gap > LONG_GAP_MS && !document.hidden) interrupt();
		lastFrame = now;
		if (gap >= 2 && gap <= 100) {
			gaps.push(gap);
			if (gaps.length > 32) gaps.shift();
		}
		if (now + 0.01 < dueAt) {
			next(0);
			return;
		}
		const url = query(now);
		if (!url) {
			stats.mode = "none";
			return;
		}
		const own = new AbortController();
		const { signal } = own;
		request = own;
		const timeout = setTimeout(() => {
			if (request === own) restart();
		}, REQUEST_MS);
		let wait = 0;
		let idle = false;
		try {
			const asked = performance.now();
			const answer = await fetch(url, { signal });
			if (signal.aborted) return;
			stats.fetches++;
			time("fetch", performance.now() - asked);
			wait = Number(answer.headers.get("X-Next-Ms")) || 0;
			const due = answer.headers.get("X-Due-Ms");
			dueAt = due === null ? 0 : now + Number(due);
			if (answer.status !== 200) {
				stats.s204++;
				empty++;
				return;
			}
			const payload = await answer.arrayBuffer();
			if (signal.aborted) return;
			whole = false;
			const [kind] = new Uint8Array(payload);
			idle = kind === K.frameIdle;
			if (idle) return;
			empty = 0;
			const from = performance.now();
			painter.paint(payload);
			stats.draws++;
			stats.bytes += payload.byteLength;
			time("paint", performance.now() - from);
		} catch (err) {
			if (signal.aborted) return;
			console.warn("cannot draw", err);
			whole = true;
			empty++;
			dueAt = 0;
		} finally {
			clearTimeout(timeout);
			if (request === own) {
				request = null;
				if (woken) {
					woken = false;
					wake();
				} else if (!idle) {
					next(empty >= 8 ? Math.max(wait, 50) : wait);
				}
			}
		}
	};

	new MutationObserver((records) => {
		// Of the nodes that come and go, only the canvases of the visuals matter; captions change their text all the time.
		const changes = records.filter(
			(r) => r.type === "attributes" || r.target.matches(".visuals"),
		);
		if (!changes.length) return;
		// Another visual of a group takes a new canvas, which may have missed the start of its picture.
		whole ||= changes.some((r) => r.addedNodes.length > 0);
		// The bars leave the picture below as they hide.
		painter.repaint();
		wake();
	}).observe(stage, {
		attributes: true,
		attributeFilter: ["hidden"],
		childList: true,
		subtree: true,
	});
	stage.addEventListener(
		"webglcontextlost",
		// So that it comes back.
		(event) => event.preventDefault(),
		true,
	);
	stage.addEventListener(
		"webglcontextrestored",
		({ target }) => {
			painter.forget(target);
			restart();
		},
		true,
	);
	window.addEventListener("resize", wake, { passive: true });
	document.addEventListener("pointerup", wake, { passive: true });
	document.addEventListener("keydown", wake, { passive: true });
	document.addEventListener("visibilitychange", restart);
	window.addEventListener("pageshow", restart);
	// Some window managers stop frames without changing `document.hidden`.
	window.addEventListener("focus", () => {
		if (performance.now() - lastFrame > LONG_GAP_MS) restart();
		else wake();
	});
	next(0);
}
