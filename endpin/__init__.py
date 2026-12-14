"""Musical time and editable performance decisions for Airlathe projects."""

from airlathe import inspect_project, load, play, record, rehearse, save, validate

from .native import NativeSession, UpgradeRequired
from .alignment import calibrate
from .arrangement import arrange, beat_frame, route, span
from .listening import compare_phrases
from .live import LiveMix, prepare_mix
from .notes import import_notes, note_events
from .playback import Playback
from .session import PlaybackSession
from .revisions import (Revision, export_session, inspect_revision, open_revision,
                        open_session, preview, render, save_revision)
from .takes import passes, punch
from .workspace import Conflict, Workspace, apply_edits, create_workspace, new_song, recover_input

__all__ = ["arrange", "beat_frame", "span", "route", "punch", "passes", "calibrate", "describe",
           "Revision", "save_revision", "inspect_revision", "open_revision", "export_session",
           "open_session", "compare_phrases", "new_song", "recover_input", "import_notes", "note_events",
           "Conflict", "Workspace", "create_workspace", "apply_edits", "LiveMix", "prepare_mix", "Playback",
           "PlaybackSession", "NativeSession", "UpgradeRequired",
           "inspect_project", "load", "save", "validate", "preview", "render", "play",
           "record", "rehearse"]


def describe():
    """Return signatures, the score convention and the boundary with Airlathe."""
    import inspect

    functions = {name: globals()[name] for name in __all__
                 if name not in ("Revision", "LiveMix", "Conflict", "UpgradeRequired")}
    for cls, methods in [(Revision, ("verify", "branch", "diff", "preview", "render")),
                         (NativeSession, ("preflight", "authorize_upgrade", "prepare", "prepare_audition",
                                          "audition_wav", "command", "poll",
                                          "status", "stop", "snapshot", "object",
                                          "retime", "timing", "operation_id", "pull", "capture", "close")),
                         (Workspace, ("receipt", "historical", "unretained_inputs", "export_v1", "snapshot",
                                      "current_token", "edit", "undo", "redo", "changes", "publish")),
                         (Playback, ("read", "seek", "status", "events", "wait", "retry", "close")),
                         (PlaybackSession, ("play", "stop", "seek", "adjust", "read", "wait_ready",
                                            "status", "events", "retry", "close")),
                         (LiveMix, ("route", "adjust", "sync"))]:
        for name in methods:
            functions[cls.__name__ + "." + name] = getattr(cls, name)
    return dict(
        api={name: dict(signature=str(inspect.signature(fn)), help=inspect.getdoc(fn))
             for name, fn in functions.items()},
        score_example=dict(tempo=[[0, 120]], regions={"line": [0, {"beat": 1}]},
                           tracks={"voice": {"name": "Lead"}}, takes={"a": "dry.wav"},
                           clips={"phrase": {"take": "a", "track": "voice", "span": "line"}}),
        timing="Integer project frames or beat objects. Spans are half-open. Clip offset counts source "
               "frames and fades count project frames. Signed speed defaults to 1 and changes pitch. "
               "Zero holds the offset sample and negative speed reverses playback.",
        compile="arrange(project, score) returns an Airlathe v1 project with metadata.arrangement.score",
        capture="Pass route(project, visits) to Airlathe. Map a dry take with calibrate and punch.",
        workspace=dict(version=1, native_history_version=2, workflow="create_workspace(revision, path), then Workspace(path) "
                       "from each local client. Pass the latest snapshot token as expected to edit, "
                       "undo, redo or publish. Conflict means reload and reconsider.",
                       access="Use shared=True at creation to inherit project folder permissions. "
                       "Existing databases keep their permissions.",
                       retention="New schema 2 workspaces retain input bytes, including code. "
                       "Schema 1 retains the initial files by default, or use retain_inputs=False "
                       "for hashes only. Standalone v1 edits add hashes only.",
                       upgrade="Review NativeSession.preflight(), then authorize_upgrade(plan) "
                       "to allow a real native release to retain approved inputs and migrate. "
                       "Close legacy clients first. Use Workspace.export_v1 for a separate fork.",
                       edit=[dict(path=["tracks", "voice", "gain"], value=0.75)],
                       channels="Declare capabilities.channels for known Python source or insert output widths. "
                       "Apply a routing change and any required repatch together in one edit.",
                       observe="changes(token) returns ordered events. Use apply_edits on each event's edits.",
                       trust="Workspaces are trusted local drafts. Verify with snapshot(verify=True) "
                       "before preview or prepare_mix. Keep the source files stable.",
                       playback="Compile with tracks. prepare_mix packs stereo stems for a region or song. "
                       "LiveMix.route maps project visits into the bank. LiveMix.sync "
                       "queues gain, pan, mute and solo. Prepare again for changed sources or routing."),
        playback=dict(native="NativeSession opens verified workspaces. Prepare separately for native playback.",
                      interactive="Keep PlaybackSession(workspace) open. It prepares while stopped. "
                      "Use play, stop, seek and adjust without waiting for renders. "
                      "read returns None on a buffer miss, an empty block when stopped, "
                      "or up to the requested stereo frames. Inspect status or wait_ready on a control thread.",
                      consumer="Playback(workspace).read(frames) supplies float32 [2, frames] "
                      "at project rate. Use a context manager and a clocked consumer outside device callbacks.",
                      preparation="Set initial_frames for bounded startup and background preparation. "
                      "Check prepared, ahead, full_fallbacks and first_block_seconds in status(). "
                      "Set allow_full=False to reject whole-timeline fallbacks for partial previews.",
                      timing="Start at position or seek within a fixed project region. "
                      "Switch prepared scores on output frame multiples "
                      "of quantum, with linear crossfades. Events refer to emitted frames.",
                      safety="Trusted writers only. Playback follows new processors automatically. "
                      "Use a feeder thread. Bounded reads can wait on the next window. "
                      "Check error for edits and buffer_error for the playing score."),
        revisions=dict(version=1, field="metadata.endpin", index="session.json",
                       identity="SHA-256 of the compiled graph, parent id, decision and declared file hashes",
                       workflow="inspect_revision before trust. open_revision verifies local inputs. "
                                "Use revision.score or revision.project to branch, then export_session.",
                       safety="Use trusted files for verification. Preview and render can execute code."),
        runtime="Use airlathe.describe() for engine contracts, capabilities and limits.",
        example="python examples/production.py runs a file-only session from an Endpin checkout. "
                "python examples/hits.py compares fixed frames and follows kick clips across edits.",
    )
