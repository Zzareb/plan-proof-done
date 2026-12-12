# Changelog

## 0.1.0

First release.

- `ppd`: one binary that is the TUI, the CLI, a stdio MCP server and the Claude Code hook handler.
- Plans of steps, each with a "done when" and a proof: a check command, any command with output files, a file, a commit, or the person's approval. Notes never count.
- Step 0: Claude writes what proves each step, and the person validates it before any step can be done.
- The TUI lists plans, steps and proofs, and shows proof files with syntax highlighting (code, JSON, CSV, YAML, TOML, Markdown, logs, diffs), images in the terminal, and search with `/`, `n` and `N`.
- Enforcement: the Stop hook keeps Claude working while steps are open, the guard hook denies edits to `.ppd/` and person-only commands, and the MCP server only runs commands the person validated.
- Plans are signed with a local key, so a plan changed outside ppd shows a warning until the person runs `ppd trust`.
- Writes take a lock, so parallel agents do not lose each other's updates.
- `ppd verify` re-runs commands and checks that proven files and commits are still there and unchanged.
- Plans bind to the Claude sessions that work on them, so another session's Stop hook leaves them alone.
- `/ppd:resume [plan id]` links a new Claude session to an existing plan.
- Linux and macOS release binaries and `install.sh`.
