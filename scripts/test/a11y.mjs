#!/usr/bin/env node
// TEMPLATE MANAGED
// The WCAG checks of test/a11y, and `accessibilityChecker` for a browser test of the project to run in each state of its page. `axe-core` looks at the page as it shows, run from DevTools, to which the content security policy of the page does not apply.
//
// usage: test/a11y.mjs <chromium> <axe.min.js> <platform> <profile> <path>...
import { execFileSync, spawn } from "node:child_process";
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

// WCAG 2.0, 2.1, and 2.2 at levels A and AA.
const TAGS = [
	"wcag2a",
	"wcag2aa",
	"wcag21a",
	"wcag21aa",
	"wcag22a",
	"wcag22aa",
];

// Returns a function that checks the page with `evaluate`, which runs an expression in it
// through `Runtime.evaluate` and resolves to its value, and resolves to one line per
// element that breaks a rule.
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

// Returns the folder that `dx build` writes the bundle of the app in, for the profile: `dx` names it
// after the bin target that it builds, in the target directory of Cargo, as
// scripts/deploy/dioxus finds it.
function bundleDir(profile) {
	const metadata = JSON.parse(
		execFileSync(
			"cargo",
			[
				"metadata",
				"--no-deps",
				"--offline",
				"--quiet",
				"--format-version",
				"1",
			],
			{
				encoding: "utf8",
			},
		),
	);
	const manifest = resolve("Cargo.toml");
	const pkg =
		metadata.packages.find((p) => p.manifest_path === manifest) ??
		metadata.packages[0];
	const bins = pkg.targets
		.filter((t) => t.kind.includes("bin"))
		.map((t) => t.name);
	const app = pkg.default_run ?? (bins.length === 1 ? bins[0] : pkg.name);
	return join(metadata.target_directory, "dx", app, profile, "web");
}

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
	for (let i = 0; i < 300; i++) {
		try {
			if ((await fetch(url)).ok) return { url, stop: () => child.kill() };
		} catch {}
		if (child.exitCode !== null) break;
		await sleep(100);
	}
	child.kill();
	throw new Error(`the server of ${dir} does not answer at ${url}`);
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
			// The page loads from here alone: a stylesheet of another host, such as the font that
			// the default index.html of `dx` imports, holds back the scripts until it loads, which a
			// proxy or no network turns into a page that never draws.
			"--no-proxy-server",
			"--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
			`--user-data-dir=${profile}`,
			"--remote-debugging-port=0",
			"about:blank",
		],
		{ stdio: "ignore" },
	);
	// Chromium writes to its profile as it quits, so the profile goes once it has quit, or
	// after a few seconds in which it did not.
	const exited = new Promise((done) => child.once("exit", done));
	const stop = async () => {
		child.kill();
		await Promise.race([exited, sleep(5000)]);
		rmSync(profile, { recursive: true, force: true });
	};
	const portFile = join(profile, "DevToolsActivePort");
	for (let i = 0; i < 200 && !existsSync(portFile); i++) await sleep(50);
	if (!existsSync(portFile)) {
		await stop();
		throw new Error(`${chromium} does not open DevTools`);
	}
	const port = readFileSync(portFile, "utf8").split("\n")[0];
	const targets = await (
		await fetch(`http://127.0.0.1:${port}/json/list`)
	).json();
	const ws = new WebSocket(
		targets.find((t) => t.type === "page").webSocketDebuggerUrl,
	);
	await new Promise((done) =>
		ws.addEventListener("open", done, { once: true }),
	);
	let nextId = 1;
	const pending = new Map();
	ws.addEventListener("message", (event) => {
		const message = JSON.parse(event.data);
		pending.get(message.id)?.(message);
		pending.delete(message.id);
	});
	const send = (method, params = {}) =>
		new Promise((done, failed) => {
			const id = nextId++;
			pending.set(id, (m) =>
				m.error
					? failed(new Error(`${method}: ${m.error.message}`))
					: done(m.result),
			);
			ws.send(JSON.stringify({ id, method, params }));
		});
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
		stop: () => {
			ws.close();
			return stop();
		},
	};
}

async function main([chromium, axePath, platform, profile, ...paths]) {
	const dir = bundleDir(profile);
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
			// The page has replaced the last one once the mark of the last one is gone, which a
			// redirect of the app does not hold up; it has drawn once its root holds a node, which
			// takes a while in a debug build.
			await evaluate("window.a11yLeft = true");
			await send("Page.navigate", { url });
			const ready = `!window.a11yLeft && document.readyState === "complete" && !!document.querySelector("#main")?.hasChildNodes()`;
			for (
				let i = 0;
				i < 600 && !(await evaluate(ready).catch(() => false));
				i++
			)
				await sleep(100);
			if (!(await evaluate(ready).catch(() => false)))
				throw new Error(`${url} shows nothing in #main`);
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
