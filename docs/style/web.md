# Web Style Guide

<!-- TEMPLATE MANAGED -->

This guide adds the rules of a web frontend to those of [`general.md`](general.md), which still apply.

## Markup

- Prefer an element or an ARIA role or state to a class, such as `[aria-current]`, `[role="alert"]`, or `[popover]` rather than `.active`. Give a class only to what no element or role expresses.

## Stylesheets

- Organize styles with CSS cascade layers (`@layer`) where multiple stylesheets interact, and put a rule that must win in a later layer.
- Pass a value that code computes to a stylesheet as a custom property in `style`, rather than as a declaration that a stylesheet cannot override without `!important`.
- Use child selectors (`>`) when a subtree holds HTML that the component does not own.

## Color and Theme

- Keep shared colors in custom properties so that themes and contrast stay consistent.
- When supporting light and dark themes, prefer `light-dark()` in one declaration over duplicating rules per theme, and apply a saved theme with an inline script in the `<head>` before the first paint to prevent a flash of the other theme.
- Keep text at a contrast ratio of 4.5 or more against each background it sits on (WCAG AA). `test:a11y` checks it with `axe-core` on the pages of `vars.a11y_pages`, so add a page there, and check each state that a click or a key opens, such as a menu or a dialog, in the accessibility panel of the browser.

## Interaction

- Keep a visible focus indicator.
- Show a scrollbar at least while the pointer or the focus is inside its container, and always on a device without hover.
- Hide a closed popover with `display: none` when an earlier rule gives its element a display (for example, `dl` or `menu`) that overrides the browser's default; set the display of the open popover with `:popover-open`.

## Units

- Use `rem` for sizes and spacing, `em` for what scales with the text around it, and `px` only for hairlines and fixed artwork.
- Name a derived number with a custom property, or explain it in a comment.

## Build

- `dx` minifies each stylesheet with `lightningcss` for the browsers of `.browserslistrc`, and rewrites a feature, such as `light-dark()` or nesting, that one of them lacks. It keeps a feature that it does not know as written, and drops broken syntax without a word, which `lint:biome` rejects first; so after using a feature that is new to the project, check how it was rewritten under `target/dx/`.
