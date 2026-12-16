# Concurrent editing

Create a Philoop workspace in a trusted project folder. Its sibling origin, input pins and retained evidence are essential. The database can include full recordings and source code even after a score edit removes a reference. Protect the entire folder. For cross-account collaboration, review [shared folder permissions](revisions.md) before creating a workspace or take.

Use `inspect` for a verified view, `token` for the current head and `historical` with an earlier token in `expected` to replay a score. Fetch ordered transactions with `changes` and `since`. Apply each event’s edits via `apply_edits`. If a missing input prevents replay, [recover the retained bytes](native.md#recovery) to a new file and check the hash before restoring the original.

## Undo and Redo

Use a stable actor and the expected token. After a conflict, inspect the latest score before deciding whether the edit still makes sense.

* **Playlist** — Inspect with your actor. Preview the returned `undo_target` or `redo_target` with `preview_revert`, then send the preview digest as `checked` on `undo` or `redo`. Each reversal appends a receipt. Editors on a linked take share its history. Offsets are for inspection.
* **Direct timeline** — For scores without a Playlist, the [project API](authoring.md#one-contract-for-scripts-and-hosts) moves the global history cursor. Review the intended offset first.
* **Live gestures** — Reopen the [session](session.md) with the same actor to reconcile pending operations. For an earlier committed sound change, [reverse its receipt](authoring.md#revert-a-sound-while-keeping-a-peers-later-notes) to preserve unrelated edits.
