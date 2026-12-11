# Bellona Roadmap

> Future milestones and architectural ideas to revisit once the working alpha is complete (to be migrated to GitHub Issues at alpha).

## Post-Alpha / Future Enhancements

### 1. Multi-Project Root Orchestrator
- **Goal:** Allow a single Root Orchestrator to control and coordinate **multiple repositories / projects** simultaneously from one unified 2.5D command canvas.
- **Capabilities:**
  - Cross-repo dependency contracts (`DependencyRequest` / `ContractProposal`) between services living in separate Git repositories (e.g., backend API repo + frontend app repo + shared SDK repo).
  - Per-project Coordinators and isolated CoW worktrees under each project's `.bellona/` directory, rolled up to one shared Orchestrator view.
  - Project-level provider routing rules, custom unit naming/avatars, and unified token/cost ledger across all linked projects.

### 2. Custom SVG Avatar Stylization Pipeline
- Allow users to upload custom `.svg` icons for Orchestrator, Coordinator, and Worker units during Project Onboarding.
- Route the uploaded SVG through the user's connected initial LLM to normalize stroke weights, isometric 2.5D perspective framing, and Bellona's accent/glow palette.

### 3. Open Provider Customization (Open Design)
- Replace fixed provider presets/API-key boxes with an open, fully customizable provider configuration:
  - Custom base URLs, OpenAI-compatible/Anthropic-compatible endpoints, and local model runners.
  - Custom CLI binaries, flags, and environment/auth hooks per provider.
  - Live connection probing and model discovery for any user-defined provider.

