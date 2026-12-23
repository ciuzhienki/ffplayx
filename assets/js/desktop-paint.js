// Paints what the engine sends, as src/engine/payload.rs packs it, on the canvases of the stage. The constant `K` of its kinds and modes comes before this script, `desktop-gl.js` and `desktop-canvas.js`, which asks for the payloads, after it.

// Gives `canvas` its size in pixels, which empties it, and returns whether it changed.
const fit = (canvas, width, height) => {
	if (canvas.width === width && canvas.height === height) return false;
	canvas.width = width;
	canvas.height = height;
	return true;
};

// The colors of a bar where both channels reach, and above that, where only the left or the right does. Each is as light as it is high.
const RAMPS = [
	[1, 1, 1],
	[1, 0, 128 / 255],
	[0, 1, 128 / 255],
];

const BAR_BYTES = 13;
const CAP_ROWS = 2;

// Walks the rectangles of the bars in a layer, from `low` to `high` rows above the bottom: `ramp` gets those of a color of `RAMPS`, and `cap` the markers of the peaks, with their color at full light and how light it is.
const eachBox = ({ view, at, count, height }, ramp, cap) => {
	for (let p = at; p < at + BAR_BYTES * count; p += BAR_BYTES) {
		const x = view.getUint16(p, true);
		const width = view.getUint16(p + 2, true);
		const left = view.getUint16(p + 4, true);
		const right = view.getUint16(p + 6, true);
		const both = Math.min(left, right);
		const top = Math.max(left, right);
		if (both > 0) ramp(x, width, both, 0, 0);
		if (top > both) ramp(x, width, top, both, left > right ? 1 : 2);
		const low = view.getUint16(p + 8, true);
		const high = Math.min(height, low + CAP_ROWS);
		const r = view.getUint8(p + 10);
		const g = view.getUint8(p + 11);
		const b = view.getUint8(p + 12);
		const peak = Math.max(r, g, b);
		if (low > 0 && high > low && peak > 0)
			cap(x, width, high, low, r / peak, g / peak, b / peak, peak / 255);
	}
};

// A painter draws on one canvas: `take` gets what the engine sent, and `paint`, where it has one, shows it. Those in 2D are for a web view without WebGL, and for the visuals over another, whose canvas is clear where they are black.
const flatBars = (canvas) => {
	const context = canvas.getContext("2d");
	if (!context) return null;
	let ramps = [];
	let rows = 0;
	return {
		backend: "(2d)",
		take(layer) {
			const { width, height } = layer;
			if (!fit(canvas, width, height)) context.clearRect(0, 0, width, height);
			if (rows !== height) {
				rows = height;
				ramps = RAMPS.map((color) => {
					const ramp = context.createLinearGradient(0, height, 0, 0);
					const rgb = color.map((c) => 255 * c);
					ramp.addColorStop(0, `rgba(${rgb},0)`);
					ramp.addColorStop(1, `rgba(${rgb},1)`);
					return ramp;
				});
			}
			const box = (x, wide, high, low, fill) => {
				context.fillStyle = fill;
				context.fillRect(x, height - high, wide, high - low);
			};
			eachBox(
				layer,
				(x, wide, high, low, ramp) => box(x, wide, high, low, ramps[ramp]),
				(x, wide, high, low, r, g, b, light) => {
					const rgb = [r, g, b].map((c) => Math.round(255 * c));
					box(x, wide, high, low, `rgba(${rgb},${light})`);
				},
			);
		},
	};
};

// Pixels. An opaque canvas clears to black.
const flatImage = (canvas, alpha = false) => {
	const context = canvas.getContext("2d", { alpha });
	if (!context) return null;
	return {
		backend: "",
		take({ width, height, clear, rects, view }) {
			if (!fit(canvas, width, height) && clear)
				context.clearRect(0, 0, width, height);
			for (const {
				at,
				bytes,
				place: [x, y, w, h],
			} of rects) {
				const pixels = new Uint8ClampedArray(view.buffer, at, bytes);
				context.putImageData(new ImageData(pixels, w, h), x, y);
			}
		},
	};
};

const flatOverlay = (canvas) => flatImage(canvas, true);

const layerCanvas = (order) =>
	document.getElementById(`ffplayx-layer-${order}`);

// Paints payloads on the canvases of `stage`, and notes in `stats` how.
// biome-ignore lint/correctness/noUnusedVariables: desktop-canvas.js calls it.
const createPainter = (stage, stats) => {
	const painters = new WeakMap();
	// A canvas keeps the first kind of context that it gets, so it keeps its painter as well: the first of `kinds` that works, or none.
	const painterOf = (canvas, ...kinds) => {
		if (!painters.has(canvas)) {
			let painter = null;
			for (const create of kinds) painter ??= create(canvas);
			painters.set(canvas, painter);
		}
		return painters.get(canvas);
	};
	const pictureOf = (canvas) =>
		painterOf(canvas, GL_PAINTERS.picture, flatImage);
	const groundOf = (canvas) => painterOf(canvas, GL_PAINTERS.ground, flatImage);

	const paintPicture = (view, planes) => {
		stats.mode = planes ? "video:yuv-gl" : "video:rgba-2d";
		const canvas = document.getElementById("ffplayx-picture");
		const painter = canvas && pictureOf(canvas);
		// The first picture may come before the engine knows what the canvas takes; then it comes again.
		if (!painter || planes !== Boolean(painter.planes)) return;
		const width = view.getUint32(1, true);
		const height = view.getUint32(5, true);
		const flags = view.getUint8(9);
		const at = 10;
		const all = { at, bytes: 4 * width * height, place: [0, 0, width, height] };
		painter.take({ width, height, flags, rects: [all], view, at });
		painter.paint?.();
	};

	// Returns the painter that took the bars: that of the visual below, or that of their own canvas, which else steps aside, hidden, so that the compositor skips it.
	const takeBars = (layer, canvas, over) => {
		const ground = over ? layerCanvas(0) : null;
		const below = ground && !ground.hidden ? groundOf(ground) : null;
		const visibility = below?.takeBars ? "hidden" : "";
		if (canvas.style.visibility !== visibility)
			canvas.style.visibility = visibility;
		if (below?.takeBars) {
			below.takeBars(layer, canvas);
			return below;
		}
		const own = painterOf(canvas, GL_PAINTERS.bars, flatBars);
		own?.take(layer);
		return own;
	};

	const takePixels = (layer, canvas, order) => {
		const painter =
			order === 0 ? groundOf(canvas) : painterOf(canvas, flatOverlay);
		painter?.take(layer);
		return painter;
	};

	const paintVisuals = (view) => {
		const layers = view.getUint8(1);
		const painted = new Set();
		let at = 2;
		for (let i = 0; i < layers; i++) {
			const order = view.getUint8(at);
			const mode = view.getUint8(at + 1);
			const layer = {
				width: view.getUint32(at + 2, true),
				height: view.getUint32(at + 6, true),
				clear: view.getUint8(at + 10) !== 0,
				count: view.getUint16(at + 11, true),
				rects: [],
				view,
				at: at + 13,
			};
			at = layer.at;
			const canvas = layerCanvas(order);
			if (mode !== K.layerRects) {
				at += BAR_BYTES * layer.count;
				if (canvas)
					painted.add(takeBars(layer, canvas, mode === K.layerBarsOverlay));
				continue;
			}
			for (let r = 0; r < layer.count; r++) {
				const place = [0, 4, 8, 12].map((o) => view.getUint32(at + o, true));
				const bytes = 4 * place[2] * place[3];
				layer.rects.push({ at: at + 16, bytes, place });
				at += 16 + bytes;
			}
			if (canvas) painted.add(takePixels(layer, canvas, order));
		}
		let backend = "";
		for (const painter of painted) {
			painter?.paint?.();
			backend ||= painter?.backend ?? "";
		}
		stats.mode = `visuals:${layers}${backend}`;
	};

	return {
		// Whether the picture can come in planes, which spares the engine the conversion to RGBA.
		takesPlanes: (canvas) => Boolean(pictureOf(canvas)?.planes),
		paint(payload) {
			const view = new DataView(payload);
			const kind = view.getUint8(0);
			if (kind === K.frameVisuals) paintVisuals(view);
			else paintPicture(view, kind === K.frameVideoYuv);
		},
		// Shows again what the canvases hold.
		repaint() {
			for (const canvas of stage.querySelectorAll("canvas"))
				painters.get(canvas)?.paint?.();
		},
		// Starts over on a canvas that lost its context.
		forget: (canvas) => painters.delete(canvas),
	};
};
