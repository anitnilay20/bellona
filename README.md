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

## Skills in local chat

Create `~/.bellona/skills/review/SKILL.md` to make `/review` available across projects.
If you use `BELLONA_CONFIG_DIR` or portable mode, put the `skills` folder in that
configuration directory instead. Start a new chat to pick up changes.

When names overlap, Bellona checks the agent's configured skill folders first,
then the project's `.bellona/skills`, then the shared folder. SSH and cloud chats
skip automatic discovery of both local registries.

## Rovo in project chat and onboarding

With a signed-in Rovo CLI that supports `rovo acp`, add a **Local CLI** agent in Agent Onboarding. Set the binary to `rovo` (or its absolute path) and the arguments to `acp`. Save it, include it in the project's available agents, and select it in chat. Bellona starts one ACP session for the conversation.

If Bellona detects Rovo, select **Rovo** in Agent Onboarding to fill in the installed path and the `acp` argument. Save the agent, then select it from the **Scan Project** menu in Project Onboarding. The scan runs `rovo run` in the project folder with the scan prompt and repository snapshot. It uses the configured executable and the desktop environment. Chat arguments and templates apply separately.

Check Agent Output for errors. If Rovo fails, times out after five minutes, or returns invalid domains, Bellona shows the manifest scan results. You can enter routing rules manually and upload SVG icons. Rovo doesn't generate routing suggestions or restyle icons.
