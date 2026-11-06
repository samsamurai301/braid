# Product

<!-- impeccable:product-schema 1 -->

The full plan is in `docs/plan/`; this is the short record design work reloads.

## Platform

web

## Stack

Svelte 5 + TypeScript + Vite in `ui/`, served by the local daemon `braidd` and hosted by a Tauri 2 shell in `desktop/`. The map is drawn by Braid's own WebGL2 renderer (ADR-006).

## Users

The primary user is the agent conductor. A developer runs two or more AI agents (Claude Code, Codex) across two or more JS/TS repos at once, and needs to know where everything is and what is happening without opening a terminal to find out. Tech leads reviewing agent work, and open-source maintainers, come later.

## Product Purpose

One live map of a developer's repos, with their agents working on it, line-level AI provenance, and review as a picture before the diff. Success is a week of running several agents with Braid as the overview.

## Positioning

A stable containment map that people learn like a city, plus authorship captured when code is written (evidence grades A–U), all from one local daemon. Nothing leaves the machine.

## Operating Context

Braid opens beside the agents' own terminals and editors, often on a second screen. It's glanced at many times an hour ("what changed, where, what needs me") and studied when reviewing a change. The map is home; everything else is a panel beside it or a lens on top of it.

## Capabilities and Constraints

- This build: workspace map down to files, stable layout, Changes lens (lines changed in 24 hours), fly-to search, details of any node with recent commits; Claude Code and Codex sessions as markers on the map, the agents panel (inbox and fleet), line-level provenance sealed in git notes, the AI share lens and `braid blame`.
- Next build: change stories, the activity stream and the Agents lens, worktrees and the collision radar.
- Local only: binds 127.0.0.1, per-install token, no remote assets, bundled fonts.
- Braid holds no AI keys and never answers an agent's permission prompt.
- Unknown authorship stays unknown and is never counted as human.

## Brand Commitments

- The Braid design system is binding: `docs/design/tokens.json`, `docs/design/components.css` (`bd-` classes) and the rules in `docs/plan/04-design.md`. That means paper and ink surfaces, the teal accent reserved for Braid's own marks, and authorship as colour plus pattern.
- Voice: plain and specific, with numbers. Sentence case. No hype words, emoji or exclamation marks. Braid speaks as Braid, never "I" or "we".
- Density: the map gets the screen. Chrome stays compact, and copy is cut to the point.

## Evidence on Hand

No users, testimonials or metrics yet. Real workspaces for testing are the user's own repos and the public corpus in `crates/braid-map/tests/corpus/`.

## Product Principles

- The map is home, and it never moves under you.
- Say what happened and where, in numbers.
- Unknown is shown, not hidden.
- Everything is reachable from the keyboard and the command palette.

## Accessibility & Inclusion

WCAG 2.1 AA contrast in both themes. Every action works by keyboard. Regions and markers have accessible names. Colour is never the only signal. Reduced motion is respected.
