# Non-Default Specialist Skill Library

Root `skills/` stores specialist guidance that should remain referenceable
but not be default-loaded as an active oasis7 skill entrypoint.

Use this surface for:

- professional method skills referenced by role cards
- retired or conditional specialist skills
- channel-specific playbooks and analysis guides
- upstream or long-form reference material that should not trigger by default

Default-loadable repo-owned skill entrypoints live under `.agents/skills/`.
Promoting material from `skills/` back into the default surface requires a
source-of-truth-first workflow change, README/role-card sync, and
`./scripts/lint-skills.sh`.

Current library entries:

- `agent-browser`: browser automation reference for Web/viewer evidence.
- `content-creation`: LiveOps, community, channel, release, and campaign copy.
- `epic-story-orchestrator-zh`: Chinese long-form story and lore-bible workflow.
- `game-architect`: game architecture planning and technical design.
- `game-interaction-design`: player-facing flow, feedback, input, and UX review.
- `game-visual-design`: player-visible screen hierarchy, readability, and
  screenshot review.
- `humanizer-zh`: Chinese text naturalization and AI-pattern reduction.
- [`oasis7-command-center`](oasis7-command-center/SKILL.md): project goals,
  current rules and decisions, Git/PR/CI delivery facts, and original
  development-session links (with optional Codex URI support) for the dashboard.
- [`oasis7-play`](oasis7-play/SKILL.md): formal player/runtime gameplay entry,
  capability discovery, and self-playtest reference for oasis7 worlds.
- `prd`: Product Requirements Document generation and improvement.
- `xiaohongshu-note-analyzer`: XiaoHongShu / RedNote note analysis reference
  for explicit LiveOps or readme-governance opt-in work.

本仓库不提供图像生成技能或脚本。
