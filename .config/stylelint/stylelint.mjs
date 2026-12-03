// TEMPLATE MANAGED
// The `stylelint` that runs the rules of rules/. The project has no `node_modules` to import it from, so it comes from the package of the command that runs, or else from wherever Node finds it, as for an editor that brings its own.
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

async function load() {
	try {
		const path = createRequire(process.argv[1]).resolve("stylelint");
		return (await import(pathToFileURL(path).href)).default;
	} catch {
		return (await import("stylelint")).default;
	}
}

export default await load();
