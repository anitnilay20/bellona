# Agent-led Bellona: the plan

Bellona becomes **an MCP server plus a UI**. Agents make every decision. Bellona's code
starts and stops agents, delivers their messages, keeps the record, and draws it.

Names below use the recommended set (Captain · Mates · Bots). In the code the roles stay
`orchestrator` / `coordinator` / `worker`, and the names shown are the project's
`RoleNames`, which can already be changed per project.

---

## 1. Who does what

| Role | Shown as | Runs | Does | Never does |
|---|---|---|---|---|
| Orchestrator | **Captain** | Always on this computer, one per project, long-lived | Talks with you, decides what a message means, hands work to Mates, creates and removes Mates, writes roll-ups to the feed, sends questions to you | The work itself. It can do anything, but its skill tells it to delegate and stay free |
| Coordinator | **Mate** | Always on this computer, long-lived | Plans its share, starts, messages, stops and removes its Bots at will, picks machines, summarises its Bots for the feed, answers its Bots' questions or passes them up | Code changes itself |
| Worker | **Bot** | On this computer or an SSH machine, in its own worktree | The actual work: plans, code, tests, PRs. Reports what is going on and hands results to its Mate | Talk to you or to the Captain directly |

## 2. What stays in Bellona's code (and nothing else)

1. **MCP server.** One server. Each agent gets a token that says its role and id, and the
   server offers only that role's tools (section 4).
2. **Launcher.** Starts and stops agent processes, creates and deletes worktrees, opens SSH
   sessions. It acts when an agent calls a tool. It never decides on its own.
3. **Message bus.** When a Bot reports, the message is delivered into its Mate's session.
   When a Mate posts, it goes to the Captain. This is plumbing, not routing.
4. **Record.** Feed posts, board state, needs, lessons, per project, in `.bellona/`.
5. **UI.** Draws the record: Chat, Feed, Board, Inbox (Needs you), worker chats.
6. **Safety floor** (the one exception to "code enforces nothing", see section 9).

**Deleted:** `talk::is_question`, `is_setup`, `is_discovery`, `split_setup`,
`places_workers`, `coordinators::parse_request`, the old dispatch path (`Runtime::dispatch`,
keyword routing, the routing agent, "which coordinator?" and "check my pick" Inbox items,
the auto-route timer and its setting), the setup handoff
(`app/orchestrator/handoff.rs`), the "Merge now" need (`pr_need`), and board stages guessed
from events.

## 3. Skills: yes, this is possible

Each role gets a built-in skill, shipped the same way as today's `browser` and
`coordinators` skills (`bellona-core/skills/<name>/SKILL.md`):

- `bellona-captain`: delegate, stay free, how to read a message (question, task, several
  tasks, setup first), which Mate to use or when to create one, roll-ups, when to ask you.
- `bellona-mate`: split work, pick machines, manage Bots, summarise and edit its last post,
  status values, cleanup when a job is done, escalate or answer questions, SSH readiness.
- `bellona-bot`: report progress, hand in results, ask when stuck, sign-in rules, git
  credentials (fall back to the host CLI such as `gh`), never sign in by itself.

How they reach the agent:
- Agents that load skill files (Claude Code, Codex) get them installed where they look.
- Any other agent gets the same text in its first prompt. So it works with every provider.

**What does not belong in a skill file:**
- **Settings.** They change, so they stay live data. The agent reads them through a
  `get_settings` tool that shows only what its role may see (section 5). The skill says
  "read your settings and follow them".
- **Lessons.** When you answer a question, the parent writes a lesson
  (`.bellona/lessons/<role>.md`) through a `remember` tool. The skill tells the agent to
  read its lessons first. You can see and delete lessons in the UI.
- **Transport.** A skill can't wake another agent. Bellona's bus does that.

## 4. MCP tools per role

Tool names use Bellona's own ids (`captain`, `mate`, `bot`; the old `orchestrator`,
`coordinator`, `worker` names still work as aliases), whatever the project calls the roles. Who is calling comes from the connection (the bridge's `--scope`), never from the
agent's arguments. Every role also keeps today's IDE, terminal and browser tools where it
needs them.

**Captain (orchestrator), all power:**
- Reads: `list_needs`, `quest_status`, `mate_brief`, `list_mates`, `list_environments`, `read_feed`, `get_settings`. *(phase 1: done)*
- `create_mate`, `add_environment`, `post_feed` (roll-ups), `remember`. *(phase 1: done)*
- `start_task(text, mate, machine?)`, `ask_user(question, options, recommended, context)`. *(phase 2: done)*
- `message_mate`, `remove_mate` (the user confirms), `change_setting` (a change that widens what agents may do waits for the user's yes); `start_task(…, quest?)` joins a task another Mate has. *(phase 8: done)*

**Mate (coordinator), full control of its Bots:**
- The reads above, `post_feed` (may replace its last post), `remember`. *(phase 1: done)*
- `start_bot(task, quest?, machine?, agent?)`, `message_bot`, `stop_bot`, `merge_bot`, `remove_bot(delete_worktree)` (the older `*_worker` names still work). *(phase 3: done)*
- `ask_user`, for now: the answer comes back to the Mate in its chat. *(phase 3: done; becomes `ask_up` in phase 5)*
- `check_machine(machine, agent)`: is a machine ready for Bots. *(phase 6: done)*
- `ask_up(question, options, recommended, context)`, `answer_bot`. *(phase 5: done)*

**Bot (worker):**
- `get_settings`: only its own task's rules. *(phase 1: done)*
- `bellona_heartbeat` (raw progress), `bellona_submit_evidence`, `bellona_ask_decision` (to its Mate from phase 5), `bellona_request_lease`, `bellona_request_dependency`. *(today)*

## 5. Settings each role can see

Secrets and the account email are never sent through MCP. Agents see only names and types.

| Settings | Captain | Mate | Bot |
|---|---|---|---|
| Agents and accounts (which agent, fallback, window limit) | read + change | read | — |
| Machines / SSH environments | read + change | read, use | its own machine |
| Project rules, autonomy, budgets, limits, max parallel workers | read + change | read (its own) | rules for its task |
| Mate guards (folders, paths, routing rules) | read + change | read (its own) | read (its own) |
| Cleanup (archive worktree, delete branch) | read | read, follow | — |
| Auto-answer stale questions after N minutes | read, follow | read | — |
| Skills and MCP servers enabled | read | read | given at launch |
| Appearance, fonts, theme | — | — | — |

## 6. Feed and board

**The path:**
1. A Bot calls `report` at each meaningful step, when it gets stuck, and when it's done.
   Agents can't keep a real 30-second timer, so the rule is event-based, with a floor: if a
   Bot has been quiet for about **2 minutes** while working, Bellona sends its Mate a short
   digest of the Bot's raw activity (plumbing, not a decision).
2. The Mate collects what arrives for up to about **60 seconds**, then writes one
   readable post per task. Example: 3 Bots on one task become one post. When it learns
   more, it **edits its last post** (`replaces`) instead of adding another.
3. The Captain gets the Mates' posts. When a task uses more than one Mate, it writes a
   roll-up that covers them. *(phase 8: Bellona gathers those Mates' posts per project and
   gives the Captain one roll-up turn about once a minute, one at a time; the roll-up
   leads the task's board card.)*
4. The feed shows the newest post per task. Older versions can be opened. A task no quest
   stands for gets a card of its own on the board, in its status's column, that opens its
   thread in the Live feed. *(phase 8)*

**Every post carries a status.** The board is built from the latest status of each task:
`planning`, `building`, `review`, `pr_open`, `ci`, `done`, `closed`, plus `blocked` or
`needs_you`. No code guesses the stage.

**Keeping the Captain free:** the Captain handles your messages first. Mate posts queue
up, and it rolls them up between your messages. Recommended: a Mate's post goes straight to
the feed, and the Captain only adds a roll-up when a task spans several Mates. This keeps
the Captain from becoming a bottleneck (decision B below).

## 7. Needs you (questions)

The same path as the feed, so every question arrives with its context:
1. A Bot calls `ask_up`. Its Mate answers if it can, from its settings and lessons.
2. If it can't, the Mate passes it to the Captain, with its own summary added.
3. If the Captain can't answer, it calls `ask_user`, which puts the question in the Inbox
   with the whole chain: who asked, what they were doing, what was tried, a recommendation.
4. Your answer goes back down the same chain. The entity that passed it up calls
   `remember`, so it can answer the same kind of question by itself next time.

**SSH example:** a Bot on a new machine can't clone. Its Mate runs `check_machine`, tries
the fixes its skill lists (for example the `gh` credential helper), then asks you. After you
answer, it writes the lesson. The next machine like it is set up without asking.

## 8. When a Bot is done (no more "Merge now")

The Mate decides, following the cleanup settings:
- If the settings say clean up: it removes the Bot (chat and worktree) and posts that it did.
- Otherwise it asks: "sso-login is done (PR #12 open). Remove its worker and worktree?"
  On yes: delete the chat and the worktree. On no: keep it.

Merging a PR is the Mate's call under the project rules, or a question to you when a rule
says ask. It is no longer a fixed step after every task.

## 9. The safety floor (the only code-enforced rules)

Recommended to keep in code, because an agent getting them wrong can't be undone:
- Never show or store secrets or the account email.
- Never sign in by itself: sign-in pages go to you.
- The sandbox and file guards (seatbelt) stay on where you turned them on.
- A spend cap: when it is reached, Bellona pauses agents rather than asking them to stop.
- Mates and the Captain run on this computer. This holds because Bellona is what launches
  them.

Everything else (autonomy, limits, routing rules, cleanup, merge rules) is something the
agent reads and follows.

## 10. Names

`RoleNames` can already be changed per project. These would be presets:

| Set | Orchestrator | Coordinator | Worker |
|---|---|---|---|
| **Ship (recommended)** | Captain | Mates | Bots |
| Chess | King | Knights | Pawns |
| Kitchen | Head Chef | Sous-chefs | Cooks |
| Hive | Queen | Scouts | Bees |
| Space | Mothership | Pilots | Drones |

## 11. Build order

1. **Foundation (done 2026-12-24):** role scopes on the MCP server (`--scope
   orchestrator|coordinator`), `get_settings` per role, the record (feed posts with status
   and `replaces` in `.bellona/feed.jsonl`, lessons in `.bellona/lessons/<role>.md`), the
   three skills (`bellona-captain`, `bellona-mate`, `bellona-bot`), the name presets.
2. **Captain (done 2026-12-24):** every message to the orchestrator runs the project's
   agent once as the Captain (its skill, the turn's facts, the Captain tools, a 10-minute
   limit). It starts work with `start_task` and asks with `ask_user`; the Inbox answer
   comes back to it as a new turn. The setup handoff code (`split_setup`, waiting work in
   `handoffs.json`) is gone. (Phase 5 keeps its open questions across a restart; phase 3
   gave the coordinator chat its own Mate turns.)
3. **Mates control Bots (done 2026-12-24):** each Mate runs as the project's agent with the
   Mate tools (`start_bot`, `message_bot`, `stop_bot`, `merge_bot`, `remove_bot`,
   `ask_user`). It gets a turn on every message in its chat (no more question-or-task
   guess), on each task the Captain's `start_task` hands it (a quest is opened for it
   first), and when one of its Bots finishes, when it decides to merge, clean up or ask.
   "Merge now" is gone: merging is the Mate's `merge_bot` under the merge rules. With no
   agent to run the Mate, one Bot starts on the whole task. (Phase 5 sends a Bot that
   fails to its Mate; phase 4 brings Mates' work to the Captain through the feed.)
4. **Feed (done 2026-12-24):** Bots' reports are gathered per Mate and handed to it every
   two minutes in one turn (with Bots quiet for 10 minutes noted once per quiet stretch;
   one such turn per Mate at a time). The Mate posts one card per task with `post_feed`,
   replacing its last one; the post shows in the Command Center at once. Live feed shows
   one card per task with every version; the board's column follows each task's latest
   status (`blocked` and `needs_you` mark the card instead of moving it). The Captain's
   turn facts carry the latest post per task, and each Mate sees its own posts with their
   ids. (Phase 8 added board cards for posts no quest stands for, and roll-up turns.)
5. **Needs you (done 2026-12-24):** a Bot's question (`bellona_ask_decision`) goes to its
   Mate first, as a turn; the Inbox item waits "with" the Mate (Delegated) and the user can
   still answer it. The Mate answers with `answer_bot`, passes it up with `ask_up`, or asks
   the user. The Captain answers a Mate with `answer_mate`, or asks the user with
   `ask_user` passing the Mate's question id, and the answer comes back to it to pass down.
   Every answer message asks for a lesson (`remember`). A Bot that stops on an error goes
   to its Mate the same way. Open questions (the Captain's and Mates' Inbox items, and
   Mates' questions to the Captain) are kept in `.bellona/questions.json` across a
   restart. (Phase 9 hands them back to the agents after a restart.)
6. **SSH readiness (done 2026-12-24):** `check_machine` (Captain and Mates) connects over
   SSH and reports, item by item, what Bots need on that machine: the connection, git, the
   agent installed and signed in (it reads only whether it is signed in, never the
   account), access to the git host, and the project's clone. Each missing item says what
   fixes it; this computer is always ready. The Mate skill says to check before the first
   Bot on a machine and after one fails there, to put fixes a Bot can make into its task,
   and to `ask_up` for keys, installs and sign-ins. Still to do: nothing runs it on its own
   (the Mate decides), and it was tested with a fake SSH, not a real machine.
7. **Cleanup (done 2026-12-24):** the old dispatch path is gone: `Runtime::dispatch` and
   `dispatch_with`, keyword routing into a coordinator, the routing agent and its
   read-only tool scope, the "which coordinator takes this?" and "is this the right
   coordinator?" Inbox items with their reload code, the auto-route timer and its "Pick a
   coordinator for me after" setting, and the unused helpers behind them (`routing_brief`,
   `routing_pick`, `parse_request`, `draft_for_folder`, `make_unique`, `is_question`,
   `is_setup`, `is_discovery`, the old orchestrator `briefing`). Tests that only checked
   that routing went; tests of what still runs moved to the Mate path (`dispatch_to`,
   `start_bot`). The unused `git2` dependency went too. The full flow ran through the
   harness: message → Captain `start_task` → Mate `start_bot`, `post_feed`, `ask_up` →
   Captain `ask_user` → answer (kept across a restart) → `answer_mate` → Mate `remember`;
   Bot ends → Mate review post and "remove it?" → `remove_bot`; `check_machine`. The run
   found that Bots without a name of their own were numbered by their random task id, so
   after a restart a newer Bot could take an older one's name (and `remove_bot` could hit
   the wrong one); they're now numbered oldest first (phase 9 saves each name once
   given).

8. **Captain's crew and roll-ups (done 2026-12-24):** three Captain tools. `message_mate`
   gives a Mate a turn on the Captain's words. `remove_mate` asks the user in the Inbox,
   then stops the Mate's running Bots (worktrees and branches stay) and takes it out of
   `.bellona/project.json`, so it doesn't come back on reload; the setup Mate can't be
   removed. `change_setting` changes one project setting (`approval`, `mate_approval`,
   `bot_approval`, `max_parallel_workers`, `daily_budget_usd`, `on_window_limit`) or Mate
   setting (`folders`, `exclude`, `protected`, `keywords`, `agent`, `autonomy`,
   `budget_usd`, `max_workers`, `ask_before_merge`, `brief`, `environment`); a change that
   lets agents do more without asking (more approval, a higher or no cap, more Bots,
   fewer protected or excluded paths, more folders, merging without asking) waits for the
   user's yes, the rest apply at once. Cleanup and auto-answer stay read-only for the
   Captain (section 5). Work that spans several Mates is one quest: `start_task` with
   `quest` adds a Mate's share to a task another Mate has (the quest shows every Mate,
   also after a restart, and the Mates already on it hear who joined). Mates' posts about
   such tasks are gathered per project and handed to the Captain in a "(Roll-up)" turn
   about once a minute, one at a time; the Captain's latest post about a task leads its
   board card. Feed tasks no quest stands for get cards of their own on the board. A
   quest update from the engine that arrived after Bellona's used to drop the quest's
   Mates and history; quest updates now keep them. The Command Center's ten-second
   reload used to drop what only the running app knows (items waiting on the user for
   the Captain's changes, machines to add and held tasks, the Captain's picks, tasks
   handed to Mates), so answering such an item said it wasn't waiting any more; the
   reload now keeps them. A roll-up waits while any Captain turn in the project runs, so
   the Captain answers the user first. The Captain's changes waiting for the user, and
   machines an agent asked to add, are kept in `.bellona/questions.json` with the other
   open questions, so a restart doesn't lose them; a waiting setting is worked out again
   against the settings of the moment when the user says yes, so edits made meanwhile
   stay.

9. **After a restart (done 2026-12-24):** about five seconds after start-up, what waited
   with an agent goes back to it. A Bot's open question, and a Bot that stopped on an
   error, go back to its Mate (the Inbox item waits with it again, and the Mate hears it
   is still open from before the restart). The questions Mates passed up that the
   Captain hadn't answered go back to the Captain in one turn; one it had already put in
   the user's Inbox stays there and isn't asked again. With no agent to run the Mate,
   the item stays with the user; with none to run the Captain, the Mates' questions go
   to the user's Inbox. Each Bot's name is saved in the project's database the first
   time it's given, so removing an older Bot no longer renumbers newer ones with the
   same task. Discovery no longer picks a Mate for what it found by keywords: when the
   user starts those tasks, the Captain decides who takes each, and the keyword and path
   router behind the old suggestion (`coordinators::route` and its helpers) is gone.

## 12. Decisions (agreed 2026-12-24)

- **A. Names:** Ship: Captain · Mates · Bots, the default and Bellona's internal ids. The
  other sets (Favorites, Mythic, Roman, Feudal, Tactical) are presets in onboarding and
  project settings, or the user types their own. Projects that saved the old defaults
  (Orchestrator, Coordinator, Worker) read as Captain, Mate, Bot.
- **B. Feed path:** a Mate's post goes straight to the feed; the Captain adds roll-ups when
  a task spans several Mates.
- **C. Safety floor:** the five rules in section 9 stay in code.
