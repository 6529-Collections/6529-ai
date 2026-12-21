"""Exercise Linux package permissions with a private build directory."""

import io
import os
from pathlib import Path
import platform
import subprocess
import tarfile
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent


@unittest.skipUnless(platform.system() == "Linux", "The Linux packages need dpkg-deb.")
class LinuxPackage(unittest.TestCase):
    def test_private_builder_produces_readable_service_files(self):
        target = "linux-arm64-cpu"
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)
            stage = out / "stage" / target
            (stage / "bin").mkdir(parents=True)
            (stage / "bin").chmod(0o700)
            binary = stage / "bin/6529-ai"
            binary.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            binary.chmod(0o700)
            info = stage / "build-info.json"
            info.write_text("{}\n", encoding="utf-8")
            info.chmod(0o600)

            subprocess.run(
                ["bash", ROOT / "deploy/release/package-linux.sh", target],
                env={**os.environ, "OUT": tmp}, umask=0o077, check=True,
            )

            def check_tree(package, prefix):
                for path, mode in (("", 0o755), ("bin", 0o755), ("bin/6529-ai", 0o755),
                                   ("share/setup.sh", 0o755), ("build-info.json", 0o644)):
                    name = f"{prefix}/{path}".rstrip("/")
                    self.assertEqual(package.getmember(name).mode, mode, name)

            archive, = (out / "dist").glob("*.tar.gz")
            with tarfile.open(archive, "r:gz") as t:
                check_tree(t, archive.name.removesuffix(".tar.gz"))
            deb, = (out / "dist").glob("*.deb")
            data = subprocess.check_output(["dpkg-deb", "--fsys-tarfile", deb])
            with tarfile.open(fileobj=io.BytesIO(data)) as t:
                check_tree(t, "./opt/6529-ai")
                self.assertEqual(t.getmember("./lib/systemd/system/6529-ai-update.timer").mode, 0o644)
            self.assertEqual(binary.stat().st_mode & 0o777, 0o700)
            self.assertEqual(info.stat().st_mode & 0o777, 0o600)
