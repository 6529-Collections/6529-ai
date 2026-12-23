"""Checks the release build before it downloads or compiles anything."""

import os
from pathlib import Path
import platform
import shutil
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent


class ReleaseBuild(unittest.TestCase):
    @unittest.skipUnless(
        platform.system() == "Linux" and platform.machine() == "x86_64",
        "The Linux x86_64 release script checks the host before it runs.",
    )
    def test_failed_updater_check_preserves_staged_files(self):
        target = "linux-x86_64-cpu"
        with tempfile.TemporaryDirectory() as tmp:
            repo = Path(tmp) / "checkout"
            script = repo / "deploy/release/build.sh"
            script.parent.mkdir(parents=True)
            shutil.copyfile(ROOT / "deploy/release/build.sh", script)
            shutil.copyfile(ROOT / "Cargo.toml", repo / "Cargo.toml")
            check = repo / "crates/updater-6529/verify.py"
            check.parent.mkdir(parents=True)
            check.write_text(
                "import sys\nassert sys.flags.isolated and sys.dont_write_bytecode\n"
                "raise SystemExit('fixture rejected')\n",
                encoding="utf-8",
            )
            out = Path(tmp) / "out"
            old = out / "stage" / target / "previous"
            old.parent.mkdir(parents=True)
            old.write_bytes(b"keep")

            result = subprocess.run(
                ["bash", str(script), target],
                cwd=tmp,
                env={**os.environ, "OUT": str(out)},
                capture_output=True,
                text=True,
                timeout=10,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("fixture rejected", result.stderr)
            self.assertEqual(old.read_bytes(), b"keep")
            self.assertFalse((out / "work").exists())

    @unittest.skipUnless(platform.system() == "Linux", "The CUDA release build runs on Linux.")
    def test_cuda_build_excludes_host_nccl(self):
        script = (ROOT / "deploy/release/build.sh").read_text(encoding="utf-8")
        start = script.index("common_flags() {")
        flags = script[start:script.index("\n}", start) + 2]
        for arch in ("x86_64", "arm64"):
            for flavor in ("cpu", "cuda"):
                target = f"linux-{arch}-{flavor}"
                with self.subTest(target=target):
                    result = subprocess.run(
                        ["bash", "-eu", "-c", flags + "\ncommon_flags"],
                        env={**os.environ, "TARGET": target},
                        capture_output=True, check=True, text=True, timeout=5,
                    )
                    nccl = [f for f in result.stdout.splitlines() if f.startswith("-DGGML_CUDA_NCCL=")]
                    self.assertEqual(nccl, ["-DGGML_CUDA_NCCL=OFF"] if flavor == "cuda" else [])

    @unittest.skipUnless(platform.system() == "Linux", "The archive runs on Linux.")
    def test_archive_leaves_debian_installs_alone(self):
        # Exercise only the ownership check, before the first system change.
        with tempfile.TemporaryDirectory() as tmp:
            for name in ("install", "uninstall"):
                script = (ROOT / "deploy/release/linux" / (name + ".sh")).read_text(encoding="utf-8")
                guard = script.index("if command -v dpkg-query")
                end = script.index("\nfi\n", guard)
                self.assertLess(end, script.index("systemctl ", end))
                self.assertNotIn("systemctl stop", script[:guard])
                self.assertNotIn("systemctl disable", script[:guard])
                self.assertNotIn("rm -rf", script[:guard])
                for code, allowed in ((0, False), (1, True), (2, False)):
                    query = Path(tmp) / "dpkg-query"
                    query.write_text(
                        "#!/bin/sh\n"
                        "test \"$1\" = -S && test \"$2\" = /opt/6529-ai/bin/6529-ai || exit 2\n"
                        f"exit {code}\n",
                        encoding="utf-8",
                    )
                    query.chmod(0o700)
                    body = 'set -eu\nAPP=/opt/6529-ai\ndie() { echo "$*" >&2; exit 1; }\n'
                    result = subprocess.run(
                        ["/bin/sh", "-c", body + script[guard:end+4]], cwd=tmp,
                        env={"PATH": tmp}, capture_output=True, text=True, timeout=5,
                    )
                    self.assertEqual(result.returncode == 0, allowed, (name, code, result.stderr))
                    if not allowed:
                        self.assertIn("Debian package", result.stderr)
