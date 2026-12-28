---
name: plan
description: Plan a piece of work before changing code. The Captain creates or reuses a read-only `plan` Mate (coordinator) with no folders and `protected: ["**"]`, hands it the request with `start_task`, and the `plan` Mate starts a Bot (worker) to inspect the repo and draft a structured plan. The `plan` Mate hands the full plan back with `submit_plan`, and the Captain shows it to the user with `propose_plan`, waiting for Go.
---

# Planning in Bellona

Use this workflow whenever the user explicitly asks for a plan before starting work
("make a plan", "plan this first", "design this before coding", "propose a plan").
For normal work requests, keep starting work directly with `start_task`.

## Roles (use the project's configured role words with the user)

Read `get_settings` first to learn the words the project uses for Captain, Mate, and Bot.
In tool calls, always use `captain`, `mate`, and `bot`.

## 1. Captain: ensure the read-only `plan` Mate exists

1. Call `list_mates`. Look for a Mate named `plan` (id `plan`).
2. If it doesn't exist yet, create it with `create_mate`:
   - `name`: `"plan"`
   - `folders`: `[]` (no folders — Bellona guards it with `protected: ["**"]`, making it
     truly read-only across every agent provider)
   - `brief`: `"Planning only. Start a Bot to inspect the codebase and write a structured \
     plan (title, goal, summary, ordered steps, risks, open questions). Never modify \
     repository files or open PRs. Hand the complete plan back with submit_plan."`
3. Hand the planning request to `plan` with `start_task` (`mate: "plan"`, including the
   user's full goal and any constraints). Bellona creates a `drafting` plan and shows the
   `plan` Mate on the map while it drafts.
4. Do not start implementation tasks on other Mates yet.

## 2. `plan` Mate: start a read-only planning Bot

1. Start a Bot via `start_bot` with clear instructions to:
   - Read the relevant files in the repository without making any edits (Bellona's
     `protected: ["**"]` guard enforces this).
   - Check which Mates exist (`list_mates`) and which area each owns.
   - Hand in a structured plan containing:
     - `title`, `goal`, `summary`
     - Ordered `steps`: `{ id, title, scope, mate?, needs_new_mate?, reason?, effort?, depends_on? }`
     - `risks`
     - `open_questions`
   - Never modify files or open a PR; exit cleanly once the plan is handed in.
2. Post progress to the feed (`post_feed`, status `planning`).
3. When the Bot finishes, call `submit_plan` with the complete structured plan so nothing
   is truncated.

## 3. Captain: present the plan and wait for Go

- `submit_plan` persists the plan in Bellona and shows it in chat and on the map.
- If drafting directly (or refining after user edits), call `propose_plan` with the rich
  shape (`title`, `goal`, `summary`, `steps`, `risks`, `open_questions`). The legacy
  `{ tasks: [{ text, mate, reason }] }` form is also accepted.
- Write a short plain-text summary covering key assumptions or open questions.
- Wait for the user to press **Go**, reorder/remove steps, edit the plan, answer/escalate
  open questions, or **Discard**. Do **not** call `start_task` on implementation Mates
  until they press **Go**.
