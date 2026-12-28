---
name: coordinators
description: Create a Bellona Mate (a coordinator - an owner for one area of a project, with its own boundaries) when the user asks for one or when work belongs to an area no Mate owns. Use the create_mate tool; check what exists first with list_mates and mate_brief.
---

# Creating Mates (coordinators) in Bellona

A Mate (Bellona's word for a coordinator) owns one area of a project: the folders it may
change, and the rules its Bots (workers) follow there. Every task in Bellona goes to a Mate,
which runs Bots in their own worktrees. You create one with the `create_mate` tool of the
`bellona` MCP server (in Claude Code: `mcp__bellona__create_mate`).

## When to create one

- The user asks for one: "make a payments coordinator", "set up an owner for web/".
- A task belongs to a folder no coordinator owns. Bellona's orchestrator does this on its
  own for tasks sent from the Command Center; do it yourself when you plan work in chat.

Don't create one for a single small change inside an area that already has an owner, and
don't create two for the same folder. When unsure what exists, ask `mate_brief`
about the likely owner, or `list_needs` and `quest_status` for what is in flight.

## What to give it

- `name`: short and plain, after the area (`payments`, `web`, `search`).
- `folders`: globs relative to the project, such as `services/payments/**`. Keep them as
  narrow as the area really is. Look at the repository before guessing.
- Boundaries, only those the user set or the repository makes obvious:
  - `exclude`: folders inside its area it doesn't own (writing there asks the user).
  - `protected`: paths its workers may never change, such as migrations, generated code,
    secrets, lockfiles. Workers are refused, and the merge gate flags them again.
  - `autonomy`: the most its workers may do without asking (`read_only_plan`,
    `ask_on_write`, `scoped_auto_approve`, `full_access`). Leave it out to follow the
    project.
  - `budget_usd` (what its workers may spend a day, in USD), `max_workers`,
    `ask_before_merge`.
- `brief`: standing instructions every worker it starts gets, in the user's words.
- `keywords`: words that should route tasks to it (`stripe`, `refunds`).
- `agent`: only when the user names one; otherwise the project's routing picks it.

## After creating it

Tell the user its name, the folders it owns and the guards you set, and that they can change
them from its card on the Command Center map. Never widen a coordinator's folders or loosen
its guards without the user asking.
