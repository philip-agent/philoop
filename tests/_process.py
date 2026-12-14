"""Noninteractive test children should not create a window under a GUI runner."""
from functools import partial
import subprocess

_flags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
run = partial(subprocess.run, creationflags=_flags)
check_output = partial(subprocess.check_output, creationflags=_flags)
