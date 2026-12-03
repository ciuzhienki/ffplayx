# Style Guide

<!-- TEMPLATE MANAGED -->

This guide holds the rules that span files and resist automation. File-specific rules belong in comments within the relevant file. Automate rules that can be enforced cost-effectively; document only the rest here.

- In plain text, enclose technical terms and other non-natural-language tokens in backticks to distinguish them from prose and avoid spell-checking false positives. Enclose URLs in angle brackets.
- When Vale reports a false positive, rewrite the sentence instead of suppressing the rule.
- Add a word that Vale does not know, such as a name of the project, below the region of `.config/vale/accept.txt`; the next lint takes it. A word there also fixes its case, so write a name in its own case everywhere, and a command, package, or file in lower case in a code span, which Vale skips in the comments of code too.
- Keep a configuration that a tool loads implicitly from outside the project, such as from a parent or the home directory, from overriding that of the project; put the tool's own at the root, or pass an option that ignores the others (e.g., `vale --config .vale.ini`).
- Give a script that people run a `# usage:` line in its header comment, and print that line on invalid arguments; one that only a tool runs, such as a Git hook, may omit it.
- Prefer an option, which a task in `mise.toml` can pass and no child process inherits, to a new environment variable, unless a standard or a wide convention names it (e.g., `LOG_LEVEL`, `RSYNC_RSH`).
- Avoid unnecessary explanations of common knowledge in code, configuration (e.g., `.gitignore`), and documentation.

## Logging

- Use Error, Warning, Info, and Trace log levels. Enable Trace logging only in debug builds.
- Let each project choose plain text or structured logging.
- Follow the plain-text format that the header of `scripts/log` gives, in every program, and time an operation as `scripts/log timed` does.

## Comment

- One line per comment paragraph unless a formatter requires wrapping.

### Document Comments

- Start with a one-sentence summary; further details may follow.
- Add examples only for common but non-obvious use cases.
- Document time and space complexity only when relevant to performance-critical usage.

### Regular Comments

- Comment only non-obvious reasoning, trade-offs, workarounds, magic constants, or deliberate deviations.
- Prefer clear names and error messages over explanatory comments.

## Failure Handling

- Use assertions for internal invariants; they are disabled in release builds.
- Prevent unintended side effects on failure; use cleanup and rollback mechanisms where appropriate (e.g., Bash: `trap`).
- Always validate untrusted external inputs and fail fast on invalid input.

## Testing

- Add a case to an existing test, as a row of a table or a parameter, before writing a new test, and give each test a behavior that no other test checks.
- Keep unit tests fast and off the network, so that their time is their own; a test that needs more is of another type, which its name gives, and its runner reports the slow ones.

## Workspace

### Naming

- Use lowercase filenames and kebab-case over underscores or spaces by default.
- Use uppercase base names for the project documents at the root (e.g., `README.md`) and for certificates.
- Prefer folder names with no more than one hyphen. For longer names, consider established abbreviations or nested directories.

### Directories

Prefer the following top-level directories unless the project or its tooling requires others: `archives/`, `assets/`, `build/`, `checkpoints/`, `config/`, `dist/`, `docs/`, `examples/`, `infra/`, `logs/`, `packaging/`, `public/`, `secrets/`, `scripts/`, `src/`, `tests/`, and `vendor/`.

- `archives/`: Store raw or staged material; avoid routine access.
- `build/`: Write the intermediate outputs of a build that its own tool does not place, such as the work folders of a packager; `target/` of Cargo stays where Cargo puts it.
- `dist/`: Write only the finished artifacts that users install or download, such as a package or a bundle.
- `packaging/`: Keep the sources that package the project for a distribution or a store, such as an RPM spec, a `Flatpak` manifest, or a desktop entry.
- `vendor/`: Store third-party files, which no formatter or linter touches; mark those that live elsewhere `linguist-vendored` in `.gitattributes`.
- `src/`: Align code units (modules, namespaces, packages) with the directory structure, and keep naming and hierarchy consistent. Use language-specific visibility conventions to distinguish internal implementation details (e.g., underscore-prefixed names where applicable). Keep public import paths concise; avoid unnecessary internal directory levels.
- `tests/`: Store only system tests and project-wide shared fixtures. Keep unit and integration tests alongside their source files; short tests do not require separate files. Name standalone test files `<name>[.<type>].test.<ext>`, with a type from `scripts/lint/test-names` or one that its `-t` option adds, where the test runner supports it; otherwise, follow its discovery conventions.

## Version Control

- Review local commits before pushing, and squash temporary or redundant ones. Before the first release, push an amended `main` with `--force-with-lease`; after it, obtain explicit user approval before rewriting remote history.
- Write the subject in the imperative mood, and include a scope only if established in the project's history. Add a body only when needed to explain what changed and why.
- When the project has an issue tracker, reference issues in the footer with the GitHub keywords (e.g., `Closes #42` or `Refs #42`).
- Retain maintenance branches only while they are actively supported.

## CI

- Keep a workflow to starting tasks and scripts, so that CI runs what a machine of your own runs, and the same on another service; leave in it only what each service does its own way, such as caches, secrets, and the files that pass between jobs.
- Install what mise does not manage, such as the components and targets of Rust or the libraries of the system, through a script that a new machine runs too (e.g., `scripts/setup/fedora`).
- Without a lock file, CI gets the latest tools, as a machine of your own does. A run that fails with no change to the project means that a tool changed, so fix the project rather than pin the tool.
- Publish only from the run of a tag, in a job after the one that checks. Put the tools that only CI needs, such as `sccache` or `goreleaser`, in `mise.runner.toml`, which mise adds where `MISE_ENV` is `runner`.
