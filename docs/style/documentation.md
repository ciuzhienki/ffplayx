# Documentation

<!-- TEMPLATE MANAGED -->

These rules hold for the documents of the project, such as `README.md` and `CONTRIBUTING.md`.

## Content

- Write each document for one reader, and give each fact one home: `README.md` for those who use the project, `CONTRIBUTING.md` for those who change it, and comments for those who read the code. Elsewhere, link to it.
- Keep `README.md` in the layout of `docs/style/readme.template.md`, which builds on [`standard-readme`](https://github.com/RichardLitt/standard-readme) with sections of its own, such as `How It Works`, and which `lint:docs` checks.
- Keep `CONTRIBUTING.md` as the single entry point for contributors and maintainers, with `Ways to Contribute` and `Development` sections, which `lint:docs` checks; split `Architecture` into `ARCHITECTURE.md` only if the document outgrows one sitting.
- Keep each document brief, aiming for 500 to 1,000 words without code (1,500 at most). Cover only what most readers need to understand, decide, or act; leave out rare options, internal details, and generic boilerplate.
- Write headings in title case, explain an idea before naming it, and use one name for it everywhere.
- Check each claim against the code or, for another project, its current documentation. If neither gives a reason, ask the authors instead of guessing.
- Link to the source of what changes often, such as versions or lists of files, instead of copying it.
- Write `README.md` and `CONTRIBUTING.md` in the layouts `readme.template.md` and `contributing.template.md` beside this guide, whose comments say what each part holds.
- Leave those comments out of the document, and remove a section that has nothing to say.

## Flow

- Let each paragraph take up what the one before it left open. The first sentences of the paragraphs, read alone, should tell the story.
- Make one point in a sentence, and name who or what acts. Split a sentence that needs a second reading.
- Write a paragraph where "because", "so", or "but" joins the points. Keep lists for items that a reader scans or looks up, and do not write them as `label: explanation`.

## Diagrams

- Add a Mermaid (or SVG) diagram when it captures the key model or flow better than prose, and state what it shows in the sentence before it.
- Show one path with the terms of the text, about ten nodes at most, and labels on non-obvious arrows (flowchart for structure, sequence diagram for order, state diagram for a lifecycle).

## Review

- Let someone new, such as an agent without your context, explain the project back from the documents alone. Rewrite what they had to guess or misread.
