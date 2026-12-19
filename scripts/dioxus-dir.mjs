#!/usr/bin/env node
// TEMPLATE MANAGED
// Locate the output of `dx` for builds, accessibility checks, and deployments.
//
// usage: dioxus-dir.mjs [--workspace]
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, realpathSync } from "node:fs";
import {
	basename,
	dirname,
	isAbsolute,
	join,
	relative,
	resolve,
	sep,
} from "node:path";

// The target directory may not exist before the first build.
function canonical(path) {
	if (existsSync(path)) return realpathSync.native(path);
	const parent = dirname(path);
	if (parent === path) return path;
	return join(canonical(parent), basename(path));
}

// `dx` separates workspaces that use an external Cargo target directory.
// Follow `shared_target_scope` in `dioxus-cli` so a previous build cannot supply another app.
function workspaceDir({ target_directory: target, workspace_root: workspace }) {
	const dir = join(target, "dx");
	const root = canonical(workspace);
	const path = relative(root, canonical(target));
	if (!isAbsolute(path) && path !== ".." && !path.startsWith(`..${sep}`))
		return dir;
	// `dx` joins the existing root with an empty path, keeping the final separator.
	const hash = createHash("sha256")
		.update(root.endsWith(sep) ? root : root + sep)
		.digest("hex")
		.slice(0, 8);
	return join(dir, `${basename(root)}-${hash}`);
}

export function dioxusDir(workspaceOnly = false) {
	const metadata = JSON.parse(
		execFileSync(
			"cargo",
			[
				"metadata",
				"--no-deps",
				"--offline",
				"--quiet",
				"--format-version",
				"1",
			],
			{ encoding: "utf8" },
		),
	);
	const dir = workspaceDir(metadata);
	if (workspaceOnly) return dir;
	const manifest = resolve("Cargo.toml");
	const pkg = metadata.packages.find((p) => p.manifest_path === manifest);
	if (!pkg) throw new Error(`No Cargo package at ${manifest}`);
	const bins = pkg.targets.filter((t) => t.kind.includes("bin"));
	const app = pkg.default_run ?? (bins.length === 1 ? bins[0].name : pkg.name);
	return join(dir, app);
}

if (import.meta.main) {
	const args = process.argv.slice(2);
	if (args.length > 1 || (args.length && args[0] !== "--workspace")) {
		console.error("usage: dioxus-dir.mjs [--workspace]");
		process.exit(1);
	}
	console.log(dioxusDir(args.length === 1));
}
