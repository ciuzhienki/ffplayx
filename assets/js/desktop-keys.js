if (!window.__ffplayxKeysInstalled) {
	window.__ffplayxKeysInstalled = true;
	document.addEventListener("keydown", (e) => {
		if (e.defaultPrevented || e.ctrlKey || e.altKey || e.metaKey) return;
		const t = e.target;
		const typing =
			t &&
			t.tagName === "INPUT" &&
			!["range", "checkbox", "file"].includes(t.type);
		if (typing) return;
		const k = e.key;
		const handled = KEYS.includes(k.length === 1 ? k.toLowerCase() : k);
		if (handled && k !== "Escape") {
			e.preventDefault();
		}
		if (handled) {
			dioxus.send({
				key: k,
				ctrl: e.ctrlKey,
				alt: e.altKey,
				meta: e.metaKey,
				shift: e.shiftKey,
				typing: false,
			});
		}
	});
}
