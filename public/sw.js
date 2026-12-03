// Keeps the player's own files so it opens offline. It handles only the page's own origin:
// requests to other sites (media at web addresses) go to the network untouched, and nothing
// is ever sent anywhere by this worker.
//
// Each request goes to the network first, so a new build shows at once; the cache answers
// only when the network fails. Builds name their files with a hash ("-dxh<hex>"), so when a
// newer file is stored, older builds of the same file are dropped.

const CACHE = "ffplayx";

self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (event) =>
	event.waitUntil(self.clients.claim()),
);

/** Returns the path without its build hash, which names the same file across builds. */
const stem = (path) => path.replace(/-dxh[0-9a-f]+(?=\.)/, "");

/**
 * Returns the address a response is stored under. The page is one page whatever its
 * address asks to open (`?playlist=...&url=...`), so it is stored once, without the query.
 */
function key(request) {
	const url = new URL(request.url);
	if (request.mode === "navigate") url.search = "";
	return url.href;
}

async function store(request, response) {
	const cache = await caches.open(CACHE);
	const path = new URL(request.url).pathname;
	for (const old of await cache.keys()) {
		const oldPath = new URL(old.url).pathname;
		if (oldPath !== path && stem(oldPath) === stem(path))
			await cache.delete(old);
	}
	await cache.put(key(request), response);
}

// Sharing with the installed app (the manifest's `share_target`, on Android) posts the files,
// or a link, to ./share. The files never leave the device: the worker answers with the page
// at `?shared` and hands them to it when it asks ("shared-files"). A link opens the page with
// it as `url`. Files no page asks for within a minute are dropped.
const SHARE = new URL("./share", self.location).pathname;
let shared = null;

async function receiveShare(event) {
	const data = await event.request.formData();
	const files = data.getAll("media").filter((item) => typeof item !== "string");
	const link = [data.get("link"), data.get("text"), data.get("title")]
		.map((value) => /https?:\/\/\S+/.exec(value ?? "")?.[0])
		.find(Boolean);
	if (files.length === 0) {
		const page = link ? `./?url=${encodeURIComponent(link)}` : "./";
		return Response.redirect(new URL(page, self.location).href, 303);
	}
	let delivered;
	shared = { files, done: new Promise((resolve) => (delivered = resolve)) };
	shared.delivered = delivered;
	event.waitUntil(
		Promise.race([
			shared.done,
			new Promise((resolve) => setTimeout(resolve, 60000)),
		]),
	);
	return Response.redirect(new URL("./?shared", self.location).href, 303);
}

self.addEventListener("message", (event) => {
	if (event.data !== "shared-files") return;
	event.source?.postMessage({ shared: shared?.files ?? [] });
	shared?.delivered();
	shared = null;
});

self.addEventListener("fetch", (event) => {
	const { request } = event;
	if (request.method === "POST" && new URL(request.url).pathname === SHARE) {
		event.respondWith(receiveShare(event));
		return;
	}
	const own = new URL(request.url).origin === self.location.origin;
	// Media requests ask for byte ranges, which the cache cannot answer.
	if (request.method !== "GET" || !own || request.headers.has("range")) return;
	event.respondWith(
		fetch(request)
			.then((response) => {
				if (response.ok) event.waitUntil(store(request, response.clone()));
				return response;
			})
			.catch(
				async () => (await caches.match(key(request))) ?? Response.error(),
			),
	);
});
