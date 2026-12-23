// The painters of `desktop-paint.js`, which comes before in the same script, that draw with WebGL. Their canvases keep no picture once the page shows it (no `preserveDrawingBuffer`, which would cost a copy of every frame), so `paint` can draw it again from the textures and corners that they still hold.

// The context of `canvas`, or null where it can have none, or lost it and waits for `webglcontextrestored`.
const openGl = (canvas, alpha) => {
	const options = { alpha, antialias: false, depth: false, stencil: false };
	const gl = canvas.getContext("webgl", options);
	return gl?.isContextLost() === false ? gl : null;
};

const fitGl = (gl, [width, height]) => {
	fit(gl.canvas, width, height);
	gl.viewport(0, 0, width, height);
};

// A program and the triangles that it draws. Each corner has a place and `paint` numbers of what shows there: a point of the texture, or a color.
const createProgram = (gl, vertex, fragment, paint) => {
	const program = gl.createProgram();
	for (const [type, source] of [
		[gl.VERTEX_SHADER, vertex],
		[gl.FRAGMENT_SHADER, fragment],
	]) {
		const shader = gl.createShader(type);
		gl.shaderSource(shader, `precision highp float;${source}`);
		gl.compileShader(shader);
		gl.attachShader(program, shader);
	}
	gl.bindAttribLocation(program, 0, "a_place");
	gl.bindAttribLocation(program, 1, "a_paint");
	gl.linkProgram(program);
	if (!gl.getProgramParameter(program, gl.LINK_STATUS)) return null;
	gl.enableVertexAttribArray(0);
	gl.enableVertexAttribArray(1);
	const buffer = gl.createBuffer();
	const uniforms = new Map();
	let corners = 0;
	return {
		// Sets the uniform `name`, whose type is that of a `gl.uniform` function, such as "2f".
		set(name, type, ...values) {
			if (!uniforms.has(name))
				uniforms.set(name, gl.getUniformLocation(program, name));
			gl.useProgram(program);
			gl[`uniform${type}`](uniforms.get(name), ...values);
		},
		load(data) {
			gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
			gl.bufferData(gl.ARRAY_BUFFER, data, gl.DYNAMIC_DRAW);
			corners = data.length / (2 + paint);
		},
		draw() {
			const bytes = 4 * (2 + paint);
			gl.useProgram(program);
			gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
			gl.vertexAttribPointer(0, 2, gl.FLOAT, false, bytes, 0);
			gl.vertexAttribPointer(1, paint, gl.FLOAT, false, bytes, 8);
			gl.drawArrays(gl.TRIANGLES, 0, corners);
		},
	};
};

const IMAGE_VERTEX = `
attribute vec2 a_place;
attribute vec2 a_paint;
varying vec2 v_point;
void main() {
	v_point = a_paint;
	gl_Position = vec4(a_place, 0.0, 1.0);
}`;

const IMAGE_FRAGMENT = `
varying vec2 v_point;
uniform sampler2D u_image;
void main() {
	gl_FragColor = vec4(texture2D(u_image, v_point).rgb, 1.0);
}`;

const PICTURE_FRAGMENT = `
varying vec2 v_point;
uniform sampler2D u_y;
uniform sampler2D u_u;
uniform sampler2D u_v;
uniform float u_bt709;
uniform float u_full;
void main() {
	float y = texture2D(u_y, v_point).r;
	float u = texture2D(u_u, v_point).r - 128.0 / 255.0;
	float v = texture2D(u_v, v_point).r - 128.0 / 255.0;
	if (u_full < 0.5) {
		y = (y - 16.0 / 255.0) * (255.0 / 219.0);
		u = u * (255.0 / 224.0);
		v = v * (255.0 / 224.0);
	}
	vec3 rgb = u_bt709 > 0.5
		? vec3(y + 1.5748 * v, y - 0.187324 * u - 0.468124 * v, y + 1.8556 * u)
		: vec3(y + 1.402 * v, y - 0.344136 * u - 0.714136 * v, y + 1.772 * u);
	gl_FragColor = vec4(clamp(rgb, 0.0, 1.0), 1.0);
}`;

// Places count up from the bottom left corner, in the pixels of `u_size`.
const BARS_VERTEX = `
attribute vec2 a_place;
attribute vec4 a_paint;
uniform vec2 u_size;
varying vec4 v_color;
void main() {
	v_color = a_paint;
	gl_Position = vec4(a_place / u_size * 2.0 - 1.0, 0.0, 1.0);
}`;

const BARS_FRAGMENT = `
varying vec4 v_color;
void main() {
	gl_FragColor = v_color;
}`;

// The whole canvas, which shows a texture turned clockwise by `turns` quarters.
const imageCorners = (turns) => {
	const data = [];
	// Two triangles between the corners 0 to 3, which count by rows from the top left.
	for (const corner of [0, 1, 2, 2, 1, 3]) {
		let [x, y] = [corner & 1, corner >> 1];
		data.push(2 * x - 1, 1 - 2 * y);
		// The top left corner shows the bottom left of the texture after one.
		for (let i = 0; i < turns; i++) [x, y] = [y, 1 - x];
		data.push(x, y);
	}
	return new Float32Array(data);
};

// Binds a new texture to `unit`, where it stays. It blends neighbors only where the canvas has another size.
const addTexture = (gl, unit) => {
	gl.activeTexture(gl.TEXTURE0 + unit);
	gl.bindTexture(gl.TEXTURE_2D, gl.createTexture());
	gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
	gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
	gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
};

// Gives the bound texture its size, and its pixels unless they are null, which leaves it black.
const sizeTexture = (gl, format, [w, h], pixels) =>
	gl.texImage2D(
		gl.TEXTURE_2D,
		0,
		format,
		w,
		h,
		0,
		format,
		gl.UNSIGNED_BYTE,
		pixels,
	);

const fillTexture = (gl, format, [x, y, w, h], pixels) =>
	gl.texSubImage2D(
		gl.TEXTURE_2D,
		0,
		x,
		y,
		w,
		h,
		format,
		gl.UNSIGNED_BYTE,
		pixels,
	);

// The bars of a layer as triangles. Their colors are multiplied by their opacity, so black adds nothing to what is below.
const createBoxes = (gl) => {
	const program = createProgram(gl, BARS_VERTEX, BARS_FRAGMENT, 4);
	if (!program) return null;
	let data = new Float32Array(0);
	let used = 0;
	const corner = (x, row, r, g, b, light) => {
		data[used++] = x;
		data[used++] = row;
		data[used++] = r * light;
		data[used++] = g * light;
		data[used++] = b * light;
		data[used++] = light;
	};
	const box = (x, width, high, low, r, g, b, above, below) => {
		corner(x, high, r, g, b, above);
		corner(x + width, high, r, g, b, above);
		corner(x, low, r, g, b, below);
		corner(x, low, r, g, b, below);
		corner(x + width, high, r, g, b, above);
		corner(x + width, low, r, g, b, below);
	};
	return {
		take(layer) {
			const { width, height, count } = layer;
			// Three boxes a bar at most, each of six corners.
			const most = count * 3 * 6 * 6;
			if (data.length < most) data = new Float32Array(2 * most);
			used = 0;
			eachBox(
				layer,
				(x, wide, high, low, ramp) => {
					const [r, g, b] = RAMPS[ramp];
					box(x, wide, high, low, r, g, b, high / height, low / height);
				},
				(x, wide, high, low, r, g, b, light) =>
					box(x, wide, high, low, r, g, b, light, light),
			);
			program.load(data.subarray(0, used));
			program.set("u_size", "2f", width, height);
		},
		draw: program.draw,
	};
};

// biome-ignore lint/correctness/noUnusedVariables: desktop-paint.js takes them.
const GL_PAINTERS = {
	// The picture of a video, from its planes.
	picture(canvas) {
		const gl = openGl(canvas, false);
		const image = gl && createProgram(gl, IMAGE_VERTEX, PICTURE_FRAGMENT, 2);
		if (!image) return null;
		gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
		for (const [unit, name] of ["u_y", "u_u", "u_v"].entries()) {
			addTexture(gl, unit);
			image.set(name, "1i", unit);
		}
		let size = [0, 0];
		let look = 0;
		return {
			planes: true,
			take({ width, height, flags, view, at }) {
				if (look !== flags || !size[0]) {
					look = flags;
					image.set("u_bt709", "1f", flags & 1);
					image.set("u_full", "1f", (flags >> 1) & 1);
					image.load(imageCorners(flags >> 2));
				}
				const resized = width !== size[0] || height !== size[1];
				size = [width, height];
				const half = [width >> 1, height >> 1];
				let start = at;
				for (const [unit, [w, h]] of [size, half, half].entries()) {
					const plane = new Uint8Array(view.buffer, start, w * h);
					start += plane.length;
					gl.activeTexture(gl.TEXTURE0 + unit);
					if (resized) sizeTexture(gl, gl.LUMINANCE, [w, h], plane);
					else fillTexture(gl, gl.LUMINANCE, [0, 0, w, h], plane);
				}
			},
			paint() {
				const [width, height] = size;
				const onSide = (look >> 2) & 1;
				fitGl(gl, onSide ? [height, width] : size);
				image.draw();
			},
		};
	},

	// The visual over time, whose rectangles come as they change. Bars over it are drawn into it as well, which spares the compositor a second canvas as large as the window.
	ground(canvas) {
		const gl = openGl(canvas, false);
		const image = gl && createProgram(gl, IMAGE_VERTEX, IMAGE_FRAGMENT, 2);
		const boxes = gl && createBoxes(gl);
		if (!image || !boxes) return null;
		addTexture(gl, 0);
		image.load(imageCorners(0));
		gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
		let size = [0, 0];
		// The bars over it: their own canvas, and the size that they are drawn for. The picture may have fewer rows, which then stretch.
		let bars = null;
		return {
			backend: "(gl1)",
			take({ width, height, clear, rects, view }) {
				if (clear || width !== size[0] || height !== size[1]) {
					size = [width, height];
					sizeTexture(gl, gl.RGBA, size, null);
				}
				for (const { at, bytes, place } of rects)
					fillTexture(
						gl,
						gl.RGBA,
						place,
						new Uint8Array(view.buffer, at, bytes),
					);
			},
			takeBars(layer, own) {
				bars = { own, size: [layer.width, layer.height] };
				boxes.take(layer);
			},
			paint() {
				// Another visual in place of the bars takes a new canvas.
				if (!bars?.own.isConnected || bars.own.hidden) bars = null;
				fitGl(gl, bars?.size ?? size);
				gl.disable(gl.BLEND);
				image.draw();
				if (!bars) return;
				gl.enable(gl.BLEND);
				boxes.draw();
			},
		};
	},

	// Bars on their own canvas.
	bars(canvas) {
		const gl = openGl(canvas, true);
		const boxes = gl && createBoxes(gl);
		if (!boxes) return null;
		let size = [0, 0];
		return {
			backend: "(gl)",
			take(layer) {
				size = [layer.width, layer.height];
				boxes.take(layer);
			},
			paint() {
				fitGl(gl, size);
				gl.clear(gl.COLOR_BUFFER_BIT);
				boxes.draw();
			},
		};
	},
};
