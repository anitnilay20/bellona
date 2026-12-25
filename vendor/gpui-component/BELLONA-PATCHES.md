# Bellona patches to gpui-component 1.0.0

This is gpui-component 1.0.0 from crates.io (Apache-2.0, see LICENSE-APACHE),
used through `[patch.crates-io]` in the workspace `Cargo.toml`. The design
(HANDOFF-BELLONA2.md, section 2.3) sets sizes the library keeps internal, so
they are changed here. Every change is marked with a `// Bellona:` comment.

| File | Change |
|---|---|
| `src/switch.rs` | Small and medium switches are 30 x 18 with a 14 px thumb. |
| `src/sizing.rs` | Button labels are 13 px, small (`XSmall`) ones 12.5 px. |
| `src/styled.rs` | `popover_style` (menus, popovers) uses 14 px corners. |
| `src/menu/popup_menu.rs` | Menus pad 6 px; rows are 34 px tall, 10 px corners, 10 px side padding, 13 px text. |
| `src/button/button.rs` | A pressed button draws at 0.96 (`bellona_press`): its edges move in, the margin takes up the room and the padding gives it back. |
| `src/menu/menu_item.rs`, `src/menu/popup_menu.rs` | A pressed menu row draws at 0.96 the same way (`press_style`). |
| `src/menu/popup_menu.rs` | A menu opens from 0.94 (160 ms, ease-out): its rows pull the far edges in by the missing 6 %, so the surface grows to fit while they fade in (`bellona-menu-open`). |

To move to a newer gpui-component, copy the new release here and reapply the
rows above (search for `Bellona:`), or drop the patch if the library gains
settings for these.
