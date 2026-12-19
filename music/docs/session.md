# Direct playback and reversible gestures

Run `philoop-score song.sqlite --session`. Send one object per line and read one reply per line. The first command checks the current token. Supply approved processor identities under authorized on prepare. The default output is manual. Paced output uses a clock and capture ring. Explicit device output requires a device build.

~~~json
{"op":"open","actor":"artist","expected":"TOKEN"}
{"op":"prepare"}
{"op":"play","epoch":0,"repeat":true}
{"op":"audition","gesture":"fader-17","version":1,"edits":[{"path":["tracks","lead","gain"],"value":0.7}]}
{"op":"pull","frames":128}
{"op":"commit","gesture":"fader-17","version":2,"edits":[{"path":["tracks","lead","gain"],"value":0.7}]}
{"op":"poll"}
{"op":"stop"}
~~~

Use actual versions and epochs from status. A commit supplies the complete final edit set. Audition may instead be cancelled with cancel and the current version. Poll until pending is zero and inspect errors. Use receipt with the returned operation id to reconcile a lost reply. After reconnecting, use the same actor and read the current version and targets from status. A linked Playlist take shares its [Undo history](workspace.md#undo-and-redo) across editors. Overlap with peer edits can invalidate an earlier gesture.

The protocol also exposes snapshot, object, timing, levels, capture, prepare_audition, audition_wav and audition_note. `levels` returns the peak of Master and each insert and channel since the previous `levels`, as FL Studio's meters show them (see [native levels](native.md#edit-one-object)). After prepare_audition or prepare, audition_note with epoch and a Playlist note (`channel`, `tick`, `duration`, `pitch`, `velocity`, optional `pan`) plays that note through its channel as a Piano Roll does and reports whether anything `sounded`. Prepare with `pattern` for FL Studio's pattern mode. See [native controls](native.md) for context, recovery and the distinction between requested and emitted sound.
