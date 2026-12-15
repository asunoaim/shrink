# shrink release notes

Every release, including a one-fix patch, must follow [the release notes style guide](docs/releases/STYLE.md). Read it and [0.4.0](docs/releases/0.4.0.md) before drafting.

Check the joke against the actual change. Keep it short and deadpan. The joke is always on us. Make the title and bullets work on their own because the app skips the intro and closing line.

Use the same file in `docs/releases/` for the app, the updater and the GitHub release.

# Design checks

Codex runs Impeccable after interface edits and checks the edited files again at the end of the turn. It skips these checks if the project has no local installation in `.agents/skills/impeccable`.

To enable checks in a fresh checkout, run `npx impeccable install --project --providers=codex`. Open a new Codex session and review the commands in `/hooks` before approving them.
