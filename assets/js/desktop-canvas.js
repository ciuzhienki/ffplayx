if (!window.__ffplayxCanvasLoop) {
	window.__ffplayxCanvasLoop = true;
	let lastVideoSeq = 0n;
	let glState = null;
	let glTried = false;

	const initGl = (canvas) => {
		if (glTried) return glState;
		glTried = true;
		const opts = {
			alpha: false,
			antialias: false,
			depth: false,
			stencil: false,
		};
		const gl =
			canvas.getContext("webgl", opts) || canvas.getContext("webgl2", opts);
		if (!gl) return null;
		const compile = (type, src) => {
			const sh = gl.createShader(type);
			gl.shaderSource(sh, src);
			gl.compileShader(sh);
			if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) return null;
			return sh;
		};
		const vs = compile(
			gl.VERTEX_SHADER,
			`
            attribute vec2 a_pos;
            varying vec2 v_uv;
            void main() {
                v_uv = vec2(a_pos.x * 0.5 + 0.5, 0.5 - a_pos.y * 0.5);
                gl_Position = vec4(a_pos, 0.0, 1.0);
            }
        `,
		);
		const fs = compile(
			gl.FRAGMENT_SHADER,
			`
            precision mediump float;
            varying vec2 v_uv;
            uniform sampler2D u_y;
            uniform sampler2D u_u;
            uniform sampler2D u_v;
            uniform float u_bt709;
            uniform float u_full;
            void main() {
                float y = texture2D(u_y, v_uv).r;
                float u = texture2D(u_u, v_uv).r - (128.0 / 255.0);
                float v = texture2D(u_v, v_uv).r - (128.0 / 255.0);
                if (u_full < 0.5) {
                    y = (y - 16.0 / 255.0) * (255.0 / 219.0);
                    u = u * (255.0 / 224.0);
                    v = v * (255.0 / 224.0);
                }
                vec3 rgb = u_bt709 > 0.5
                    ? vec3(y + 1.5748 * v, y - 0.187324 * u - 0.468124 * v, y + 1.8556 * u)
                    : vec3(y + 1.402 * v, y - 0.344136 * u - 0.714136 * v, y + 1.772 * u);
                gl_FragColor = vec4(clamp(rgb, 0.0, 1.0), 1.0);
            }
        `,
		);
		if (!vs || !fs) return null;
		const prog = gl.createProgram();
		gl.attachShader(prog, vs);
		gl.attachShader(prog, fs);
		gl.linkProgram(prog);
		if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) return null;
		gl.useProgram(prog);
		const buf = gl.createBuffer();
		gl.bindBuffer(gl.ARRAY_BUFFER, buf);
		gl.bufferData(
			gl.ARRAY_BUFFER,
			new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]),
			gl.STATIC_DRAW,
		);
		const loc = gl.getAttribLocation(prog, "a_pos");
		gl.enableVertexAttribArray(loc);
		gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
		const makeTex = (unit, name) => {
			const tex = gl.createTexture();
			gl.activeTexture(gl.TEXTURE0 + unit);
			gl.bindTexture(gl.TEXTURE_2D, tex);
			gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
			gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
			gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
			gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
			gl.uniform1i(gl.getUniformLocation(prog, name), unit);
			return tex;
		};
		gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
		glState = {
			gl,
			texY: makeTex(0, "u_y"),
			texU: makeTex(1, "u_u"),
			texV: makeTex(2, "u_v"),
			uBt709: gl.getUniformLocation(prog, "u_bt709"),
			uFull: gl.getUniformLocation(prog, "u_full"),
			w: 0,
			h: 0,
		};
		return glState;
	};

	const drawStats = {
		fetches: 0,
		draws: 0,
		s204: 0,
		bars: 0,
		bytes: 0,
		lastBytes: 0,
		fetchMsSum: 0,
		fetchMsMax: 0,
		paintMsSum: 0,
		paintMsMax: 0,
		mode: "idle",
		w: 0,
		h: 0,
		sh: 0,
		dpr: 1,
	};
	window.__ffplayxDrawStats = drawStats;

	let emptyStreak = 0;
	let idleTimer = 0;
	// When the next draw of the visuals is due, by the clock of the animation frames, as the engine said: a frame before it would ask for nothing, so it passes without asking. 0 asks on the next frame.
	let dueAt = 0;
	// The time between animation frames, from which the page estimates the frame of the display, as FrameClock of src/viz/pacing.rs does: each gap lasts a whole number of frames, as many as it is long against one frame, the middle of the shortest gaps. The engine locks its columns to the frame once the page sends it, and a display whose refresh varies gives none.
	const frameGaps = [];
	let lastFrameTime = 0;
	const frameEstimate = () => {
		if (frameGaps.length < 8) return 0;
		const shortest = Math.min(...frameGaps);
		const single = frameGaps
			.filter((gap) => gap <= shortest * 1.5)
			.sort((a, b) => a - b);
		const unit = single[Math.floor(single.length / 2)] ?? shortest;
		let time = 0;
		let frames = 0;
		let whole = 0;
		for (const gap of frameGaps) {
			const n = Math.round(gap / unit);
			if (n >= 1 && n <= 8 && Math.abs(gap / unit - n) <= 0.25) {
				time += gap;
				frames += n;
				whole++;
			}
		}
		return whole * 4 >= frameGaps.length * 3 ? time / frames : 0;
	};
	let rafId = 0;
	let fetching = false;
	let wokenWhileFetching = false;
	let specGlCache = null;
	let layer1Standalone = false;
	const layerCtx = new Map();
	const barsGl = new Map();
	const barGrads = new Map();
	const barPrevTop = new Map();
	const barPrevOverlay = new Map();

	const fillBarVerts = (holder, gl, ch, overlay, count, bytes, view, off) => {
		// At most 3 disjoint quads per bar (both + left/right + cap), 6 vertices * 6 floats each.
		const needed = count * 3 * 36;
		if (needed > holder.barsData.length) {
			let cap = Math.max(holder.barsData.length, 1024);
			while (cap < needed) cap *= 2;
			holder.barsData = new Float32Array(cap);
			gl.bindBuffer(gl.ARRAY_BUFFER, holder.barsBuf);
			gl.bufferData(
				gl.ARRAY_BUFFER,
				holder.barsData.byteLength,
				gl.DYNAMIC_DRAW,
			);
		}
		const d = holder.barsData;
		const invCh = 1 / ch;
		const inv255 = 1 / 255;
		const midB = 128 / 255;
		let f = 0;
		const pushQuad = (x0, y0, x1, y1, tr, tg, tb, ta, br, bg, bb, ba) => {
			d[f++] = x0;
			d[f++] = y0;
			d[f++] = tr;
			d[f++] = tg;
			d[f++] = tb;
			d[f++] = ta;
			d[f++] = x1;
			d[f++] = y0;
			d[f++] = tr;
			d[f++] = tg;
			d[f++] = tb;
			d[f++] = ta;
			d[f++] = x0;
			d[f++] = y1;
			d[f++] = br;
			d[f++] = bg;
			d[f++] = bb;
			d[f++] = ba;
			d[f++] = x0;
			d[f++] = y1;
			d[f++] = br;
			d[f++] = bg;
			d[f++] = bb;
			d[f++] = ba;
			d[f++] = x1;
			d[f++] = y0;
			d[f++] = tr;
			d[f++] = tg;
			d[f++] = tb;
			d[f++] = ta;
			d[f++] = x1;
			d[f++] = y1;
			d[f++] = br;
			d[f++] = bg;
			d[f++] = bb;
			d[f++] = ba;
		};
		for (let b = 0, p = off; b < count; b++, p += 13) {
			const x0 = view.getUint16(p, true);
			const x1 = x0 + view.getUint16(p + 2, true);
			const lh = view.getUint16(p + 4, true);
			const rh = view.getUint16(p + 6, true);
			const lo = Math.min(lh, rh);
			if (lo > 0) {
				const t0 = lo * invCh;
				pushQuad(
					x0,
					ch - lo,
					x1,
					ch,
					t0,
					t0,
					t0,
					overlay ? t0 : 1,
					0,
					0,
					0,
					overlay ? 0 : 1,
				);
			}
			if (lh > rh) {
				const t0 = lh * invCh;
				const t1 = rh * invCh;
				pushQuad(
					x0,
					ch - lh,
					x1,
					ch - rh,
					t0,
					0,
					midB * t0,
					overlay ? t0 : 1,
					t1,
					0,
					midB * t1,
					overlay ? t1 : 1,
				);
			} else if (rh > lh) {
				const t0 = rh * invCh;
				const t1 = lh * invCh;
				pushQuad(
					x0,
					ch - rh,
					x1,
					ch - lh,
					0,
					t0,
					midB * t0,
					overlay ? t0 : 1,
					0,
					t1,
					midB * t1,
					overlay ? t1 : 1,
				);
			}
			const cap = view.getUint16(p + 8, true);
			if (cap > 0) {
				const yEnd = ch - cap;
				const yStart = Math.max(0, yEnd - 2);
				if (yEnd > yStart) {
					const r = bytes[p + 10];
					const gr = bytes[p + 11];
					const bl = bytes[p + 12];
					const aByte = overlay ? Math.max(r, gr, bl) : 255;
					if (aByte > 0) {
						const rf = r * inv255;
						const gf = gr * inv255;
						const bf = bl * inv255;
						const af = aByte * inv255;
						pushQuad(x0, yStart, x1, yEnd, rf, gf, bf, af, rf, gf, bf, af);
					}
				}
			}
		}
		if (f > 0) {
			gl.bindBuffer(gl.ARRAY_BUFFER, holder.barsBuf);
			gl.bufferSubData(gl.ARRAY_BUFFER, 0, d.subarray(0, f));
		}
		return f / 6;
	};

	const getSpecGl = (canvas) => {
		if (!canvas) return null;
		if (specGlCache && specGlCache.canvas === canvas) return specGlCache.state;
		const opts = {
			alpha: false,
			premultipliedAlpha: false,
			antialias: false,
			depth: false,
			stencil: false,
		};
		const gl =
			canvas.getContext("webgl", opts) || canvas.getContext("webgl2", opts);
		if (!gl) {
			specGlCache = { canvas, state: null };
			return null;
		}
		const compile = (type, src) => {
			const sh = gl.createShader(type);
			gl.shaderSource(sh, src);
			gl.compileShader(sh);
			if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) return null;
			return sh;
		};
		const link = (vsSrc, fsSrc) => {
			const vs = compile(gl.VERTEX_SHADER, vsSrc);
			const fs = compile(gl.FRAGMENT_SHADER, fsSrc);
			if (!vs || !fs) return null;
			const prog = gl.createProgram();
			gl.attachShader(prog, vs);
			gl.attachShader(prog, fs);
			gl.linkProgram(prog);
			if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) return null;
			return prog;
		};
		const specProg = link(
			`
            attribute vec2 a_pos;
            varying vec2 v_uv;
            void main() {
                v_uv = vec2(a_pos.x * 0.5 + 0.5, 0.5 - a_pos.y * 0.5);
                gl_Position = vec4(a_pos, 0.0, 1.0);
            }
        `,
			`
            precision mediump float;
            varying vec2 v_uv;
            uniform sampler2D u_tex;
            void main() {
                gl_FragColor = vec4(texture2D(u_tex, v_uv).rgb, 1.0);
            }
        `,
		);
		const barsProg = link(
			`
            attribute vec2 a_pos;
            attribute vec4 a_color;
            uniform vec2 u_size;
            varying vec4 v_color;
            void main() {
                vec2 ndc = (a_pos / u_size) * 2.0;
                gl_Position = vec4(ndc.x - 1.0, 1.0 - ndc.y, 0.0, 1.0);
                v_color = a_color;
            }
        `,
			`
            precision mediump float;
            varying vec4 v_color;
            void main() {
                gl_FragColor = v_color;
            }
        `,
		);
		if (!specProg || !barsProg) {
			specGlCache = { canvas, state: null };
			return null;
		}
		const quadBuf = gl.createBuffer();
		gl.bindBuffer(gl.ARRAY_BUFFER, quadBuf);
		gl.bufferData(
			gl.ARRAY_BUFFER,
			new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]),
			gl.STATIC_DRAW,
		);
		const tex = gl.createTexture();
		gl.activeTexture(gl.TEXTURE0);
		gl.bindTexture(gl.TEXTURE_2D, tex);
		gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
		gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
		gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
		gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
		gl.pixelStorei(gl.UNPACK_ALIGNMENT, 1);
		gl.useProgram(specProg);
		gl.uniform1i(gl.getUniformLocation(specProg, "u_tex"), 0);

		const barsBuf = gl.createBuffer();
		gl.bindBuffer(gl.ARRAY_BUFFER, barsBuf);
		const barsData = new Float32Array(4096 * 6);
		gl.bufferData(gl.ARRAY_BUFFER, barsData.byteLength, gl.DYNAMIC_DRAW);
		gl.disable(gl.DEPTH_TEST);

		const state = {
			gl,
			specProg,
			barsProg,
			sPos: gl.getAttribLocation(specProg, "a_pos"),
			bPos: gl.getAttribLocation(barsProg, "a_pos"),
			bCol: gl.getAttribLocation(barsProg, "a_color"),
			uSize: gl.getUniformLocation(barsProg, "u_size"),
			quadBuf,
			tex,
			barsBuf,
			barsData,
			barsVerts: 0,
			w: 0,
			h: 0,
		};
		specGlCache = { canvas, state };
		return state;
	};

	const renderSpecGl = (sgl) => {
		const gl = sgl.gl;
		if (sgl.w <= 0 || sgl.h <= 0) return;
		const layer1 = document.getElementById("ffplayx-layer-1");
		const barsVisible = !!(layer1 && !layer1.hidden);
		if (!barsVisible) sgl.barsVerts = 0;

		gl.useProgram(sgl.specProg);
		gl.bindBuffer(gl.ARRAY_BUFFER, sgl.quadBuf);
		gl.enableVertexAttribArray(sgl.sPos);
		gl.vertexAttribPointer(sgl.sPos, 2, gl.FLOAT, false, 0, 0);
		if (sgl.bCol >= 0 && sgl.bCol !== sgl.sPos) {
			gl.disableVertexAttribArray(sgl.bCol);
		}
		gl.activeTexture(gl.TEXTURE0);
		gl.bindTexture(gl.TEXTURE_2D, sgl.tex);
		gl.disable(gl.BLEND);
		gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);

		if (barsVisible && sgl.barsVerts > 0) {
			gl.useProgram(sgl.barsProg);
			gl.bindBuffer(gl.ARRAY_BUFFER, sgl.barsBuf);
			gl.enableVertexAttribArray(sgl.bPos);
			gl.vertexAttribPointer(sgl.bPos, 2, gl.FLOAT, false, 24, 0);
			gl.enableVertexAttribArray(sgl.bCol);
			gl.vertexAttribPointer(sgl.bCol, 4, gl.FLOAT, false, 24, 8);
			gl.enable(gl.BLEND);
			gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
			gl.drawArrays(gl.TRIANGLES, 0, sgl.barsVerts);
			gl.disable(gl.BLEND);
		}
	};

	const getBarsGl = (order, canvas) => {
		if (!canvas) return null;
		const cached = barsGl.get(order);
		if (cached && cached.canvas === canvas) return cached.state;
		const opts = {
			alpha: true,
			premultipliedAlpha: true,
			antialias: false,
			depth: false,
			stencil: false,
		};
		const gl =
			canvas.getContext("webgl", opts) || canvas.getContext("webgl2", opts);
		if (!gl) {
			barsGl.set(order, { canvas, state: null });
			return null;
		}
		const compile = (type, src) => {
			const sh = gl.createShader(type);
			gl.shaderSource(sh, src);
			gl.compileShader(sh);
			if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) return null;
			return sh;
		};
		const vs = compile(
			gl.VERTEX_SHADER,
			`
            attribute vec2 a_pos;
            attribute vec4 a_color;
            uniform vec2 u_size;
            varying vec4 v_color;
            void main() {
                vec2 ndc = (a_pos / u_size) * 2.0;
                gl_Position = vec4(ndc.x - 1.0, 1.0 - ndc.y, 0.0, 1.0);
                v_color = a_color;
            }
        `,
		);
		const fs = compile(
			gl.FRAGMENT_SHADER,
			`
            precision mediump float;
            varying vec4 v_color;
            void main() {
                gl_FragColor = v_color;
            }
        `,
		);
		if (!vs || !fs) {
			barsGl.set(order, { canvas, state: null });
			return null;
		}
		const prog = gl.createProgram();
		gl.attachShader(prog, vs);
		gl.attachShader(prog, fs);
		gl.linkProgram(prog);
		if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
			barsGl.set(order, { canvas, state: null });
			return null;
		}
		gl.useProgram(prog);
		gl.disable(gl.BLEND);
		gl.disable(gl.DEPTH_TEST);
		const barsBuf = gl.createBuffer();
		gl.bindBuffer(gl.ARRAY_BUFFER, barsBuf);
		const barsData = new Float32Array(4096 * 6);
		gl.bufferData(gl.ARRAY_BUFFER, barsData.byteLength, gl.DYNAMIC_DRAW);
		const aPos = gl.getAttribLocation(prog, "a_pos");
		const aCol = gl.getAttribLocation(prog, "a_color");
		gl.enableVertexAttribArray(aPos);
		gl.vertexAttribPointer(aPos, 2, gl.FLOAT, false, 24, 0);
		gl.enableVertexAttribArray(aCol);
		gl.vertexAttribPointer(aCol, 4, gl.FLOAT, false, 24, 8);
		const state = {
			gl,
			barsBuf,
			barsData,
			uSize: gl.getUniformLocation(prog, "u_size"),
			w: 0,
			h: 0,
			verts: 0,
			overlay: false,
		};
		barsGl.set(order, { canvas, state });
		return state;
	};

	const drawBarsGl = (
		bgl,
		canvas,
		cw,
		ch,
		overlay,
		count,
		bytes,
		view,
		off,
	) => {
		const gl = bgl.gl;
		if (canvas.width !== cw || canvas.height !== ch) {
			canvas.width = cw;
			canvas.height = ch;
		}
		if (bgl.w !== cw || bgl.h !== ch) {
			gl.viewport(0, 0, cw, ch);
			gl.uniform2f(bgl.uSize, cw, ch);
			bgl.w = cw;
			bgl.h = ch;
		}
		bgl.verts = fillBarVerts(bgl, gl, ch, overlay, count, bytes, view, off);
		bgl.overlay = overlay;
		paintBarsGl(bgl);
	};

	const paintBarsGl = (bgl) => {
		const gl = bgl.gl;
		gl.clearColor(0, 0, 0, bgl.overlay ? 0 : 1);
		gl.clear(gl.COLOR_BUFFER_BIT);
		if (bgl.verts > 0) {
			gl.drawArrays(gl.TRIANGLES, 0, bgl.verts);
		}
	};

	// The WebGL canvases keep no picture once the page shows it (no `preserveDrawingBuffer`, which would cost a copy of every frame), so `snapshot` of public/stage.js calls this first, in the same task, to paint them again from the textures and vertices they still hold.
	window.__ffplayxRepaint = () => {
		if (glState && glState.w > 0 && glState.h > 0) {
			glState.gl.drawArrays(glState.gl.TRIANGLE_STRIP, 0, 4);
		}
		if (specGlCache?.state) renderSpecGl(specGlCache.state);
		for (const { state } of barsGl.values()) {
			if (state && state.w > 0 && state.h > 0) paintBarsGl(state);
		}
	};

	const getLayerCtx = (order, canvas) => {
		if (!canvas) return null;
		const cached = layerCtx.get(order);
		if (cached && cached.canvas === canvas) return cached.ctx;
		// Layer 0 (spectrogram) is always opaque; disabling alpha skips full-screen blending.
		const ctx =
			order === 0
				? canvas.getContext("2d", { alpha: false }) || canvas.getContext("2d")
				: canvas.getContext("2d");
		if (ctx) layerCtx.set(order, { canvas, ctx });
		return ctx;
	};

	const getBarGrads = (order, ctx, ch, overlay) => {
		let g = barGrads.get(order);
		if (g && g.ctx === ctx && g.ch === ch && g.overlay === overlay) return g;
		const make = (r, gr, b) => {
			const grad = ctx.createLinearGradient(0, ch, 0, 0);
			if (overlay) {
				grad.addColorStop(0, `rgba(${r},${gr},${b},0)`);
				grad.addColorStop(1, `rgba(${r},${gr},${b},1)`);
			} else {
				grad.addColorStop(0, "rgb(0,0,0)");
				grad.addColorStop(1, `rgb(${r},${gr},${b})`);
			}
			return grad;
		};
		g = {
			ctx,
			ch,
			overlay,
			both: make(255, 255, 255),
			left: make(255, 0, 128),
			right: make(0, 255, 128),
		};
		barGrads.set(order, g);
		return g;
	};

	const hasVisibleVisual = () => {
		const box = document.querySelector(".visuals");
		if (!box || box.hidden) return false;
		for (let i = 0; i < box.children.length; i++) {
			if (!box.children[i].hidden) return true;
		}
		return false;
	};

	const wakeLoop = () => {
		emptyStreak = 0;
		dueAt = 0;
		// A second rAF chain would double the polling until the page reloads.
		if (fetching) {
			wokenWhileFetching = true;
			return;
		}
		if (idleTimer) {
			clearTimeout(idleTimer);
			idleTimer = 0;
		}
		if (!rafId) rafId = requestAnimationFrame(drawLoop);
	};
	window.__ffplayxWakeDraw = wakeLoop;

	const scheduleNext = (delayMs) => {
		if (delayMs > 0) {
			idleTimer = setTimeout(() => {
				idleTimer = 0;
				rafId = requestAnimationFrame(drawLoop);
			}, delayMs);
		} else {
			rafId = requestAnimationFrame(drawLoop);
		}
	};

	const stageEl = document.querySelector(".stage");
	if (stageEl && typeof MutationObserver !== "undefined") {
		new MutationObserver((records) => {
			// Of the nodes that come and go, only canvases of the visuals matter; captions change their text all the time.
			const relevant = records.some(
				(r) =>
					r.type === "attributes" || r.target.classList?.contains("visuals"),
			);
			if (!relevant) return;
			const layer1 = document.getElementById("ffplayx-layer-1");
			if (
				specGlCache?.state &&
				layer1?.hidden &&
				specGlCache.state.barsVerts > 0
			) {
				specGlCache.state.barsVerts = 0;
				renderSpecGl(specGlCache.state);
			}
			wakeLoop();
		}).observe(stageEl, {
			attributes: true,
			attributeFilter: ["hidden"],
			// Another visual of a group takes a new canvas, which may come hidden.
			childList: true,
			subtree: true,
		});
	}
	window.addEventListener("resize", wakeLoop, { passive: true });
	document.addEventListener("pointerup", wakeLoop, { passive: true });
	document.addEventListener("keydown", wakeLoop, { passive: true });

	// Only requestAnimationFrame calls it, with the time of the frame, which ticks with the display; the engine steps the visuals by it, rather than by when each request reaches it.
	const drawLoop = async (frameTime) => {
		rafId = 0;
		const gap = frameTime - lastFrameTime;
		lastFrameTime = frameTime;
		if (gap >= 2 && gap <= 100) {
			frameGaps.push(gap);
			if (frameGaps.length > 32) frameGaps.shift();
		}
		if (dueAt && frameTime + 0.01 < dueAt) {
			rafId = requestAnimationFrame(drawLoop);
			return;
		}
		const stage = document.querySelector(".stage");
		const pic = document.getElementById("ffplayx-picture");
		if (!stage || !pic) {
			scheduleNext(100);
			return;
		}
		const showVideo = !pic.hidden;
		if (!showVideo && !hasVisibleVisual()) {
			drawStats.mode = "none";
			return;
		}
		const gls = showVideo ? initGl(pic) : glState;
		const preferYuv = gls ? 1 : 0;
		const dpr = Math.min(window.devicePixelRatio || 1, 2);
		const w = Math.max(
			0,
			Math.round(stage.clientWidth * (showVideo ? dpr : 1)),
		);
		const h = Math.max(
			0,
			Math.round(stage.clientHeight * (showVideo ? dpr : 1)),
		);
		const sh = Math.max(
			0,
			Math.round(window.screen ? window.screen.height : 0),
		);
		drawStats.w = w;
		drawStats.h = h;
		drawStats.sh = sh;
		drawStats.dpr = window.devicePixelRatio || 1;
		let nextMs = 0;
		let park = false;
		fetching = true;
		const frameMs = frameEstimate();
		try {
			const url = `/ffplayx/frame?w=${w}&h=${h}&sh=${sh}&video=${showVideo ? 1 : 0}&yuv=${preferYuv}&vseq=${lastVideoSeq}&t=${frameTime}${frameMs ? `&fi=${frameMs.toFixed(3)}` : ""}`;
			const tFetch = performance.now();
			const resp = await fetch(url);
			const fetchMs = performance.now() - tFetch;
			drawStats.fetches++;
			drawStats.fetchMsSum += fetchMs;
			if (fetchMs > drawStats.fetchMsMax) drawStats.fetchMsMax = fetchMs;
			nextMs = Number(resp.headers.get("X-Next-Ms")) || 0;
			const due = Number(resp.headers.get("X-Due-Ms") ?? Number.NaN);
			dueAt = Number.isFinite(due) ? frameTime + due : 0;
			if (resp.status === 200) {
				const buf = await resp.arrayBuffer();
				const bytes = new Uint8Array(buf);
				if (bytes.length === 0 || bytes[0] === K.frameIdle) {
					park = true;
					dueAt = 0;
					return;
				}
				emptyStreak = 0;
				const tPaint = performance.now();
				const view = new DataView(buf);
				const kind = bytes[0];
				drawStats.draws++;
				drawStats.bytes += bytes.length;
				drawStats.lastBytes = bytes.length;
				if (kind === K.frameVideoYuv && gls && bytes.length >= 18) {
					drawStats.mode = "video:yuv-gl";
					lastVideoSeq = view.getBigUint64(1, true);
					const vw = view.getUint32(9, true);
					const vh = view.getUint32(13, true);
					const flags = bytes[17];
					const yLen = vw * vh;
					const cw = vw >> 1;
					const ch = vh >> 1;
					const cLen = cw * ch;
					if (vw > 0 && vh > 0 && bytes.length >= 18 + yLen + 2 * cLen) {
						const gl = gls.gl;
						const resized = gls.w !== vw || gls.h !== vh;
						if (resized) {
							pic.width = vw;
							pic.height = vh;
							gl.viewport(0, 0, vw, vh);
							gls.w = vw;
							gls.h = vh;
						}
						const upload = (unit, tex, pw, ph, off, len) => {
							gl.activeTexture(gl.TEXTURE0 + unit);
							gl.bindTexture(gl.TEXTURE_2D, tex);
							const slice = new Uint8Array(buf, off, len);
							if (resized) {
								gl.texImage2D(
									gl.TEXTURE_2D,
									0,
									gl.LUMINANCE,
									pw,
									ph,
									0,
									gl.LUMINANCE,
									gl.UNSIGNED_BYTE,
									slice,
								);
							} else {
								gl.texSubImage2D(
									gl.TEXTURE_2D,
									0,
									0,
									0,
									pw,
									ph,
									gl.LUMINANCE,
									gl.UNSIGNED_BYTE,
									slice,
								);
							}
						};
						upload(0, gls.texY, vw, vh, 18, yLen);
						upload(1, gls.texU, cw, ch, 18 + yLen, cLen);
						upload(2, gls.texV, cw, ch, 18 + yLen + cLen, cLen);
						gl.uniform1f(gls.uBt709, flags & 1 ? 1.0 : 0.0);
						gl.uniform1f(gls.uFull, flags & 2 ? 1.0 : 0.0);
						gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
					}
				} else if (kind === K.frameVideo && bytes.length >= 17) {
					drawStats.mode = "video:rgba-2d";
					lastVideoSeq = view.getBigUint64(1, true);
					const vw = view.getUint32(9, true);
					const vh = view.getUint32(13, true);
					if (vw > 0 && vh > 0 && bytes.length >= 17 + vw * vh * 4) {
						if (pic.width !== vw || pic.height !== vh) {
							pic.width = vw;
							pic.height = vh;
						}
						const ctx = pic.getContext("2d");
						if (ctx) {
							const slice = new Uint8ClampedArray(buf, 17, vw * vh * 4);
							ctx.putImageData(new ImageData(slice, vw, vh), 0, 0);
						}
					}
				} else if (kind === K.frameVisuals && bytes.length >= 2) {
					const layers = bytes[1];
					let backend = "";
					let specGlDirty = null;
					const layer0 = document.getElementById("ffplayx-layer-0");
					const specVisible = !!(layer0 && !layer0.hidden);
					let off = 2;
					for (let i = 0; i < layers && off + 13 <= bytes.length; i++) {
						const order = bytes[off];
						const mode = bytes[off + 1];
						const cw = view.getUint32(off + 2, true);
						const ch = view.getUint32(off + 6, true);
						const clear = bytes[off + 10] !== 0;
						const count = view.getUint16(off + 11, true);
						off += 13;
						const canvas = document.getElementById(`ffplayx-layer-${order}`);
						if (mode === K.layerBarsOpaque || mode === K.layerBarsOverlay) {
							const overlay = mode === K.layerBarsOverlay;
							const byteLen = count * 13;
							const sgl = overlay && specVisible ? getSpecGl(layer0) : null;
							if (sgl && cw > 0 && ch > 0 && off + byteLen <= bytes.length) {
								// Composite overlay bars onto the opaque spectrogram WebGL canvas in a single GPU pass, avoiding a second full-screen compositor surface. The bars' own canvas, painted while they showed alone, steps aside: hidden, so the compositor skips it, rather than resized to nothing under a live WebGL context.
								if (layer1Standalone && canvas) {
									canvas.style.visibility = "hidden";
									layer1Standalone = false;
								}
								const gl = sgl.gl;
								if (layer0.width !== cw || layer0.height !== ch) {
									layer0.width = cw;
									layer0.height = ch;
								}
								if (sgl.w !== cw || sgl.h !== ch) {
									gl.viewport(0, 0, cw, ch);
									gl.useProgram(sgl.barsProg);
									gl.uniform2f(sgl.uSize, cw, ch);
									gl.activeTexture(gl.TEXTURE0);
									gl.bindTexture(gl.TEXTURE_2D, sgl.tex);
									gl.texImage2D(
										gl.TEXTURE_2D,
										0,
										gl.RGBA,
										cw,
										ch,
										0,
										gl.RGBA,
										gl.UNSIGNED_BYTE,
										null,
									);
									sgl.w = cw;
									sgl.h = ch;
								}
								sgl.barsVerts = fillBarVerts(
									sgl,
									gl,
									ch,
									true,
									count,
									bytes,
									view,
									off,
								);
								specGlDirty = sgl;
								backend = "(gl1)";
								drawStats.bars = count;
							} else {
								const bgl = getBarsGl(order, canvas);
								if (bgl && cw > 0 && ch > 0 && off + byteLen <= bytes.length) {
									backend = "(gl)";
									drawStats.bars = count;
									layer1Standalone = true;
									canvas.style.visibility = "";
									drawBarsGl(
										bgl,
										canvas,
										cw,
										ch,
										overlay,
										count,
										bytes,
										view,
										off,
									);
								} else {
									const ctx = getLayerCtx(order, canvas);
									if (canvas) canvas.style.visibility = "";
									if (canvas && (canvas.width !== cw || canvas.height !== ch)) {
										canvas.width = cw;
										canvas.height = ch;
									}
									if (
										ctx &&
										cw > 0 &&
										ch > 0 &&
										off + byteLen <= bytes.length
									) {
										backend = "(2d)";
										const fullClear =
											clear || barPrevOverlay.get(order) !== overlay;
										barPrevOverlay.set(order, overlay);
										const prevTop = fullClear
											? 0
											: (barPrevTop.get(order) ?? 0);
										const clearY = Math.max(0, Math.min(ch, prevTop));
										if (clearY < ch) {
											if (overlay) {
												ctx.clearRect(0, clearY, cw, ch - clearY);
											} else {
												ctx.fillStyle = "#000";
												ctx.fillRect(0, clearY, cw, ch - clearY);
											}
										}
										let minTop = ch;
										if (count > 0) {
											const g = getBarGrads(order, ctx, ch, overlay);
											let hasBoth = false;
											let hasLeft = false;
											let hasRight = false;
											ctx.beginPath();
											for (let b = 0, p = off; b < count; b++, p += 13) {
												const lh = view.getUint16(p + 4, true);
												const rh = view.getUint16(p + 6, true);
												const lo = Math.min(lh, rh);
												if (lo > 0) {
													const y = ch - lo;
													if (y < minTop) minTop = y;
													ctx.rect(
														view.getUint16(p, true),
														y,
														view.getUint16(p + 2, true),
														lo,
													);
													hasBoth = true;
												}
											}
											if (hasBoth) {
												ctx.fillStyle = g.both;
												ctx.fill();
											}
											ctx.beginPath();
											for (let b = 0, p = off; b < count; b++, p += 13) {
												const lh = view.getUint16(p + 4, true);
												const rh = view.getUint16(p + 6, true);
												if (lh > rh) {
													const y = ch - lh;
													if (y < minTop) minTop = y;
													ctx.rect(
														view.getUint16(p, true),
														y,
														view.getUint16(p + 2, true),
														lh - rh,
													);
													hasLeft = true;
												}
											}
											if (hasLeft) {
												ctx.fillStyle = g.left;
												ctx.fill();
											}
											ctx.beginPath();
											for (let b = 0, p = off; b < count; b++, p += 13) {
												const lh = view.getUint16(p + 4, true);
												const rh = view.getUint16(p + 6, true);
												if (rh > lh) {
													const y = ch - rh;
													if (y < minTop) minTop = y;
													ctx.rect(
														view.getUint16(p, true),
														y,
														view.getUint16(p + 2, true),
														rh - lh,
													);
													hasRight = true;
												}
											}
											if (hasRight) {
												ctx.fillStyle = g.right;
												ctx.fill();
											}
											for (let b = 0, p = off; b < count; b++, p += 13) {
												const cap = view.getUint16(p + 8, true);
												if (cap > 0) {
													const yEnd = ch - cap;
													const yStart = Math.max(0, yEnd - 2);
													if (yEnd > yStart) {
														if (yStart < minTop) minTop = yStart;
														const bx = view.getUint16(p, true);
														const bw = view.getUint16(p + 2, true);
														const r = bytes[p + 10];
														const gr = bytes[p + 11];
														const bl = bytes[p + 12];
														if (overlay) {
															const a = Math.max(r, gr, bl);
															if (a > 0) {
																const s = 255 / a;
																ctx.fillStyle = `rgba(${Math.round(r * s)},${Math.round(gr * s)},${Math.round(bl * s)},${(a / 255).toFixed(3)})`;
																ctx.fillRect(bx, yStart, bw, yEnd - yStart);
															}
														} else {
															ctx.fillStyle = `rgb(${r},${gr},${bl})`;
															ctx.fillRect(bx, yStart, bw, yEnd - yStart);
														}
													}
												}
											}
										}
										barPrevTop.set(order, minTop);
									}
								}
							}
							off += byteLen;
						} else {
							const sgl = order === 0 ? getSpecGl(canvas) : null;
							if (sgl && cw > 0 && ch > 0) {
								const gl = sgl.gl;
								const resized = sgl.w !== cw || sgl.h !== ch;
								if (canvas.width !== cw || canvas.height !== ch) {
									canvas.width = cw;
									canvas.height = ch;
								}
								if (resized) {
									gl.viewport(0, 0, cw, ch);
									gl.useProgram(sgl.barsProg);
									gl.uniform2f(sgl.uSize, cw, ch);
									sgl.w = cw;
									sgl.h = ch;
									sgl.barsVerts = 0;
								}
								gl.activeTexture(gl.TEXTURE0);
								gl.bindTexture(gl.TEXTURE_2D, sgl.tex);
								if (resized || clear) {
									gl.texImage2D(
										gl.TEXTURE_2D,
										0,
										gl.RGBA,
										cw,
										ch,
										0,
										gl.RGBA,
										gl.UNSIGNED_BYTE,
										null,
									);
								}
								for (let r = 0; r < count && off + 16 <= bytes.length; r++) {
									const x = view.getUint32(off, true);
									const y = view.getUint32(off + 4, true);
									const rw = view.getUint32(off + 8, true);
									const rh = view.getUint32(off + 12, true);
									off += 16;
									const len = rw * rh * 4;
									if (off + len > bytes.length) break;
									if (rw > 0 && rh > 0) {
										const slice = new Uint8Array(buf, off, len);
										gl.texSubImage2D(
											gl.TEXTURE_2D,
											0,
											x,
											y,
											rw,
											rh,
											gl.RGBA,
											gl.UNSIGNED_BYTE,
											slice,
										);
									}
									off += len;
								}
								specGlDirty = sgl;
								if (!backend) backend = "(gl1)";
							} else {
								// A picture in place of the bars, such as the persistence spectrum, draws on its own canvas: bars that the spectrogram canvas composited go.
								if (order !== 0) {
									if (canvas) canvas.style.visibility = "";
									layer1Standalone = true;
									if (specGlCache?.state && specGlCache.state.barsVerts > 0) {
										specGlCache.state.barsVerts = 0;
										specGlDirty = specGlCache.state;
									}
								}
								const ctx = getLayerCtx(order, canvas);
								if (canvas && (canvas.width !== cw || canvas.height !== ch)) {
									canvas.width = cw;
									canvas.height = ch;
								} else if (
									ctx &&
									clear &&
									cw > 0 &&
									ch > 0 &&
									mode === K.layerRects
								) {
									if (order === 0) {
										ctx.fillStyle = "#000";
										ctx.fillRect(0, 0, cw, ch);
									} else {
										ctx.clearRect(0, 0, cw, ch);
									}
								}
								for (let r = 0; r < count && off + 16 <= bytes.length; r++) {
									const x = view.getUint32(off, true);
									const y = view.getUint32(off + 4, true);
									const rw = view.getUint32(off + 8, true);
									const rh = view.getUint32(off + 12, true);
									off += 16;
									const len = rw * rh * 4;
									if (off + len > bytes.length) break;
									if (ctx && rw > 0 && rh > 0) {
										const slice = new Uint8ClampedArray(buf, off, len);
										ctx.putImageData(new ImageData(slice, rw, rh), x, y);
									}
									off += len;
								}
							}
						}
					}
					if (specGlDirty) {
						renderSpecGl(specGlDirty);
					}
					drawStats.mode = `visuals:${layers}${backend}`;
				}
				const paintMs = performance.now() - tPaint;
				drawStats.paintMsSum += paintMs;
				if (paintMs > drawStats.paintMsMax) drawStats.paintMsMax = paintMs;
			} else {
				drawStats.s204++;
				emptyStreak = Math.min(emptyStreak + 1, 16);
			}
		} catch (_) {
			emptyStreak = Math.min(emptyStreak + 1, 16);
			dueAt = 0;
		} finally {
			fetching = false;
			if (wokenWhileFetching) {
				wokenWhileFetching = false;
				park = false;
				emptyStreak = 0;
				nextMs = 0;
				dueAt = 0;
			}
			if (!park) {
				scheduleNext(emptyStreak >= 8 ? Math.max(nextMs, 50) : nextMs);
			}
		}
	};
	rafId = requestAnimationFrame(drawLoop);
}
