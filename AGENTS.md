# Developing Philoop

Read [PHILOSOPHY.md](PHILOSOPHY.md) and apply all five principles.

## Development

- Do not create or modify Markdown files unless the user explicitly requests it.
- Prefer architecture, types, tests and lint rules over written instructions.
- Implement each musical operation once in the shared editor.
- Write regression tests for new behavior. Keep `philoop-agent`’s `describe` response current.

## Worktrees

- Run builds and tests through `tools/run.sh` or `.\tools\run.ps1`.
- Launch desktop windows through `tools/dev-window.sh` or `.\tools\dev-window.ps1`.
- Stop runs by task, never by process name. Ask before closing a musician’s window.
- Run the [repository checks](.github/workflows/rust.yml) before completing changes.
