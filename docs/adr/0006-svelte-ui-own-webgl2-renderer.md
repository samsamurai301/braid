# ADR-006: Svelte 5 UI with a small WebGL2 map renderer

Status: Accepted · 5 Nov 2026. This changes the Phase 3 plan, which named deck.gl.

## Context

The UI runs in four webview hosts, and the first download must stay under 500 KB gzipped. The map has to hold 60 fps with up to about 20,000 tiles drawn. Phase 3 proposed deck.gl on WebGL2. deck.gl and luma.gl come to about 350 KB gzipped; with the bundled fonts that is already over budget. The map draws only nested rectangles, labels and a few markers, so deck.gl's generality buys little.

## Decision

- The UI is Svelte 5 with TypeScript and Vite.
- The map uses Braid's own renderer: one WebGL2 instanced-quad shader for every region. The authorship patterns (solid, hatched, dotted, hollow), the lens fills, selection rings and outlines are all computed in the shader.
- Label plates are drawn on a Canvas2D overlay, culled by available space.
- Picking walks the containment tree; no GPU picking pass is needed.
- WebGPU stays a later upgrade, because Linux webviews lack it.

## Consequences

- The renderer is a few hundred lines of code Braid owns and has to test.
- Arcs between regions (imports, blast radius) need a second, small instanced layer when they arrive in v1.
- If the renderer ever needs much more than rectangles, revisit deck.gl in a new ADR.
