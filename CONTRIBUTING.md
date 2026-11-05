# Contributing to Braid

Braid is early and built in the open. Issues and small pull requests are welcome.

## Before you open a pull request

- **Sign off every commit** (`git commit -s`). By signing off you accept the [Developer Certificate of Origin](https://developercertificate.org/). CI rejects commits that aren't signed off.
- **Make one change per commit**, and say why in the message.
- **Keep to the scope.** Features follow the release column in `docs/plan/02-product.md`. For anything outside the current milestone, open an issue first.
- **Changing the architecture?** Add a new ADR in `docs/adr/`. Don't edit an old one.

## Checks

Rust:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

UI:

```bash
pnpm --dir ui install
pnpm --dir ui check
pnpm --dir ui test
pnpm --dir ui build
```

## Rules that CI enforces

- No `unwrap` outside tests.
- Licences: crates are `MIT OR Apache-2.0`; the apps are Apache-2.0. No copyleft dependencies, and EPL or MPL ones only unmodified. Never add `tldraw` or any `@cosmograph/*` package.
- UI colours, type, spacing, radii and shadows come only from `docs/design/tokens.json`. Every view works in light and dark and from the keyboard.
- The daemon binds 127.0.0.1 only and makes no network calls the user didn't configure.

## Licence

Unless you say otherwise, your contribution is licensed under the licence of the part it goes into: `MIT OR Apache-2.0` for crates, Apache-2.0 for the apps.
