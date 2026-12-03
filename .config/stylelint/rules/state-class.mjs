// TEMPLATE MANAGED
// A state that ARIA names lives in its attribute, which a style selects, rather than in a class (docs/style/web.md). It is a rule of its own, so that selector-class-pattern stays free for how a project names its classes.
import stylelint from "../stylelint.mjs";

const ruleName = "web/state-class";
const messages = stylelint.utils.ruleMessages(ruleName, {
	named: (name) =>
		`Class ${name} names a state that ARIA has (hint: select its attribute, such as [aria-pressed="true"] or [aria-current="true"])`,
});

const STATES = new Set(
	"active checked current disabled expanded hidden on open pressed selected".split(
		" ",
	),
);
// A string or an attribute selector, whose dots start no class.
const NOT_CLASSES =
	/"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|\[(?:"(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*'|[^\]"'])*\]/g;

const rule = (on) => (root, result) => {
	if (!on) return;
	root.walkRules((node) => {
		const selector = node.selector.replace(NOT_CLASSES, " ");
		for (const [, name] of selector.matchAll(/\.((?:\\.|[-\w])+)/g)) {
			if (!STATES.has(name)) continue;
			stylelint.utils.report({
				ruleName,
				result,
				node,
				message: messages.named(name),
			});
		}
	});
};
rule.ruleName = ruleName;
rule.messages = messages;

export default stylelint.createPlugin(ruleName, rule);
