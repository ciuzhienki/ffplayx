// region TEMPLATE MANAGED
// `stylelint` uses this file. The rules of docs/style/web.md that it checks are the plugins of .config/stylelint/rules/, each of them on; Biome formats the stylesheets and checks their syntax and its own rules, so none of those is here. A project adds settings below the region, adds a rule as a file of rules/, and turns one off with null. rules/ holds only plugins; what they share goes beside it, as stylelint.mjs does.
import { readdirSync } from "node:fs";

const folder = new URL("./.config/stylelint/rules/", import.meta.url);
const plugins = await Promise.all(
	readdirSync(folder)
		.filter((file) => file.endsWith(".mjs"))
		.sort()
		.map(async (file) => (await import(new URL(file, folder).href)).default),
);
const rules = Object.fromEntries(
	plugins.map((plugin) => [plugin.ruleName, true]),
);
// endregion

export default {
	plugins,
	rules: {
		...rules,
	},
};
