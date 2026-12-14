# Share an editable score

A workspace is a local SQLite file beside a [verified revision](revisions.md).
Anyone who can read the database can also read its archived recordings,
code and other declared inputs, even after a clip has been discarded.
Choose a private workspace unless sharing every retained input is authorized.
Keep the original revision and input files stable.

* The default `ep.create_workspace(revision, path)` starts schema 1 with
  an archive of the initial revision's inputs. Use `retain_inputs=False`
  or CLI `workspace create --no-archive` to keep hashes only.
  Standalone schema 1 edits, including new WAV imports, record hashes
  without archiving new bytes. Legacy databases can have no archive at all.
* For a **new destination** choose `schema=2` or CLI `workspace create
  --schema 2` to start with native history and retain declared inputs
  at creation and on first use. Creation never replaces a workspace.
  Ordinary revisions and published projects remain v1 in both cases.
  [Native processors](authoring.md) extend editable graphs. Bundle the
  frozen mix for independent Airlathe v1 playback.
* Opening and inspecting a legacy workspace leaves it unchanged.
  [Native upgrades](native.md#recovery-and-compatibility) require deliberate
  approval for the exact workspace, version and inputs. Close legacy
  clients before upgrading. Python and CLI edits work without an upgrade.

Use `workspace.historical(token, verify=True)` for an earlier state even
after an edit clears its redo branch. Missing or changed current inputs
fail verification. A missing discarded take does not prevent inspection
of the current score. The historical score and hash remain available,
but verification of that state requires its original files. Check
`workspace.unretained_inputs()` for names and pinned hashes without an
archive. To extract retained bytes, use
`ep.recover_input(database, name, new_path)`. It checks the digest and
never overwrites a file.

A musician can use one client for the entire session. A second client
can join at any time using the same file. Neither has to run a server or
keep the other process alive. For a portable collection of finished choices,
use `ep.export_session` and `ep.open_session`.

## Start a song

Use a new folder in a trusted project. Choose a length and sample rate
before recording. For an existing song, open its revision and skip the
creation of the blank project.

~~~python
from pathlib import Path
import endpin as ep

root = Path("demo")
root.mkdir()
start = ep.save_revision(ep.new_song(frames=480000), root / "start.json")
panel = ep.create_workspace(start, root / "song.sqlite")
view = panel.snapshot()
view = panel.edit([
    {"path": ["tracks", "voice"], "value": {"name": "Vocal"}},
    {"path": ["regions", "line"], "value": [{"beat": 2}, {"beat": 6}]},
], expected=view["token"], actor="listener")
~~~

To add a recording, put the WAV in the project and add both a take and
a clip in one edit. The next example assumes a trusted `voice.wav` in `demo`.

~~~python
view = panel.edit([
    {"path": ["takes", "pass-1"], "value": "voice.wav"},
    {"path": ["clips", "reply"], "value": {
        "take": "pass-1", "span": "line", "track": "voice", "fade_in": 120}},
], actor="listener", expected=view["token"])
~~~

The score can also hold [instruments, effects](mixer.md) and
[notes](notes.md). Each object keeps its key when renamed, moved or
edited. Pass a complete score dictionary to `edit` for a programmatic
rewrite. For small changes use a list of edits. A path is an array of
literal object keys. Parent objects must exist. The first mixer field on
an implicit backing track creates its row in `tracks`. A value adds or replaces
the final key. Omitting `value` removes an existing key. Replace a list,
such as an insert order, in one operation. Endpin compiles the complete
result before committing. Validation failures and interrupted writes leave
the previous state intact.

## Share with another local account

Clients running as the same user can keep the default above. Endpin normally
builds the database in a private temporary directory. On Windows the published
file can retain that directory's restricted permissions even when the project
folder grants access to another editor.

To use the folder's ordinary file permissions, choose a trusted folder and
opt in when creating the workspace. Use either Python or the CLI.

~~~python
band = ep.create_workspace(start, root / "band.sqlite", shared=True)
~~~

~~~sh
endpin workspace create demo/band.sqlite demo/start.json --shared
~~~

The database inherits the folder's access rules like a new sibling file.
On POSIX systems the process umask and default ACLs still apply. Check who
can read the entire history, including discarded edits, and trust every
writer. Editors need read access to the revision and inputs, read/write
access to the database and permission to create and remove SQLite journals
in the folder. Each client's sandbox must also permit those operations.

Endpin publishes the finished database without replacing an existing file.
It never changes folder permissions or updates permissions on existing
databases. To share a current draft while keeping its history private,
publish it as a new revision and create a shared workspace from that
revision under a new name. The new workspace starts with an empty undo stack.

## Follow changes and handle conflicts

~~~python
producer = ep.Workspace(root / "song.sqlite")
seen = producer.snapshot()
view = panel.edit([{"path": ["tracks", "voice", "gain"], "value": 0.8}],
                  expected=view["token"], actor="listener", gesture="drag-12")
try:
    producer.edit([{"path": ["tracks", "voice", "gain"], "value": 0.6}],
                  expected=seen["token"], actor="producer")
except ep.Conflict as conflict:
    print(conflict.current, producer.changes(seen["token"]))
    seen = producer.snapshot()  # Keep the listener's choice.
~~~

* Each read or successful edit returns a token, the original revision ID
  in `origin`, editable copies of `score` and compiled `project`, and
  `can_undo` and `can_redo`. Every writer supplies the token it observed.
  A stale write fails even after an undo returns to an identical score.
  Unchanged edits keep the existing token. Use fresh actor and gesture
  identifiers to distinguish independent gestures. Actor names are
  attribution supplied by the client and grant no permissions.
* Poll `changes(token, limit=100)` for committed events in order. The
  event contains `actor`, `gesture`, `action`, `edits` and its new `token`.
  Advance a local score with `ep.apply_edits(score, event["edits"])`
  and resume from that token. Repeat until the result is empty, or take
  a fresh snapshot to catch up immediately. A client can decide which
  proposals still make sense. Blindly retrying with a new token defeats
  conflict detection.
* Consecutive edits with the same actor and nonempty gesture ID form
  one undo step. Each remains individually observable. Another actor,
  a different gesture, undo or redo ends the group. History is shared.
  `panel.undo(expected=view["token"], actor="listener")` reverses the
  latest step regardless of authorship. Redo uses the returned token.
  A new edit after undo clears redo. Publish alternatives worth keeping
  before replacing them.

## Hear and keep a choice

For arrangement changes during playback use [Playback](playback.md).
It follows commits across processes, including undo and redo. A client
can poll `panel.current_token()` to detect a change without compiling the
score or reading any audio. For temporary fader changes on fixed stems,
use the following workflow.

~~~python
state = panel.snapshot(verify=True)
mix = ep.prepare_mix(state["project"], root / "stems.wav", root=root)
saved = panel.publish(root / "choice.json", expected=state["token"],
                      decision={"intent": "Leave room for the reply"})
saved.render().export(root / "mix.wav")
~~~

Follow [the live guide](live.md) for temporary controls, syncing an
accepted edit and recovering from a competing change. The
[two-client trial](../examples/shared.py) verifies a running mix through
a loop boundary without using audio hardware.

The workspace edits the score over a fixed project. Use a new revision
for changes to the underlying graph, duration or attachments. Publishing
freezes the requested snapshot as a child of the original revision.
The workspace stays open and its base stays fixed. Multiple publications
are siblings. Include important reasoning and evidence in the published
project. The private change log and undo stack stay local.

Use trusted local files on a filesystem with SQLite locking and hard
links. Each new declared input is hashed on first use. Ordinary edits
reuse the recorded hashes. Snapshots contain unsealed drafts. Call
`snapshot(verify=True)` before trusted execution to recheck the original
revision, current inputs and plugin binaries. Publishing checks again.
Keep input files stable. Put new versions at new paths. Preparing a mix,
rendering and previewing can execute code. A workspace cannot authorize
an unfamiliar processor on your behalf. Never share a live database by
file synchronization or include it in a public archive. Its history can
retain names and discarded material.

## Use separate processes

Run the following in a trusted directory with a starting revision. Each
command emits JSON. Replace `TOKEN` with the current workspace token for
each write. For changes, use the token from before the edits of interest.

~~~sh
endpin workspace create mix.sqlite start.json
endpin workspace show mix.sqlite --verify
endpin workspace edit mix.sqlite edits.json --actor listener --expected TOKEN
endpin workspace changes mix.sqlite --since TOKEN
endpin workspace undo mix.sqlite --actor listener --expected TOKEN
endpin workspace redo mix.sqlite --actor listener --expected TOKEN
endpin workspace publish mix.sqlite --out take.json --expected TOKEN --decision why.json
~~~

An edit file contains an array of path edits or a complete score object.
Use `-` for stdin. A conflict exits with status 1 and JSON containing
`error`, `message`, `expected` and `current` on stderr. A persistent Python
client avoids reopening the original revision for every command.
