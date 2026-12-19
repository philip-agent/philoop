# Concurrent editing

Create a Philoop workspace in a trusted project folder. Its embedded base graph, input pins and retained evidence are essential. The database can include full recordings and source code even after a score edit removes a reference. Protect the entire folder and use a folder whose readers and writers you trust.

Use `inspect` for a verified view and `token` for the current head. Fetch ordered transactions with `changes` and `since`. Apply each event’s edits via `apply_edits`. If a missing input prevents replay, [recover the retained bytes](native.md#recovery) to a new file and check the hash before restoring the original. Use `save_workspace` to snapshot a workspace and its pinned files atomically to a new `.sqlite` path.

## Undo and Redo

Use a stable actor and the expected token. After a conflict, inspect the latest score before deciding whether the edit still makes sense.

* **Playlist** — Inspect with your actor. Preview the returned `undo_target` or `redo_target` with `preview_revert`, then send the preview digest as `checked` on `undo` or `redo`. Each reversal appends a receipt.
* **Direct timeline** — For scores without a Playlist, the [project API](authoring.md#one-contract-for-scripts-and-hosts) moves the global history cursor with `undo` and `redo`.
* **Live gestures** — Reopen the [session](session.md) with the same actor to reconcile pending operations. For an earlier committed sound change, [reverse its receipt](authoring.md#revert-a-sound-while-keeping-a-peers-later-notes) to preserve unrelated edits.
