"""Guest folder decisions with invented mount tables and no host operations."""

import importlib.util
import io
from pathlib import Path, PurePosixPath
import signal
import stat
import subprocess
import unittest
from unittest.mock import Mock, patch

GUEST = Path(__file__).resolve().parents[1] / "deploy" / "guest"
spec = importlib.util.spec_from_file_location("guest_guard", GUEST / "guard.py")
guard = importlib.util.module_from_spec(spec)
spec.loader.exec_module(guard)

OUT = PurePosixPath("/fixture/out")
WORK = PurePosixPath("/fixture/build")
ROOTS = {OUT: [1, 2], WORK: [1, 3]}
BUILDER = WORK / "builder"
PRIOR = {str(BUILDER): [1, 4]}
BASE = {1: "/", 2: "/fixture", 3: "/fixture/build-old", 4: "/fixture/build2/sub"}


def table(points):
    return "".join(f"{mid} 1 0:1 / {name} rw - mock mock rw\n" for mid, name in points.items())


class GuestGuard(unittest.TestCase):
    def setUp(self):
        self.points = dict(BASE)
        self.ids = {**ROOTS, BUILDER: [1, 4]}
        self.calls = []
        self.event = lambda *args: None
        for obj, name, effect in [
            (guard, "identity", lambda path: self.ids.get(path, [1, 9])),
            (guard.Path, "read_bytes", lambda: table(self.points).encode()),
            (guard, "command", self.command),
            (guard.shutil, "rmtree", lambda p: self.calls.append(("remove", p))),
            (guard.os, "fsync", lambda _: None),
        ]:
            stub = patch.object(obj, name, side_effect=effect)
            stub.start()
            self.addCleanup(stub.stop)

    def command(self, action, *args):
        target = args[-1] if action != "chroot" else BUILDER
        self.calls.append((action, target.name))
        self.event(action, target.name)
        if action == "mount":
            self.points[10 if target.name == "dev" else 11] = target
        if action == "umount":
            del self.points[10 if target.name == "dev" else 11]

    def test_cache_and_recreation_reject_mounts_and_uncertainty(self):
        for remove in (False, True):
            for point in (WORK, BUILDER, BUILDER / "dev", BUILDER / "proc",
                          WORK / "elsewhere", OUT / "copyright", OUT):
                with self.subTest(remove=remove, point=point):
                    self.points = {**BASE, 7: point, 8: point}
                    with self.assertRaises(RuntimeError):
                        guard.use(ROOTS, PRIOR, BUILDER, remove)
            self.points = dict(BASE)
            for invalid in (b"", b"partial", table({2: "/other"}).encode(),
                            table({**BASE, 6: "/a/../b"}).encode(), b"\xff",
                            b"1 1 0:1 / / rw shared:1 - mock mock rw\n",
                            b"1 1 0:1 / / rw - mock mock rw\nbroken\n"):
                with patch.object(guard.Path, "read_bytes", return_value=invalid):
                    with self.assertRaises((RuntimeError, UnicodeError)):
                        guard.use(ROOTS, PRIOR, BUILDER, remove)
            with patch.object(guard.Path, "read_bytes", side_effect=OSError):
                with self.assertRaises(OSError):
                    guard.use(ROOTS, PRIOR, BUILDER, remove)
            for path in (OUT, WORK, BUILDER):
                with patch.dict(self.ids, {path: [1, 99]}):
                    with self.assertRaises(RuntimeError):
                        guard.use(ROOTS, PRIOR, BUILDER, remove)
            with self.assertRaises(RuntimeError):
                guard.use(ROOTS, {}, BUILDER, remove)
            with self.assertRaises(RuntimeError):
                guard.use(ROOTS, PRIOR, WORK, remove)
        self.assertEqual(self.calls, [])

    def test_recheck_even_on_cache_hit(self):
        for remove in (False, True):
            guard.check(ROOTS, PRIOR)
            with patch.dict(self.points, {8: BUILDER / "dev"}):
                with self.assertRaises(RuntimeError):
                    guard.use(ROOTS, PRIOR, BUILDER, remove)
            self.assertEqual(self.calls, [])
            guard.use(ROOTS, PRIOR, BUILDER, remove)
        self.assertEqual(self.calls, [("remove", BUILDER)])
        self.assertEqual(guard.inventory(table({**BASE, 9: r"/with\040space"}))[9],
                         PurePosixPath("/with space"))

    def test_only_recognized_or_new_empty_folders_can_start(self):
        marker = Mock()
        marker.lstat.side_effect = FileNotFoundError
        with self.assertRaises(RuntimeError):
            guard.claim(marker, PRIOR, False)
        marker.lstat.side_effect = None
        marker.lstat.return_value = Mock(st_mode=stat.S_IFREG | 0o600, st_uid=0, st_nlink=1)
        for contents in ("null", "{}", "incomplete"):
            marker.read_text.return_value = contents
            with self.assertRaises((RuntimeError, ValueError)):
                guard.claim(marker, PRIOR, False)
        marker.open.assert_not_called()
        marker.open = unittest.mock.mock_open()
        marker.read_text.return_value = guard.json.dumps(PRIOR)
        guard.claim(marker, PRIOR, False)
        marker.open().write.assert_called_with("null\n")
        marker.lstat.side_effect = FileNotFoundError
        guard.claim(marker, PRIOR, True)
        marker.open.assert_called_with("x")

    def test_normal_setup_and_reverse_release(self):
        guard.inside(ROOTS, ["stub"])
        self.assertEqual(self.calls, [("mount", "dev"), ("mount", "proc"), ("chroot", "builder"),
                                      ("umount", "proc"), ("umount", "dev")])
        self.assertEqual(self.points, BASE)

    def test_interruption_and_partial_setup(self):
        for stop, expected in [("dev", []), ("proc", ["dev"]), ("builder", ["proc", "dev"])]:
            def interrupt(action, name):
                if action != "umount" and name == stop:
                    guard.interrupted(signal.SIGTERM, None)
            self.calls.clear()
            self.event = interrupt
            with self.assertRaises(SystemExit) as error:
                guard.inside(ROOTS, ["stub"])
            self.assertEqual(error.exception.code, 128 + signal.SIGTERM)
            self.assertEqual([n for op, n in self.calls if op == "umount"], expected)
            self.assertEqual(self.points, BASE)

    def test_changed_mount_is_never_released(self):
        def replace(action, _name):
            if action == "chroot":
                self.points[20] = self.points.pop(10)
        self.event = replace
        with patch.object(guard.sys, "stderr", io.StringIO()), self.assertRaises(RuntimeError):
            guard.inside(ROOTS, ["stub"])
        self.assertIn(("umount", "proc"), self.calls)
        self.assertNotIn(("umount", "dev"), self.calls)

    def test_busy_mount_preserves_command_failure_and_blocks_reuse(self):
        def fail(action, name):
            if action == "chroot":
                raise subprocess.CalledProcessError(17, "stub")
            if action == "umount" and name == "proc":
                raise OSError("busy")
        self.event = fail
        with patch.object(guard.sys, "stderr", io.StringIO()), self.assertRaises(subprocess.CalledProcessError) as err:
            guard.inside(ROOTS, ["stub"])
        self.assertEqual(err.exception.returncode, 17)
        self.assertIn(("umount", "dev"), self.calls)
        with self.assertRaises(RuntimeError):
            guard.use(ROOTS, PRIOR, BUILDER, True)

    def test_unverified_final_state_fails_a_successful_command(self):
        def corrupt(action, name):
            if action == "umount" and name == "dev":
                self.points.clear()
                self.points[10] = BUILDER / "dev"
        self.event = corrupt
        with patch.object(guard.sys, "stderr", io.StringIO()), self.assertRaises(RuntimeError):
            guard.inside(ROOTS, ["stub"])

    def test_contention_stops_before_claim_and_releases_descriptors(self):
        locks = Mock(LOCK_EX=2, LOCK_NB=4)
        locks.flock.side_effect = [None, BlockingIOError]
        with patch.dict(guard.sys.modules, {"fcntl": locks}), \
                patch.object(guard.os, "O_DIRECTORY", 1, create=True), \
                patch.object(guard.os, "O_NOFOLLOW", 2, create=True), \
                patch.object(guard.os, "open", side_effect=[8, 9]), \
                patch.object(guard.os, "close") as close, \
                patch.object(guard.os, "fstat", return_value=Mock(st_dev=1, st_ino=9)), \
                patch.object(Path, "mkdir"), self.assertRaises(BlockingIOError), \
                guard.ExitStack() as stack:
            guard.lock_folders(stack, Path("out"), Path("work"))
        self.assertEqual(close.call_count, 2)
        locks.flock.assert_called_with(9, 6)

    def test_unknown_output_stops_before_creating_work(self):
        out, work = Path("out"), Path("work")
        with patch.object(guard, "mounts", return_value={}), \
                patch.object(Path, "lstat", side_effect=FileNotFoundError), \
                patch.object(Path, "iterdir", return_value=[out / "other"]):
            with self.assertRaises(RuntimeError):
                guard.preflight(out, work)

    def test_partial_mount_failure_keeps_exit_status(self):
        def fail(action, name):
            if action == "mount" and name == "proc":
                raise subprocess.CalledProcessError(9, "stub")
        self.event = fail
        with self.assertRaises(subprocess.CalledProcessError) as error:
            guard.inside(ROOTS, ["stub"])
        self.assertEqual(error.exception.returncode, 9)
        self.assertEqual(self.calls, [("mount", "dev"), ("mount", "proc"), ("umount", "dev")])
        self.assertEqual(self.points, BASE)

    def test_overlaid_builder_prevents_release(self):
        def overlay(action, name):
            if action == "chroot":
                self.points[12] = BUILDER
        self.event = overlay
        with patch.object(guard.sys, "stderr", io.StringIO()), self.assertRaises(RuntimeError):
            guard.inside(ROOTS, ["stub"])
        self.assertFalse(any(op == "umount" for op, _ in self.calls))

    def test_inherited_state_must_match_before_use(self):
        dirs = {"out": [1, 2], "work": [1, 3]}
        stamp = {"roots": dirs, "namespace": "mnt:[2]", "dirs": {}}
        env = {"GUEST_STATE": guard.json.dumps(stamp), "GUEST_LOCKS": "[8,9]",
               "GUEST_BUILDER": "[1,4]"}
        with patch.dict(guard.os.environ, env), patch.object(guard.os, "readlink") as namespace, \
                patch.object(guard.os, "fstat") as info:
            namespace.return_value = "mnt:[1]"
            with self.assertRaisesRegex(RuntimeError, "namespace"):
                guard.main("inside", "stub")
            namespace.return_value = "mnt:[2]"
            info.return_value = Mock(st_dev=1, st_ino=5)
            with self.assertRaisesRegex(RuntimeError, "lock"):
                guard.main("inside", "stub")
            info.side_effect = [Mock(st_dev=1, st_ino=i) for i in (2, 3)]
            with self.assertRaisesRegex(RuntimeError, "builder changed"):
                guard.main("inside", "stub")
        self.assertEqual(self.calls, [])

    def test_guard_precedes_cache_probe_and_ships_with_source(self):
        script = (GUEST / "build.sh").read_text()
        self.assertLess(script.index('guard check "$BUILDER"'), script.index('! -x "$BUILDER/'))
        self.assertIn("unshare --mount --propagation private", script)
        self.assertIn('guard remove "$BUILDER"', script)
        self.assertNotIn("rm -rf", script)
        self.assertIn("deploy/guest/guard.py", (GUEST / "source.sh").read_text())
