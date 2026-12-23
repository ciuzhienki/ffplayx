// `Dioxus` applies its DOM edits, and confirms them, on the next animation frame. A web view that is out of view may give none, and every future of the app waits for the confirmation, playback included. So the edits come at once in a page that says it is hidden, and soon in one that only stopped drawing.
const { interpreter } = window;
if (
	["rafEdits", "enqueueBytes", "flushQueuedBytes", "markEditsFinished"].every(
		(name) => typeof interpreter?.[name] === "function",
	)
) {
	interpreter.rafEdits = (bytes) => {
		interpreter.enqueueBytes(bytes);
		let frame = 0;
		let timer = 0;
		const apply = () => {
			cancelAnimationFrame(frame);
			clearTimeout(timer);
			interpreter.flushQueuedBytes();
			interpreter.markEditsFinished();
		};
		if (document.hidden) {
			apply();
			return;
		}
		frame = requestAnimationFrame(apply);
		timer = setTimeout(apply, 100);
	};
} else {
	console.warn("the interpreter of `Dioxus` changed: edits need frames");
}
