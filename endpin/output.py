"""Output adapters for the listen command. The receiving host owns its device clock."""

import errno
import json
import shutil
import subprocess
import sys
import time


def _pump(stream, sink, block, *, paced):
    # FFplay can accept several seconds of PCM before its pipe blocks.
    # Limit how far the producer reads ahead. Never catch up in a burst
    # after an unexpectedly slow write. Other hosts supply backpressure.
    lead = 0.1
    deadline = time.monotonic()
    previous = None
    while True:
        if paced:
            delay = deadline - time.monotonic() - lead
            if delay > 0:
                time.sleep(delay)
        chunk = stream.read(block)
        error = stream.status()["error"]
        if error and error != previous:
            print(json.dumps({"playback_error": error}), file=sys.stderr, flush=True)
        previous = error
        if not chunk.shape[1]:
            return
        data = memoryview(chunk.T.astype("<f4", copy=False).tobytes())
        while data:
            try:
                count = sink.write(data)
            except OSError as exc:
                # Windows can report EINVAL when the pipe reader goes away.
                if sys.platform == "win32" and exc.errno == errno.EINVAL:
                    raise BrokenPipeError("audio pipe closed") from exc
                raise
            if not count:
                raise BrokenPipeError("audio output stopped accepting samples")
            data = data[count:]
        if paced:
            deadline = max(time.monotonic(), deadline) + chunk.shape[1] / stream.rate


def _play(stream, block, executable):
    command = [executable, "-loglevel", "error", "-nodisp", "-autoexit", "-nofind_stream_info",
               "-f", "f32le", "-sample_rate", str(stream.rate), "-ch_layout", "stereo",
               "-i", "pipe:0"]
    player = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, bufsize=0,
                              creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
    try:
        with player.stdin:
            try:
                _pump(stream, player.stdin, block, paced=True)
            except BrokenPipeError:
                # The listener may have closed FFplay. Check its exit code.
                pass
        # EOF lets the player drain its audio queue before autoexit.
        code = player.wait()
        if code:
            raise RuntimeError(f"FFplay exited with status {code}")
    finally:
        if player.poll() is None:
            player.kill()
            player.wait()


def run_listener(args):
    from . import Playback

    if not 1 <= args.block <= 65536:
        raise ValueError("expected --block between 1 and 65536 frames")
    region = args.region
    if args.start is not None or args.stop is not None:
        if region is not None or args.start is None or args.stop is None:
            raise ValueError("supply either --region or both --start and --stop")
        region = [args.start, args.stop]
    if args.stdout:
        if sys.stdout.isatty():
            raise ValueError("redirect --stdout to a binary file or pipe")
    else:
        executable = shutil.which("ffplay")
        if not executable:
            raise FileNotFoundError("listen needs FFplay on PATH or --stdout for an external host")
    with Playback(args.database, region=region, loop=args.loop, fade=args.fade,
                  position=args.position, initial_frames=args.initial_frames, allow_full=not args.no_full,
                  quantum=args.quantum, store=args.store) as stream:
        if args.stdout:
            # Use the raw stream to avoid a second flush at exit on a closed pipe.
            sink = getattr(sys.stdout.buffer, "raw", sys.stdout.buffer)
            try:
                _pump(stream, sink, args.block, paced=False)
            except BrokenPipeError:
                return 0
        else:
            _play(stream, args.block, executable)
    return 0
