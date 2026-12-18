# Pack and adjust a mixer bank

`prepare_mix` takes expected, a new WAV path in out and an optional region. It prepares up to 128 pre-fader stereo pairs including backing, sorted by literal track ID. The result includes path, SHA-256, sample rate, absolute start and stop, routing signature, controls and a stereo Philoop graph. Each stem warms independently from frame zero. The writer interleaves 1,024 frames at a time and needs temporary disk space about the size of the final bank. Keep the WAV below the RIFF size limit.

The packed limit of 256 channels is separate from the live session bus and processor limits. For a large bank, create the score without `playable:true` and check each stem or prepare the bank. A full simultaneous native mix can exceed its bus budget even when each stem works independently.

With the bank object and expected token, `mix_route` maps project visits into bank offsets. `mix_sync` returns current controls and graph if the sources, routing and input hashes still match. Prepare a new bank after changing a note or sample’s pan, timing or sound. A track fader change or a new marker can reuse the bank. Moving a MIDI clip or audio clip to another track changes its routing, so prepare a new bank. For a temporary adjustment give a complete map of gain, pan, mute and solo rows to `mix_graph`. Keep every channel pair in its original slot. Use the returned graph with the bank as Philoop backing. Queue a replacement with the desired fade in a running Philoop session, then check the applied frame and monitor. A queued command alone cannot prove playback.

For direct control without packing a bank use [session audition](session.md). Neither temporary workflow changes the saved score.
