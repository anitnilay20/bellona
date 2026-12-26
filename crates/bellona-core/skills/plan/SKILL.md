---
name: plan
description: Plan a piece of work before changing code. The Captain ensures a dedicated `plan` Mate (coordinator) exists, hands it the planning request with `start_task`, and the `plan` Mate starts a Bot (worker) to inspect the repo and produce a structured plan. The plan is then shown on the map and in chat with `propose_plan`, waiting for the user to press Go.
---

# Planning in Bellona

Use this workflow whenever the user explicitly asks for a plan before starting work
("make a plan", "plan this first", "design this before coding", "propose a plan").
For normal work requests, keep starting work directly with `start_task`.

## Roles (use the project's configured role words with the user)

Read `get_settings` first to learn the words the project uses for Captain, Mate, and Bot.
In tool calls, always use `captain`, `mate`, and `bot`.

## 1. Captain: ensure a `plan` Mate exists

1. Call `list_mates`. Look for a Mate named `plan` (id `plan`).
2. If it doesn't exist yet, create it with `create_mate`:
   - `name`: `"plan"`
   - `folders`: `[]` (or the narrowest read-only scope needed — the planning Mate inspects
     code and never edits source files)
   - `brief`: `"Planning only. Inspect the codebase and break requested work into clear, \
     ordered tasks assigned to the Mate that owns each area. Never modify repository files \
     or open PRs. Always start a Bot to do the exploration and planning, then report the \
     structured plan back."`
3. Hand the planning request to `plan` with `start_task` (`mate: "plan"`, including the
   user's full goal and any constraints). Do not start implementation tasks on other Mates
   yet.
4. Tell the user briefly that the `plan` Mate is starting a Bot to draft the plan.

## 2. `plan` Mate: start a planning Bot

1. Start a Bot via `start_bot` with clear instructions to:
   - Read the relevant files in the repository without making any edits.
   - Check which Mates exist (`list_mates`) and which area each owns.
   - Return a concise, structured plan listing:
     - Ordered tasks (short title + concrete scope)
     - Which Mate owns each task (leave empty if a new Mate is needed)
     - Why that Mate owns it (one short phrase)
     - Key risks or open questions for the user
2. Post progress to the feed (`post_feed`, status `planning`).
3. When the Bot finishes, pass its structured plan back cleanly.

## 3. Present the plan and wait for Go

1. Call `propose_plan` with the ordered `tasks` array:
   - `text`: short, clear task title
   - `mate`: owning Mate id from `list_mates` (omit if unknown / needs a new Mate)
   - `reason`: brief reason why this Mate owns the part
2. Write a short plain-text summary covering any key assumptions or open questions.
3. Wait for the user to press **Go**, **Edit plan**, or **Discard** on the map or in the
   drawer's chat. Do **not** call `start_task` on implementation Mates until they press Go.
