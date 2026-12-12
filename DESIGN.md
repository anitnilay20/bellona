# Bellona UI Design Guidelines

These rules govern all UI work in `crates/bellona-ui`.

## 1. Tooltips on Every Icon Button (Required)
- **Every icon-only button MUST have a tooltip.**
- Use `components::IconButton::new(id, icon, tooltip)` for standard icon buttons (its constructor requires a tooltip), and `.tooltip(...)` on `components::RailButton` or any clickable icon element.
- Never ship an untooltipped icon button.

## 2. Theme Palette Tokens
- Never hardcode hex colors in views or components.
- Always read surface, border, text, and semantic signal colors from `components::colors::*()`, which delegates to `crate::theme::palette()`.
- New themes (e.g., Catppuccin, Material, Tokyo Night) should be added as `ThemeId` variants in `crates/bellona-ui/src/theme.rs`.

## 3. Apple Squircle Concentricity & Floating Islands
- Use concentric radii from `components::radius` (`ISLAND`, `PANEL`, `CARD`, `CONTROL`, `PILL`, `BADGE`).
- Floating overlays (such as the tactical minimap and zoom controls) should use soft elevation shadows instead of harsh outlines or redundant labels.

## 4. Zero Mock Data
- UI views must render live state from `CoreEngine`, `ProjectConfig`, and `StateStore`—or clean empty states until a project is onboarded and workers are dispatched.

## 5. `gpui-kit` First (Components & Dropdowns)
- Every UI widget (buttons, inputs, textareas, dropdowns/popovers, badges, spinners, separators, tooltips) MUST use a `gpui_kit::component::*` primitive directly or a shared wrapper in `crates/bellona-ui/src/components/` built on top of `gpui-kit`.
- Do not hand-roll raw `div()` buttons or inline `v_flex()` dropdown lists when `gpui_kit::component::{button::Button, popover::Popover, select::Select, ...}` exists.
