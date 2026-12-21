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

    def test_updater_enable_is_verified_and_never_retried_on_upgrade(self):
        # Execute the package script with a private filesystem, debconf,
        # service setup, and systemctl. Never call the host's service manager.
        postinst = (ROOT / "deploy/release/linux/debian/postinst").read_text(encoding="utf-8")
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "run/systemd/system").mkdir(parents=True)
            (root / "usr/share/debconf").mkdir(parents=True)
            (root / "usr/share/debconf/confmodule").write_text(
                "db_get() { RET=alone; }\ndb_stop() { :; }\n", encoding="utf-8",
            )
            setup = root / "opt/6529-ai/share/setup.sh"
            setup.parent.mkdir(parents=True)
            setup.write_text("#!/bin/sh\nexit 0\n", encoding="utf-8")
            setup.chmod(0o755)
            systemctl = root / "systemctl"
            systemctl.write_text("""#!/bin/sh
echo "$*" >> calls
case "$1" in
  enable) test "$MODE" != failed ;;
  is-enabled) test "$MODE:$3" != failed:6529-ai-update.timer ;;
  is-active) test "$MODE:$3" != partial:6529-ai-update.path ;;
  *) exit 2 ;;
esac
""", encoding="utf-8")
            systemctl.chmod(0o755)
            for prefix in ("/run/", "/usr/share/", "/opt/", "/var/lib/"):
                postinst = postinst.replace(prefix, '"$PWD"' + prefix)

            def configure(mode):
                return subprocess.run(
                    ["/bin/sh", "-c", postinst, "postinst", "configure"],
                    cwd=root, env={"PATH": f"{tmp}:/usr/bin:/bin", "MODE": mode},
                    capture_output=True, text=True, check=True,
                )

            mark = root / "var/lib/6529-ai-updater/turned-on-once"
            calls = root / "calls"
            for mode in ("failed", "partial"):
                with self.subTest(mode=mode):
                    calls.write_text("", encoding="utf-8")
                    for _ in range(2):
                        result = configure(mode)
                        self.assertIn("updater setup incomplete", result.stderr)
                        self.assertIn("sudo systemctl enable --now", result.stderr)
                        self.assertNotIn("are active", result.stdout)
                        self.assertEqual(mark.read_text().strip(), "incomplete")
                    self.assertIn("are active", configure("repaired").stdout)
                    self.assertEqual(mark.read_bytes(), b"")
                    self.assertEqual(calls.read_text().count("enable --now"), 1)
                    mark.unlink()

            self.assertIn("are active", configure("ok").stdout)
            self.assertEqual(mark.read_bytes(), b"")
            calls.unlink()
            # An empty mark includes installs by the old package. An operator
            # who has since turned units off must keep that choice.
            configure("failed")
            self.assertFalse(calls.exists())
