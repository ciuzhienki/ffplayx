#!/usr/bin/env node
// TEMPLATE MANAGED
// The WCAG checks of test/a11y, and `accessibilityChecker` for a browser test of the project to run in each state of its page. `axe-core` looks at the page as it shows, run from DevTools, to which the content security policy of the page does not apply.
//
// usage: test/a11y.mjs <chromium> <axe.min.js> <platform> <profile> <path>...
import { spawn } from "node:child_process";
import {
	existsSync,
	mkdtempSync,
	readFileSync,
	rmSync,
	statSync,
} from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { extname, join, normalize, resolve } from "node:path";
import { pathToFileURL } from "node:url";
import { dioxusDir } from "../dioxus-dir.mjs";

// WCAG 2.0, 2.1, and 2.2 at levels A and AA.
const TAGS = [
	"wcag2a",
	"wcag2aa",
	"wcag21a",
	"wcag21aa",
	"wcag22a",
	"wcag22aa",
];

// Returns a function that checks the page with `evaluate`, which runs an expression in it through `Runtime.evaluate` and resolves to its value, and resolves to one line per element that breaks a rule.
export function accessibilityChecker(evaluate, axePath) {
	const source = readFileSync(axePath, "utf8");
	return async () => {
		// A page that loaded again since the last check lost the script.
		if (!(await evaluate("typeof axe === 'object'"))) {
			await evaluate(source);
		}
		return evaluate(`axe
			.run(document, { runOnly: { type: "tag", values: ${JSON.stringify(TAGS)} } })
			.then((r) => r.violations.flatMap((v) =>
				v.nodes.map((n) => \`\${v.id} \${n.target.join(" ")}: \${n.failureSummary.replace(/\\s+/g, " ")}\`),
			))`);
	};
}

// The views of each page that test/a11y checks.
const VIEWS = [
	{ name: "desktop", width: 1280, height: 800, mobile: false },
	{ name: "phone", width: 390, height: 844, mobile: true },
];
const SCHEMES = ["light", "dark"];
const TYPES = {
	".css": "text/css",
	".html": "text/html",
	".ico": "image/x-icon",
	".js": "text/javascript",
	".json": "application/json",
	".png": "image/png",
	".svg": "image/svg+xml",
	".wasm": "application/wasm",
	".webmanifest": "application/manifest+json",
	".woff2": "font/woff2",
};

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

// Serves `root` on a free port of the loopback, with index.html for any path that is no file.
async function serveFiles(root) {
	const server = createServer((request, response) => {
		const path = normalize(
			decodeURIComponent(new URL(request.url, "http://x").pathname),
		);
		let file = join(root, path);
		if (
			!file.startsWith(root) ||
			!existsSync(file) ||
			statSync(file).isDirectory()
		) {
			file = join(root, "index.html");
		}
		response.writeHead(200, {
			"content-type": TYPES[extname(file)] ?? "application/octet-stream",
		});
		response.end(readFileSync(file));
	});
	await new Promise((done) => server.listen(0, "127.0.0.1", done));
	return {
		url: `http://127.0.0.1:${server.address().port}/`,
		stop: () => server.close(),
	};
}

// Runs the server of a full-stack app on a free port, and waits until it answers.
async function runServer(dir) {
	const probe = createServer();
	await new Promise((done) => probe.listen(0, "127.0.0.1", done));
	const port = probe.address().port;
	await new Promise((done) => probe.close(done));
	const child = spawn(join(dir, "server"), [], {
		cwd: dir,
		env: { ...process.env, IP: "127.0.0.1", PORT: String(port) },
		stdio: "inherit",
	});
	const url = `http://127.0.0.1:${port}/`;
	let failure;
	child.once("error", (err) => {
		failure = err;
	});
	const deadline = Date.now() + 30000;
	while (Date.now() < deadline) {
		try {
			if ((await fetch(url, { signal: AbortSignal.timeout(1000) })).ok)
				return { url, stop: () => child.kill() };
		} catch {}
		if (failure || child.exitCode !== null || child.signalCode !== null) break;
		await sleep(100);
	}
	child.kill();
	if (failure) throw failure;
	throw new Error(`the server of ${dir} does not answer at ${url}`);
}

// DevTools may close during navigation or stop replying. Settle every outstanding call in either case.
class DevToolsError extends Error {}

export async function connectDevTools(ws, timeout = 30000) {
	const pending = new Map();
	let closed;
	let nextId = 1;
	function fail(reason) {
		closed ??= new DevToolsError(reason);
		for (const { reject } of pending.values()) reject(closed);
	}
	function request(id, method, start) {
		if (closed) return Promise.reject(closed);
		const timer = setTimeout(
			() => fail(`DevTools timed out on ${method}`),
			timeout,
		);
		return new Promise((resolve, reject) => {
			pending.set(id, { resolve, reject });
			start();
		}).finally(() => {
			clearTimeout(timer);
			pending.delete(id);
		});
	}
	ws.addEventListener("close", () => fail("DevTools closed"));
	ws.addEventListener("error", () => fail("DevTools connection failed"));
	ws.addEventListener("message", ({ data }) => {
		let message;
		try {
			message = JSON.parse(data);
		} catch {
			fail("DevTools sent invalid JSON");
			return;
		}
		const call = pending.get(message.id);
		if (message.error) call?.reject(new Error(message.error.message));
		else call?.resolve(message.result);
	});
	await request(0, "open", () => {
		ws.addEventListener("open", () => pending.get(0)?.resolve(), {
			once: true,
		});
	});
	return (method, params = {}) => {
		const id = nextId++;
		return request(id, method, () =>
			ws.send(JSON.stringify({ id, method, params })),
		);
	};
}

// Starts headless Chromium on a free DevTools port, without the network, and connects to its page.
async function openBrowser(chromium) {
	const profile = mkdtempSync(join(tmpdir(), "a11y-"));
	const child = spawn(
		chromium,
		[
			"--headless=new",
			"--no-sandbox",
			"--disable-gpu",
			"--disable-dev-shm-usage",
			"--no-first-run",
			// The page loads from here alone: a stylesheet of another host, such as the font that the default index.html of `dx` imports, holds back the scripts until it loads, which a proxy or no network turns into a page that never draws.
			"--no-proxy-server",
			"--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
			`--user-data-dir=${profile}`,
			"--remote-debugging-port=0",
			"about:blank",
		],
		{ stdio: ["ignore", "ignore", "pipe"] },
	);
	// Keep the end of the browser log for startup failures, even on a noisy runner.
	let stderr = "";
	child.stderr.setEncoding("utf8").on("data", (chunk) => {
		stderr = (stderr + chunk).slice(-4096);
	});
	let failure;
	let ws;
	const exited = new Promise((done) => {
		child.once("error", (err) => {
			failure = err;
			done();
		});
		child.once("exit", done);
	});
	const stop = async () => {
		ws?.close();
		child.kill();
		let timer;
		await Promise.race([
			exited,
			new Promise((done) => {
				timer = setTimeout(done, 5000);
			}),
		]);
		clearTimeout(timer);
		if (child.exitCode === null && child.signalCode === null && !failure) {
			child.kill("SIGKILL");
			await exited;
		}
		rmSync(profile, { recursive: true, force: true, maxRetries: 3 });
	};
	let send;
	try {
		const portFile = join(profile, "DevToolsActivePort");
		// The first launch can overlap a full-stack build. Wait for the complete port line, as Chromium creates the file before writing to it.
		const deadline = Date.now() + 30000;
		let port;
		for (;;) {
			if (failure) throw failure;
			const exit = child.signalCode ?? child.exitCode;
			if (exit !== null)
				throw new Error(`${chromium} exited (${exit}) before opening DevTools`);
			if (existsSync(portFile))
				port = readFileSync(portFile, "utf8").match(/^(\d+)\r?\n/)?.[1];
			if (port) break;
			if (Date.now() >= deadline)
				throw new Error(`${chromium} did not open DevTools within 30s`);
			await sleep(50);
		}
		const response = await fetch(`http://127.0.0.1:${port}/json/list`, {
			signal: AbortSignal.timeout(10000),
		});
		const page = (await response.json()).find((t) => t.type === "page");
		if (!page?.webSocketDebuggerUrl) throw new Error("DevTools has no page");
		ws = new WebSocket(page.webSocketDebuggerUrl);
		send = await connectDevTools(ws);
	} catch (err) {
		await stop();
		if (stderr.trim()) console.error(stderr.trim());
		throw err;
	}
	const evaluate = async (expression) => {
		const { result, exceptionDetails } = await send("Runtime.evaluate", {
			expression,
			returnByValue: true,
			awaitPromise: true,
		});
		if (exceptionDetails)
			throw new Error(
				exceptionDetails.exception?.description ?? exceptionDetails.text,
			);
		return result.value;
	};
	return {
		send,
		evaluate,
		stop,
	};
}

async function main([chromium, axePath, platform, profile, ...paths]) {
	const dir = join(dioxusDir(), profile, "web");
	const site =
		platform === "fullstack"
			? await runServer(dir)
			: await serveFiles(join(dir, "public"));
	const browser = await openBrowser(chromium).catch((err) => {
		site.stop();
		throw err;
	});
	// An interrupt, as of Ctrl+C or a test runner that gives up, still removes the profile.
	for (const signal of ["SIGINT", "SIGTERM"]) {
		process.once(signal, async () => {
			site.stop();
			await browser.stop();
			process.exit(130);
		});
	}
	try {
		const { send, evaluate } = browser;
		const check = accessibilityChecker(evaluate, axePath);
		await send("Page.enable");
		let failed = false;
		for (const path of paths) {
			const url = new URL(path, site.url).href;
			// The page has replaced the last one once the mark of the last one is gone, which a redirect of the app does not hold up; it has drawn once its root holds a node, which takes a while in a debug build.
			await evaluate("window.a11yLeft = true");
			await send("Page.navigate", { url });
			const ready = `!window.a11yLeft && document.readyState === "complete" && !!document.querySelector("#main")?.hasChildNodes()`;
			const isReady = async () => {
				try {
					return await evaluate(ready);
				} catch (err) {
					// A navigation can replace the execution context while the socket stays open.
					if (err instanceof DevToolsError) throw err;
					return false;
				}
			};
			for (let i = 0; i < 600 && !(await isReady()); i++) await sleep(100);
			if (!(await isReady())) throw new Error(`${url} shows nothing in #main`);
			for (const view of VIEWS) {
				for (const scheme of SCHEMES) {
					await send("Emulation.setDeviceMetricsOverride", {
						width: view.width,
						height: view.height,
						deviceScaleFactor: 1,
						mobile: view.mobile,
					});
					await send("Emulation.setEmulatedMedia", {
						features: [{ name: "prefers-color-scheme", value: scheme }],
					});
					await evaluate(
						"new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)))",
					);
					for (const line of await check()) {
						console.error(`${path}, ${view.name}, ${scheme}: ${line}`);
						failed = true;
					}
				}
			}
		}
		return failed ? 1 : 0;
	} finally {
		site.stop();
		await browser.stop();
	}
}

if (
	process.argv[1] &&
	import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
	main(process.argv.slice(2)).then(
		(code) => process.exit(code),
		(err) => {
			console.error(err.message);
			process.exit(2);
		},
	);
}
