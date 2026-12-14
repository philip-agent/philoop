"""Compare published workspace permissions with Windows file creation rules."""

import os
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import unittest
import uuid
from contextlib import closing
from pathlib import Path

import endpin as ep


@unittest.skipUnless(sys.platform == "win32", "Windows access control")
class WorkspacePermissionsTests(unittest.TestCase):
    def test_shared_and_default_access_rules(self):
        # TemporaryDirectory itself can suppress the inheritance we need to test.
        root = Path(tempfile.gettempdir()) / f"endpin-{uuid.uuid4().hex}"
        root.mkdir()
        self.addCleanup(shutil.rmtree, root)
        base = ep.save_revision(ep.new_song(frames=8000), root / "start.json")
        with closing(sqlite3.connect(root / "direct.sqlite")) as db:
            db.execute("CREATE TABLE probe (x)")

        # Measure the private staging policy of the installed Python version.
        with tempfile.TemporaryDirectory(dir=root) as staging:
            probe = Path(staging) / "probe"
            probe.touch()
            os.link(probe, root / "private.txt")

        ep.create_workspace(base, root / "default.sqlite")
        ep.create_workspace(base, root / "shared.sqlite", shared=True)
        rules = subprocess.check_output([
            "powershell.exe", "-NoProfile", "-NonInteractive", "-Command", """
            $ErrorActionPreference = 'Stop'
            'direct.sqlite', 'shared.sqlite', 'private.txt', 'default.sqlite' | ForEach-Object {
                (Get-Acl -LiteralPath $_).GetSecurityDescriptorSddlForm('Access')
            }
            """], cwd=root, text=True, timeout=15,
                                        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        direct, shared, private, default = rules.splitlines()
        self.assertEqual(shared, direct)
        self.assertEqual(default, private)
