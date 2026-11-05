# ADR-003: Containment map with anchored top tiers and ordered strip treemaps

Status: Proposed · 5 Nov 2026 (the stability test decides)

## Context

The map is only useful if things stay where people learned them. Force-directed graphs reshuffle on every change. The MVP target: after 100 recorded commits, untouched files move less than 5% of the view width on average.

## Decision

- The map is a containment map. Every code node is a region inside its parent: workspace, group, repo, package, folder, file.
- **Top tiers** (groups, repos, packages) are ordered by the Fiedler vector of their dependency graph and laid out once as an ordered treemap. The rectangles are saved as anchors in `.braid/map.json`, keyed by manifest and package names. After that they change only when a node is added or removed, or when someone presses "tidy".
- **Inside a package**, folders and files go in path order in an ordered strip treemap, folders first. Area grows with the square root of the line count, with a minimum. A region resizes only when its weight changes by more than 10%.
- Circle packing and Voronoi treemaps get built only if this layout fails the test.

## Consequences

- A new file lands between its alphabetical neighbours, and nothing else moves far.
- Areas drift from exact proportion over time. "Tidy" restores them, on purpose and only when asked.
