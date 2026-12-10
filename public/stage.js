// What the page does with the picture of the stage, for both targets, beside public/ui.js: stepping a video frame by frame, saving a picture of the stage, and measuring what the statistics panel shows. The page loads it after public/ui.js, whose `__ffplayxUi` calls these functions too; the desktop window runs both from its <head>, so it holds no closing script tag.
(() => {
	const frameTimes = new WeakMap();

	// Measures the time between the frames of the video of the stage while it plays, for `stepFrame`: browsers do not tell a video's frame rate. A busy browser may present only every other frame, without counting the rest as presented or as dropped, so the time between two presented frames is a whole number of frames. The shortest such time since the video loaded holds the fewest; the frames that the browser decoded over three quarters of a second or more, a rough rate, tell how many, which a guess off by a quarter still rounds to.
	function watchFrames() {
		const video = document.querySelector("video.picture");
		if (!video?.requestVideoFrameCallback || video.__ffplayxFrames) return;
		// What the measure holds, which the smoke test reports when a step goes wrong.
		const seen = { least: Number.POSITIVE_INFINITY, per: 1, count: 0, span: 0 };
		video.__ffplayxFrames = seen;
		const decoded = () =>
			video.getVideoPlaybackQuality?.().totalVideoFrames ?? 0;
		let last = null;
		// How long the video has played on since it started or jumped; the count of decoded frames waits a quarter of a second, past the frames that the browser decodes ahead as it starts.
		let settle = 0;
		let span = 0;
		let count = 0;
		const restart = () => {
			last = null;
			settle = 0;
			span = 0;
			count = 0;
		};
		video.addEventListener("seeking", restart);
		video.addEventListener("emptied", () => {
			restart();
			seen.least = Number.POSITIVE_INFINITY;
			seen.per = 1;
			frameTimes.delete(video);
		});
		const onFrame = (_now, meta) => {
			const now = {
				time: meta.mediaTime,
				frames: meta.presentedFrames,
				decoded: decoded(),
			};
			// A frame shown while paused comes of a seek or a step, whose seeking event may come only after it, with the frames decoded again from a key frame.
			if (video.paused || video.seeking) restart();
			else if (last) {
				const time = now.time - last.time;
				// Up to half a second, two frames at 4 a second; anything else is a jump.
				if (now.frames > last.frames && time > 0.004 && time < 0.5) {
					// The shortest time between two frames shown one after the other is the time of a frame, unless the screen never shows them all.
					seen.least = Math.min(seen.least, time);
					if (settle < 0.25) settle += time;
					else {
						span += time;
						count += now.decoded - last.decoded;
					}
				} else if (now.frames > last.frames) restart();
			}
			if (!video.paused && !video.seeking) last = now;
			if (Number.isFinite(seen.least)) {
				// How many frames the shortest time holds, as the count of decoded frames last told, which holds across seeks.
				if (span >= 0.75 && count > 0) {
					seen.per = Math.max(1, Math.round((seen.least * count) / span));
					seen.span = span;
					seen.count = count;
				}
				const step = seen.least / seen.per;
				// Between 250 and 5 frames a second.
				if (step > 0.004 && step < 0.2) frameTimes.set(video, step);
			}
			video.requestVideoFrameCallback(onFrame);
		};
		video.requestVideoFrameCallback(onFrame);
	}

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

	let frames = 0;
	let framesSince = 0;
	let framesUntil = 0;
	const countFrame = (now) => {
		frames++;
		if (now < framesUntil) requestAnimationFrame(countFrame);
		else framesSince = 0;
	};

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
				`requests=${(draw.fetches / span).toFixed(1)}`,
				`draws=${(draw.draws / span).toFixed(1)}`,
				`empty=${(draw.s204 / span).toFixed(1)}`,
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

	// Keeps the screen on while `keepAwake` asks for "screen". The browser lets go of the lock whenever the page hides, so it is asked for again when the page shows; `watchAwake` starts that, and its `send` hears, once, why the browser refuses.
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

	// Draws what the stage shows, the picture or the visuals without the controls, into a PNG at the stage's size in device pixels. The page downloads it as `name`; the desktop window, which has no downloads, sends it as a data URL. Sends "error:<reason>" if it cannot, and "saved" once the page saved it.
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
