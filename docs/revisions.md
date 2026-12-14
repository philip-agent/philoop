# Reopen a musical decision

Start with one question. If the backing, recording or processor changed overnight, can another operator tell which version they are hearing? An Endpin revision records both the explanation for a choice and the inputs that produced it. A session groups revisions for handoff. No service or conversation is required to read either.

## Capture a decision

Work beside the inputs of a trusted project. A plain v1 graph still works without a score. Use object metadata and reserve `metadata.endpin` for the revision record.

~~~python
from pathlib import Path
import endpin as ep

root = Path("song")
project = ep.load(root / "draft.json")
project.setdefault("attachments", {})["selection"] = "choose.py"
first = ep.save_revision(project, root / "first.json", decision={
    "intent": "Keep breaths audible",
    "program": "choose.py",
    "alternatives": ["short fade", "leave dry"],
})
print(first.id)
~~~

The decision is an arbitrary JSON object. State the question, preserve the observations and include enough information to change the method. Use the score for audible arrangement choices. Put any code or data needed by DSP on the relevant graph node. Use project attachments for supporting programs, references, reports and other evidence. A filename in a decision is just text. Only declared files travel, including unused takes. A script's dependencies and the contents of nested projects are never discovered automatically.

Ordinary revisions are complete Airlathe v1 projects with independently playable compiled nodes. The score remains at `metadata.arrangement.score`. Endpin checks that the score and generated nodes agree when saving, inspecting and opening a revision. Recompile an edited score with `ep.arrange` before saving. Store new input versions under new relative filenames. Changing the original inputs in place will invalidate earlier decisions.

The [native authoring API](authoring.md) also supports editable revisions containing the Endpin `processor` extension. These require native Endpin to reconstruct the score and run approved modules. Use `bundle` to deliver both the editable revision under `edit/` and a separate portable Airlathe v1 `play.json` that plays the frozen stereo `mix.wav`. The portable graph cannot change the underlying notes or processors.

## Inspect, verify, branch

~~~python
info = ep.inspect_revision(root / "first.json")
print(info["decision"], info["files"], info["project"]["executable"])
~~~

Inspection verifies the record's internal consistency and lists declared inputs without reading them. Check the declarations before trusting a session. Hashes detect a changed input. They do not authenticate an author, isolate code or make plugins safe.

For a handoff, keep the revision ID from the original request separately. After reviewing and authorizing access to the files, supply it as `expected` to reject a different revision, including a replacement with valid hashes. In the CLI use `verify --expected ID` or `revise --expected ID`.

~~~python
original = ep.open_revision(root / "first.json", expected=first.id)
score = original.score
score["backing_gain"] = 0.85
alternative = original.branch(root / "quiet.json", score=score,
                              decision={"intent": "Leave more space for the answer"})
print(original.diff(alternative))
~~~

* `revision.project` and `revision.score` give editable copies. The project copy omits the revision record. Supply either a replacement score or your own compiled `project=` to `branch`. Supplying neither preserves the graph and permits a new explanation. The parent ID is recorded in each child. There is no implicit latest take.
* `revision.diff(other)` compares the opened data, including file hashes. `revision.verify()` checks the current files on disk. `revision.preview("answer")` and `revision.render()` check again before trusted execution and accept Airlathe options such as `targets`, `store` and `base`. For a fixed interval use `revision.preview([start, stop])`. Keep the original and proposed revisions until someone chooses between them. See [comparing previews](listening.md).
* The plain `ep.load` and `ep.save` functions remain low-level graph I/O. Avoid editing a published JSON file or a stored snapshot. Use `run.checkout` before changing stored inputs. The revision writer uses an exclusive hard link to publish a finished JSON file on a filesystem supporting hard links. A competing writer cannot replace an existing proposal.
* Direct Airlathe calls interpret the audio graph and ignore the Endpin record. When using that route, check the evidence with Endpin first if identity matters. Keep inputs stable between verification and execution. Verification reads the full declared files even for a short preview. Live streams and changes by concurrent writers cannot be frozen by a hash check.

## Move the session

~~~python
ep.export_session([original, alternative], "handoff")
a, b = ep.open_session("handoff")
assert b.parent == a.id
~~~

Export writes a new directory containing `session.json`, the selected revision files and their declared relative inputs. Files at the same relative path are shared only when the hashes agree. Keep distinct filenames for different versions. Export rejects ambiguous destinations and conflicting content. It copies bytes and verifies the result before publishing. Review private material before sharing, including unused audio, code, names in reports and plugin state.

The index is a snapshot of an explicit selection. Creating another branch leaves that index unchanged. Export again to a new folder to include more versions. Ancestry can refer to a parent outside the selection. A revision can travel alone. Opening an export hashes each common input path once and returns the verified revisions in index order. No cached render, hidden session database or original asset directory is needed.

Use a new directory for each recovery. If verification fails, restore the declared bytes or recover the original from an Airlathe checkout. To intentionally replace missing material, work from a reviewed draft and record what changed in a new decision. Keep immutable runs with their stores if exact historical buffers matter.

## Version 1 contract

| Field | Meaning |
| --- | --- |
| `metadata.endpin.version` | Integer 1, independent of the Airlathe project version |
| `id` | Lowercase SHA-256 of the entire graph including the revision record, omitting only the record's own `id` |
| `parent` | Parent ID or JSON null for a first decision |
| `decision` | JSON object supplied by the producer |
| `files` | Map of every declared relative input name to SHA-256 of its bytes |
| `session.json` | Object with integer `version` 1 and an ordered `revisions` array of objects with `project` (a sibling filename) and `id` |

For the ID, use Python's `json.dumps(graph, sort_keys=True, separators=(",", ":"), ensure_ascii=True, allow_nan=False).encode("utf-8")` before inserting the ID. Renaming or moving an entire revision does not change it. The Airlathe project hash includes the ID too, so the two hashes have different meanings. An older plain draft can become a first revision with `save_revision` or `endpin revise`.

A native plugin stays external. Saving pins its binary hash in the graph and verifies an existing pin. Verification needs the same file at its declared absolute location. Export never installs or copies plugins. Host libraries, undeclared imports, random external inputs and hardware behavior are outside the revision contract. Archive the software environment separately when needed.
