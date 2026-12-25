# Vaultage — a fork of Arke

**Vaultage** is a modified version of [Arke](https://github.com/Koimsurai/Arke) (AGPL-3.0-only,
Copyright (C) 2026 Koimsurai; see `NOTICE` and `LICENSE`). This fork changes what the app is for:
instead of a file explorer, it is a **hard-drive catalogue** — the drive as a collection of things
worth looking at.

## What changed

The base is Arke 0.15.0 unchanged: the same crates, the same GPUI UI, the same file operations,
the same search. Everything below is added on top of it, and nothing of Arke's own behaviour was
removed.

### Showcase — Quick Look at full window

`Space` opens Quick Look as a card, as in Arke. **F** (or the button with the arrows-out mark in
the card's title bar) takes that card to the **whole window**: the list, the sidebar and the
title bar give way to a single stage, and the item sits in the middle of it as a plate.

- Photos, PDF pages, slide decks, documents, workbooks, archives, folders and text keep their
  own preview and are framed on a lit stage with a soft shadow — a photo isn't stretched to the
  window and a page isn't pinned to its edges.
- Everything else gets a **catalogue plate**: a large stand-in for the type's icon, the name,
  the type, and the facts — size, modified, created, format — laid out like a museum label.
- The arrows still walk the list and the plate follows; the footer shows the keys and the item's
  place in the list.
- `F` goes back to the card, `Esc` leaves the showcase for the card first and closes Quick Look
  on the second press. A video that is playing keeps `F` for its own fullscreen, as before.

Files: `crates/app/src/explorer/preview/showcase.rs` (new), plus the `showcase` flag threaded
through `explorer/preview.rs`, `preview/pane.rs`, `preview/quick_look.rs`, `explorer/view.rs`
and `explorer/selection.rs` (the `F` key and `Esc`).

## Building

The fork is Arke's workspace with the same toolchain (`rust-toolchain.toml`, Rust 1.100, MSVC):

```bash
cargo build --release -p arke-app     # the app
cargo run   -p arke-app               # run it
cargo nextest run --workspace         # tests
```

The build needs the MSVC build tools and rustup, as Arke does. On a machine without them the
source still type-checks up to the point the linker runs.

## Licence and attribution

AGPL-3.0-only, with Arke's additional terms kept: the copyright notice stays in the source and in
the app's About page, this version says it is modified, and it carries its own name and logo. See
`NOTICE`, `TRADEMARK.md` and `LICENSE`. Arke's name and logo are not used as the name or logo of
this fork.

## Rebrand

The build is now Vaultage-branded:

- Window title (`app_windows.rs`), the fallback title (`navigation.rs`) and the About page name
  (`settings_panel/about.rs`) say Vaultage; the About page also carries the AGPL fork notice.
- Windows resources (`arke.rc`): ProductName / FileDescription "Vaultage", InternalName
  "vaultage", OriginalFilename "vaultage.exe".
- App icon: `assets/brand/arke.ico`, `arke-32.png` and `arke-96.png` are now the Vaultage mark
  (a dark vault door with four coloured bars, the Constellation palette).
- The taskbar AppUserModelID is `Vaultage.Vaultage` (`platform/src/windows/app_id.rs`).
- Settings and data live under `%APPDATA%\Vaultage` and `%LOCALAPPDATA%\Vaultage`
  (`platform/src/paths.rs`), so an existing Arke profile is not touched.
- All UI strings in `crates/app/locales/*.yml` name Vaultage (the upstream Arke copyright and the
  NOTICE / TRADEMARK files are unchanged).

The executable is still built as `arke.exe` (the package and binary names are untouched, so
scripts and the installer keep working); copy it to `vaultage.exe` if you want the name to match.
