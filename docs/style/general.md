# Style Guide

<!-- TEMPLATE MANAGED -->

This guide holds the rules that span files and resist automation. File-specific rules belong in comments within the relevant file. Automate rules that can be enforced cost-effectively; document only the rest here.

- Keep a configuration that a tool loads implicitly from outside the project, such as from a parent or the home directory, from overriding that of the project; put the tool's own at the root, or pass an option that ignores the others.
- Give a script that people run a `# usage:` line in its header comment, and print that line on invalid arguments; one that only a tool runs, such as a Git hook, may omit it.
- Prefer an option, which a task in `mise.toml` can pass and no child process inherits, to a new environment variable, unless a standard or a wide convention names it (e.g., `LOG_LEVEL`, `RSYNC_RSH`).
- Do not include explanations of common knowledge or time-sensitive details in comments, descriptions, or documentation.
- Write each paragraph on a single line, regardless of length, unless wrapping is required by a formatter, including code comments.

## Prose

- In plain text, enclose technical terms and other non-natural-language tokens in backticks to distinguish them from prose and avoid spell-checking false positives. Enclose URLs in angle brackets.
- When Vale reports a false positive, rewrite the sentence instead of suppressing the rule.
- Add a word that Vale does not know, such as a name of the project, below the region of `.config/vale/accept.txt`. A word there also fixes its case, so write a name in its own case everywhere, and a command, package, or file in lower case in a code span, which Vale skips in the comments of code too.

## Documentation

- Keep template comments, place content below them, and leave the comments to the template.
- Do not modify, add, or remove second-level headings; this structure is checked by `mise run lint:docs`.
- At most ~1,500 words. Move detailed content to a separate file under `docs/`.
- Check each claim against the code or, for another project, its current documentation. If neither gives a reason, ask the authors instead of guessing.
- Link to the source of what changes often, such as versions or lists of files, instead of copying it.
- Let someone new, such as an agent without your context, explain the project back from the documents alone. Rewrite what they had to guess or misread.
- Add a Mermaid (or SVG) diagram when it captures the key model or flow better than prose, and state what it shows in the sentence before it.
- Diagrams show one path with the terms of the text, about ten nodes at most, and labels on non-obvious arrows (flowchart for structure, sequence diagram for order, state diagram for a lifecycle).

## Logging

- Use Error, Warning, Info, and Trace log levels. Enable Trace logging only in debug builds.
- Follow the plain-text format that the header of `scripts/log` gives, in every program, and time an operation as `scripts/log timed` does.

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
- `vendor/`: Store third-party files, which no formatter or linter touches; mark those that live elsewhere `linguist-vendored` in `.gitattributes`.
- `src/`: Align code units (modules, namespaces, packages) with the directory structure, and keep naming and hierarchy consistent. Use language-specific visibility conventions to distinguish internal implementation details (e.g., underscore-prefixed names where applicable). Keep public import paths concise; avoid unnecessary internal directory levels.
- `tests/`: Store only system tests and project-wide shared fixtures. Keep unit and integration tests alongside their source files; short tests do not require separate files. Name standalone test files `<name>[.<type>].test.<ext>`, with a type from `scripts/lint/test-names` or one that its `-t` option adds, where the test runner supports it; otherwise, follow its discovery conventions.

Maintain consistent top-level directories even in dedicated packaging or deployment repositories: always place files in `packaging/` or `infra/`.

## CI

- Keep a workflow to starting tasks and scripts, so that CI runs what a machine of your own runs, and the same on another service; leave in it only what each service does its own way, such as caches, secrets, and the files that pass between jobs.
- Install what mise does not manage, such as the components and targets of Rust or the libraries of the system, through a script that a new machine runs too (e.g., `scripts/setup/fedora`).
- Without a lock file, CI gets the latest tools, as a machine of your own does. A run that fails with no change to the project means that a tool changed, so fix the project rather than pin the tool.
- Check each tree of files once. A run on the same files as one that passed, such as a pull request and then its merge, or a run of a schedule, repeats only the checks that depend on the history of commits and tags. On GitHub, use `scripts/ci-tree -r` with `mise run verify:history` on a cache hit. Older workflows that call `scripts/ci-tree` without `-r` reuse results only for the same commit. Run `ci` yourself only where no CI does.
- Publish only from the run of a tag, in a job after the one that checks. Put the tools that only CI needs, such as `sccache` or `goreleaser`, in `mise.runner.toml`, which mise adds where `MISE_ENV` is `runner`.
