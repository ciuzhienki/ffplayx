// TEMPLATE MANAGED
// An animation or a transition that moves or scales content stops for `prefers-reduced-motion` (docs/style/web.md): the rule that starts it, or another of the same selector in the stylesheet, nests `@media (prefers-reduced-motion: reduce)` with a declaration of the same kind, or it starts only in `@media (prefers-reduced-motion: no-preference)`.
import stylelint from "../stylelint.mjs";

const ruleName = "web/reduced-motion";
const messages = stylelint.utils.ruleMessages(ruleName, {
	moves: (kind) =>
		`This ${kind} moves or scales content but goes on for prefers-reduced-motion (hint: nest \`@media (prefers-reduced-motion: reduce) { ${kind}: none; }\` in the rule)`,
});

// The properties whose change moves or scales what shows.
const MOVING =
	/^(transform|translate|scale|rotate|top|right|bottom|left|inset(-.+)?|offset(-.+)?|all)$/;
const media = (node, query) =>
	node.type === "atrule" &&
	node.name.toLowerCase() === "media" &&
	new RegExp(`prefers-reduced-motion\\s*:\\s*${query}`, "i").test(node.params);

// The names of the `@keyframes` of `root` that move or scale content.
function movingKeyframes(root) {
	const names = new Set();
	root.walkAtRules(/^keyframes$/i, (frames) => {
		frames.walkDecls((decl) => {
			if (MOVING.test(decl.prop.toLowerCase())) names.add(frames.params.trim());
		});
	});
	return names;
}

// Whether `decl` moves or scales content, as a transition or as an animation.
function moves(decl, kind, keyframes) {
	const words = decl.value.toLowerCase().split(/[\s,]+/);
	return kind === "transition"
		? words.some((word) => MOVING.test(word))
		: words.some((word) => keyframes.has(word));
}

// Whether `rule`, or a rule of the same selector in `root`, nests a reduced-motion query that sets the `kind`.
function stops(rule, kind, root) {
	const selector = rule.selector.replace(/\s+/g, " ").trim();
	let found = false;
	root.walkRules((other) => {
		if (found || other.selector.replace(/\s+/g, " ").trim() !== selector)
			return;
		other.each((child) => {
			if (!media(child, "reduce")) return;
			child.walkDecls((decl) => {
				if (decl.prop.toLowerCase().startsWith(kind)) found = true;
			});
		});
	});
	return found;
}

const rule = (on) => (root, result) => {
	if (!on) return;
	const keyframes = movingKeyframes(root);
	root.walkDecls(
		/^(transition|transition-property|animation|animation-name)$/i,
		(decl) => {
			const kind = decl.prop.toLowerCase().startsWith("transition")
				? "transition"
				: "animation";
			if (!moves(decl, kind, keyframes)) return;
			let rule = null;
			for (
				let node = decl.parent;
				node && node.type !== "root";
				node = node.parent
			) {
				if (media(node, "reduce") || media(node, "no-preference")) return;
				if (node.type === "atrule" && /keyframes$/i.test(node.name)) return;
				if (node.type === "rule" && !rule) rule = node;
			}
			if (rule && stops(rule, kind, root)) return;
			stylelint.utils.report({
				ruleName,
				result,
				node: decl,
				message: messages.moves(kind),
			});
		},
	);
};
rule.ruleName = ruleName;
rule.messages = messages;

export default stylelint.createPlugin(ruleName, rule);
