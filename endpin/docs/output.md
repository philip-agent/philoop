# Output options

`endpin-native PATH --pcm` reads one JSON plan to EOF, with expected token, range, optional authorized identities, quantum, fade and repeat as in [continuous playback](playback.md). It writes interleaved stereo float32 little-endian at the project rate, with errors on stderr. Pace consumption at the sink. Use an external player only when sound output is wanted. The caller owns player shutdown and drain. No player starts automatically.

`--session` manual pull is device-free. For clocked testing prepare with output paced, call capture frequently and check timing and capture_dropped. Explicit output device requires the devices feature and trusted Airlathe audio helper. Capture of a dry recording is separate from the paced sink ring. See [alignment](alignment.md).
