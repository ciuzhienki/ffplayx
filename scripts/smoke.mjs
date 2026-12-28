// Drives the player in Chromium over CDP, plays a stereo tone, and checks the spectrogram.
// Usage: node smoke.mjs <cdp-port> <page-url> <screenshot-path> <work-dir>
// The work directory holds tone-1.wav and tone-2.wav (1 kHz left, 3 kHz right), list.m3u8 naming both tones from other folders, tone.srt, and other.srt.
import {
	existsSync,
	readdirSync,
	readFileSync,
	statSync,
	unlinkSync,
	writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { accessibilityChecker } from "./test/a11y.mjs";

const [port, pageUrl, screenshotPath, workDir] = process.argv.slice(2);
const toneFiles = [`${workDir}/tone-1.wav`, `${workDir}/tone-2.wav`];
const SAMPLE_RATE = 44100; // REFERENCE_RATE in src/player.rs: the spectrum is drawn as if at this rate
const LEFT_HZ = 1000;
const RIGHT_HZ = 3000;
const COLUMNS_PER_SECOND = 50; // FFplay default `rdftspeed` of 20 ms

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

const targets = await (
	await fetch(`http://127.0.0.1:${port}/json/list`)
).json();
const ws = new WebSocket(
	targets.find((t) => t.type === "page").webSocketDebuggerUrl,
);
await new Promise((resolve) =>
	ws.addEventListener("open", resolve, { once: true }),
);

let nextId = 1;
const pending = new Map();
const logs = [];
let fileChoosers = 0;
ws.addEventListener("message", (event) => {
	const msg = JSON.parse(event.data);
	if (msg.method === "Page.fileChooserOpened") {
		fileChoosers++;
	} else if (pending.has(msg.id)) {
		pending.get(msg.id)(msg);
		pending.delete(msg.id);
	} else if (msg.method === "Runtime.exceptionThrown") {
		logs.push(msg.params.exceptionDetails.exception?.description);
	} else if (
		msg.method === "Runtime.consoleAPICalled" &&
		msg.params.type === "error"
	) {
		logs.push(msg.params.args.map((a) => a.value ?? a.description).join(" "));
	}
});
const send = (method, params = {}) =>
	new Promise((resolve, reject) => {
		const id = nextId++;
		pending.set(id, (m) =>
			m.error
				? reject(new Error(`${method}: ${m.error.message}`))
				: resolve(m.result),
		);
		ws.send(JSON.stringify({ id, method, params }));
	});
const evaluate = async (expression) =>
	(
		await send("Runtime.evaluate", {
			expression,
			returnByValue: true,
			awaitPromise: true,
		})
	).result.value;

await send("Runtime.enable");
await send("Page.enable");
await send("Page.setInterceptFileChooserDialog", { enabled: true });
await send("Page.setDownloadBehavior", {
	behavior: "allow",
	downloadPath: `${workDir}/downloads`,
});
// Record what the content security policy blocks; scripts added this way are exempt from it.
await send("Page.addScriptToEvaluateOnNewDocument", {
	source: `window.__violations = [];
    document.addEventListener("securitypolicyviolation", (e) => window.__violations.push(e.violatedDirective + " " + e.blockedURI));`,
});
await send("Browser.grantPermissions", {
	origin: new URL(pageUrl).origin,
	permissions: ["wakeLockScreen"],
});
await send("Page.addScriptToEvaluateOnNewDocument", {
	source: `window.__wakeLocks = 0;
    const request = navigator.wakeLock?.request.bind(navigator.wakeLock);
    if (request) navigator.wakeLock.request = async (type) => {
      const lock = await request(type);
      window.__wakeLocks++;
      lock.addEventListener("release", () => window.__wakeLocks--);
      return lock;
    };`,
});
await send("Page.navigate", { url: pageUrl });
// Debug bundles are large, so give them time to start.
for (
	let i = 0;
	i < 600 && !(await evaluate("!!document.querySelector('input[type=file]')"));
	i++
) {
	await sleep(100);
}
const center = (selector) =>
	evaluate(`(() => {
    const r = document.querySelector('${selector}').getBoundingClientRect();
    return { x: r.x + r.width / 2, y: r.y + r.height / 2 };
  })()`);
const clickAt = async ({ x, y }) => {
	for (const type of ["mousePressed", "mouseReleased"]) {
		await send("Input.dispatchMouseEvent", {
			type,
			x,
			y,
			button: "left",
			clickCount: 1,
		});
	}
};
const click = async (selector) => clickAt(await center(selector));
// A point of the stage that no panel covers, where a click plays or pauses.
const stagePoint = () =>
	evaluate(`(() => {
    const stage = document.querySelector(".stage");
    const r = stage.getBoundingClientRect();
    const y = r.y + r.height / 2;
    for (let i = 1; i < 10; i++) {
      const x = r.x + (r.width * i) / 10;
      if (stage.contains(document.elementFromPoint(x, y))) return { x, y };
    }
  })()`);
// How the end of the playlist shows: the picture toned, the words for a screen reader, and where the media stands.
const ending = () =>
	evaluate(`(() => {
    const media = document.querySelector("video");
    return {
      toned: document.querySelector(".stage").classList.contains("finished"),
      filter: getComputedStyle(document.querySelector(".stage > .picture")).filter,
      said: document.querySelector(".alerts .announce")?.textContent ?? null,
      paused: media.paused,
      left: media.duration - media.currentTime,
      at: media.currentTime,
      current: document.querySelector('.track[aria-current="true"] .name')?.textContent ?? null,
      first: document.querySelector(".track:not(.broken) .name")?.textContent ?? null,
    };
  })()`);
const moveMouse = (x, y) =>
	send("Input.dispatchMouseEvent", { type: "mouseMoved", x, y });
const accessible = accessibilityChecker(evaluate, process.env.AXE);
const a11y = {};
const checkA11y = async (state) => {
	a11y[state] = await accessible();
};
await checkA11y("start");
const startScreen = await evaluate(`({
  playlist: !!document.querySelector('.top button[aria-label="Playlist"]'),
  help: !!document.querySelector('.top button[aria-label="Help"]'),
})`);
await click(".hint .text-button");
await sleep(200);
await click(".hint .popup .item");
await sleep(300);
const chooserFromClick = fileChoosers;
const { result: input } = await send("Runtime.evaluate", {
	expression: "document.querySelector('input[type=file]')",
});
if (!input.objectId) {
	console.error("E smoke test: the player did not render a file input", logs);
	process.exit(1);
}
await send("DOM.setFileInputFiles", {
	objectId: input.objectId,
	files: toneFiles,
});
await sleep(3000);

const report = await evaluate(`(() => {
  const video = document.querySelector("video");
  const canvas = document.querySelector("canvas.spectrogram");
  const { width, height } = canvas;
  const img = canvas.getContext("2d").getImageData(0, 0, width, height).data;
  const at = (x, y) => { const i = (y * width + x) * 4; return [img[i], img[i + 1], img[i + 2]]; };
  let lastColumn = -1;
  for (let x = 0; x < width; x++) {
    for (let y = 0; y < height; y++) if (at(x, y).some((c) => c > 0)) { lastColumn = x; break; }
  }
  const column = Math.max(0, lastColumn - 1);
  const peak = (channel) => {
    let best = { value: -1, y: -1 };
    for (let y = 0; y < height; y++) if (at(column, y)[channel] > best.value) best = { value: at(column, y)[channel], y };
    return { bin: height - 1 - best.y, rgb: at(column, best.y) };
  };
  return {
    playing: !video.paused, time: video.currentTime, height, lastColumn,
    reference: screen.height,
    left: peak(0), right: peak(1),
    message: document.querySelector(".message")?.textContent ?? null,
  };
})()`);

const shot = await send("Page.captureScreenshot", { format: "png" });
writeFileSync(screenshotPath, Buffer.from(shot.data, "base64"));

// Real input events go through focus and default actions like typing and clicking.
const NAMED_KEYS = {
	" ": ["Space", 32],
	Backspace: ["Backspace", 8],
	Enter: ["Enter", 13],
	Escape: ["Escape", 27],
	"[": ["BracketLeft", 219],
	"]": ["BracketRight", 221],
	",": ["Comma", 188],
	".": ["Period", 190],
	"`": ["Backquote", 192],
	ArrowLeft: ["ArrowLeft", 37],
	ArrowUp: ["ArrowUp", 38],
	ArrowDown: ["ArrowDown", 40],
	Home: ["Home", 36],
	PageUp: ["PageUp", 33],
	PageDown: ["PageDown", 34],
};
const SHIFT = 8;
const press = async (key, modifiers = 0) => {
	const [code, vk] =
		NAMED_KEYS[key] ??
		(/^\d$/.test(key)
			? [`Digit${key}`, key.charCodeAt(0)]
			: [`Key${key.toUpperCase()}`, key.toUpperCase().charCodeAt(0)]);
	const event = {
		key,
		code,
		modifiers,
		windowsVirtualKeyCode: vk,
		...(key.length === 1 ? { text: key } : {}),
	};
	await send("Input.dispatchKeyEvent", { type: "keyDown", ...event });
	await send("Input.dispatchKeyEvent", { type: "keyUp", ...event });
};
const setFiles = async (selector, files) => {
	const { result } = await send("Runtime.evaluate", {
		expression: `document.querySelector('${selector}')`,
	});
	await send("DOM.setFileInputFiles", { objectId: result.objectId, files });
};
const text = (selector) =>
	evaluate(`document.querySelector("${selector}")?.textContent ?? null`);
const rows = () =>
	evaluate(
		`[...document.querySelectorAll(".track .name")].map((e) => e.textContent)`,
	);
const keys = {};
const isIdle = () =>
	evaluate(`document.querySelector(".player").classList.contains("idle")`);
const waitIdle = async (want, ms) => {
	for (let waited = 0; waited < ms && (await isIdle()) !== want; waited += 100)
		await sleep(100);
	return isIdle();
};
{
	const stage = await center(".stage");
	await moveMouse(stage.x, stage.y);
	keys.idleWhilePlaying = await waitIdle(true, 4000);
	const bar = await center(".bar .time");
	await moveMouse(bar.x, bar.y);
	keys.shownOnMove = !(await isIdle());
	await sleep(3500);
	keys.idleOverBar = await isIdle();
	await moveMouse(stage.x, stage.y);
}
keys.title = await text(".top .title");
keys.sessionTitle = await evaluate(
	`navigator.mediaSession.metadata?.title ?? null`,
);
keys.sessionPlaying = await evaluate(`navigator.mediaSession.playbackState`);
keys.wakeWhilePlaying = await evaluate("window.__wakeLocks");
await checkA11y("playing");
await click('button[aria-label="Next"]');
await sleep(300);
keys.afterNext = await text(".top .count");
// Focus now sits on the Next button; Space must pause without clicking it again.
keys.pausedBeforeSpace = await evaluate(
	`document.querySelector("video").paused`,
);
await press(" ");
await sleep(300);
keys.afterSpace = await text(".top .count");
keys.pausedAfterSpace = await evaluate(
	`document.querySelector("video").paused`,
);
keys.sessionPaused = await evaluate(`navigator.mediaSession.playbackState`);
keys.wakeWhilePaused = await evaluate("window.__wakeLocks");
await press("i");
await sleep(100);
keys.info = await evaluate(
	`[...document.querySelectorAll(".info dt")].map((e) => e.textContent)`,
);
await press("i");
await press("h");
await sleep(100);
keys.help = await evaluate(`({
  keys: document.querySelectorAll(".help kbd").length,
  version: document.querySelector(".help .version")?.textContent ?? null,
})`);
await checkA11y("help");
await press("Escape");
await sleep(100);
keys.helpClosed = await evaluate(`!document.querySelector(".help")`);
// Shuffle starts off (so the picked files are in the order of their names; see `rowsBefore`), and s turns it on and off, each kept for the next visit. The rest runs with it off.
await press("s");
await sleep(100);
keys.shuffleNotice = await text(".notice");
keys.shuffleSaved = await evaluate(`localStorage.getItem("ffplayx.shuffle")`);
await press("s");
await sleep(100);
keys.shuffleOff = {
	notice: await text(".notice"),
	saved: await evaluate(`localStorage.getItem("ffplayx.shuffle")`),
};
{
	const paused = () => evaluate(`document.querySelector("video").paused`);
	await click(".stage");
	await sleep(300);
	keys.stageClickPlays = !(await paused());
	await click(".stage");
	await sleep(300);
	keys.stageClickPauses = await paused();
}
{
	const time = async () =>
		Math.round(await evaluate(`document.querySelector("video").currentTime`));
	const seeks = [];
	for (const [key, modifiers] of [
		["8", 0],
		["ArrowLeft", 0],
		["ArrowLeft", SHIFT],
		["5", 0],
		["Home", 0],
	]) {
		await press(key, modifiers);
		await sleep(200);
		seeks.push(await time());
	}
	keys.seeks = seeks;
	await press("ArrowDown");
	await sleep(200);
	keys.volumeDown = await evaluate(`document.querySelector("video").volume`);
	keys.volumeNotice = await text(".notice");
	keys.alertPlace = await evaluate(`(() => {
    const r = document.querySelector(".notice").getBoundingClientRect();
    return {
      dx: Math.abs(r.x + r.width / 2 - innerWidth / 2),
      dy: Math.abs(r.y + r.height / 2 - innerHeight / 2),
      z: Number(getComputedStyle(document.querySelector(".alerts")).zIndex),
    };
  })()`);
	await press("ArrowUp");
	await sleep(200);
	keys.volumeUp = await evaluate(`document.querySelector("video").volume`);
	await press("PageUp");
	await sleep(300);
	keys.pageUp = await text(".top .count");
	await press("PageDown");
	await sleep(300);
	keys.pageDown = await text(".top .count");
	await press(" ");
	await sleep(200);
}

await click('button[aria-label^="Repeat"]');
await sleep(100);
keys.repeatAll = await text(".notice");
await click('button[aria-label^="Repeat"]');
await sleep(100);
keys.repeatOne = await text(".notice");

await press("]");
await sleep(100);
keys.speedUp = await evaluate(`document.querySelector("video").playbackRate`);
keys.speedLabel = await text(".icon-button.speed");
await press("Backspace");
await sleep(100);
keys.speedReset = await evaluate(
	`document.querySelector("video").playbackRate`,
);
{
	await click(".icon-button.speed");
	await sleep(200);
	const slider = await evaluate(`(() => {
    const r = document.querySelector(".speed-popup .slider").getBoundingClientRect();
    return { left: r.left + 1, right: r.right - 1, y: r.top + r.height / 2 };
  })()`);
	const clickAt = async (x, y) => {
		for (const type of ["mousePressed", "mouseReleased"]) {
			await send("Input.dispatchMouseEvent", {
				type,
				x,
				y,
				button: "left",
				clickCount: 1,
			});
		}
		await sleep(150);
		return evaluate(`document.querySelector("video").playbackRate`);
	};
	keys.sliderMax = await clickAt(slider.right, slider.y);
	keys.sliderMin = await clickAt(slider.left, slider.y);
	await click(".speed-popup .preset:nth-child(5)");
	await sleep(150);
	keys.preset = await evaluate(`document.querySelector("video").playbackRate`);
	await press("Backspace");
	await click(".icon-button.speed");
	await sleep(100);
}

{
	const isOpen = () => evaluate(`!!document.querySelector(".visual-menu")`);
	const button = await center('button[aria-label="Visuals"]');
	const stage = await center(".stage");
	await moveMouse(button.x, button.y);
	await sleep(150);
	keys.hoverOpens = await isOpen();
	await checkA11y("menu");
	await moveMouse(stage.x, stage.y);
	await sleep(500);
	keys.leaveCloses = !(await isOpen());
	await moveMouse(button.x, button.y);
	await click('button[aria-label="Visuals"]');
	await moveMouse(stage.x, stage.y);
	await sleep(500);
	keys.clickPins = await isOpen();
	await moveMouse(button.x, button.y);
	await click('button[aria-label="Visuals"]');
	await sleep(100);
	keys.clickCloses = !(await isOpen());
	await moveMouse(stage.x, stage.y);
	await moveMouse(button.x, button.y);
	await sleep(150);
	keys.menuInside = await evaluate(`(() => {
    const r = document.querySelector(".visual-menu").getBoundingClientRect();
    return r.left >= 0 && r.right <= document.documentElement.clientWidth;
  })()`);
	await moveMouse(stage.x, stage.y);
	await sleep(500);
}

await click('button[aria-label="Subtitles"]');
await sleep(200);
await setFiles('input[accept=".srt,.vtt"]', [`${workDir}/tone.srt`]);
await sleep(800);
keys.subtitles = await evaluate(
	`[...document.querySelector("video").textTracks].map((t) => t.mode + ":" + t.label)`,
);

const canvasState = () =>
	evaluate(`(() => {
    const canvas = document.querySelector("canvas.spectrogram");
    const img = canvas.getContext("2d").getImageData(0, 0, 8, canvas.height).data;
    return { width: canvas.width, height: canvas.height, lit: img.some((v, i) => i % 4 !== 3 && v > 0) };
  })()`);
keys.canvasBefore = await canvasState();
await press("l");
await sleep(200);
keys.canvasAfter = await canvasState();
await checkA11y("playlist");
keys.rowsBefore = await rows();
{
	const firstCue = () =>
		evaluate(
			`[...document.querySelector("video").textTracks].find((t) => t.mode === "showing")?.cues?.[0]?.startTime ?? null`,
		);
	await press("x");
	await sleep(200);
	keys.subtitleDelay = {
		notice: await text(".notice"),
		later: await firstCue(),
	};
	await press("z");
	await sleep(200);
	keys.subtitleDelay.back = await firstCue();
}
await setFiles("input[type=file]", [`${workDir}/other.srt`]);
await sleep(800);
keys.unnamedSubtitle = await evaluate(`({
  tracks: [...document.querySelector("video").textTracks].map((t) => t.label),
  marked: [...document.querySelectorAll(".track")].map((r) => !!r.querySelector(".subtitles")),
})`);
{
	if (!(await evaluate(`!!document.querySelector(".panel")`))) {
		console.error("E smoke test: t did not open the playlist", logs);
		process.exit(1);
	}
	keys.sideAtStart = await evaluate(
		`document.querySelector(".panel").classList.contains("left") ? "left" : "right"`,
	);
	const handle = await center(".panel .handle");
	await send("Input.dispatchMouseEvent", {
		type: "mousePressed",
		x: handle.x,
		y: handle.y,
		button: "left",
		clickCount: 1,
	});
	for (const x of [handle.x + 100, 600, 900]) {
		await send("Input.dispatchMouseEvent", {
			type: "mouseMoved",
			x,
			y: handle.y,
			button: "left",
			buttons: 1,
		});
	}
	await send("Input.dispatchMouseEvent", {
		type: "mouseReleased",
		x: 900,
		y: handle.y,
		button: "left",
		clickCount: 1,
	});
	await sleep(200);
	keys.sideAfterDrag = await evaluate(
		`document.querySelector(".panel").classList.contains("left") ? "left" : "right"`,
	);
	await click('.panel button[aria-label="Move to the other side"]');
	// The panel glides for 240 ms and reports its side once it docks.
	await sleep(500);
	keys.sideAfterButton = await evaluate(
		`document.querySelector(".panel").classList.contains("left") ? "left" : "right"`,
	);
	keys.sideSaved = await evaluate(
		`localStorage.getItem("ffplayx.playlist-side")`,
	);
}
{
	const before = fileChoosers;
	await click('.panel button[aria-label^="Add files"]');
	await sleep(200);
	keys.addMenu = await evaluate(
		`[...document.querySelectorAll(".panel .popup .item")].map((e) => e.textContent)`,
	);
	await click(".panel .popup .item:nth-child(2)");
	await sleep(300);
	keys.folderChooser = fileChoosers - before;
}
{
	const from = await center('.track[data-index="1"]');
	const to = await center('.track[data-index="0"]');
	const mouse = (type, y) =>
		send("Input.dispatchMouseEvent", {
			type,
			x: from.x,
			y,
			button: "left",
			buttons: type === "mouseReleased" ? 0 : 1,
			clickCount: 1,
		});
	await mouse("mouseMoved", from.y);
	await mouse("mousePressed", from.y);
	await mouse("mouseMoved", from.y - 10);
	await sleep(50);
	// Near the top edge of the first row, which is the slot before it.
	await mouse("mouseMoved", to.y - 12);
	await sleep(100);
	await mouse("mouseReleased", to.y - 12);
	await sleep(200);
}
keys.rowsAfterDrag = await rows();

// Export writes into a folder the user picks. The picker becomes a folder in the page's private file system that holds files as large as the tones, as the music folder would.
const toneSize = statSync(toneFiles[0]).size;
await evaluate(`(async () => {
  const root = await navigator.storage.getDirectory();
  const music = await root.getDirectoryHandle("music", { create: true });
  for (const name of ["tone-1.wav", "tone-2.wav"]) {
    const writable = await (await music.getFileHandle(name, { create: true })).createWritable();
    await writable.truncate(${toneSize});
    await writable.close();
  }
  window.showDirectoryPicker = async () => music;
})()`);
const readExport = (name) =>
	evaluate(`(async () => {
    const music = await (await navigator.storage.getDirectory()).getDirectoryHandle("music");
    try { return await (await (await music.getFileHandle("${name}")).getFile()).text(); } catch { return null; }
  })()`);
await click('.panel button[aria-label="Export as .m3u8"]');
await sleep(800);
keys.exported = await readExport("playlist.m3u8");
keys.exportNotice = await text(".notice");
await click('.panel button[aria-label="Export as .m3u8"]');
await sleep(800);
keys.secondExport = (await readExport("playlist-2.m3u8")) !== null;
// Without a folder picker, as in Firefox, the playlist is downloaded instead.
await evaluate(`window.showDirectoryPicker = undefined`);
await click('.panel button[aria-label="Export as .m3u8"]');
const downloaded = `${workDir}/downloads/playlist.m3u8`;
for (let i = 0; i < 30 && !existsSync(downloaded); i++) await sleep(100);
keys.downloaded = existsSync(downloaded)
	? readFileSync(downloaded, "utf8")
	: null;
keys.downloadNotice = await text(".notice");

await setFiles("input[type=file]", [`${workDir}/list.m3u8`]);
await sleep(800);
keys.importedRows = await rows();
keys.missingRows = await evaluate(
	`document.querySelectorAll(".track.missing").length`,
);
keys.importPlaying = await evaluate(`!document.querySelector("video").paused`);
await sleep(1500);
{
	const layer = (name) =>
		evaluate(`(() => {
      const c = document.querySelector("canvas.${name}");
      if (c.hidden || !c.width) return { hidden: c.hidden, width: c.width, lit: 0 };
      const img = c.getContext("2d").getImageData(0, 0, c.width, c.height).data;
      let lit = 0;
      for (let i = 0; i < img.length; i += 4) if (img[i] || img[i + 1] || img[i + 2]) lit++;
      return { hidden: c.hidden, width: c.width, height: c.height, lit };
    })()`);
	keys.spectrogramBefore = await layer("spectrogram");
	await click('button[aria-label="Visuals"]');
	await sleep(200);
	await click(".visual-menu .item.bars");
	await sleep(800);
	keys.spectrogramAfter = await layer("spectrogram");
	keys.bars = await layer("bars");
	keys.visualsSaved = await evaluate(`localStorage.getItem("ffplayx.visuals")`);
	const barsRow = () =>
		evaluate(`(() => {
      const row = document.querySelector(".visual-menu .item.bars");
      return {
        on: row.getAttribute("aria-checked"),
        text: row.querySelector(".label").textContent,
      };
    })()`);
	keys.barsOn = await barsRow();
	const cornerAlpha = () =>
		evaluate(
			`document.querySelector("canvas.bars").getContext("2d").getImageData(0, 0, 1, 1).data[3]`,
		);
	keys.blend = await cornerAlpha();
	await click(".visual-menu .item.spectrogram");
	await sleep(500);
	keys.barsAlphaAsBottom = await cornerAlpha();
	await click(".visual-menu .item.spectrogram");
	await sleep(1000);
	keys.barsAlphaAsOverlay = await cornerAlpha();
	keys.spectrogramAgain = await layer("spectrogram");
	// A second click turns the bars off.
	await click(".visual-menu .item.bars");
	await sleep(100);
	keys.barsOff = await barsRow();
	await click(".visual-menu .item.spectrogram");
	await sleep(300);
	keys.allOff = await evaluate(
		`[...document.querySelectorAll(".visuals canvas")].every((c) => c.hidden && c.width === 0)`,
	);
	await click(".visual-menu .item.spectrogram");
	await click('button[aria-label="Visuals"]');
	await sleep(300);
	// The visuals have no key: v and Shift+V leave them as the menu set them.
	const before = await evaluate(`localStorage.getItem("ffplayx.visuals")`);
	await press("v");
	await press("V", 8);
	await sleep(100);
	keys.vKept = [
		before,
		await evaluate(`localStorage.getItem("ffplayx.visuals")`),
	];
	// The other visual of each group takes its canvas, and the spectrogram comes back alone.
	await click('button[aria-label="Visuals"]');
	await sleep(200);
	await click(".visual-menu .item.reassigned");
	await click(".visual-menu .item.persistence");
	await sleep(1000);
	keys.swapSaved = await evaluate(`localStorage.getItem("ffplayx.visuals")`);
	keys.reassigned = await layer("reassigned");
	keys.persistence = await layer("persistence");
	keys.persistenceBox = await evaluate(
		`document.querySelector("canvas.persistence").getBoundingClientRect().width`,
	);
	await click(".visual-menu .item.spectrogram");
	await click(".visual-menu .item.vectorscope");
	await sleep(1000);
	keys.pairSaved = await evaluate(`localStorage.getItem("ffplayx.visuals")`);
	keys.vectorscope = await layer("vectorscope");
	await click(".visual-menu .item.waves");
	await sleep(500);
	keys.wavesSaved = await evaluate(`localStorage.getItem("ffplayx.visuals")`);
	keys.waves = await layer("waves");
	await click(".visual-menu .item.stereo");
	await sleep(500);
	keys.stereo = await layer("stereo");
	keys.stereoSaved = await evaluate(`localStorage.getItem("ffplayx.visuals")`);
	await click(".visual-menu .item.chroma");
	await sleep(500);
	keys.chroma = await layer("chroma");
	keys.chromaSaved = await evaluate(`localStorage.getItem("ffplayx.visuals")`);
	keys.pitches = await evaluate(
		`document.querySelectorAll(".pitch-labels span").length`,
	);
	await click(".visual-menu .item.envelope");
	await sleep(500);
	keys.envelope = await layer("envelope");
	keys.envelope.saved = await evaluate(
		`localStorage.getItem("ffplayx.visuals")`,
	);
	await click(".visual-menu .item.spectrogram");
	await click(".visual-menu .item.waves");
	await click('button[aria-label="Visuals"]');
	await sleep(300);
	keys.swapBack = await evaluate(`localStorage.getItem("ffplayx.visuals")`);
}
const panelShot = await send("Page.captureScreenshot", { format: "png" });
writeFileSync(
	screenshotPath.replace(/\.png$/, "-playlist.png"),
	Buffer.from(panelShot.data, "base64"),
);

{
	const stage = await center(".stage");
	const data = {
		items: [],
		files: [`${workDir}/album`],
		dragOperationsMask: 1,
	};
	for (const type of ["dragEnter", "dragOver", "drop"]) {
		await send("Input.dispatchDragEvent", {
			type,
			x: stage.x,
			y: stage.y,
			data,
		});
	}
	await sleep(800);
	keys.rowsAfterFolderDrop = await rows();
	for (const type of ["dragEnter", "dragOver", "drop"]) {
		await send("Input.dispatchDragEvent", {
			type,
			x: stage.x,
			y: stage.y,
			data,
		});
	}
	await sleep(800);
	keys.repeatedDrop = { rows: await rows(), notice: await text(".notice") };
	await setFiles("input[type=file]", [
		...toneFiles.slice(0, 2),
		`${workDir}/album/tone-3.wav`,
	]);
	await sleep(500);
	keys.repeatedPick = { rows: await rows(), notice: await text(".notice") };
}
{
	const before = await rows();
	await setFiles("input[type=file]", [
		`${workDir}/tone.wma`,
		`${workDir}/clip.avi`,
		`${workDir}/tone.wma`,
	]);
	await sleep(300);
	keys.playedElsewhere = {
		notice: await text(".notice.warning"),
		rowsKept: (await rows()).join("|") === before.join("|"),
		accept: await evaluate(
			`document.querySelector("input[type=file]").accept.split(",")`,
		),
	};
}
{
	await setFiles("input[type=file]", [
		`${workDir}/broken.wav`,
		`${workDir}/gone.wav`,
	]);
	await sleep(500);
	unlinkSync(`${workDir}/gone.wav`);
	const listed = await rows();
	await click(`.track:nth-child(${listed.indexOf("broken.wav") + 1})`);
	let notice = null;
	for (let i = 0; i < 40 && !/gone\.wav/.test(notice ?? ""); i++) {
		await sleep(100);
		notice = await text(".notice.warning");
	}
	keys.removal = {
		order: listed.slice(-2),
		notice,
		struck: await evaluate(
			`[...document.querySelectorAll(".track.broken .name")].map((e) => e.textContent).sort()`,
		),
		current: await text('.track[aria-current="true"] .name'),
	};
	await click(`.track:nth-child(${(await rows()).indexOf("broken.wav") + 1})`);
	let retry = null;
	for (let i = 0; i < 40 && !/^skipped broken\.wav/.test(retry ?? ""); i++) {
		await sleep(100);
		retry = await text(".notice.warning");
	}
	keys.retry = {
		notice: retry,
		struck: await evaluate(
			`[...document.querySelectorAll(".track.broken .name")].map((e) => e.textContent).sort()`,
		),
	};
	// The last entry cannot play, so the playlist ends with nothing to show, and a click starts it over.
	await sleep(3000);
	keys.finished = await ending();
	await clickAt(await stagePoint());
	await sleep(300);
	keys.finishedRestarted = await ending();
}
{
	await setFiles("input[type=file]", [
		`${workDir}/clip.webm`,
		`${workDir}/clip.srt`,
	]);
	await sleep(500);
	await click(`.track:nth-child(${(await rows()).indexOf("clip.webm") + 1})`);
	await sleep(1500);
	const state = () =>
		evaluate(`({
      picture: !document.querySelector("video").hidden,
      visuals: !document.querySelector(".visuals").hidden,
      captions: document.querySelector(".captions:not([hidden])")?.textContent ?? null,
    })`);
	keys.videoStart = await state();
	{
		const time = () => evaluate(`document.querySelector("video").currentTime`);
		await press(".");
		await sleep(300);
		const first = await time();
		await press(".");
		await sleep(300);
		const second = await time();
		await press(",");
		await sleep(300);
		keys.frames = {
			paused: await evaluate(`document.querySelector("video").paused`),
			forward: second - first,
			back: (await time()) - second,
			measure: await evaluate(
				`(({ least, per, count, span }) => ({ least, per, count, span }))(document.querySelector("video").__ffplayxFrames ?? {})`,
			),
		};
	}
	await press("S", SHIFT);
	let pictures = [];
	for (let i = 0; i < 30 && !pictures.length; i++) {
		await sleep(100);
		pictures = readdirSync(`${workDir}/downloads`).filter((f) =>
			/^clip-.*\.png$/.test(f),
		);
	}
	keys.picture = {
		files: pictures,
		png:
			pictures.length > 0 &&
			readFileSync(`${workDir}/downloads/${pictures[0]}`)
				.subarray(1, 4)
				.toString() === "PNG",
		notice: await text(".notice"),
	};
	await press("`");
	await sleep(700);
	keys.stats = await evaluate(
		`document.querySelector(".stats")?.innerText ?? null`,
	);
	await checkA11y("statistics");
	await click(".stats .lines");
	await sleep(200);
	keys.statsClick = await evaluate(`({
      paused: document.querySelector("video").paused,
      select: getComputedStyle(document.querySelector(".stats")).userSelect,
    })`);
	const statsShot = await send("Page.captureScreenshot", { format: "png" });
	writeFileSync(
		screenshotPath.replace(/\.png$/, "-stats.png"),
		Buffer.from(statsShot.data, "base64"),
	);
	await press("`");
	await sleep(100);
	keys.statsClosed = await evaluate(`!document.querySelector(".stats")`);
	const pausedAt = await evaluate(
		`document.querySelector("video").currentTime`,
	);
	await click('.track[aria-current="true"]');
	await sleep(300);
	keys.currentClick = await evaluate(`({
      playing: !document.querySelector("video").paused,
      from: ${pausedAt},
      at: document.querySelector("video").currentTime,
    })`);
	await click('button[aria-label="Visuals"]');
	await sleep(200);
	await click(".visual-menu .item.videos");
	await sleep(800);
	keys.videoCovered = await state();
	keys.videosSaved = await evaluate(
		`localStorage.getItem("ffplayx.visuals-on-videos")`,
	);
	await click(".visual-menu .item.spectrogram");
	await sleep(300);
	keys.videoBlack = await state();
	keys.videoBlackLayers = await evaluate(
		`[...document.querySelectorAll(".visuals canvas")].every((c) => c.width === 0)`,
	);
	await click(".visual-menu .item.spectrogram");
	await click(".visual-menu .item.videos");
	await click('button[aria-label="Visuals"]');
	await sleep(300);
	keys.videoAgain = await state();
	// The video is the last entry: with repeat off, played to its end, it stays there toned, a click shows it in its own colors, and the next starts the playlist over.
	const repeat = async (label) => {
		for (let i = 0; i < 3; i++) {
			if (
				await evaluate(
					`!!document.querySelector('button[aria-label="Repeat: ${label}"]')`,
				)
			)
				return;
			await click('button[aria-label^="Repeat"]');
		}
	};
	await repeat("off");
	await press("9");
	for (let i = 0; i < 40 && !(await ending()).toned; i++) await sleep(100);
	keys.videoEnded = await ending();
	await clickAt(await stagePoint());
	await sleep(300);
	keys.videoResumed = await ending();
	await clickAt(await stagePoint());
	await sleep(300);
	keys.videoRestarted = await ending();
	await repeat("one track");
}
{
	await setFiles("input[type=file]", [`${workDir}/tagged.flac`]);
	let listed = [];
	for (let i = 0; i < 30 && !listed.includes("Band – Song"); i++) {
		await sleep(100);
		listed = await rows();
	}
	keys.tagRow = listed.includes("Band – Song");
	await click(`.track:nth-child(${listed.indexOf("Band – Song") + 1})`);
	await sleep(800);
	await press("i");
	await sleep(300);
	keys.tagInfo = await evaluate(`(() => {
    const keys = [...document.querySelectorAll(".info dt")].map((e) => e.textContent);
    const values = [...document.querySelectorAll(".info dd")].map((e) => e.textContent);
    const cover = document.querySelector(".info-panel .cover");
    return { rows: Object.fromEntries(keys.map((k, i) => [k, values[i]])), cover: cover?.naturalWidth ?? 0 };
  })()`);
	await press("i");
	keys.tagSession = await evaluate(`(() => {
    const m = navigator.mediaSession.metadata;
    return { title: m?.title, artist: m?.artist, album: m?.album, artwork: m?.artwork.length ?? 0 };
  })()`);
}
{
	const now = () => evaluate(`document.querySelector("video").currentTime`);
	const band = () =>
		evaluate(
			`(() => { const e = document.querySelector(".ab-loop"); return e ? e.getBoundingClientRect().width : null; })()`,
		);
	if (await evaluate(`document.querySelector("video").paused`))
		await press(" ");
	await sleep(300);
	const start = await now();
	await press("b");
	keys.abMark = await band();
	await sleep(1200);
	const end = await now();
	await press("b");
	keys.abBand = await band();
	const times = [];
	for (let i = 0; i < 30; i++) {
		times.push(await now());
		await sleep(100);
	}
	keys.abLoop = {
		start,
		end,
		low: Math.min(...times),
		high: Math.max(...times),
		wrapped: times.some((t, i) => i > 0 && t < times[i - 1]),
	};
	await press("b");
	await sleep(100);
	keys.abOff = await band();
}
{
	await click('.panel button[aria-label="Delete tracks"]');
	await sleep(100);
	const state = () =>
		evaluate(`({
      bar: !!document.querySelector(".delete-bar"),
      deleteEnabled: !document.querySelector(".delete-bar .danger")?.disabled,
      all: document.querySelector(".select-all")?.getAttribute("aria-checked") ?? null,
      boxes: document.querySelectorAll('.track[role="checkbox"]').length,
      chosen: [...document.querySelectorAll('.track[aria-checked="true"] .name')].map((e) => e.textContent).sort(),
    })`);
	keys.deleteStart = await state();
	await checkA11y("delete");
	await click(".select-all");
	await click(".select-all");
	await sleep(100);
	keys.deleteNone = await state();
	await click(".track:nth-child(1)");
	await sleep(100);
	keys.deleteChosen = await state();
	keys.rowsBeforeDelete = await rows();
	await click(".delete-bar .danger");
	await sleep(300);
	keys.rowsAfterDelete = await rows();
	keys.deleteEnd = await state();
}
keys.pipButton = await evaluate(
	`!!document.querySelector('.bar button[aria-label="Picture-in-picture"]')`,
);
if (keys.pipButton) {
	await press("p");
	await sleep(1000);
	keys.pip = await evaluate(`(async () => {
    const w = documentPictureInPicture.window;
    if (!w) return null;
    const doc = w.document;
    const c = doc.querySelector("canvas");
    const img = c.getContext("2d").getImageData(0, 0, c.width, c.height).data;
    const lit = img.some((v, i) => i % 4 !== 3 && v > 0);
    const video = document.querySelector("video");
    const before = video.paused;
    doc.querySelector(".play").click();
    await new Promise((r) => setTimeout(r, 300));
    const toggled = video.paused !== before;
    doc.querySelector(".play").click();
    const key = (k) => doc.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true }));
    key("s");
    await new Promise((r) => setTimeout(r, 200));
    const alert = doc.querySelector(".alert").textContent;
    key("s");
    const buttons = [...doc.querySelectorAll("button")].map((b) => b.className);
    const cover = !!document.querySelector(".pip-cover");
    w.close();
    await new Promise((r) => setTimeout(r, 300));
    return { lit, toggled, alert, buttons, cover, coverAfter: !!document.querySelector(".pip-cover") };
  })()`);
}
keys.tooltips = await evaluate(
	`document.querySelectorAll("button[title]").length`,
);
// Closing the playlist under the mouse must not keep the panels from hiding, which they do only while playing; once the playlist has finished, the first press goes back into its last entry, and the next starts it over.
for (let i = 0; i < 2; i++) {
	if (!(await evaluate(`document.querySelector("video").paused`))) break;
	await press(" ");
	await sleep(300);
}
await click('.panel button[aria-label="Close"]');
{
	const stage = await center(".stage");
	await moveMouse(stage.x, stage.y);
	keys.idleAfterClose = await waitIdle(true, 4000);
}

keys.policy = await evaluate(
	`document.querySelector('meta[http-equiv="Content-Security-Policy"]')?.content ?? null`,
);
keys.violationsBefore = await evaluate(`window.__violations.slice()`);
keys.fetchOut = await evaluate(
	`fetch("https://example.com/").then(() => "loaded", () => "blocked")`,
);
await sleep(200);
keys.violationsAfter = await evaluate(`window.__violations.slice()`);
keys.worker = await evaluate(`Promise.race([
    navigator.serviceWorker.ready.then((r) => r.active?.scriptURL ?? null),
    new Promise((r) => setTimeout(() => r("timeout"), 5000)),
  ])`);
keys.manifest =
	await evaluate(`fetch("./manifest.webmanifest").then((r) => r.json()).then((m) => ({
    name: m.name, handlers: m.file_handlers?.length ?? 0, icons: m.icons.length,
  }))`);
keys.installErrors = (
	await send("Page.getInstallabilityErrors")
).installabilityErrors.map((e) => e.errorId);
{
	await send("Browser.grantPermissions", {
		origin: new URL(pageUrl).origin,
		permissions: [
			"clipboardReadWrite",
			"clipboardSanitizedWrite",
			"wakeLockScreen",
		],
	});
	await send("Emulation.setFocusEmulationEnabled", { enabled: true });
	await evaluate(`navigator.clipboard.writeText("example.com/clip.mp3")`);
	await press("l");
	await sleep(200);
	await click('.panel button[aria-label^="Add files"]');
	await sleep(200);
	await click(".panel .popup .item:last-of-type");
	await sleep(300);
	const field = () =>
		evaluate(`(() => {
      const input = document.querySelector(".dialog input");
      return input && { value: input.value, selected: input.selectionEnd - input.selectionStart, focused: document.activeElement === input };
    })()`);
	keys.urlOpened = {
		field: await field(),
		menu: await evaluate(`!!document.querySelector(".panel .popup")`),
	};
	await checkA11y("address");
	const speedBefore = await evaluate(
		`document.querySelector("video").playbackRate`,
	);
	// The pasted address is selected, so typing replaces it.
	await send("Input.insertText", { text: "nope" });
	await press("Enter");
	await sleep(100);
	keys.urlRefused = await text(".notice.warning");
	for (let i = 0; i < 4; i++) await press("Backspace");
	keys.urlTypingKept =
		(await evaluate(`document.querySelector("video").playbackRate`)) ===
		speedBefore;
	const ftp = "ftp://127.0.0.1/a.mp3";
	await send("Input.insertText", { text: ftp });
	await press("Enter");
	await sleep(100);
	keys.urlScheme = await text(".notice.warning");
	for (let i = 0; i < ftp.length; i++) await press("Backspace");
	await send("Input.insertText", { text: "127.0.0.1:9/stream.webm" });
	await press("Enter");
	await sleep(300);
	keys.urlAdded = {
		rows: await rows(),
		dialog: await evaluate(`!!document.querySelector(".dialog")`),
	};
	const stage = await center(".stage");
	const data = {
		items: [
			{ mimeType: "text/uri-list", data: "http://127.0.0.1:9/linked.webm" },
		],
		dragOperationsMask: 1,
	};
	for (const type of ["dragEnter", "dragOver", "drop"]) {
		await send("Input.dispatchDragEvent", {
			type,
			x: stage.x,
			y: stage.y,
			data,
		});
	}
	await sleep(300);
	keys.urlDropped = await rows();
	for (const type of ["dragEnter", "dragOver", "drop"]) {
		await send("Input.dispatchDragEvent", {
			type,
			x: stage.x,
			y: stage.y,
			data,
		});
	}
	await sleep(300);
	keys.urlRepeated = {
		rows: (await rows()).length,
		notice: await text(".notice"),
	};
	await press("l");
	await sleep(200);
}

await press("l");
await sleep(200);
await click('.panel button[aria-label="Delete tracks"]');
await click(".select-all");
await click(".delete-bar .danger");
await sleep(200);
keys.hintAfterQuit = await evaluate(`!!document.querySelector(".hint")`);
keys.sessionAfterQuit = await evaluate(`navigator.mediaSession.playbackState`);
{
	const dialog = () => evaluate(`!!document.querySelector(".dialog")`);
	const open = async () => {
		await click(".hint .text-button");
		await sleep(200);
		await click(".hint .popup .item:last-of-type");
		await sleep(200);
	};
	await open();
	keys.hintDialog = {
		shown: await dialog(),
		value: await evaluate(
			`document.querySelector(".dialog input")?.value ?? null`,
		),
		focus: await evaluate(`document.activeElement?.tagName ?? null`),
	};
	await press("Escape");
	await sleep(100);
	keys.hintDialog.afterEscape = await dialog();
	await open();
	keys.hintDialog.reopened = await dialog();
	// Low on the left, beside the dialog.
	const y = await evaluate(
		`document.querySelector(".backdrop").getBoundingClientRect().bottom - 10`,
	);
	for (const type of ["mousePressed", "mouseReleased"]) {
		await send("Input.dispatchMouseEvent", {
			type,
			x: 10,
			y,
			button: "left",
			clickCount: 1,
		});
	}
	await sleep(100);
	keys.hintDialog.afterClick = await dialog();
}
{
	const page = () =>
		evaluate(`({
      languages: navigator.languages.join(","),
      lang: document.documentElement.lang,
      hint: document.querySelector(".hint .drop")?.textContent ?? null,
      full: document.querySelector(".bar button[aria-label='全屏']") !== null,
      // One request, the one that index.html started.
      requests: performance.getEntriesByType("resource")
        .filter((entry) => new URL(entry.name).pathname.startsWith("/locales/")).length,
      atReady: window.__langAtReady ?? null,
    })`);
	keys.english = await page();
	const userAgent = await evaluate(`navigator.userAgent`);
	await send("Emulation.setUserAgentOverride", {
		userAgent,
		acceptLanguage: "zh-CN,zh",
	});
	// Browsers judge the page's language as it loads, so lang must be right by then.
	await send("Page.addScriptToEvaluateOnNewDocument", {
		source: `document.addEventListener("DOMContentLoaded", () => { window.__langAtReady = document.documentElement.lang; });`,
	});
	await send("Page.reload");
	for (
		let i = 0;
		i < 50 && !(await evaluate(`!!document.querySelector(".hint")`));
		i++
	)
		await sleep(100);
	keys.chinese = await page();
	keys.chineseViolations = await evaluate(`window.__violations.slice()`);
	await send("Emulation.setUserAgentOverride", {
		userAgent,
		acceptLanguage: "en-US",
	});
}
{
	const tap = async (selector) => {
		const { x, y } = await center(selector);
		await send("Input.dispatchTouchEvent", {
			type: "touchStart",
			touchPoints: [{ x, y }],
		});
		await send("Input.dispatchTouchEvent", {
			type: "touchEnd",
			touchPoints: [],
		});
		await sleep(300);
	};
	const state = () =>
		evaluate(`({
      paused: document.querySelector("video").paused,
      idle: document.querySelector(".player").classList.contains("idle"),
      locked: document.querySelector(".player").classList.contains("locked"),
      bar: getComputedStyle(document.querySelector(".bar")).display !== "none",
      locks: [...document.querySelectorAll(".lock")].map((b) => b.getAttribute("aria-pressed")),
    })`);
	const fits = [];
	await send("Emulation.setTouchEmulationEnabled", {
		enabled: true,
		maxTouchPoints: 5,
	});
	for (const width of [360, 390]) {
		await send("Emulation.setDeviceMetricsOverride", {
			width,
			height: 780,
			deviceScaleFactor: 2,
			mobile: true,
		});
		await send("Page.reload");
		// The hint mounts before the stylesheet that selects the touch or drop text.
		for (
			let i = 0;
			i < 50 &&
			!(await evaluate(`(() => {
        const hint = document.querySelector(".hint");
        return hint && getComputedStyle(hint).display === "flex";
      })()`));
			i++
		)
			await sleep(100);
		if (width === 360)
			keys.touchHint = await evaluate(
				`[...document.querySelectorAll(".hint p")].find((p) => getComputedStyle(p).display !== "none")?.textContent ?? null`,
			);
		await setFiles("input[type=file]", toneFiles);
		for (
			let i = 0;
			i < 50 && (await evaluate(`document.querySelector("video").paused`));
			i++
		)
			await sleep(100);
		fits.push(
			await evaluate(
				`({ width: innerWidth, page: document.documentElement.scrollWidth, bar: document.querySelector(".bar").scrollWidth })`,
			),
		);
	}
	keys.mobile = { fits };
	await checkA11y("phone");
	for (let i = 0; i < 60 && !(await state()).idle; i++) await sleep(100);
	keys.mobile.beforeTap = await state();
	await tap(".stage");
	keys.mobile.tapWhileIdle = await state();
	await tap(".stage");
	keys.mobile.tapToPause = await state();
	await tap(".stage");
	keys.mobile.tapToPlay = await state();
	keys.mobile.lockSymmetry = await evaluate(`(() => {
    const left = document.querySelector(".lock.left")?.getBoundingClientRect();
    const right = document.querySelector(".lock.right")?.getBoundingClientRect();
    return left && right
      ? Math.abs(left.left - (innerWidth - right.right)) < 1 &&
          Math.abs(left.top - right.top) < 1 &&
          left.width === right.width &&
          left.height === right.height
      : false;
  })()`);
	await tap(".lock.left");
	keys.mobile.locked = await state();
	await tap(".stage");
	keys.mobile.lockHidden = await state();
	await tap(".stage");
	keys.mobile.lockShown = await state();
	await tap(".lock.right");
	keys.mobile.unlocked = await state();
	await send("Emulation.clearDeviceMetricsOverride");
	await send("Emulation.setTouchEmulationEnabled", { enabled: false });
}
{
	const files = createServer((request, response) => {
		const name = new URL(request.url, "http://x").pathname.slice(1);
		const path = `${workDir}/${name}`;
		if (!/^[\w.-]+$/.test(name) || !existsSync(path)) {
			response.writeHead(404, { "Access-Control-Allow-Origin": "*" }).end();
			return;
		}
		// Byte ranges, as media servers answer them, let the browser seek in the media.
		const body = readFileSync(path);
		const range = /^bytes=(\d+)-(\d*)$/.exec(request.headers.range ?? "");
		const headers = {
			"Access-Control-Allow-Origin": "*",
			"Accept-Ranges": "bytes",
		};
		if (name.endsWith(".html")) headers["Content-Type"] = "text/html";
		if (range) {
			const start = Number(range[1]);
			const end = range[2]
				? Math.min(Number(range[2]), body.length - 1)
				: body.length - 1;
			headers["Content-Range"] = `bytes ${start}-${end}/${body.length}`;
			response.writeHead(206, headers).end(body.subarray(start, end + 1));
		} else {
			response.writeHead(200, headers).end(body);
		}
	});
	await new Promise((resolve) => files.listen(0, "127.0.0.1", resolve));
	const site = `http://127.0.0.1:${files.address().port}`;
	writeFileSync(
		`${workDir}/remote.m3u8`,
		"#EXTM3U\n#EXTINF:20,Remote A\ntone-1.wav\n#EXTINF:20,Remote B\nC:\\Music\\tone-2.wav\n",
	);
	writeFileSync(
		`${workDir}/remote.srt`,
		"1\n00:00:00,000 --> 00:01:00,000\nHello remote\n",
	);
	const visualsBefore = await evaluate(
		`localStorage.getItem("ffplayx.visuals")`,
	);
	const query = new URLSearchParams([
		["playlist", `${site}/remote.m3u8`],
		["subtitle", `${site}/early.srt`],
		["url", `${site}/tone-2.wav`],
		["subtitle", `${site}/remote.srt`],
		["url", `${site}/tone-1.wav`],
		["t", "1.5"],
		["repeat", "all"],
		["visuals", "bars"],
		["speed", "2.5x"],
		["volume", "40"],
	]);
	await send("Page.navigate", { url: `${pageUrl}?${query}` });
	for (
		let i = 0;
		i < 50 &&
		(await evaluate(`document.querySelectorAll(".track").length`)) < 3;
		i++
	)
		await sleep(100);
	await sleep(500);
	keys.requested = await evaluate(`({
    rows: [...document.querySelectorAll(".track .name")].map((e) => e.textContent),
    missing: document.querySelectorAll(".track.missing").length,
    policy: document.querySelector('meta[http-equiv="Content-Security-Policy"]')?.content ?? null,
    time: document.querySelector("video").currentTime,
    source: document.querySelector("video").currentSrc,
    rate: document.querySelector("video").playbackRate,
    volume: document.querySelector("video").volume,
    warning: document.querySelector(".notice.warning")?.textContent ?? null,
    repeat: !!document.querySelector('button[aria-label="Repeat: loop all"]'),
    layers: ["spectrogram", "bars"].filter((name) => document.querySelector("canvas." + name)?.hidden === false),
    visualsSaved: localStorage.getItem("ffplayx.visuals"),
  })`);
	keys.requested.visualsBefore = visualsBefore;
	await click(".track:nth-child(3)");
	await sleep(800);
	keys.requested.subtitle = await evaluate(`(() => {
    const track = [...document.querySelector("video").textTracks].find((t) => t.mode === "showing");
    return track ? { label: track.label, cue: track.activeCues?.[0]?.text ?? null } : null;
  })()`);
	keys.requested.violations = await evaluate(`window.__violations.slice()`);
	keys.requested.site = site;
	// Sharing with the installed app posts to ./share, as these forms on another site do; the service worker hands the files to the page it opens, and opens a link as `url`.
	writeFileSync(
		`${workDir}/share.html`,
		`<form id="files" method="post" enctype="multipart/form-data" action="${pageUrl}share">` +
			`<input type="file" name="media" multiple></form>` +
			`<form id="link" method="post" enctype="multipart/form-data" action="${pageUrl}share">` +
			`<input name="text" value="listen: ${site}/tone-1.wav"></form>`,
	);
	const shareAs = async (form) => {
		await send("Page.navigate", { url: `${site}/share.html` });
		for (
			let i = 0;
			i < 50 && !(await evaluate(`!!document.querySelector("#${form}")`));
			i++
		)
			await sleep(100);
		if (form === "files") await setFiles("#files input", toneFiles);
		await evaluate(`document.querySelector("#${form}").submit()`);
		await sleep(500);
		for (
			let i = 0;
			i < 50 && !(await evaluate(`!!document.querySelector(".top .count")`));
			i++
		)
			await sleep(100);
		await sleep(1000);
		return evaluate(`({
      address: location.pathname + location.search,
      count: document.querySelector(".top .count")?.textContent ?? null,
      source: document.querySelector("video")?.currentSrc ?? null,
      playing: !document.querySelector("video").paused,
      alert: document.querySelector(".alerts")?.textContent ?? "",
    })`);
	};
	keys.sharedFiles = await shareAs("files");
	keys.sharedLink = await shareAs("link");

	// Switch tabs during the short track. The next track should keep playing without extending the time spent drawing in the background.
	await send("Emulation.setFocusEmulationEnabled", { enabled: false });
	const background = new URLSearchParams([
		["url", `${site}/short.wav`],
		["url", `${site}/tone-1.wav`],
		["visuals", "spectrogram"],
		["repeat", "off"],
		["speed", "1x"],
	]);
	const sample = (pip = false) =>
		evaluate(`(() => {
      const video = document.querySelector("video");
      const c = ${pip} ? documentPictureInPicture.window?.document.querySelector("canvas") : document.querySelector("canvas.spectrogram");
      if (!video || !c?.width || !c.height) return null;
      const pixels = c.getContext("2d").getImageData(0, 0, c.width, c.height).data;
      let lit = 0;
      for (let i = 0; i < pixels.length; i += 4) if (pixels[i] || pixels[i + 1] || pixels[i + 2]) lit++;
      return { hidden: document.hidden, visible: !c.ownerDocument.hidden, track: video.currentSrc.split("/").pop(), time: video.currentTime, lit };
    })()`);
	const switchTabs = async (pip) => {
		await send("Page.navigate", { url: `${pageUrl}?${background}` });
		let first;
		for (let i = 0; i < 50; i++) {
			await sleep(100);
			first = await sample();
			if (first?.track === "short.wav" && first.lit) break;
		}
		if (pip) {
			await press("p");
			await sleep(350);
		}
		const { targetId } = await send("Target.createTarget", {
			url: "about:blank",
		});
		await sleep(2200);
		const before = await sample(pip);
		await sleep(600);
		const after = await sample(pip);
		await send("Page.bringToFront");
		await send("Target.closeTarget", { targetId });
		if (pip) await evaluate("documentPictureInPicture.window?.close()");
		await sleep(500);
		return { first, before, after, restored: await sample() };
	};
	keys.background = await switchTabs(false);
	if (keys.pipButton) keys.backgroundPip = await switchTabs(true);
	files.close();
}
if (process.env.ONLINE) {
	const readme = readFileSync(new URL("../README.md", import.meta.url), "utf8");
	const example = /^https:\/\/ffplayx\.ciuzhienki\.org\/(\?\S+)$/m.exec(readme);
	keys.online = { example: example?.[0] ?? null, tracks: [] };
	if (example) {
		await send("Page.navigate", { url: `${pageUrl}${example[1]}` });
		for (
			let i = 0;
			i < 100 &&
			(await evaluate(`document.querySelectorAll(".track").length`)) === 0;
			i++
		)
			await sleep(100);
		const count = await evaluate(`document.querySelectorAll(".track").length`);
		for (let i = 1; i <= count; i++) {
			await click(`.track:nth-child(${i})`);
			await sleep(6000);
			keys.online.tracks.push(
				await evaluate(`(() => {
          const video = document.querySelector("video");
          const canvas = document.querySelector("canvas.spectrogram");
          const pixels = canvas.width ? canvas.getContext("2d").getImageData(0, 0, canvas.width, canvas.height).data : [];
          let lit = 0;
          for (let i = 0; i < pixels.length; i += 4) if (pixels[i] || pixels[i + 1] || pixels[i + 2]) lit++;
          return {
            source: video.currentSrc.split("/").pop(),
            time: video.currentTime,
            picture: video.videoWidth > 0,
            lit,
            message: document.querySelector(".message")?.textContent ?? null,
          };
        })()`),
			);
		}
		keys.online.violations = await evaluate(`window.__violations.slice()`);
	}
}
ws.close();

// The spectrum is sized for a window as tall as the screen (`ffplay -fs`) and scaled to the canvas. Same rule as `nb_freq` in src/viz/rdft.rs: the FFT window is the smallest power of two >= 2 * reference height.
const windowLen = 2 ** Math.ceil(Math.log2(Math.max(2, 2 * report.reference)));
const rowsPerBin = report.height / report.reference;
const expectedRow = (hz) => ((hz * windowLen) / SAMPLE_RATE) * rowsPerBin;
const tolerance = Math.max(1, rowsPerBin) + 1;
const failures = [];
const check = (ok, what) => ok || failures.push(what);
check(report.message === null, `player shows an error: ${report.message}`);
check(
	report.playing && report.time > 1,
	`media is not playing (time ${report.time})`,
);
check(
	Math.abs(report.left.bin - expectedRow(LEFT_HZ)) <= tolerance,
	`left peak at row ${report.left.bin}, expected ${expectedRow(LEFT_HZ).toFixed(1)}`,
);
check(
	Math.abs(report.right.bin - expectedRow(RIGHT_HZ)) <= tolerance,
	`right peak at row ${report.right.bin}, expected ${expectedRow(RIGHT_HZ).toFixed(1)}`,
);
check(
	report.left.rgb[0] === 255 && report.left.rgb[1] < 16,
	`left peak color ${report.left.rgb} is not red`,
);
check(
	report.right.rgb[1] === 255 && report.right.rgb[0] < 16,
	`right peak color ${report.right.rgb} is not green`,
);
const [r, g, b] = report.left.rgb;
check(b === (r + g) >> 1, `blue ${b} is not the average of ${r} and ${g}`);
const expectedColumns = report.time * COLUMNS_PER_SECOND;
check(
	report.lastColumn > expectedColumns * 0.7 &&
		report.lastColumn < expectedColumns * 1.3,
	`cursor at column ${report.lastColumn}, expected about ${expectedColumns.toFixed(0)}`,
);
check(keys.idleWhilePlaying, "panels did not hide while playing");
check(
	keys.shownOnMove && !keys.idleOverBar,
	`panels hid while the mouse was over the bar (shown ${keys.shownOnMove}, idle ${keys.idleOverBar})`,
);
check(
	/^tone-\d\.wav$/.test(keys.title ?? ""),
	`top bar title is ${keys.title}`,
);
check(
	keys.sessionTitle === keys.title && keys.sessionPlaying === "playing",
	`media session shows ${keys.sessionTitle} ${keys.sessionPlaying}`,
);
check(
	keys.wakeWhilePlaying === 1 && keys.wakeWhilePaused === 0,
	`screen wake locks playing and paused: ${keys.wakeWhilePlaying}, ${keys.wakeWhilePaused}`,
);
check(
	keys.sessionPaused === "paused",
	`media session state after pause: ${keys.sessionPaused}`,
);
check(
	keys.afterNext === "2 / 2",
	`Next did not move to track 2: ${keys.afterNext}`,
);
check(
	keys.afterSpace === keys.afterNext,
	`Space on the focused Next button changed track: ${keys.afterSpace}`,
);
check(
	keys.pausedAfterSpace !== keys.pausedBeforeSpace,
	"Space did not toggle pause",
);
check(
	keys.info.includes("modified") &&
		!keys.info.includes("title") &&
		!keys.info.includes("speed"),
	`i showed the details ${keys.info}`,
);
check(
	keys.stageClickPlays && keys.stageClickPauses,
	`clicks on the picture: plays ${keys.stageClickPlays}, pauses ${keys.stageClickPauses}`,
);
check(keys.seeks.join(",") === "16,11,0,10,0", `seek keys gave ${keys.seeks}`);
check(
	Math.abs(keys.volumeDown - 0.95) < 1e-6 &&
		keys.volumeUp === 1 &&
		/volume 95%/.test(keys.volumeNotice ?? ""),
	`volume keys gave ${keys.volumeDown}, ${keys.volumeUp}, notice ${keys.volumeNotice}`,
);
check(
	keys.alertPlace.dx < 2 && keys.alertPlace.dy < 40 && keys.alertPlace.z >= 20,
	`notice is not in the middle on top: ${JSON.stringify(keys.alertPlace)}`,
);
check(
	keys.pageUp === "1 / 2" && keys.pageDown === "2 / 2",
	`page keys gave ${keys.pageUp}, ${keys.pageDown}`,
);
check(
	keys.removal.order.join(",") === "broken.wav,gone.wav" &&
		keys.removal.struck.join(",") === "broken.wav,gone.wav" &&
		!["broken.wav", "gone.wav"].includes(keys.removal.current) &&
		/skipped 2 entries that cannot play: broken\.wav \(.+\); gone\.wav \(the file was moved/.test(
			keys.removal.notice ?? "",
		),
	`entries that cannot play: ${JSON.stringify(keys.removal)}`,
);
check(
	/^skipped broken\.wav \(/.test(keys.retry.notice ?? "") &&
		keys.retry.struck.join(",") === "broken.wav,gone.wav",
	`retrying a struck-out entry: ${JSON.stringify(keys.retry)}`,
);
check(
	keys.videoStart.picture &&
		!keys.videoStart.visuals &&
		keys.videoStart.captions === null &&
		!keys.videoCovered.picture &&
		keys.videoCovered.visuals &&
		keys.videoCovered.captions === "Hello clip" &&
		keys.videosSaved === "on" &&
		keys.videoAgain.picture &&
		!keys.videoAgain.visuals,
	`visuals on videos: ${JSON.stringify([keys.videoStart, keys.videoCovered, keys.videosSaved, keys.videoAgain])}`,
);
check(
	!keys.videoBlack.picture && keys.videoBlack.visuals && keys.videoBlackLayers,
	`replacing the video with no visual chosen: ${JSON.stringify(keys.videoBlack)}, layers empty ${keys.videoBlackLayers}`,
);
check(
	keys.finished.toned &&
		keys.finished.said === "The playlist has played to its end" &&
		keys.finished.paused &&
		!keys.finishedRestarted.toned &&
		keys.finishedRestarted.said === null &&
		!keys.finishedRestarted.paused &&
		keys.finishedRestarted.at < 1 &&
		keys.finishedRestarted.current === keys.finishedRestarted.first,
	`the end of the playlist on an entry that cannot play, then a click: ${JSON.stringify([keys.finished, keys.finishedRestarted])}`,
);
check(
	keys.videoEnded.toned &&
		keys.videoEnded.filter.includes("sepia") &&
		keys.videoEnded.paused &&
		!keys.videoResumed.toned &&
		keys.videoResumed.filter === "none" &&
		keys.videoResumed.said === null &&
		keys.videoResumed.paused &&
		keys.videoResumed.left < 0.5 &&
		keys.videoResumed.current === "clip.webm" &&
		!keys.videoRestarted.toned &&
		!keys.videoRestarted.paused &&
		keys.videoRestarted.at < 1 &&
		keys.videoRestarted.current === keys.videoRestarted.first,
	`a video played to the end of the playlist, then a click, then another: ${JSON.stringify([keys.videoEnded, keys.videoResumed, keys.videoRestarted])}`,
);
check(
	!keys.pipButton ||
		(keys.pip?.lit &&
			keys.pip.toggled &&
			/shuffle (on|off)/.test(keys.pip.alert) &&
			keys.pip.cover &&
			!keys.pip.coverAfter &&
			keys.pip.buttons.join(",") === "speed,play,full"),
	`picture-in-picture window: ${JSON.stringify(keys.pip)}`,
);
check(
	keys.tagRow &&
		keys.tagInfo.rows.title === "Song" &&
		keys.tagInfo.rows.artist === "Band" &&
		keys.tagInfo.rows.album === "Album" &&
		keys.tagInfo.rows.track === "3 / 12" &&
		keys.tagInfo.rows.format === "FLAC" &&
		keys.tagInfo.rows["sample rate"] === "44.1 kHz" &&
		!("comment" in keys.tagInfo.rows) &&
		!("video" in keys.tagInfo.rows) &&
		keys.tagInfo.cover === 64 &&
		keys.tagSession.title === "Song" &&
		keys.tagSession.artist === "Band" &&
		keys.tagSession.artwork === 1,
	`tags: row ${keys.tagRow}, ${JSON.stringify(keys.tagInfo)}, session ${JSON.stringify(keys.tagSession)}`,
);
check(
	keys.abMark !== null &&
		keys.abBand > keys.abMark &&
		keys.abOff === null &&
		keys.abLoop.wrapped &&
		keys.abLoop.low >= keys.abLoop.start - 0.05 &&
		keys.abLoop.high <= keys.abLoop.end + 0.15,
	`A-B loop: mark ${keys.abMark}, band ${keys.abBand}, off ${keys.abOff}, ${JSON.stringify(keys.abLoop)}`,
);
check(
	keys.help.keys >= 20 &&
		/FFplayx \d+\.\d+/.test(keys.help.version ?? "") &&
		keys.helpClosed,
	`help panel: ${JSON.stringify(keys.help)}, closed ${keys.helpClosed}`,
);
check(
	startScreen.playlist && startScreen.help,
	`start screen buttons: ${JSON.stringify(startScreen)}`,
);
check(keys.tooltips === 0, `${keys.tooltips} buttons have tooltips`);
check(
	keys.hoverOpens &&
		keys.leaveCloses &&
		keys.clickPins &&
		keys.clickCloses &&
		keys.menuInside,
	`menu hover: opens ${keys.hoverOpens}, closes ${keys.leaveCloses}, click pins ${keys.clickPins}, click closes ${keys.clickCloses}, inside ${keys.menuInside}`,
);
check(
	keys.shuffleNotice === "shuffle on" &&
		keys.shuffleSaved === "on" &&
		keys.shuffleOff.notice === "shuffle off" &&
		keys.shuffleOff.saved === "off",
	`s did not turn shuffle on and off and keep it: ${keys.shuffleNotice}, saved ${keys.shuffleSaved}, then ${JSON.stringify(keys.shuffleOff)}`,
);
check(
	keys.rowsBefore.join("|") === "tone-1.wav|tone-2.wav",
	`picked files are not in name order: ${keys.rowsBefore}`,
);
check(
	/loop on/.test(keys.repeatAll ?? "") &&
		/repeat one on/.test(keys.repeatOne ?? ""),
	`repeat button did not cycle: ${keys.repeatAll}, ${keys.repeatOne}`,
);
check(
	keys.speedUp === 1.5 && keys.speedReset === 1,
	`speed keys gave ${keys.speedUp} then ${keys.speedReset}`,
);
check(keys.speedLabel === "1.5x", `speed button shows ${keys.speedLabel}`);
check(
	keys.sliderMax === 16 && keys.sliderMin === 0.1 && keys.preset === 2,
	`speed slider gave ${keys.sliderMax} and ${keys.sliderMin}, preset ${keys.preset}`,
);
check(
	keys.spectrogramAfter.width === keys.spectrogramBefore.width &&
		keys.spectrogramAfter.lit >= keys.spectrogramBefore.lit,
	`adding visuals changed the spectrogram: ${JSON.stringify(keys.spectrogramBefore)} -> ${JSON.stringify(keys.spectrogramAfter)}`,
);
check(
	!keys.bars.hidden && keys.bars.lit > 0,
	`bars layer: ${JSON.stringify(keys.bars)}`,
);
check(
	keys.barsAlphaAsBottom === 255 &&
		keys.barsAlphaAsOverlay === 0 &&
		keys.spectrogramAgain.lit > 0,
	`layer roles: bars alpha ${keys.barsAlphaAsBottom} as bottom, ${keys.barsAlphaAsOverlay} as overlay, spectrogram ${JSON.stringify(keys.spectrogramAgain)}`,
);
check(
	keys.visualsSaved === "spectrogram,bars" && keys.blend === 0,
	`visuals saved ${keys.visualsSaved}, bars corner alpha ${keys.blend}`,
);
check(
	keys.barsOn.on === "true" &&
		keys.barsOn.text === "Bars" &&
		keys.barsOff.on === "false" &&
		keys.barsOff.text === "Bars",
	`bars on and off: ${JSON.stringify([keys.barsOn, keys.barsOff])}`,
);
check(keys.allOff, "turning every visual off left a canvas drawn");
check(
	keys.swapSaved === "reassigned,persistence" &&
		keys.reassigned.lit > 0 &&
		keys.persistence.lit > 0 &&
		keys.persistence.width <= 960 &&
		keys.persistenceBox >= keys.persistence.width &&
		keys.pairSaved === "spectrogram,vectorscope" &&
		keys.vectorscope.lit > 0 &&
		keys.vectorscope.width <= 960 &&
		keys.wavesSaved === "spectrogram,waves" &&
		keys.waves.lit > 0 &&
		keys.waves.width <= 960 &&
		keys.stereoSaved === "stereo,waves" &&
		keys.stereo.lit > 0 &&
		keys.chromaSaved === "chroma,waves" &&
		keys.chroma.lit > 0 &&
		keys.pitches === 12 &&
		keys.swapBack === "spectrogram",
	`other visuals: saved ${keys.swapSaved} then ${keys.pairSaved} then ${keys.swapBack}, ${JSON.stringify([keys.reassigned, keys.persistence, keys.persistenceBox, keys.vectorscope, keys.waves, keys.stereo, keys.stereoSaved, keys.chroma, keys.chromaSaved, keys.pitches])}`,
);
check(
	keys.envelope.lit > 0 && keys.envelope.saved === "envelope,waves",
	`envelope: ${JSON.stringify(keys.envelope)}`,
);
check(
	keys.vKept[0] === keys.vKept[1],
	`v changed the visuals: ${JSON.stringify(keys.vKept)}`,
);
check(
	keys.canvasAfter.width === keys.canvasBefore.width &&
		keys.canvasAfter.height === keys.canvasBefore.height &&
		keys.canvasAfter.lit,
	`opening the playlist changed the canvas: ${JSON.stringify(keys.canvasBefore)} -> ${JSON.stringify(keys.canvasAfter)}`,
);
check(
	keys.sideAtStart === "left" &&
		keys.sideAfterDrag === "right" &&
		keys.sideAfterButton === "left" &&
		keys.sideSaved === "left",
	`playlist side: start ${keys.sideAtStart}, drag ${keys.sideAfterDrag}, button ${keys.sideAfterButton}, saved ${keys.sideSaved}`,
);
check(
	keys.deleteStart.bar &&
		keys.deleteStart.deleteEnabled &&
		keys.deleteStart.all === "mixed" &&
		keys.deleteStart.chosen.join(",") === "broken.wav,gone.wav" &&
		keys.deleteStart.boxes === keys.rowsBeforeDelete.length &&
		!keys.deleteNone.deleteEnabled &&
		keys.deleteNone.all === "false" &&
		keys.deleteChosen.deleteEnabled &&
		keys.deleteChosen.all === "mixed" &&
		keys.rowsAfterDelete.join("|") ===
			keys.rowsBeforeDelete.slice(1).join("|") &&
		!keys.deleteEnd.bar,
	`delete mode: ${JSON.stringify([keys.deleteStart, keys.deleteNone, keys.deleteChosen, keys.rowsBeforeDelete, keys.rowsAfterDelete, keys.deleteEnd])}`,
);
check(
	keys.addMenu.length === 3 && keys.folderChooser === 1,
	`add menu ${keys.addMenu} opened ${keys.folderChooser} pickers`,
);
check(
	keys.rowsAfterFolderDrop.join("|") === "Tone B|Tone A|tone-3.wav|tone-4.wav",
	`folder drop did not add both tracks after the playlist, leaving its own playlist alone: ${keys.rowsAfterFolderDrop}`,
);
check(
	keys.repeatedDrop.rows.join("|") === keys.rowsAfterFolderDrop.join("|") &&
		keys.repeatedDrop.notice === "already in the playlist: 2" &&
		keys.repeatedPick.rows.join("|") === keys.rowsAfterFolderDrop.join("|") &&
		keys.repeatedPick.notice === "already in the playlist: 3",
	`adding the same files again: ${JSON.stringify([keys.repeatedDrop, keys.repeatedPick])}`,
);
check(
	keys.playedElsewhere.notice ===
		"files skipped: 3; this browser does not play .avi, .wma, which the desktop app plays" &&
		keys.playedElsewhere.rowsKept &&
		keys.playedElsewhere.accept.includes(".mkv") &&
		keys.playedElsewhere.accept.includes(".m3u8") &&
		!keys.playedElsewhere.accept.includes(".avi"),
	`media that only the desktop app plays: ${JSON.stringify(keys.playedElsewhere)}`,
);
check(
	keys.idleAfterClose,
	"panels stopped hiding after the playlist closed under the mouse",
);
check(
	keys.sessionAfterQuit === "none",
	`media session state after deleting all: ${keys.sessionAfterQuit}`,
);
check(
	keys.subtitles.length === 1 && keys.subtitles[0].startsWith("showing:"),
	`subtitle track not shown: ${keys.subtitles}`,
);
check(
	keys.frames.paused &&
		Math.abs(keys.frames.forward - 1 / 15) < 0.01 &&
		Math.abs(keys.frames.back + 1 / 15) < 0.01,
	`. and , did not step one frame: ${JSON.stringify(keys.frames)}`,
);
check(
	keys.picture.png &&
		/^picture downloaded: clip-\d\d-\d\d-\d\d\.png$/.test(
			keys.picture.notice ?? "",
		),
	`Shift+S did not download a picture: ${JSON.stringify(keys.picture)}`,
);
check(
	/Input: WEBM, from 'clip\.webm'/.test(keys.stats ?? "") &&
		/Video: 320x180, ~1[45]\.\d\d fps \(measured\)/.test(keys.stats ?? "") &&
		/paused/.test(keys.stats ?? "") &&
		/visuals/i.test(keys.stats ?? "") &&
		keys.statsClosed,
	`\` did not show the statistics: ${JSON.stringify(keys.stats)}`,
);
check(
	keys.statsClick.paused && /text/.test(keys.statsClick.select),
	`a click on the statistics went through to the stage: ${JSON.stringify(keys.statsClick)}`,
);
check(
	keys.currentClick.playing && keys.currentClick.at >= keys.currentClick.from,
	`a click on the entry playing started it over: ${JSON.stringify(keys.currentClick)}`,
);
check(
	keys.subtitleDelay.notice === "subtitle delay: +0.1 s" &&
		Math.abs(keys.subtitleDelay.later - 0.1) < 1e-6 &&
		Math.abs(keys.subtitleDelay.back) < 1e-6,
	`x and z did not move the subtitles: ${JSON.stringify(keys.subtitleDelay)}`,
);
check(
	keys.unnamedSubtitle.tracks.join("|") === "tone.srt|other.srt" &&
		keys.unnamedSubtitle.marked.filter(Boolean).length === 1,
	`a subtitle named after no entry did not go with the one that plays: ${JSON.stringify(keys.unnamedSubtitle)}`,
);
check(
	keys.rowsBefore.length === 2 &&
		keys.rowsAfterDrag[0] === keys.rowsBefore[1] &&
		keys.rowsAfterDrag[1] === keys.rowsBefore[0],
	`drag did not reorder: ${keys.rowsBefore} -> ${keys.rowsAfterDrag}`,
);
check(
	chooserFromClick === 1,
	`clicking the start screen's button opened ${chooserFromClick} file pickers`,
);
const exportedLines = keys.exported?.trim().split("\n") ?? [];
check(
	exportedLines[0] === "#EXTM3U" &&
		exportedLines.filter((l) => l.startsWith("#EXTINF:20,")).length === 2 &&
		["tone-1.wav", "tone-2.wav"].every((name) =>
			exportedLines.includes(name),
		) &&
		/saved music\/playlist\.m3u8/.test(keys.exportNotice ?? "") &&
		keys.secondExport,
	`exported playlist is wrong: ${JSON.stringify(keys.exported)}, ${keys.exportNotice}, second ${keys.secondExport}`,
);
const downloadedLines = keys.downloaded?.trim().split("\n") ?? [];
check(
	["tone-1.wav", "tone-2.wav"].every((name) =>
		downloadedLines.includes(name),
	) && /move it next to the tracks/.test(keys.downloadNotice ?? ""),
	`downloaded playlist is wrong: ${JSON.stringify(keys.downloaded)}, ${keys.downloadNotice}`,
);
check(
	keys.importedRows.join("|") === "Tone B|Tone A" && keys.missingRows === 0,
	`import gave ${keys.importedRows} with ${keys.missingRows} missing`,
);
check(keys.importPlaying, "imported playlist did not start playing");
check(
	keys.hintAfterQuit,
	"deleting every track did not return to the start screen",
);
check(
	/connect-src 'self'/.test(keys.policy ?? "") &&
		/default-src 'none'/.test(keys.policy ?? "") &&
		keys.violationsBefore.length === 0 &&
		keys.fetchOut === "blocked" &&
		keys.violationsAfter.some((v) =>
			v.startsWith("connect-src https://example.com"),
		),
	`network policy: ${JSON.stringify([keys.policy, keys.violationsBefore, keys.fetchOut, keys.violationsAfter])}`,
);
check(
	/\/sw\.js$/.test(keys.worker ?? "") &&
		keys.manifest?.handlers === 1 &&
		keys.manifest.icons === 3 &&
		keys.installErrors.length === 0,
	`web app: worker ${keys.worker}, manifest ${JSON.stringify(keys.manifest)}, installability ${keys.installErrors}`,
);
check(
	keys.urlOpened.field?.value === "example.com/clip.mp3" &&
		keys.urlOpened.field.selected === 20 &&
		keys.urlOpened.field.focused &&
		!keys.urlOpened.menu &&
		/^not a web address: nope/.test(keys.urlRefused ?? "") &&
		keys.urlTypingKept &&
		/^cannot play ftp:\/\/ addresses/.test(keys.urlScheme ?? "") &&
		keys.urlAdded.rows.includes("stream.webm") &&
		!keys.urlAdded.dialog &&
		keys.urlDropped.includes("linked.webm") &&
		keys.urlRepeated.rows === keys.urlDropped.length &&
		keys.urlRepeated.notice ===
			"already in the playlist: http://127.0.0.1:9/linked.webm",
	`web address: ${JSON.stringify(keys.urlOpened)}, refused ${keys.urlRefused}, typing kept ${keys.urlTypingKept}, scheme ${keys.urlScheme}, ${JSON.stringify(keys.urlAdded)}, dropped ${keys.urlDropped}, again ${JSON.stringify(keys.urlRepeated)}`,
);
check(
	keys.hintDialog.shown &&
		keys.hintDialog.value === "example.com/clip.mp3" &&
		keys.hintDialog.focus === "INPUT" &&
		!keys.hintDialog.afterEscape &&
		keys.hintDialog.reopened &&
		!keys.hintDialog.afterClick,
	`start screen URL dialog: ${JSON.stringify(keys.hintDialog)}`,
);
check(
	keys.english.lang === "en" &&
		/^Drop audio/.test(keys.english.hint ?? "") &&
		keys.chinese.languages.startsWith("zh-CN") &&
		keys.chinese.lang === "zh-Hans" &&
		keys.chinese.hint ===
			"将音频或视频文件、文件夹、字幕、播放列表或链接拖到这里。" &&
		keys.chinese.full &&
		keys.english.requests === 0 &&
		keys.chinese.requests === 1 &&
		keys.chinese.atReady === "zh-Hans" &&
		keys.chineseViolations.length === 0,
	`languages: English ${JSON.stringify(keys.english)}, Chinese ${JSON.stringify(keys.chinese)}, violations ${keys.chineseViolations}`,
);
{
	const r = keys.requested;
	check(
		r.rows.join("|") === "Remote A|Remote B|tone-2.wav" &&
			r.missing === 1 &&
			r.policy?.includes(`connect-src 'self' ${r.site};`) &&
			r.violations.length === 0 &&
			r.source === `${r.site}/tone-1.wav` &&
			r.time >= 1.5 &&
			r.repeat &&
			r.rate === 2.5 &&
			r.volume === 0.4 &&
			r.layers.join("|") === "bars" &&
			r.visualsSaved === r.visualsBefore &&
			/^entries imported: 3; not found: 1; .*subtitle without a url before it: http:\/\/127\.0\.0\.1:\d+\/early\.srt$/.test(
				r.warning ?? "",
			) &&
			r.subtitle?.label === "remote.srt" &&
			r.subtitle.cue === "Hello remote",
		`page address parameters: ${JSON.stringify(r)}`,
	);
}
check(
	keys.sharedFiles.address === "/" &&
		keys.sharedFiles.count === "1 / 2" &&
		keys.sharedFiles.source.startsWith("blob:") &&
		keys.sharedFiles.playing &&
		keys.sharedLink.count === "1 / 1" &&
		keys.sharedLink.source.endsWith("/tone-1.wav") &&
		keys.sharedLink.playing,
	`share target: ${JSON.stringify([keys.sharedFiles, keys.sharedLink])}`,
);
{
	const m = keys.mobile;
	check(
		m.fits.every((f) => f.page <= f.width && f.bar <= f.width) &&
			keys.touchHint ===
				"Open audio or video files, subtitles, or a playlist." &&
			m.beforeTap.idle &&
			!m.beforeTap.paused &&
			!m.tapWhileIdle.idle &&
			!m.tapWhileIdle.paused &&
			m.tapToPause.paused &&
			!m.tapToPlay.paused &&
			m.lockSymmetry &&
			m.locked.locked &&
			m.locked.locks.join(",") === "true,true" &&
			!m.locked.bar &&
			!m.locked.idle &&
			m.lockHidden.locked &&
			m.lockHidden.idle &&
			!m.lockHidden.paused &&
			!m.lockHidden.bar &&
			m.lockShown.locked &&
			!m.lockShown.idle &&
			!m.lockShown.paused &&
			!m.unlocked.locked &&
			m.unlocked.locks.join(",") === "false,false" &&
			m.unlocked.bar &&
			!m.unlocked.paused,
		`phone: ${JSON.stringify({ ...m, hint: keys.touchHint })}`,
	);
}
for (const [name, run] of [
	["background", keys.background],
	["picture-in-picture", keys.backgroundPip],
]) {
	if (!run) continue;
	const { first, before, after, restored } = run;
	check(
		first?.track === "short.wav" &&
			first.lit > 0 &&
			before?.hidden &&
			before.track === "tone-1.wav" &&
			after?.hidden &&
			after.time > before.time &&
			restored?.hidden === false &&
			restored.time > after.time &&
			(name === "background"
				? after.lit === before.lit && restored.lit > after.lit
				: before.visible && after.visible && after.lit > before.lit),
		`${name} playback: ${JSON.stringify(run)}`,
	);
}
if (keys.online) {
	const { example, tracks, violations } = keys.online;
	check(
		example !== null &&
			tracks.length >= 3 &&
			violations?.length === 0 &&
			tracks.every(
				(t) => t.time > 1 && t.message === null && (t.picture || t.lit > 0),
			) &&
			tracks.some((t) => t.picture),
		`online example: ${JSON.stringify(keys.online)}`,
	);
}
check(
	Object.values(a11y).every((found) => found.length === 0),
	`accessibility: ${JSON.stringify(a11y, null, 1)}`,
);
check(logs.length === 0, `page errors: ${logs.join("; ")}`);

console.log(JSON.stringify({ ...report, chooserFromClick, keys }));
if (failures.length > 0) {
	for (const failure of failures) console.error(`E smoke test: ${failure}`);
	process.exit(1);
}
console.log(`I smoke test: passed (screenshot: ${screenshotPath})`);
