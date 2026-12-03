// What the page does with the picture of the stage, for both targets, beside public/ui.js:
// stepping a video frame by frame, saving a picture of the stage, and measuring what the
// statistics panel shows. The page loads it after public/ui.js, whose `__ffplayxUi` calls
// these functions too; the desktop window runs both from its <head>, so it holds no closing
// script tag.
(() => {
	// The time between two frames of each video, as `watchFrames` measures it.
	const frameTimes = new WeakMap();

	// Measures the time between the frames of the video of the stage while it plays, for
	// `stepFrame`: browsers do not tell a video's frame rate. A busy browser may present only
	// every other frame, without counting the rest as presented or as dropped, so the time
	// between two presented frames is a whole number of frames. The shortest such time since the
	// video loaded holds the fewest; the frames that the browser decoded over three quarters of a
	// second or more, a rough rate, tell how many, which a guess off by a quarter still rounds to.
	function watchFrames() {
		const video = document.querySelector("video.picture");
		if (!video?.requestVideoFrameCallback || video.__ffplayxFrames) return;
		video.__ffplayxFrames = true;
		const decoded = () => video.getVideoPlaybackQuality?.().totalVideoFrames;
		let last = null;
		// Where the count of decoded frames starts: the second frame after a seek, past the
		// frames that the browser decodes ahead before it shows the first.
		let start = null;
		let least = Number.POSITIVE_INFINITY;
		// How many frames the shortest time holds, as the count of decoded frames last told,
		// which holds across seeks.
		let per = 1;
		// A seek decodes again from a key frame, which the count of decoded frames takes in.
		video.addEventListener("seeking", () => {
			last = null;
			start = null;
		});
		video.addEventListener("emptied", () => {
			last = null;
			start = null;
			least = Number.POSITIVE_INFINITY;
			per = 1;
			frameTimes.delete(video);
		});
		const onFrame = (_now, meta) => {
			if (last) {
				const frames = meta.presentedFrames - last.frames;
				const time = (meta.mediaTime - last.time) / frames;
				// Up to half a second, two frames at 4 a second; anything longer spans a jump.
				if (frames > 0 && time > 0.004 && time < 0.5)
					least = Math.min(least, time);
				start ??= { time: meta.mediaTime, decoded: decoded() };
			}
			if (Number.isFinite(least)) {
				const span = start ? meta.mediaTime - start.time : 0;
				const count = start ? decoded() - start.decoded : 0;
				if (span >= 0.75 && count > 0)
					per = Math.max(1, Math.round((least * count) / span));
				const step = least / per;
				// Between 250 and 5 frames a second.
				if (step > 0.004 && step < 0.2) frameTimes.set(video, step);
			}
			last = { time: meta.mediaTime, frames: meta.presentedFrames };
			video.requestVideoFrameCallback(onFrame);
		};
		video.requestVideoFrameCallback(onFrame);
	}

	// Pauses the video of the stage and moves it one frame forward (`direction` 1) or back
	// (-1). Before it has played, the time of a frame is not known and a step is 1/30 s:
	// sends "guess" then, and "frame" otherwise.
	function stepFrame(direction, send) {
		const video = document.querySelector("video.picture");
		if (!video) return;
		video.pause();
		const known = frameTimes.get(video);
		send(known ? "frame" : "guess");
		const step = known ?? 1 / 30;
		const target = video.currentTime + direction * step;
		video.currentTime = Math.max(0, Math.min(target, video.duration || target));
	}

	// Animation frames counted for `pageStats`, which keeps the count going while it is asked.
	let frames = 0;
	let framesSince = 0;
	let framesUntil = 0;
	const countFrame = (now) => {
		frames++;
		if (now < framesUntil) requestAnimationFrame(countFrame);
		else framesSince = 0;
	};

	// Sends, as `key=value` pairs separated by spaces, what the page measures for the
	// statistics panel since the previous call: animation frames a second; on desktop, the
	// drawing of the canvas script (its `__ffplayxDrawStats`); and for a video of the stage,
	// the frames the browser dropped, its frame time as `watchFrames` measures it, and how
	// many seconds ahead it has loaded; and `selecting=1` while text of the panel is chosen.
	function pageStats(send) {
		const now = performance.now();
		const out = [];
		if (framesSince) {
			const span = Math.max(1, now - framesSince) / 1000;
			out.push(`fps=${(frames / span).toFixed(1)}`);
		} else {
			requestAnimationFrame(countFrame);
		}
		frames = 0;
		framesSince = now;
		framesUntil = now + 2000;

		const draw = window.__ffplayxDrawStats;
		if (draw?.since) {
			const span = Math.max(1, now - draw.since) / 1000;
			out.push(
				`draws=${(draw.draws / span).toFixed(1)}`,
				`empty=${draw.s204}`,
				`fetch=${(draw.fetches ? draw.fetchMsSum / draw.fetches : 0).toFixed(2)}`,
				`fetchMax=${draw.fetchMsMax.toFixed(1)}`,
				`paint=${(draw.draws ? draw.paintMsSum / draw.draws : 0).toFixed(2)}`,
				`paintMax=${draw.paintMsMax.toFixed(1)}`,
				`kbs=${(draw.bytes / 1024 / span).toFixed(0)}`,
				`mode=${draw.mode || "idle"}`,
			);
			for (const key of [
				"draws",
				"fetches",
				"s204",
				"bytes",
				"fetchMsSum",
				"fetchMsMax",
				"paintMsSum",
				"paintMsMax",
			])
				draw[key] = 0;
		}
		if (draw) draw.since = now;

		const video = document.querySelector("video.picture");
		if (video?.videoWidth) {
			const quality = video.getVideoPlaybackQuality?.();
			if (quality)
				out.push(
					`dropped=${quality.droppedVideoFrames}`,
					`frames=${quality.totalVideoFrames}`,
				);
			const step = frameTimes.get(video);
			if (step) out.push(`frameTime=${step.toFixed(5)}`);
			out.push(`size=${video.videoWidth}x${video.videoHeight}`);
		}
		const media = video ?? document.querySelector("audio, video");
		if (media) {
			const at = media.currentTime;
			for (let i = 0; i < media.buffered.length; i++) {
				if (media.buffered.start(i) <= at && at <= media.buffered.end(i)) {
					out.push(`ahead=${(media.buffered.end(i) - at).toFixed(1)}`);
					break;
				}
			}
		}
		// Text chosen in the panel, which a new reading would take away while it is copied.
		const chosen = window.getSelection();
		if (
			chosen &&
			!chosen.isCollapsed &&
			chosen.anchorNode?.parentElement?.closest(".stats")
		)
			out.push("selecting=1");
		send(out.join(" "));
	}

	// Keeps the screen on while `keepAwake` asks for "screen". The browser lets go of the lock
	// whenever the page hides, so it is asked for again when the page shows; `watchAwake`
	// starts that, and its `send` hears, once, why the browser refuses.
	const awake = {
		want: false,
		lock: null,
		asking: false,
		send: null,
		told: false,
	};
	const refuse = (reason) => {
		if (awake.told) return;
		awake.told = true;
		awake.send?.(reason);
	};
	async function takeLock() {
		if (!awake.want || awake.lock || awake.asking) return;
		if (document.visibilityState !== "visible") return;
		if (!navigator.wakeLock) {
			refuse("this browser has no Screen Wake Lock API");
			return;
		}
		awake.asking = true;
		try {
			const lock = await navigator.wakeLock.request("screen");
			lock.addEventListener("release", () => {
				if (awake.lock === lock) awake.lock = null;
			});
			awake.lock = lock;
			// The wish may have changed while the browser answered.
			if (!awake.want) dropLock();
		} catch (err) {
			refuse(`${err.name}: ${err.message}`);
		} finally {
			awake.asking = false;
		}
	}
	function dropLock() {
		const lock = awake.lock;
		awake.lock = null;
		lock?.release().catch((err) => refuse(`${err.name}: ${err.message}`));
	}
	function watchAwake(send) {
		awake.send = send;
		document.addEventListener("visibilitychange", takeLock);
	}
	function keepAwake(what) {
		awake.want = what === "screen";
		if (awake.want) takeLock();
		else dropLock();
	}

	// Draws what the stage shows, the picture or the visuals without the controls, into a PNG
	// at the stage's size in device pixels. The page downloads it as `name`; the desktop
	// window, which has no downloads, sends it as a data URL. Sends "error:<reason>" if it
	// cannot, and "saved" once the page saved it.
	function snapshot(name, desktop, send) {
		const stage = document.querySelector(".stage");
		if (!stage) {
			send("error:no stage");
			return;
		}
		const box = stage.getBoundingClientRect();
		const scale = window.devicePixelRatio || 1;
		const canvas = document.createElement("canvas");
		canvas.width = Math.max(1, Math.round(box.width * scale));
		canvas.height = Math.max(1, Math.round(box.height * scale));
		const context = canvas.getContext("2d");
		context.fillStyle = "#000";
		context.fillRect(0, 0, canvas.width, canvas.height);
		// The desktop window's WebGL canvases hold their picture only until it shows.
		window.__ffplayxRepaint?.();
		const parts = stage.querySelectorAll(
			"video.picture, canvas.picture, canvas.layer",
		);
		for (const part of parts) {
			if (
				part.closest("[hidden]") ||
				getComputedStyle(part).visibility === "hidden"
			)
				continue;
			const isVideo = part instanceof HTMLVideoElement;
			const width = isVideo ? part.videoWidth : part.width;
			const height = isVideo ? part.videoHeight : part.height;
			const rect = part.getBoundingClientRect();
			if (!width || !height || !rect.width || !rect.height) continue;
			// Every part fits its box keeping its proportions (`object-fit: contain`).
			const fit = Math.min(rect.width / width, rect.height / height);
			const w = width * fit;
			const h = height * fit;
			const x = rect.left - box.left + (rect.width - w) / 2;
			const y = rect.top - box.top + (rect.height - h) / 2;
			context.drawImage(part, x * scale, y * scale, w * scale, h * scale);
		}
		if (desktop) {
			try {
				send(canvas.toDataURL("image/png"));
			} catch (err) {
				send(`error:${err.message}`);
			}
			return;
		}
		canvas.toBlob((blob) => {
			if (!blob) {
				send("error:the picture is empty");
				return;
			}
			const link = document.createElement("a");
			link.href = URL.createObjectURL(blob);
			link.download = name;
			link.click();
			setTimeout(() => URL.revokeObjectURL(link.href), 60_000);
			send("saved");
		}, "image/png");
	}

	Object.assign(window.__ffplayxFunctions, {
		watchFrames,
		stepFrame,
		snapshot,
		pageStats,
		watchAwake,
		keepAwake,
	});
})();
