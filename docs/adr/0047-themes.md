# 0047: Themes

## Status

Built (proposed 2026-12-20): the theme contract and Original (#402), the Themes
plugin (#409) and the native parts on iPhone (#432).
Builds on ADR 0011 (the platform UX direction and its customisation
layers), ADR 0005 (UI extension security), ADR 0006 (entitlements and the
open-core boundary), ADR 0024 (Limiara on the device), ADR 0040 (plugin
capability grants) and ADR 0042 (languages, for how a member's choice and
a workspace default are kept).

Agreed in discussion (2026-12-20):

- How the product looks is pluggable. A **theme** changes colour, type,
  corner shapes, density and motion, and a plugin may declare one.
- Seven themes were compared on Jobs Today, a visit and New request, on
  phone and desktop, by day and at night: Hi-vis, Azulejo, Night shift,
  **Tuga**, **Mãe**, **Avó** and **Original**.
- **Original is the default.** It is drawn from the Limiara mark: the
  forest-green tile, the warm glow of the bulb and the violet elephant
  filament.
- **Theme names are proper nouns.** Tuga, Mãe, Avó and Original keep
  their Portuguese names in every language, the English interface
  included. A theme's description is translated like any other label.
  Hi-vis and Night shift likewise keep their English names in every
  language, the Portuguese interface included (decided 2026-12-20).

Amended with the manifest slice (2026-12-20): §6 lists the reasons the
validator built in slice 3 gives (`invalid_name`, `invalid_text`, and
`malformed` in the shell) and the danger button's pair, `canvas` on
`danger`.

Amended with the delivery slice (2026-12-20): §7 says how the shell
applies a theme, as one stylesheet it writes from typed values, rather
than through the CSS object model.

## Context

The web shell has one light palette in `apps/web/src/styles/tokens.css`.
Components mostly read semantic tokens (`--surface-canvas`,
`--text-secondary`, `--action-primary`), which ADR 0011 and
`docs/product/ui-foundations.md` describe as the theming contract for a
later colour-scheme choice. An audit of the shell on 2026-12-20 found:

- no dark theme in the main app (only the external host has one);
- 31 hard-coded colours in the shell's CSS and 11 in the primitives, which
  a theme could not reach;
- control borders at 1.82:1 against white, under the 3:1 that WCAG 2.1
  1.4.11 asks of a control's boundary;
- links on record pages and tables in the browser's default blue, because
  no rule gives every anchor the link colour;
- a focus ring whose own contrast against forest green is 1.69:1, saved
  only by its canvas-coloured offset.

The product is now a tool a technician carries all day (ADR 0041), first
in Portugal. People want to make it feel like theirs, and plugins want to
bring a look with them. Plugin code never runs in the authenticated
origin (ADR 0005) and plugin data is always inert, so a theme cannot be
a stylesheet or a script. It has to be data the host checks and draws.

## Decision

### 1. A theme is inert token data

A theme is a set of values for named **roles**, plus a few choices from
lists the host defines. It holds no CSS, no JavaScript, no URLs, no font
files and no images. The host parses it into typed values, refuses
anything it does not recognise, and is the only thing that turns those
values into styles.

A plugin declares themes in its manifest:

```toml
[[themes]]
name = "tuga"
label = "Tuga"
description = "The Portuguese flag: green and red, with the armillary sphere's gold."
type = { display = "rubik", text = "rubik", display_weight = 800 }
shape = { control = 12, card = 14, hero = 20 }
density = "comfortable"
motion = "gentle"
ornament = "flag"

[themes.light]
canvas = "#ffffff"
surface = "#f5f7f4"

[themes.dark]
canvas = "#0d1611"
surface = "#15211a"
```

Each mode lists every required role (§2); the sample shows two.

- `name` is the theme's id within the plugin, `[a-z][a-z0-9_]{0,31}`.
  The theme is known as `<plugin>:<name>`, like an app or a card.
- `label` is the theme's name as people see it, at most 32 characters. It
  is a proper noun and is **not translated** (agreed above): the
  plugin's locale files may not override it.
- `description` is at most 160 characters and is translated through the
  plugin's locale files, like any other plugin label (ADR 0042 §4).
- A plugin declares at most 8 themes.
- Both `light` and `dark` are required. A theme that is meant to be dark
  first still says what it looks like by day, so every member can follow
  their device's appearance.

Themes are part of the manifest, so they are versioned with the plugin
and validated when the registry reads it. They are not records and not a
layout overlay (ADR 0011 §4): a theme changes how everything looks, never
what is on a screen.

### 2. Roles

Each mode (`light`, `dark`) gives every required role a colour, as six
hexadecimal digits (`#rrggbb`). There is no alpha, no named colour and no
function, so a value can only ever be a colour.

| Role | Used for |
| --- | --- |
| `canvas` | The page behind everything. |
| `surface` | Cards, panels, fields and sheets. |
| `surface_muted` | Quiet fills: chips, skeletons, the unfilled part of a path. |
| `text` | Body text and headings. |
| `text_muted` | Secondary text and labels. |
| `line` | Dividers and card edges. |
| `line_strong` | Field borders and other control boundaries. |
| `primary` | The main action and the current step. |
| `on_primary` | Text and icons on `primary`. |
| `hero` | The one emphasised card on a screen, such as Next visit. |
| `on_hero` | Text and icons on `hero`. |
| `link` | Links. |
| `positive`, `positive_text` | Done and success: the fill, and text in that colour. |
| `caution`, `caution_text` | Waiting and warnings. |
| `danger`, `danger_text` | Errors and destructive actions. |
| `rail` | The desktop navigation rail. |
| `on_rail` | Text and icons on `rail`. |

An ornament (§4) may take up to two more colours, `ornament_1` and
`ornament_2`, which only the ornament uses. Object colours
(`--object-people` and the like) stay host-owned in this version.

The host derives everything else, such as hover and pressed states and
tints, from these roles with fixed rules, so a theme cannot produce a
hover state that fails contrast.

### 3. Type, shape, density and motion

- **Type.** `display` and `text` each name a family from a list the app
  bundles. The first list holds the families the seven themes use: Archivo,
  Young Serif, Figtree, Manrope, Rubik, Fraunces, DM Sans, Nunito and
  Plus Jakarta Sans, all under the SIL Open Font License. The fonts ship
  inside the app and are served from its own origin (`font-src 'self'` in
  the device shell already). A theme can never point at a font file or a
  remote font. `display_weight` is between 400 and 900, and
  `display_width` between 75 and 100 per cent where the family has a
  width axis. Body size, the type scale and line heights are host-owned.
  Only the active theme's families load.
- **Shape.** Corner radii for controls, cards and the hero, each from 0 to
  32 pixels, or `full` for controls (pill buttons). `full` rounds
  buttons and one-line fields only: a panel or a field of several lines
  that shares the control's corner takes the card's instead, because a
  tall surface with a pill's corner is an oval.
- **Density.** `compact`, `comfortable` or `spacious`. It scales padding
  and row spacing only. It never shrinks a touch target below the
  host's minimum or text below the host's sizes (§5).
  - The host scales every spacing step by one factor: 0.8, 1 or 1.25.
  - Touch targets, control heights and text sizes have their own tokens,
    which it never scales.
  - The shell's frame keeps its spacing at every density: the top bar,
    the rail, the phone menu and the page margins.
- **Motion.** `none`, `minimal`, `gentle` or `expressive`. It picks a
  host-defined set of durations and whether ambient animation runs, such
  as the pulse on a visit that is on its way.

### 4. Ornaments

An ornament is a small decoration the host draws behind the emphasised
card: `none`, `stripes`, `tiles`, `rings`, `flag`, `petals`, `stitch` or
`elephant` in this version. Each is a host-owned SVG in the app's own
code, coloured from the theme's roles. A theme only picks one by name,
and the host adds new ones in its own releases. An ornament never sits
under text in a way that lowers its contrast: the host lays out the card
around it, as the flag band does in Tuga.

- **Where it is drawn.** Every ornament is a band of pattern down the
  hero's leading edge. The card's content starts beside the band, so no
  text or button sits on it.
- **Its colour.** The host picks the first of `ornament_1` and
  `ornament_2` that stands apart from `hero` (1.5:1), else `on_hero`. The
  flag uses `ornament_1` for its band and `ornament_2` for the armillary
  sphere.
- **When it is off.** With more contrast (§5) or forced colours there is
  no band, and the card keeps its usual padding.

### 5. What a theme can never change

These stay with the host, whatever the theme says:

- **Focus.** The focus ring is drawn by the host in two contrasting
  rings (an inner `canvas` ring and an outer ring the host picks from
  `text` or `primary`, whichever has at least 3:1 against both `canvas`
  and `surface`). A theme does not set it.
- **Safe areas**, the status-bar strip and the drawer's insets.
- **Touch targets** of at least 44 by 44 points, and the 36-point compact
  button only where it is used today.
- **Text sizes and line heights**, and the minimum of 13 points for any
  text.
- **Reduced motion.** Under `prefers-reduced-motion: reduce`, motion is
  `none` whatever the theme says.
- **More contrast.** Under `prefers-contrast: more`, the host draws the
  theme with `line` and `line_strong` set to `text`, `text_muted` set to
  `text`, and ornaments off.
- **Forced colours.** Under `forced-colors: active`, the system's colours
  win and the theme steps aside, as the primitives do today.
- Status is never shown by colour alone: chips keep their text and icons.

### 6. Every theme is checked when it is read

The registry validates a theme when it reads a manifest, and the shell
validates it again when it reads it from the contributions (§8), as it
does every contribution. A theme that fails is refused as a whole:
nothing of it is shown, and the member sees the workspace default.

The checks:

- every required role is present in both modes, and nothing else is;
- every colour is `#rrggbb`; every name, label and description is within
  its bounds; every enum value is known; the type families are on the
  bundled list;
- **contrast**, computed with the WCAG 2.1 formula for each pair below,
  in `light` and in `dark`:

| Foreground | Background | At least |
| --- | --- | --- |
| `text` | `canvas`, `surface`, `surface_muted` | 4.5:1 |
| `text_muted` | `canvas`, `surface` | 4.5:1 |
| `link` | `canvas`, `surface` | 4.5:1 |
| `on_primary` | `primary` | 4.5:1 |
| `on_hero` | `hero` | 4.5:1 |
| `on_rail` | `rail` | 4.5:1 |
| `positive_text`, `caution_text`, `danger_text` | `surface` | 4.5:1 |
| `canvas` | `danger` | 4.5:1 |
| `line_strong` | `canvas`, `surface` | 3:1 |
| `primary` | `canvas`, `surface` | 3:1 |

A refused theme carries a stable code with the theme and the first
failure, as other manifest errors do:

- in the registry, `ManifestError::InvalidTheme { theme, reason }`, with
  a reason from a fixed list: `invalid_name`, `invalid_text` (control
  or bidirectional characters in a label or description),
  `out_of_range`, `unknown_font`, `unknown_ornament`, `unknown_role`,
  `missing_role`, `invalid_colour`, `too_many`, `contrast` (naming the
  pair, the mode and the ratio), and the field it is at;
- in the shell, the theme is left out of the list and the reason is
  logged without the theme's values. The shell also refuses anything not
  shaped like a theme as `malformed`, as the registry's parser does.

`canvas` on `danger` is the label of the host's danger button.

The checks are the same code on the server and in the shell's tests: a
small Rust module for the registry, and a TypeScript module the shell
uses, with a shared table of test cases so the two cannot drift.

### 7. How tokens reach each surface

- **Web.** The shell turns the validated theme into CSS custom
  properties, from typed values only, never by copying a string, and
  writes them as one stylesheet for the shell's own document (the
  external host keeps its own schemes). The light and dark sets follow
  `prefers-color-scheme` unless the member chose one (§8), and motion
  sits under `prefers-reduced-motion: no-preference`. Original following
  the device needs no stylesheet: `tokens.css` holds it. Component CSS reads only roles and host tokens; the hard-coded
  colours the audit found move onto roles first (§11, slice 2).
- **Device shell.** The Tauri shell serves the same web build from its own
  origin, so it needs nothing more. Its content security policy is
  unchanged.
- **Native SwiftUI parts** (notifications, widgets, the iPhone app's own
  screens): the bridge answers the member's resolved theme as data, the
  same JSON the contributions carry, and the native code maps roles to
  `Color` and the type families to the fonts bundled with the app. Native
  code applies the same rules as §5.
- **Native chrome** (slice 8). Until the app has screens of its own, the
  native parts are the window behind the page, the light or dark style
  and system sheets. The web shell sends the resolved mode and the
  theme's `canvas` and `primary` by day and at night to
  `PUT /api/device/appearance`. The shell refuses anything but a mode and
  four `#rrggbb` colours with `device.appearance_invalid`, keeps the rest
  in the app's directory so the next launch starts in it, and hands it to
  the platform. On iOS the window takes the member's light or dark style
  (the status bar, the keyboard and system sheets follow), the canvas
  behind the page, so nothing flashes white before it paints, and the
  primary as the accent of system sheets. The desktop window takes the
  style and the canvas. The primary passes as a control colour against
  the canvas (§5), so the accent needs no further check. Theme text never
  reaches native code.

### 8. Choosing a theme

- **Delivery.** The UI contributions endpoint carries the themes the
  workspace offers (each enabled plugin's, plus the built-in Original),
  and the workspace default. The shell does not ask for themes anywhere
  else, so offline it has what the replica holds.
- **The member's choice.** Settings → Appearance offers the theme (the
  workspace default first, marked as such, then each offered theme with a
  small preview drawn from its roles) and the mode: `Use device setting`,
  `Light` or `Dark`. The default is the workspace's theme and the
  device's setting.
- **Where it is kept.** As with language (ADR 0042 §2), the first version
  keeps the choice on the device, with the app's settings, and per
  browser on the web. Then it becomes a **member preference** in the
  workspace, kept in a tenant-scoped table with `tenant_id`, RLS enabled
  and forced, and one row per member, which the member's replica carries
  so the choice follows them to their other devices. A member reads and
  changes only their own row. When both exist, the device's choice wins,
  as for language.
  - The table is `member_appearance`; the member reads and changes their
    row at `/me/appearance` in the workspace, and the member is always
    the caller. A choice is refused with `appearance.invalid` unless it
    is a theme id (or none, for the workspace's default) and a mode. It
    is a preference, so it is not audited.
  - A choice is saved in both places. A device with no choice of its own
    follows the workspace's copy without making it its own, so it keeps
    following until someone chooses there. An open page reads the copy
    again when it comes back into view and every 15 seconds, as the
    shell does its contributions, so a sync or another device's choice
    shows without a reload.
  - **The replica carries it.** A device's token reaches
    `/me/appearance`; an API client's does not.
    - Each sync first sends a choice made on the device, then takes the
      workspace's copy into the replica, unless a newer choice was made
      on the device meanwhile. While the device is online, a choice made
      there goes with the next push instead of waiting for a sync.
    - The bridge answers `/me/appearance` from the replica, so the shell
      on a synced device saves and follows it as a browser does.
    - A server that refuses the route leaves the replica's copy as it is,
      and the sync goes on.
    - A local workspace serves no such route.
- **The workspace default** is a workspace setting, changed by an
  administrator holding `workspace.settings.manage` (ADR 0042 §1), and
  audited. A standalone workspace starts on Original.
  - It is `default_theme` in the workspace's settings, beside the time
    zone (ADR 0045 E2), in both stores. A change names only the settings
    it changes, and each needs its own permission: the time zone stays
    under `objects.manage`.
  - It is kept as a theme id whether or not the theme is offered. The
    contributions name it as the default only while the workspace offers
    it, and Original otherwise.
  - The owner of a local workspace on a device holds the permission. A
    synced device changes nothing: the server does.
- **When a theme goes away** (its plugin is disabled or upgraded without
  it, or it now fails validation), members on it see the workspace
  default, and a workspace default that went away falls back to
  Original. Their choice is kept, so it comes back if the theme does.

### 9. Themes, permissions and entitlements stay apart

- **Not a permission.** Any member may choose any theme the workspace
  offers. Choosing needs no permission. Setting the workspace default
  needs `workspace.settings.manage`, a permission on the workspace's
  settings rather than on themes.
- **Not an entitlement.** Nothing in limiara-core gates a theme behind an
  entitlement (ADR 0006). A theme is never a reason to show or hide a
  feature.
- **Not a runtime capability.** Declaring a theme needs no capability
  grant (ADR 0040): a theme is data the host reads, and it gives the
  plugin no access to anything.

### 10. Where the seven themes live

- **Original is built in.** The host ships Original as its own theme, so
  there is always a default that needs no plugin, in a workspace with no
  plugins and on a device before the first sync.
- **The others ship in a first-party plugin** that declares them with
  `[[themes]]`, like any other plugin would. It is the first test of the
  manifest contract. Tuga, Mãe and Avó went first. Hi-vis, Azulejo and
  Night shift ship in it too (decided 2026-12-20).
  - They keep the comparison page's colours, type, corners, density and
    motion, with danger colours added.
  - Hi-vis's button orange is a shade deeper by day (`#e85500` for
    `#ff6a13`), the nearest that passes 3:1 against its canvas. The
    brighter orange stays on its hero card.

### 11. Slices

One pull request each, each based on main:

1. This ADR.
2. **Roles in the host.** Name the roles in `tokens.css`, move the
   hard-coded colours onto them, fix the audit's findings (control
   borders, link colour, the record page overflowing on a phone), and
   ship Original by day and at night, following the device's setting.
3. **The validator.** The role table, the bounds and the contrast check
   in Rust and TypeScript, with the shared test cases.
4. **The manifest.** `[[themes]]` in the plugin contract and the
   registry, refused with `ManifestError::InvalidTheme`.
5. **Delivery and choice.** Themes and the workspace default in the
   contributions, Settings → Appearance, the bundled fonts and the
   ornaments, with the choice kept on the device.
6. **The first-party themes plugin**, with Tuga, Mãe and Avó.
7. **The member preference** in the workspace and the replica, and the
   workspace default for administrators. In three parts, one pull request
   each: the preference in the workspace, with its route and the web
   shell; the workspace default, with `workspace.settings.manage` and its
   audit; the preference in the replica, for devices.
8. **Native.** The theme in the native chrome (the window, its light or
   dark style and system sheets), and in SwiftUI's own screens and
   widgets once the app has any.

## Alternatives considered

- **Themes as CSS.** The most flexible, and the reason ADR 0005 exists:
  a stylesheet can hide or overlay controls, load remote resources and
  weaken focus. Rejected.
- **Free-form token maps.** Letting a theme set any custom property by
  name lets it set properties the host never meant to expose, such as
  focus and spacing. A fixed role list is smaller to check and to keep
  stable. Rejected.
- **Adjusting a failing theme.** Nudging colours until they pass would
  ship colours nobody chose, and hide the failure from the author.
  Refusing with the failing pair tells them what to fix. Rejected.
- **Design Tokens Community Group files.** Their format describes any
  token, which is the free-form map again. A converter from that format
  into a `[[themes]]` table could come later for authors.
- **Themes as entitlements.** Selling looks belongs in a commercial
  edition, not in limiara-core, and would mix entitlements with
  appearance. Rejected (§9).

## Consequences

- The shell's CSS reads roles only. A hard-coded colour in a component
  becomes a review finding.
- Plugins can bring a look without code, and the contrast check is
  enforced for every theme, first-party ones included.
- The app grows by the bundled fonts. Only the active theme's families
  load, so a member downloads one or two.
- Screenshots in design checks and visual tests run in Original by day
  and at night; other themes are covered by the validator rather than by
  screenshots.

## Open questions

Names this ADR invents, to agree before they are built:

- the manifest table `[[themes]]` and its keys (`type`, `shape`,
  `density`, `motion`, `ornament`);
- the role names in §2;
- the density values (`compact`, `comfortable`, `spacious`), the motion
  values (`none`, `minimal`, `gentle`, `expressive`) and the ornament
  names (`stripes`, `tiles`, `rings`, `flag`, `petals`, `stitch`,
  `elephant`);
- `ManifestError::InvalidTheme` and its reasons;
- **Settings → Appearance** as the setting's name;
- the first-party themes plugin's id.

And to decide:

- whether a theme may later set object colours (`--object-*`).
