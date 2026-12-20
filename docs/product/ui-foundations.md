# Limiara UI foundations

**Status:** Original, the built-in theme, by day and at night ([ADR 0047](../adr/0047-themes.md), slice 2)

**Visual source:** [Selected People workspace direction](./assets/contacts-people-workspace-direction.png)

These foundations translate the selected warm editorial direction into a small set of reusable, accessible primitives. They are intentionally host-level rather than Contacts-specific so plugin-contributed interfaces inherit the same visual language and interaction contract.

## Token model

Tokens live in `apps/web/src/styles/tokens.css`, in two layers:

- **Theme roles** (`--theme-canvas`, `--theme-text`, `--theme-primary`, `--theme-line-strong` and the rest of ADR 0047 §2) are the only colours a theme sets. Original sets them by day in `:root` and at night under `prefers-color-scheme: dark`.
- **Host tokens** (`--surface-canvas`, `--text-secondary`, `--border-control`, `--action-primary-hover`, `--rail-surface`, `--focus-ring` and the like) are derived from the roles with fixed rules, mostly `color-mix()`. Components read host tokens only.

No stylesheet in the shell writes a colour of its own or reads a palette value; `apps/web/checks/theme.test.ts` fails if one does, and checks every role pair in ADR 0047 §6 against WCAG 2.1 AA in both modes. The external host keeps its own colour schemes, because it is a separate public origin.

Original takes its colours from the Limiara mark: the forest-green tile for actions and the rail, the warm glow of the bulb for the night's primary, and the violet of the elephant filament for links. Under `prefers-contrast: more`, lines and secondary text take the text colour.

Members choose a theme and Use device setting, Light or Dark in **Settings → Appearance**; the choice is kept on the device, per workspace. A plugin's theme reaches the shell through the UI contributions, is checked by `apps/web/src/themes/validate.ts`, and is written as one stylesheet from typed values (`apps/web/src/themes/apply.ts`).

## Typography

Display headings and product text use Plus Jakarta Sans, bundled with the app (`@fontsource-variable/plus-jakarta-sans`) and served from its own origin; only the Latin subsets a page needs are downloaded. Headings use the theme's display weight and tracking (`--font-display-weight`, `--font-display-tracking`). No screen should introduce another type family.

## Primitive contract

The initial primitives are exported from `apps/web/src/components/ui`:

- `Button` and `IconButton` provide hierarchy, loading, disabled, destructive, and labelled icon-only actions.
- `TextField` and `Select` associate labels, descriptions, validation state, and error text with their controls.
- `Badge` expresses neutral, selected, success, warning, and danger states using text as well as colour.
- `Avatar` provides deterministic initials when no image is supplied and preserves an accessible name.
- `Alert` uses assertive announcement only for danger; informational, success, and warning feedback use status semantics.
- `EmptyState` gives a clear explanation and optional next action without adding dashboard-card chrome.
- `Skeleton` exposes one named loading status while keeping its visual lines hidden from assistive technology.

Product icons come from `@phosphor-icons/react`. Use the regular outline family for normal actions and filled status icons where faster recognition helps. Do not add emoji, text glyphs, or hand-drawn SVG icons.

## Accessibility rules

- Keyboard focus is the host's, not the theme's: a canvas-coloured ring, then a ring in the theme's primary, so it stays visible on every surface (ADR 0047 §5).
- Interactive targets are at least 44px for standard and icon controls; the explicitly compact button remains 36px for secondary inline use.
- Disabled state changes text, surface, border, and cursor rather than opacity alone.
- Errors and statuses include text and icon cues; colour is never the only signal.
- Motion tokens collapse to 1ms and skeleton/spinner animations stop under `prefers-reduced-motion: reduce`.
- Forced-colour mode delegates controls to system colours while preserving visible focus.

## Review the states

Run the web development server and open `/__ui`. The showcase is only rendered in Vite development mode; production builds continue to render the application demonstration.

Representative evidence: [desktop showcase](./assets/ui-foundations-desktop.jpg) and [mobile showcase](./assets/ui-foundations-mobile.jpg).
