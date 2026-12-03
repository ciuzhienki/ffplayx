// TEMPLATE MANAGED
// An outline goes only where a `:focus-visible` style replaces it (docs/style/web.md): a declaration that removes it sits in a rule whose selector, or that of a rule around it, has `:focus-visible`.
import stylelint from "../stylelint.mjs";

const ruleName = "web/focus-outline";
const messages = stylelint.utils.ruleMessages(ruleName, {
	removed:
		"This removes the focus outline outside a `:focus-visible` rule that replaces it (hint: move it into `:focus-visible` with another indicator, or drop it)",
});

// Whether `decl` takes the outline away.
function removes(decl) {
	const prop = decl.prop.toLowerCase();
	const words = decl.value.trim().toLowerCase().split(/\s+/);
	if (prop === "outline")
		return words.includes("none") || /^0[a-z]*$/.test(words[0] ?? "");
	if (prop === "outline-style") return words[0] === "none";
	if (prop === "outline-width") return /^0[a-z]*$/.test(words[0] ?? "");
	return false;
}

const rule = (on) => (root, result) => {
	if (!on) return;
	root.walkDecls(/^outline(-style|-width)?$/i, (decl) => {
		if (!removes(decl)) return;
		for (
			let node = decl.parent;
			node && node.type !== "root";
			node = node.parent
		) {
			if (node.type === "rule" && node.selector.includes(":focus-visible"))
				return;
		}
		stylelint.utils.report({
			ruleName,
			result,
			node: decl,
			message: messages.removed,
		});
	});
};
rule.ruleName = ruleName;
rule.messages = messages;

export default stylelint.createPlugin(ruleName, rule);
