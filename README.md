# Bellona

Hierarchical multi-agent development platform (**Dictator → Commanders → Soldiers**) built with a headless Rust core (`bellona-core`) and a native GPUI desktop shell (`bellona-ui`).

## Workspace Structure

- `crates/bellona-core`: Durable SQLite (WAL) state machine, DuckDB analytics/query layer, `git2` isolated worktree orchestrator (`.bellona/worktrees/`), and strict hierarchical event routing.
- `crates/bellona-ui`: Native GPU-accelerated desktop interface built with GPUI and `gpui-kit`.

## Quick Start

```bash
# Check core engine
cargo check -p bellona-core

# Run desktop shell (once GPUI platform dependencies are installed)
cargo run -p bellona-ui
```
