# ADR-003: Containment map with anchored top tiers and ordered strip treemaps

Status: Accepted · 5 Nov 2026, on the stability test below

## Context

The map is only useful if things stay where people learned them. Force-directed graphs reshuffle on every change. The MVP target: after 100 recorded commits, untouched files move less than 5% of the view width on average.

## Decision

- The map is a containment map. Every code node is a region inside its parent: workspace, group, repo, package, folder, file.
- **Top tiers** (groups and repos) are ordered by the Fiedler vector of their dependency graph and laid out once as an ordered treemap. The rectangles are saved as anchors in `.braid/map.json`, keyed by manifest and package names. After that they change only when a node is added or removed, or when someone presses "tidy".
- **Inside a repo**, folders, packages and files go in path order in an ordered strip treemap, folders first. Area grows with the square root of the line count, with a minimum. A region resizes only when its weight changes by more than 10%.
- Four changes from the published strip treemap keep tiny siblings readable next to huge ones (a monorepo's `.github` beside `apps`):
  - a row grows only while its *worst* aspect ratio improves, not its mean;
  - every sibling gets at least a third of an even share of its parent's area;
  - a run of narrow items in a row stacks into one column, still in order;
  - a poor last row folds into the row above.
- Circle packing and Voronoi treemaps get built only if this layout fails the test.

## Consequences

- A new file lands between its alphabetical neighbours, and nothing else moves far.
- Areas drift from exact proportion over time. "Tidy" restores them, on purpose and only when asked.
- Packages aren't anchored on their own. They sit in path order inside their folder (for example `packages/*`), which keeps containment intact and measured just as stable.

## Result

`crates/braid-map/tests/stability.rs` replays 100 first-parent commits of three public MIT-licensed repos, recorded in `tests/corpus/`. For each commit it measures how far the centre of every file the commit didn't touch moved, as a share of the view width. It also measures shape: the share of regions longer than 8:1 ("slivers"). It runs in CI and fails if the average movement reaches 5% or slivers reach 1%.

| Repo | Files | Mean movement | Worst single commit | Slivers | Median aspect |
| --- | --- | --- | --- | --- | --- |
| hono | 488 | 0.38% | 18.8% | 0.0% | 1.57 |
| excalidraw | 1,257 | 0.16% | 3.3% | 0.2% | 1.44 |
| vite | 2,861 | 0.04% | 2.0% | 0.3% | 1.52 |

The averages are 13 to 130 times under the target, so circle packing and Voronoi treemaps weren't built. The worst commit is a large restructure. That's where a big move is expected, and the 10% weight hysteresis keeps it to one event, not a slow drift.

The first render of a real monorepo showed slivers that movement alone doesn't catch: dot-folders 0.7 units wide beside a 1,480-unit `apps`. The paper's mean-aspect rule and plain proportional areas gave 4.0–4.9% slivers. The worst-aspect rule and the floor cut that to 2.4–3.4%. Stacking narrow runs and folding the last row cut it to 0.0–0.3%, with movement unchanged. A stronger floor (half an even share) moved even less, but gave hono more slivers and distorted areas more.
