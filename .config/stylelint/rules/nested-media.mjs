// TEMPLATE MANAGED
// A media query nests inside the rule that it changes (docs/style/web.md), so that the rule says all that it does.
import stylelint from "../stylelint.mjs";

const ruleName = "web/nested-media";
const messages = stylelint.utils.ruleMessages(ruleName, {
	outside:
		"This media query is outside the rule that it changes (hint: write `.rule { @media ... { ... } }`)",
});

const rule = (on) => (root, result) => {
	if (!on) return;
	root.walkAtRules(/^media$/i, (media) => {
		let parent = media.parent;
		while (parent?.type === "atrule") parent = parent.parent;
		if (parent?.type === "root") {
			stylelint.utils.report({
				ruleName,
				result,
				node: media,
				message: messages.outside,
				word: "@media",
			});
		}
	});
};
rule.ruleName = ruleName;
rule.messages = messages;

export default stylelint.createPlugin(ruleName, rule);
