// What the playlist panel does under the pointer, for both targets, beside public/ui.js:
// dragging the panel between the sides, windowing a long list, and reordering its rows. The
// page loads it after public/ui.js, whose `__ffplayxUi` calls this function too; the desktop
// window runs it from its <head>, so it holds no closing script tag.
(() => {
	// Drags the playlist panel between the sides (`side:<left|right>`), reports which rows a long
	// list scrolls into view (`window:<first>:<count>`), and reorders rows by dragging
	// (`reorder_start:<from>`, `move:<from>:<to>`, `reorder_end`).
	function watchPanel(
		threshold,
		reorderThreshold,
		rowHeight,
		tracksPad,
		virtualThreshold,
		send,
	) {
		const panel = document.querySelector(".panel");
		const handle = panel?.querySelector(".handle");
		const tracks = panel?.querySelector(".tracks");
		if (panel && tracks && !tracks.__ffplayxVirtual) {
			tracks.__ffplayxVirtual = true;
			let sentFirst = 0;
			let sentVisible = 20;
			let scrollRaf = 0;
			const reportWindow = (force) => {
				scrollRaf = 0;
				if (!tracks.isConnected) return;
				const total = Number(tracks.dataset.count) || 0;
				if (total <= virtualThreshold) return;
				const viewH =
					tracks.getBoundingClientRect().height || tracks.clientHeight || 600;
				const first = Math.max(
					0,
					Math.floor(Math.max(0, tracks.scrollTop - tracksPad) / rowHeight),
				);
				const visible = Math.max(1, Math.min(64, Math.ceil(viewH / rowHeight)));
				if (
					force ||
					Math.abs(first - sentFirst) >= 4 ||
					Math.abs(visible - sentVisible) >= 2
				) {
					sentFirst = first;
					sentVisible = visible;
					send(`window:${first}:${visible}`);
				}
			};
			tracks.addEventListener(
				"scroll",
				() => {
					if (!scrollRaf)
						scrollRaf = requestAnimationFrame(() => reportWindow(false));
				},
				{ passive: true },
			);
			if (typeof ResizeObserver !== "undefined") {
				const ro = new ResizeObserver(() => reportWindow(true));
				ro.observe(tracks);
			}
			reportWindow(true);
		}
		if (panel && handle && !handle.__ffplayxDrag) {
			handle.__ffplayxDrag = true;
			let startX = null;
			let startY = null;
			let dx = 0;
			let dy = 0;
			let raf = 0;
			let settleTimer = 0;
			let pid = null;
			let pendingSide = null;
			const clearSettle = () => {
				if (settleTimer) {
					clearTimeout(settleTimer);
					settleTimer = 0;
				}
				panel.style.transition = "";
				if (pendingSide) {
					const s = pendingSide;
					pendingSide = null;
					send(`side:${s}`);
				}
			};
			panel.addEventListener("transitionend", (e) => {
				if (e.target === panel && e.propertyName === "transform") {
					clearSettle();
				}
			});
			// FLIP animation using inline styles so `dioxus` class updates never
			// interrupt the glide into the target dock slot.
			const dockTo = (nextSide, notify) => {
				const before = panel.getBoundingClientRect();
				const curSide = panel.classList.contains("left") ? "left" : "right";
				if (nextSide !== curSide) {
					panel.classList.remove(curSide);
					panel.classList.add(nextSide);
				}
				panel.style.transition = "none";
				panel.style.transform = "translate3d(0, 0, 0)";
				const after = panel.getBoundingClientRect();
				const invX = before.left - after.left;
				const invY = before.top - after.top;
				delete panel.dataset.dragging;
				if (tracks) tracks.style.pointerEvents = "";
				if (Math.abs(invX) > 0.5 || Math.abs(invY) > 0.5) {
					panel.style.transform = `translate3d(${invX}px, ${invY}px, 0)`;
					void panel.offsetWidth;
					panel.style.transition =
						"transform 0.24s cubic-bezier(0.22, 1, 0.36, 1)";
					panel.style.transform = "translate3d(0, 0, 0)";
					pendingSide = notify && nextSide !== curSide ? nextSide : null;
					if (settleTimer) clearTimeout(settleTimer);
					settleTimer = setTimeout(clearSettle, 280);
				} else {
					panel.style.transition = "";
					panel.style.transform = "translate3d(0, 0, 0)";
					if (notify && nextSide !== curSide) {
						send(`side:${nextSide}`);
					}
				}
			};
			const applyMove = () => {
				raf = 0;
				if (startX === null) return;
				panel.style.transform = `translate3d(${Math.round(dx)}px, ${Math.round(dy)}px, 0)`;
			};
			handle.addEventListener("pointerdown", (e) => {
				if (e.button !== 0) return;
				e.preventDefault();
				clearSettle();
				startX = e.clientX;
				startY = e.clientY;
				dx = 0;
				dy = 0;
				pid = e.pointerId;
				try {
					handle.setPointerCapture(pid);
				} catch (_) {}
				panel.dataset.dragging = "1";
				panel.style.transition = "none";
				if (tracks) tracks.style.pointerEvents = "none";
			});
			handle.addEventListener("pointermove", (e) => {
				if (startX === null) return;
				dx = e.clientX - startX;
				dy = e.clientY - startY;
				if (!raf) {
					raf = requestAnimationFrame(applyMove);
				}
			});
			const finishPanel = (e, commit) => {
				if (startX === null) return;
				if (raf) {
					cancelAnimationFrame(raf);
					raf = 0;
				}
				const finalDx = e ? e.clientX - startX : dx;
				const finalDy = e ? e.clientY - startY : dy;
				const x = e ? e.clientX : 0;
				if (pid !== null) {
					try {
						handle.releasePointerCapture(pid);
					} catch (_) {}
				}
				// Apply final drag position before measuring `before` so FLIP starts
				// from the exact release point.
				panel.style.transform = `translate3d(${finalDx}px, ${finalDy}px, 0)`;
				startX = null;
				startY = null;
				pid = null;
				const curSide = panel.classList.contains("left") ? "left" : "right";
				const width =
					document.documentElement.clientWidth || window.innerWidth || 0;
				const nextSide =
					commit && Math.abs(finalDx) >= threshold && width > 0
						? x < width / 2
							? "left"
							: "right"
						: curSide;
				dockTo(nextSide, commit);
			};
			handle.addEventListener("pointerup", (e) => finishPanel(e, true));
			handle.addEventListener("pointercancel", (e) => finishPanel(e, false));
			const sideToggle = panel.querySelector(".side-toggle");
			if (sideToggle) {
				sideToggle.addEventListener("click", () => {
					const curSide = panel.classList.contains("left") ? "left" : "right";
					dockTo(curSide === "left" ? "right" : "left", true);
				});
			}
		}
		if (panel && tracks && !tracks.__ffplayxHoverMarquee) {
			tracks.__ffplayxHoverMarquee = true;
			let activeHover = null;
			const stopHover = (el) => {
				if (!el) return;
				el.classList.remove("scrolling");
				el.style.removeProperty("--shift");
				el.style.removeProperty("--duration");
			};
			tracks.addEventListener("pointerover", (e) => {
				if (
					panel.dataset.dragging === "1" ||
					tracks.classList.contains("reordering")
				)
					return;
				const hit = e.target?.closest ? e.target.closest("li.track") : null;
				const box = hit ? hit.querySelector(".hover-marquee") : null;
				if (box === activeHover) return;
				stopHover(activeHover);
				activeHover = box;
				if (!box) return;
				const textW = box.scrollWidth;
				if (textW > box.clientWidth + 1) {
					const shift = textW + 48;
					const duration = Math.max(shift / 40, 2.5);
					box.style.setProperty("--shift", `${shift}px`);
					box.style.setProperty("--duration", `${duration}s`);
					box.classList.add("scrolling");
				}
			});
			tracks.addEventListener("pointerout", (e) => {
				if (!activeHover) return;
				const row = activeHover.closest("li.track");
				if (!row || !e.relatedTarget || !row.contains(e.relatedTarget)) {
					stopHover(activeHover);
					activeHover = null;
				}
			});
		}
		if (panel && tracks && !tracks.__ffplayxReorder) {
			tracks.__ffplayxReorder = true;
			let row = null;
			let from = -1;
			let startY = 0;
			let pid = null;
			let dragging = false;
			let target = null;
			let lastSlot = -1;
			let suppressClick = false;
			let markEl = null;
			let markCls = "";

			const clearMark = () => {
				if (markEl) {
					markEl.classList.remove(markCls);
					markEl = null;
					markCls = "";
				}
			};

			const updateTarget = (clientY) => {
				const box = tracks.getBoundingClientRect();
				const edge = 28;
				if (clientY < box.top + edge) {
					tracks.scrollTop -= Math.ceil((box.top + edge - clientY) / 3);
				} else if (clientY > box.bottom - edge) {
					tracks.scrollTop += Math.ceil((clientY - (box.bottom - edge)) / 3);
				}
				const total = Number(tracks.dataset.count) || 0;
				if (total === 0) {
					clearMark();
					target = null;
					lastSlot = -1;
					return;
				}
				const relY = clientY - box.top + tracks.scrollTop - tracksPad;
				const slot = Math.max(0, Math.min(total, Math.round(relY / rowHeight)));
				if (slot === lastSlot) return;
				lastSlot = slot;
				const to = slot > from ? slot - 1 : slot;
				clearMark();
				if (to !== from) {
					target = to;
					const markIdx = slot < total ? slot : total - 1;
					const el = tracks.querySelector(`li.track[data-index="${markIdx}"]`);
					if (el) {
						markEl = el;
						markCls = slot < total ? "over" : "over-after";
						markEl.classList.add(markCls);
					}
				} else {
					target = null;
				}
			};

			const finishReorder = (commit) => {
				if (!row) return;
				const wasDragging = dragging;
				const moveFrom = from;
				const moveTo = target;
				if (wasDragging && pid !== null) {
					try {
						tracks.releasePointerCapture(pid);
					} catch (_) {}
				}
				clearMark();
				row.classList.remove("dragging-row");
				tracks.classList.remove("reordering");
				row = null;
				from = -1;
				pid = null;
				dragging = false;
				target = null;
				lastSlot = -1;
				if (wasDragging) {
					suppressClick = true;
					setTimeout(() => {
						suppressClick = false;
					}, 0);
					send("reorder_end");
					if (commit && moveTo !== null && moveTo !== moveFrom) {
						send(`move:${moveFrom}:${moveTo}`);
					}
				}
			};

			tracks.addEventListener(
				"click",
				(e) => {
					if (suppressClick) {
						e.preventDefault();
						e.stopPropagation();
						suppressClick = false;
					}
				},
				true,
			);

			tracks.addEventListener("pointerdown", (e) => {
				if (e.button === 2 && dragging) {
					e.preventDefault();
					finishReorder(false);
					return;
				}
				if (e.button !== 0 || panel.classList.contains("deleting")) return;
				const hit = e.target?.closest ? e.target.closest("li.track") : null;
				if (!hit || !tracks.contains(hit)) return;
				const idx = Number(hit.dataset.index);
				if (!Number.isInteger(idx)) return;
				row = hit;
				from = idx;
				startY = e.clientY;
				pid = e.pointerId;
				dragging = false;
				target = null;
				lastSlot = -1;
			});

			let reorderRaf = 0;
			let pendingY = 0;
			const flushReorder = () => {
				reorderRaf = 0;
				if (dragging) updateTarget(pendingY);
			};

			const onMove = (e) => {
				if (!panel.isConnected) {
					if (reorderRaf) cancelAnimationFrame(reorderRaf);
					window.removeEventListener("pointermove", onMove);
					window.removeEventListener("pointerup", onUp);
					window.removeEventListener("pointercancel", onCancel);
					return;
				}
				if (!row || e.pointerId !== pid) return;
				if (!dragging) {
					if (Math.abs(e.clientY - startY) < reorderThreshold) return;
					dragging = true;
					try {
						tracks.setPointerCapture(pid);
					} catch (_) {}
					tracks.classList.add("reordering");
					row.classList.add("dragging-row");
					send(`reorder_start:${from}`);
				}
				e.preventDefault();
				pendingY = e.clientY;
				if (!reorderRaf) {
					reorderRaf = requestAnimationFrame(flushReorder);
				}
			};

			const onUp = (e) => {
				if (!row || e.pointerId !== pid) return;
				if (reorderRaf) {
					cancelAnimationFrame(reorderRaf);
					reorderRaf = 0;
				}
				finishReorder(true);
			};

			const onCancel = (e) => {
				if (!row || e.pointerId !== pid) return;
				if (reorderRaf) {
					cancelAnimationFrame(reorderRaf);
					reorderRaf = 0;
				}
				finishReorder(false);
			};

			window.addEventListener("pointermove", onMove);
			window.addEventListener("pointerup", onUp);
			window.addEventListener("pointercancel", onCancel);
		}
	}

	Object.assign(window.__ffplayxFunctions, { watchPanel });
})();
