# Toolkit suggestions, 2026-12

New pieces merged in markdown-shared-rs (main 79e7fb9): `propgrid` (#135), `controls::number::NumberField` (#136), `datepicker` (#137), the `taskbar` count badge and `mdshared_ui::Image` (#134). `combo` (#139) is not merged yet and is left out. Read `docs/features/*.md` and the CATALOGUE row in the toolkit before adopting. Each item below needs a toolkit pin at or after 79e7fb9.

> Barbican is mid-adoption of the toolkit and already plans to take these pieces; this list only pins down where.

| Where | Piece | What it replaces or fills | Effort |
|---|---|---|---|
| `src/ui/desk.rs:199-200` | `taskbar::Overlay::set_count` (or `taskbar::count_badge`) | The unread overlay is rendered from `icon::overlay_svg` and set through `platform::win::set_overlay`; the toolkit piece was made for this (U5) and handles COM, `9+` and the palette. Keep setting it again on `TaskbarButtonCreated` (`src/ui/window.rs:2296`). | S |
| `src/ui/desk.rs:9`, `Cargo.toml:48-49` | `mdshared_ui::Image` | `mdshared-text` is a dependency only for the tray picture type; with the re-export the dependency can go (`src/ui/shot.rs:2` names it only in a comment). | S |
| Vacation period (`src/vacation.rs`, dates in `VacationResponse`) and the event editor (`src/cal_editor.rs:10`, `parse_local`) | `datepicker` (with its time field for events) | The UI has no date input yet; when these screens are ported, use the picker instead of typed dates. | M |
