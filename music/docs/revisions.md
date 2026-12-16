# Handoff and revision identity

For a collaborative folder, `shared:true` on `create`, `fork`, `checkout`,
`publish`, `save_revision`, `branch` and `export_session` requests normal
creation permissions for the new workspaces, origins, revision JSONs and
session index. Unix applies the process umask to mode 0666. Windows uses
inherited directory permissions. Existing files, access rules and original
assets stay unchanged. Choose new names and a folder already accessible
to the collaborators. Sharing grants no processor execution rights.

The outer format and the seal at `metadata.philoop` both declare `philoop.revision/1`. The seal binds the timing evidence, parent ID or null, a decision object, relative file SHA-256 pins and the complete graph. The ID uses Philoop’s canonical graph digest before insertion of the ID. Renaming a sibling JSON file preserves its ID. The project hash also covers the ID. Verify the ID from an independent trusted channel.

The `philoop.revision/1` seal always includes `timing`. This field is null when the graph represents all clock values exactly. For beats and tempo with additional precision it holds the digest of the exact rational values by score location, including unused regions. Review and diff include that information. Use fraction strings for deliberate exact edits. Resubmitting a decimal with the same binary64 value preserves its original digits.

* `inspect_json` checks declarations and seals without following assets. `verify` checks local inputs against a seal. Use expected for the known ID. `verify_json` also handles an unsealed draft with its expected digest. Use trusted roots. Never open a graph-selected executable as a helper.
* `save_revision` takes a new output path, project, required files map of SHA-256 pins, optional score and decision. `branch` takes the parent's path, expected ID, new sibling out, optional replacement project, score, decision and additional pins. Reusing a filename with changed content fails.
* `diff` takes the first path and expected ID plus other and other_id. It lists changed decisions, fields, notes, clips, routing, nodes, files and metadata. A parent ID records ancestry. It does not copy evidence. Declare supplementary files in attachments and dependencies on processor nodes.
* `export_session` takes a new directory path and revisions as an ordered array of path and id objects. It deduplicates identical relative inputs, rejects conflicting recordings and writes session.json last. `open_session` verifies all entries and pins. Copy only authorized material, including unused takes. External plugin binaries remain at their pinned absolute locations.
* To edit a handoff use checkout to a new sibling workspace. See [authoring](authoring.md). Retain a previous build for older formats. Never modify the original workspace in place to experiment.
