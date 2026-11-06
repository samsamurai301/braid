---
name: Braid
description: A live survey map of a developer's repos; paper and ink, one teal for Braid's own marks.
colors:
  surface: "#edf1f0"
  surface-raised: "#f9fbfa"
  surface-sunken: "#e1e8e6"
  region-a: "#f4f7f6"
  region-b: "#e8eeec"
  line: "#c6d1cf"
  line-strong: "#6f7e85"
  ink: "#13202a"
  ink-muted: "#4a5a65"
  ink-faint: "#5e6d75"
  accent: "#0b7a75"
  accent-soft: "#d2eae7"
  on-accent: "#ffffff"
  warn: "#8f5d06"
  lens-1: "#ddefec"
  lens-2: "#a9d8d1"
  lens-3: "#6dbdb3"
  lens-4: "#2f9a90"
  lens-5: "#0b7a75"
typography:
  wordmark:
    fontFamily: "Archivo, Arial Narrow, system-ui, sans-serif"
    fontSize: "17px"
    fontWeight: 800
    lineHeight: "24px"
    letterSpacing: "-0.01em"
  title:
    fontFamily: "Archivo, Arial Narrow, system-ui, sans-serif"
    fontSize: "22px"
    fontWeight: 700
    lineHeight: "28px"
  repo-name:
    fontFamily: "Archivo, Arial Narrow, system-ui, sans-serif"
    fontSize: "13px"
    fontWeight: 700
    lineHeight: "18px"
  heading:
    fontFamily: "IBM Plex Sans, system-ui, sans-serif"
    fontSize: "17px"
    fontWeight: 600
    lineHeight: "24px"
  body:
    fontFamily: "IBM Plex Sans, system-ui, sans-serif"
    fontSize: "15px"
    fontWeight: 400
    lineHeight: "22px"
  body-sm:
    fontFamily: "IBM Plex Sans, system-ui, sans-serif"
    fontSize: "13px"
    fontWeight: 400
    lineHeight: "18px"
  label:
    fontFamily: "IBM Plex Sans, system-ui, sans-serif"
    fontSize: "12px"
    fontWeight: 600
    lineHeight: "16px"
    letterSpacing: "0.01em"
  map-label:
    fontFamily: "IBM Plex Sans, system-ui, sans-serif"
    fontSize: "11px"
    fontWeight: 500
    lineHeight: "14px"
  code-sm:
    fontFamily: "IBM Plex Mono, ui-monospace, monospace"
    fontSize: "12px"
    fontWeight: 400
    lineHeight: "16px"
rounded:
  sm: "4px"
  md: "8px"
  lg: "12px"
  pill: "999px"
spacing:
  space-1: "4px"
  space-2: "8px"
  space-3: "12px"
  space-4: "16px"
  space-5: "24px"
  space-6: "32px"
  space-7: "48px"
components:
  button:
    backgroundColor: "{colors.surface-raised}"
    textColor: "{colors.ink}"
    typography: "{typography.label}"
    rounded: "{rounded.md}"
    height: "32px"
    padding: "0 12px"
  button-hover:
    backgroundColor: "{colors.surface-sunken}"
  button-ghost:
    backgroundColor: "transparent"
    textColor: "{colors.ink-muted}"
    rounded: "{rounded.md}"
  button-ghost-pressed:
    backgroundColor: "{colors.accent-soft}"
    textColor: "{colors.ink}"
  search-field:
    backgroundColor: "{colors.surface-sunken}"
    textColor: "{colors.ink-muted}"
    typography: "{typography.label}"
    rounded: "{rounded.md}"
    height: "32px"
  lens-switch:
    backgroundColor: "{colors.surface-sunken}"
    rounded: "{rounded.pill}"
    padding: "2px"
  lens-option:
    backgroundColor: "transparent"
    textColor: "{colors.ink-muted}"
    typography: "{typography.label}"
    rounded: "{rounded.pill}"
    padding: "6px 12px"
  lens-option-active:
    backgroundColor: "{colors.surface-raised}"
    textColor: "{colors.ink}"
  label-plate:
    backgroundColor: "{colors.surface-raised}"
    textColor: "{colors.ink}"
    typography: "{typography.map-label}"
    rounded: "{rounded.sm}"
    height: "16px"
  floating-panel:
    backgroundColor: "{colors.surface-raised}"
    textColor: "{colors.ink}"
    typography: "{typography.body-sm}"
    rounded: "{rounded.lg}"
    padding: "16px"
    width: "360px"
  palette-row-active:
    backgroundColor: "{colors.accent-soft}"
    textColor: "{colors.ink}"
    rounded: "{rounded.md}"
    height: "40px"
---

# Design System: Braid

Values live in `docs/design/tokens.json` (both themes; generated into `ui/src/styles/tokens.css` by `ui/scripts/tokens.ts`), the `bd-` classes in `docs/design/components.css`, and the rules in `docs/plan/04-design.md`. Those files are the source of truth. This file records how the shipped map screen (Operate mode, `ui/src/App.svelte`) actually uses them. The frontmatter carries light-theme values; dark values sit in `.impeccable/design.json` and `tokens.json`.

## Overview

**Creative North Star: "The Survey Map"**

The map is the screen. Braid draws a workspace the way a survey sheet draws ground: pale paper regions nested inside each other, hairline edges, small labels on their own plates, and one teal ink that marks what changed and what you picked. The chrome is a single 48px bar and three floating objects. Everything else is the map, and the map does not move under you: lenses recolour it, they never re-lay it.

Density is high and quiet. Type is small (11 to 13px on the map and in panels), the palette is cool grey-green paper with near-black ink, and saturation is spent only on the lens scale and Braid's own marks. Both themes are first-class; the dark theme is the same sheet at night, not a separate mood.

**Key Characteristics:**
- One 48px top bar, no icon rail, map edge to edge below it.
- Floating legend (bottom left), zoom stack (bottom right), details panel (top right, closed by default).
- Labels always sit on raised plates, never directly on a fill.
- One teal hue for change intensity; accent only for selection, focus and the primary action.
- Borders first; shadows only on things that float.

## Colors

Cool paper and blue-black ink, with a single teal that carries both the change scale and Braid's own marks.

### Primary
- **Survey Teal** (accent): the selection ring, the focus ring, the selected label plate's stroke, the caret in the palette. Never decoration, never status.
- **Teal Wash** (accent-soft): the pressed details toggle, the active palette row, text selection. Text on it is ink.

### Tertiary (lens scale)
- **Change Teal 1 to 5** (lens-1 to lens-5): fills for files and collapsed containers under the Changes lens, stepped at 1, 5, 20, 80 and 320+ lines changed in 24 hours. Open containers keep their paper so nesting stays readable.

### Neutral
- **Paper** (surface): the window ground and the letterbox bands around the map.
- **Sunken Ground** (surface-sunken): the workspace sheet the regions sit on, the search field, hover wells.
- **Raised Sheet** (surface-raised): the top bar, label plates, legend, zoom stack, details panel, palette.
- **Region A / Region B**: unlensed regions, alternating by nesting depth.
- **Hairline** (line) and **Firm Edge** (line-strong): dividers and file edges at far zoom; container outlines, control borders and the hover ring.
- **Ink / Muted Ink / Faint Ink**: primary text; metadata and inactive controls; breadcrumb separators and commit meta on raised surfaces only.
- **Caution** (warn): the Offline badge and the overlap ring, always with a word.

**The Marks Rule.** Accent means "Braid is pointing at this": selection, focus, the one primary action. If it is not one of those, it is not accent.

**The Plate Rule.** No text is ever set directly on a lens fill or a region. Every map label sits on a raised plate.

**The Colour Plus Pattern Rule.** Authorship (human, ai, mixed, unknown in `tokens.json`) is always colour plus pattern: human solid, AI hatched, mixed dotted, unknown hollow. The AI share lens uses them: each file (and each closed folder) takes the pattern of whoever wrote most of its lines, and unknown wins a tie, so a file is never shown as anyone's on thin evidence.

## Typography

**Display Font:** Archivo (Arial Narrow, system-ui fallback), bundled at 700 and 800 only
**Body Font:** IBM Plex Sans (system-ui fallback), bundled at 400, 500, 600
**Label/Mono Font:** IBM Plex Mono (ui-monospace fallback), bundled at 400, 500

**Character:** A wide, confident grotesque for names only, a sober humanist sans for everything you read, and a mono for anything you might copy.

### Hierarchy
- **Wordmark** (Archivo 800, 17/24, -0.01em): "Braid" beside the mark in the top bar. Nowhere else.
- **Title** (Archivo 700, 22/28): the empty and error states' one heading.
- **Repo name** (Archivo 700, 13/18 in the bar; 12/16 on map plates): workspace and repo names, in the switcher, the breadcrumb and on repo plates. Archivo means "this is a name".
- **Heading** (Plex Sans 600, 17/24): the details panel's node name.
- **Body** (Plex Sans 400, 15/22): palette input, status messages.
- **Body small** (Plex Sans 400, 13/18): breadcrumbs, panel text, rows, hover cards, the 24h total.
- **Label** (Plex Sans 600, 12/16, +0.01em): buttons, lens options, panel section headings in sentence case.
- **Map label** (Plex Sans 500, 11/14): folder and file names on plates.
- **Code small** (Plex Mono 400, 12/16): paths, counts, legend ticks; numbers use tabular figures.

**The Copyable Mono Rule.** Mono is for paths, SHAs and counts, the things a person copies or compares. Prose and labels are never mono.

**The Bundled Fonts Rule.** Fonts are local latin woff2 files from @fontsource (`ui/src/styles/fonts.css`), weights listed above only. No remote font or asset request, ever.

## Layout

A two-row shell: the 48px top bar (topbar-height), then a stage that the map fills edge to edge. No icon rail ships on this screen, even though `tokens.json` still defines rail-width. The bar runs, left to right: mark and wordmark, workspace name or switcher, the zoom breadcrumb (long paths keep the repo and the last two steps), the search button (up to 300px), the lens switcher, then the 24h total, the Agents button (with a warn badge "2 need you" while anything waits) and the details toggle.

Floating objects sit on the stage at space-3 (12px) from its edges: the legend bottom left (max 420px), the zoom stack bottom right, the details panel top right and the agents panel top left, both at space-2 (8px) inset and panel-width (360px) wide. Panels fit their content, scroll inside themselves, stop above the legend or the zoom stack, and never resize or re-lay the map; both can be open at once. The command palette is a 560px dialog, 72px from the top.

The map world is a fixed 16:10 sheet (1600 by 1000 units from braid-map). On windows taller than 16:10 it letterboxes: paper bands above and below, the sheet centred.

Responsive steps, all in the bar: below 1080px the 24h total hides; below 860px search collapses to a 36px icon button; below 640px the breadcrumb and wordmark hide. Spacing is a 4px base (space-1 to space-7).

**The Map Is The Screen Rule.** Chrome is one bar plus floating objects. Nothing docks beside the map or shrinks it.

## Elevation & Depth

Flat by default, tonal by structure. Depth on the map is the tonal stack surface, then the sunken workspace ground, then alternating region-a/region-b by depth, then raised plates. Shadows appear only on objects that float over the map: shadow-raised on the legend, zoom stack and details panel; shadow-pop on the palette, hover card and status banner. Every floating object also has a 1px line border; the shadow never stands alone.

**The Borders Before Shadows Rule.** Separate with line and space first. A shadow means "this floats over the map", nothing else.

## Shapes

Gently rounded and consistent: 4px for plates, crumbs, rows and map regions; 8px for buttons, the search field, legend, zoom stack and hover cards; 12px for the details panel and palette; pill for the lens switcher and badges. Map regions round with their size: 4px corners at 16px and above on screen, 2px from 6px, square below that, so tiny tiles stay crisp.

Strokes follow the token roles: hairline (1px) for dividers and far-zoom edges, 1.5px for icons (Lucide at strokeWidth 1.5) and the hover ring, 2px for selection and the focus ring.

## Components

### Buttons
- **Shape:** gently rounded (8px), 32px high (26px small).
- **Default:** raised sheet with a firm-edge border, ink label. Hover sinks to the sunken ground.
- **Ghost:** no border or fill; used for the workspace switcher, the details toggle and close. The details toggle shows its pressed state with teal wash.
- **Focus:** the one ring, 2px accent, 2px offset, on every control.
- **Disabled lens options** stay focusable: `aria-disabled="true"` plus a visually hidden reason linked by `aria-describedby` and repeated in the title ("Arrives with agent capture"). They are never removed or greyed past legibility.

### Lens switcher
- **Style:** a pill track on the sunken ground with a hairline border; options are label-type pills.
- **State:** the active option lifts to the raised sheet with an inset firm-edge line; inactive options are muted ink and go to ink on hover.

### Search
- **Style:** a button styled as a field: sunken ground, hairline border (firm edge on hover), magnifier, placeholder text and a key-cap showing ⌘K or Ctrl K. Opens the palette.

### Floating panel (details)
- **Corner Style:** 12px. **Background:** raised sheet. **Border:** 1px line. **Shadow:** shadow-raised. **Padding:** 16px, 16px gaps.
- Header: folder or file icon, heading-type name, mono path (select-all). Then a muted facts line, plain buttons (Zoom to folder, Copy path), and sections headed in label type: "Changed most inside" rows and "Recent commits".
- Enters with a 160ms slide-and-fade; reduced motion makes it instant.

### Command palette
- **Style:** 560px dialog, 12px radius, shadow-pop, backdrop of the sunken ground at 60%. The input row is 48px. Rows are 40px with a muted icon, a 600 label and a muted detail (mono for paths). The active row is teal wash. Opens with a 120ms drop.

### Legend and zoom
- **Legend:** one line: the low tick "1", five lens swatches each outlined with an inset firm-edge line, the high tick "320+", the lens's sentence, and an info button that discloses how it is measured.
- **Legend under AI share:** the AuthorshipKey instead of the scale (`bd-authkey` with the four `bd-auth` swatches: Agent, Agent then a person, Person, Unknown) and the workspace's share in words ("Agents wrote 18% of 519 lines"); it wraps to two lines rather than shrink.

### Agent markers
- **Style:** `bd-agent` (28px pill, mono monogram CC or CX on the raised sheet). Working is the accent ring; `--waiting` the warn ring and "!" badge; `--done` the quiet firm-edge ring for finished and idle sessions. Ended sessions have no marker.
- **Place:** the top-right corner, 6px in, of the deepest region of the file the session touched last that is at least 24px on screen, so at far zoom it sits on the repo. Like labels, it clamps into the visible part of its region. Up to three side by side, then a "+n" marker.
- **Motion:** a 200ms glide when the session moves to another file; none while panning; instant with reduced motion.
- **Behaviour:** markers are buttons named "Claude Code in web, waiting for permission". A click or Enter opens the agents panel at that session and flies to its file.

### Agents panel (inbox and fleet)
- **Frame:** the floating panel recipe (12px, raised sheet, 1px line, shadow-raised), top left. The header is a small tab track (the lens-switcher style) with Inbox and Fleet and their counts in mono, plus a ghost close button. Arrow keys switch tabs.
- **Inbox:** `bd-inbox` rows, newest first: a marker, a 600-weight line saying what is needed ("Wants to run npm test", "Waiting for your input", "Finished its turn"), a mono context line (tool and model, repo, branch or worktree, file), then small buttons: Jump to session, Show on map, and Mark as seen for finished turns. The picked row gets a 2px accent bar on its left. A footer line says "You answer in the agent's own window. Braid never answers for you." There is never an approve, deny or reply control. Empty: "Nothing waiting on you."
- **Fleet:** `bd-session` cards in a 12px-padded column: marker, tool and model (the button the keyboard reaches), the state badge (warn "Needs you", else neutral Working, Finished, Idle, Ended), what it wants while waiting, the mono where-line, up to three edited files then "+n more", and a footer with `bd-add`/`bd-del` line counts and how long it has run. The picked card gets the accent border.
- **Jump to session** asks braidd to bring the agent's terminal forward and shows the outcome in a status line under the row (or the folder it runs in, when Braid can't).

### Details panel, authorship
- An Authorship section under the facts: a `bd-ribbon` of the four kinds in legend order, the share in words with numbers ("75% by agents · 30 of 40 lines"), the AuthorshipKey, and a muted note that unknown is never counted as human. Then "Agents here": a row per live session in the region.
- **Zoom stack:** three 32 by 30px icon buttons (in, out, fit) in one bordered 8px column, divided by hairlines.

### Map region (signature)
- **Fill:** region-a/region-b by depth, or the lens step for files and collapsed containers. The workspace sits on the sunken ground.
- **Edge:** containers always take the firm edge. Files take a hairline at far zoom and the firm edge once the tile is 24px or more on screen, so readable files have readable edges.
- **Hover:** a 1.5px firm-edge ring.
- **Selection:** a 2px accent ring with a 1px raised-sheet line just inside it, so the selection still reads on the darkest lens fill. Rings draw above children.
- **Label plates:** raised sheet, 4px radius, 16px high; map-label type, repo names in Archivo 700. The selected node's plate gets a 1px accent stroke. Container labels are sticky: they clamp into view while you are inside the container. Labels are placed by priority (repos first, then by change) and truncate with an ellipsis rather than overlap.

## Do's and Don'ts

### Do:
- **Do** take every colour, size, radius and shadow from the token variables; the map renderer reads them from CSS at runtime, never hard-coded.
- **Do** put every map label on a raised plate, and keep container labels sticky.
- **Do** keep the details panel floating at panel-width, fitted to content, without moving the map.
- **Do** mark unavailable controls with `aria-disabled` and a stated reason.
- **Do** make every view work in light and dark and from the keyboard (arrows, Enter, Backspace, Escape, i, a, f, 1, 2, +, −, / and ⌘K on this screen).
- **Do** let the 16:10 world letterbox on tall windows rather than stretch.

### Don't:
- **Don't** add an icon rail, side tree or stat cards around the map.
- **Don't** use accent for decoration or status, or warn/crit without a word.
- **Don't** set text directly on a lens fill or region.
- **Don't** let a lens move the layout; lenses only recolour.
- **Don't** load fonts or any asset from the network, or ship non-latin or non-woff2 font files without a reason.

### Open questions (from the finish review; not decisions)
- **lens-1 against unchanged regions.** The lowest lens step is hard to tell from region-a/region-b in both themes. Unresolved at token level.
- **Dark lens direction.** In dark theme the lens scale gets lighter as it rises (lens-5 is the brightest), which contradicts "more always means darker" in `04-design.md`. Either the rule becomes "more always means stronger" or the dark ramp changes. Unresolved.
