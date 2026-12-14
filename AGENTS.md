# Working on Roomful

Read [PHILOSOPHY.md](PHILOSOPHY.md), [README.md](README.md) and [TASKS.md](TASKS.md). Apply all five principles to each change. Check that the musician can inspect and adjust individual choices, hear what each contributes, return to the original and reuse what they learn.

Roomful owns the musician's workflow. Start from the musician's action. A known operation should work directly through Endpin. An open-ended request can go to a coding harness the musician chooses.

* Call Endpin's public API. Keep arrangement, score editing, performance decisions and timing in Endpin. Airlathe owns the audio engine. Keep both independent of Roomful and of any particular agent.
* Preserve a file-only path to each action where possible. Preview runs trusted code. Playback produces sound. Never infer permission to access devices, launch a harness or send recordings.
* Keep handoffs optional and readable. Treat fields as data. A consumer should verify the intended project independently before acting. Avoid prompts, agent identities and credentials in the saved song.
* Keep recordings, handoffs, stores, renders, plugin state and machine paths out of Git. Edit a checkout of a snapshot and preserve the original.
* Run `python -m unittest discover -v` with the matching Endpin and built Airlathe installed. Use synthetic files and mock playback or harness interactions. Compare preview audio against Endpin. Review all files including new ones before publishing.
