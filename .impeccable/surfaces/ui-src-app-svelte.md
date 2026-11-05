---
version: 1
slug: "ui-src-app-svelte"
primary_target: "ui/src/App.svelte"
related_targets: []
---

# Map home

Mode: Operate. Build path: code-led (an Operate surface).

## Direction contract

THESIS: The map is the screen. This refuses the category default of an IDE frame: an icon rail, side trees and stat cards around a small canvas. The chrome is one 48 px bar and a few floating controls; everything else is the workspace drawn as a survey map that never moves under you.

OWN-WORLD: Paper and ink from tokens.json. A `surface` ground, with regions alternating `region-a`/`region-b` by depth and edged with `line`/`line-strong` hairlines. Labels sit on `surface-raised` plates: IBM Plex Sans 11/14, repo names in Archivo 700. Changes are a one-hue teal scale (`lens-1`…`lens-5`). `accent` is used only for selection, focus and the primary action; `warn`/`crit` only for states. Plex Mono for paths, counts and SHAs. Signature move: lens-filled regions with plates, where more always means darker.

STORY: A conductor glances at the map, and the darkest regions are where code changed in the last 24 hours. They zoom in by click or Enter. `i` opens details: lines, changes, recent commits. ⌘K flies anywhere. Nothing they learned moves.

FIRST VIEWPORT: The top bar holds, left to right: the mark, the workspace switcher, the zoom breadcrumb, search (⌘K), the lens switcher (Changes on; AI share and Agents disabled) and the panel toggle. The map runs edge to edge below it. A one-line legend floats bottom left; zoom + − fit floats bottom right. The details panel floats right at panel-width and is closed by default.

FORM: Structure pinned by the approved plan and the confirmed brief; no concept roll. seed: none (structure pinned by brief)

FINISH: unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance
