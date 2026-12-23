# Bellona Agent Instructions

## Rules for every UI crate (`bellona-ui`, `orchestrator-ui`, `chat-ui`, `ide-ui`, …)

Check these before finishing any UI change:

1. **Lists are `List` / `ListItem`.** Any list of things (dropdown and menu choices, filters, pickers, search results, rows in a panel) renders each entry as a `gpui_kit::component::list::ListItem`, and a dropdown is a `Popover` holding those rows. Never hand-build rows from `div`s or stacked `Button`s.
2. **Everything clickable shows it.** Every clickable element has a hover effect and `.cursor_pointer()`. `ListItem` and `Button` already have both; a clickable `div` needs `.hover(...)` and `.cursor_pointer()` (but never chain `.hover(...)` on a `ListItem`: it panics under `gpui-fast`).
3. **The selected choice is marked.** In a list of choices, the current one is `.selected(true)` (or carries a check), so you can see what's picked.

## `bellona-ui` Architecture & Conventions

1. **`mod.rs` + `ui.rs` Feature Split:**
   - Every UI module lives in its own folder under `crates/bellona-ui/src/<feature>/` (e.g. `app/`, `sidebar/`, `topbar/`, `theme/`).
   - `mod.rs` defines the struct, state, props/builders, and helpers.
   - `ui.rs` implements `Render` (for stateful `Entity<T>` views) or `RenderOnce` (for stateless `#[derive(IntoElement)]` components).
2. **Lift State Up, Pass Props Down:**
   - Shared navigation and app-level state belong on `App` (`crates/bellona-ui/src/app/mod.rs`).
   - Stateless shell pieces (`Sidebar`, `TopBar`, `components/*`) should be `#[derive(IntoElement)]` + `RenderOnce`, receiving `active`, data, and `on_*` callbacks as props—avoid duplicating state in child `Entity<T>`s.
3. **`gpui-kit` First & Theme Tokens:**
   - Use `gpui_kit::component::*` (`TitleBar`, `Button`, `Popover`, `Input`, `Textarea`, `TextView`, `Tooltip`, etc.) directly or wrap them in `crates/bellona-ui/src/components/`.
   - Always read colors from `cx.theme()` (`gpui_kit::component::ActiveTheme`) rather than custom color palettes.
   - Define themes as `gpui-kit` JSON files under `crates/bellona-ui/themes/` (`bellona-dark.json` is the default) and apply via `crate::theme::apply_theme`.
4. **Design Rules:**
   - Follow [DESIGN.md](DESIGN.md) for required tooltips on icon-only buttons, concentric squircle radii (`components::radius`), and zero mock data.
5. **Dropdowns, Popups & Interactive Items:**
   - For dropdowns and selection popups, use `gpui_kit::component::popover::Popover` with `gpui_kit::component::list::ListItem` rows (and `.overflow_y_scrollbar()` for scrollable lists).
   - Every clickable item must have hover feedback and `.cursor_pointer()` (`ListItem` includes built-in hover styling—do not chain `.hover(...)` on `ListItem`, which panics under `gpui-fast`).
