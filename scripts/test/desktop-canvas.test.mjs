// Run the desktop renderer with a controllable frame clock and asset handler.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { runInNewContext } from "node:vm";

const script = (name) =>
	readFileSync(
		new URL(`../../assets/js/desktop-${name}.js`, import.meta.url),
		"utf8",
	);
// In the order of src/desktop.rs.
const source = ["paint", "gl", "canvas"].map(script).join("");
const idle = () => new Response(new Uint8Array([0]));
const picture = () => new Response(new Uint8Array([2, 0]));

function page() {
	const window = new EventTarget();
	const document = new EventTarget();
	const stage = Object.assign(new EventTarget(), {
		clientWidth: 320,
		clientHeight: 180,
	});
	document.querySelector = (selector) => (selector === ".stage" ? stage : {});
	document.getElementById = (id) =>
		id === "ffplayx-picture" ? { hidden: true } : null;
	stage.querySelectorAll = () => [];
	let mutate;
	let time = 0;
	let id = 0;
	const frames = new Map();
	const timers = new Map();
	const requests = [];
	runInNewContext(source, {
		K: { frameIdle: 0, frameVisuals: 2 },
		window,
		document,
		console,
		MutationObserver: class {
			constructor(changed) {
				mutate = changed;
			}
			observe() {}
		},
		performance: { now: () => time },
		AbortController,
		requestAnimationFrame: (fn) => {
			frames.set(++id, fn);
			return id;
		},
		cancelAnimationFrame: (key) => frames.delete(key),
		setTimeout: (fn, ms) => {
			timers.set(++id, { fn, ms });
			return id;
		},
		clearTimeout: (key) => timers.delete(key),
		fetch: (path, { signal }) =>
			new Promise((resolve) => {
				const query = new URL(path, "http://localhost").searchParams;
				requests.push({ query, signal, resolve });
			}),
	});
	return {
		frames,
		timers,
		window,
		stage,
		mutate: (...records) => mutate(records),
		visible(show) {
			document.hidden = !show;
			document.dispatchEvent(new Event("visibilitychange"));
		},
		frame(elapsed = 20) {
			assert.equal(frames.size, 1, "only one animation loop");
			const [[key, draw]] = frames;
			frames.delete(key);
			time += elapsed;
			const done = draw(time);
			assert.equal(requests.length, 1);
			return { ...requests.pop(), done };
		},
	};
}

test("a parked background loop wakes with the full picture", async () => {
	const p = page();
	p.visible(false);
	const hidden = p.frame();
	assert.equal(hidden.query.get("hidden"), "1");
	hidden.resolve(idle());
	await hidden.done;
	assert.equal(p.frames.size + p.timers.size, 0);
	p.visible(true);
	const shown = p.frame();
	assert.equal(shown.query.has("hidden"), false);
	assert.equal(shown.query.get("repaint"), "1");
	shown.resolve(picture());
	await shown.done;
	const next = p.frame();
	assert.equal(next.query.has("repaint"), false);
	next.resolve(idle());
	await next.done;
	assert.equal(p.frames.size + p.timers.size, 0);
});

test("a response body left behind by a minimize cannot paint or restart the loop", async () => {
	const p = page();
	const old = p.frame();
	const body = Promise.withResolvers();
	const reading = Promise.withResolvers();
	old.resolve({
		status: 200,
		headers: new Headers(),
		arrayBuffer: () => {
			reading.resolve();
			return body.promise;
		},
	});
	await reading.promise;
	p.visible(false);
	p.visible(true);
	assert.ok(old.signal.aborted);
	const current = p.frame();
	body.resolve(await picture().arrayBuffer());
	await old.done;
	assert.equal(p.window.__ffplayxDrawStats.draws, 0);
	assert.equal(p.frames.size, 0);
	p.window.__ffplayxWakeDraw();
	current.resolve(idle());
	await current.done;
	assert.equal(p.frames.size, 1, "wake during an idle response is kept");
});

test("a stalled request recovers even without a visibility event", async () => {
	const p = page();
	const stalled = p.frame();
	const [timeout] = p.timers.values();
	assert.ok(timeout.ms > 0);
	timeout.fn();
	assert.ok(stalled.signal.aborted);
	const current = p.frame();
	assert.equal(current.query.get("repaint"), "1");
	current.resolve(picture());
	await current.done;
	stalled.resolve(idle());
	await stalled.done;
	assert.equal(p.frames.size, 1);
});

test("an animation frame after a long gap restores the picture without a focus event", async () => {
	const p = page();
	const first = p.frame();
	first.resolve(picture());
	await first.done;
	const next = p.frame(60000);
	assert.equal(next.query.get("repaint"), "1");
	next.resolve(idle());
	await next.done;
	assert.equal(p.frames.size + p.timers.size, 0);
});

test("context restoration replaces a pending frame with a repaint", async () => {
	const p = page();
	const lost = new Event("webglcontextlost", { cancelable: true });
	p.stage.dispatchEvent(lost);
	assert.ok(lost.defaultPrevented);
	p.stage.dispatchEvent(new Event("webglcontextrestored"));
	const restored = p.frame();
	assert.equal(restored.query.get("repaint"), "1");
	restored.resolve(picture());
	await restored.done;
	assert.equal(p.frames.size, 1);
});

test("a window without area asks for nothing until it has one", async () => {
	const p = page();
	const first = p.frame();
	first.resolve(picture());
	await first.done;
	p.stage.clientHeight = 0;
	const [[key, draw]] = p.frames;
	p.frames.delete(key);
	await draw(40);
	assert.equal(p.frames.size + p.timers.size, 0);
	p.stage.clientHeight = 180;
	p.window.dispatchEvent(new Event("resize"));
	const next = p.frame();
	assert.equal(next.query.get("h"), "180");
	next.resolve(idle());
	await next.done;
});

test("a new canvas gets the whole picture, and captions draw nothing", async () => {
	const p = page();
	const first = p.frame();
	first.resolve(idle());
	await first.done;
	const record = (visuals, addedNodes) => ({
		type: "childList",
		target: { matches: () => visuals },
		addedNodes,
	});
	p.mutate(record(false, [{}]));
	assert.equal(p.frames.size, 0);
	p.mutate(record(true, [{}]));
	const next = p.frame();
	assert.equal(next.query.get("repaint"), "1");
	next.resolve(idle());
	await next.done;
});

// Runs `code` after the painters, with WebGL that notes the numbers it gets.
function paint(code, canvases = {}) {
	const loads = [];
	const known = {
		getProgramParameter: () => true,
		isContextLost: () => false,
		bufferData: (_target, data) => loads.push([...data]),
	};
	const gl = new Proxy(known, {
		get: (own, name) =>
			own[name] ?? (/^[A-Z_0-9]+$/.test(name) ? name : () => ({})),
		set: (own, name, value) => {
			own[name] = value;
			return true;
		},
	});
	const canvas = (extra) => {
		const made = { style: {}, hidden: false, isConnected: true, ...extra };
		made.getContext = (kind) =>
			kind === "webgl" ? Object.assign(gl, { canvas: made }) : null;
		return made;
	};
	const elements = Object.fromEntries(
		Object.entries(canvases).map(([id, extra]) => [id, canvas(extra)]),
	);
	const stats = {};
	const painter = runInNewContext(
		`${script("paint")}${script("gl")};createPainter(stage, stats)`,
		{
			K: {
				frameVideo: 1,
				frameVisuals: 2,
				frameVideoYuv: 3,
				layerRects: 0,
				layerBarsOverlay: 2,
			},
			document: { getElementById: (id) => elements[id] ?? null },
			stage: { querySelectorAll: () => Object.values(elements) },
			stats,
		},
	);
	code(painter, elements);
	return { loads, stats };
}

test("a video that lies on its side is turned upright", () => {
	const payload = new Uint8Array([
		3,
		4,
		0,
		0,
		0,
		2,
		0,
		0,
		0,
		1 << 2,
		...Array(12),
	]);
	const { loads, stats } = paint(
		(painter, { "ffplayx-picture": picture }) => {
			assert.ok(painter.takesPlanes(picture));
			painter.paint(payload.buffer);
			assert.deepEqual([picture.width, picture.height], [2, 4]);
		},
		{ "ffplayx-picture": {} },
	);
	assert.equal(stats.mode, "video:yuv-gl");
	// The top left corner shows the bottom left of the frame, and the top right its top left.
	assert.deepEqual(loads.at(-1).slice(0, 8), [-1, 1, 0, 1, 1, 1, 0, 0]);
});

test("bars join the visual below at their own size, and leave it as they hide", () => {
	const u32 = (n) => [n & 255, n >> 8, 0, 0];
	const pixels = [0, 0, ...u32(8), ...u32(720), 1, 0, 0];
	const bars = [1, 2, ...u32(8), ...u32(1000), 1, 1, 0];
	const bar = [0, 0, 8, 0, 9, 0, 9, 0, 0, 0, 0, 0, 0];
	const payload = new Uint8Array([2, 2, ...pixels, ...bars, ...bar]);
	paint(
		(painter, { "ffplayx-layer-0": below, "ffplayx-layer-1": own }) => {
			painter.paint(payload.buffer);
			assert.equal(own.style.visibility, "hidden");
			assert.deepEqual([below.width, below.height], [8, 1000]);
			own.hidden = true;
			painter.repaint();
			assert.deepEqual([below.width, below.height], [8, 720]);
		},
		{ "ffplayx-layer-0": {}, "ffplayx-layer-1": {} },
	);
});

// Runs the script that applies the DOM edits of `Dioxus`, and returns what it did and what it waits for.
function edits(hidden) {
	const done = [];
	const frames = new Map();
	const timers = new Map();
	const interpreter = {
		rafEdits: () => done.push("original"),
		enqueueBytes: (bytes) => done.push(bytes),
		flushQueuedBytes: () => done.push("flush"),
		markEditsFinished: () => done.push("finish"),
	};
	runInNewContext(script("edits"), {
		window: { interpreter },
		document: { hidden },
		console,
		requestAnimationFrame: (fn) => frames.set(1, fn) && 1,
		cancelAnimationFrame: (id) => frames.delete(id),
		setTimeout: (fn) => timers.set(2, fn) && 2,
		clearTimeout: (id) => timers.delete(id),
	});
	interpreter.rafEdits("bytes");
	return { done, frames, timers };
}

test("edits come at once in a hidden page, and once in one that shows", () => {
	assert.deepEqual(edits(true).done, ["bytes", "flush", "finish"]);
	for (const first of ["frames", "timers"]) {
		const waiting = edits(false);
		assert.deepEqual(waiting.done, ["bytes"]);
		const [apply] = waiting[first].values();
		apply();
		assert.deepEqual(waiting.done, ["bytes", "flush", "finish"]);
		assert.equal(waiting.frames.size + waiting.timers.size, 0);
	}
});
