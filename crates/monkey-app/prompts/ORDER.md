# Prompt order

Built by `system_prompt` in `src/prompt.rs`. Later text wins where it conflicts with earlier text. The three scene files are the built-in text; this file is not injected.

1. Who the bot is, one line.
2. The kind scene: `root.md`, `project.md`, or `specialist.md`.
3. The bot's roster, read fresh from the store every turn: each visible bot's id, name, kind, charter and allowed scope. Absent when empty; specialists have no upward roster.
4. The bot's own `AGENTS.md` (`bots/<id>/AGENTS.md`). The person's rules for this bot. An empty file adds no section, so it cannot erase the scene.
5. Charter.
6. `rules.md`
7. `notes.md`
8. `crew.md`
9. Each project-root `AGENTS.md`, named with the path it came from.

Creating a bot writes an empty `AGENTS.md` only when the file is missing. A file that already has text is kept. `POST /bots/:id/agents` with `{"text": "..."}` is the explicit write and may replace that text, because the person asked to set it.
