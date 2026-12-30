"""Guest folder decisions with invented mount tables and no host operations."""

import importlib.util
import io
import os
from pathlib import Path, PurePosixPath
import signal
import stat
import subprocess
import sys
import unittest
from unittest.mock import Mock, call, patch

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

    def test_lock_descriptors_and_failure_cleanup(self):
        for failure in ("none", "contention", "limit"):
            locks = Mock(LOCK_EX=2, LOCK_NB=4, F_DUPFD_CLOEXEC=1030)
            locks.fcntl.side_effect = [100, OSError("limit") if failure == "limit" else 101]
            if failure == "contention":
                locks.flock.side_effect = [None, BlockingIOError]
            with self.subTest(failure=failure), patch.dict(sys.modules, {"fcntl": locks}), \
                    patch.object(os, "O_DIRECTORY", 1, create=True), \
                    patch.object(os, "O_NOFOLLOW", 2, create=True), \
                    patch.object(os, "open", side_effect=[3, 3]), \
                    patch.object(os, "close") as close, \
                    patch.object(os, "fstat", return_value=Mock(st_dev=1, st_ino=9)), \
                    patch.object(Path, "mkdir"):
                with guard.ExitStack() as stack:
                    if failure == "none":
                        _, fds = guard.lock_folders(stack, Path("out"), Path("work"))
                        self.assertEqual(fds, [100, 101])
                    else:
                        with self.assertRaises(OSError) as error:
                            guard.lock_folders(stack, Path("out"), Path("work"))
                        if failure == "limit":
                            self.assertIn("open file limit", str(error.exception))
                        else:
                            self.assertIsInstance(error.exception, BlockingIOError)
                    self.assertEqual(close.call_args_list, [call(3), call(3)])
                self.assertEqual(locks.fcntl.call_args_list, [call(3, 1030, 100)] * 2)
                held = [100] if failure == "limit" else [100, 101]
                self.assertEqual(locks.flock.call_args_list, [call(fd, 6) for fd in held])
                self.assertEqual(close.call_args_list[2:], [call(fd) for fd in reversed(held)])

    def test_repeat_bootstrap_accepts_the_stamped_nested_work_folder(self):
        out = Path("cache/guest-build")
        work = out / "work"
        marker = work / guard.MARK
        entries = {out: [], work: []}
        directory = Mock(st_mode=stat.S_IFDIR | 0o700)
        regular = Mock(st_mode=stat.S_IFREG | 0o600, st_uid=0, st_nlink=1)

        def status(path):
            if path == marker and marker not in entries[work]:
                raise FileNotFoundError
            return directory if path in entries else regular

        def create(path, **_):
            entries.setdefault(path, [])
            if path == work and work not in entries[out]:
                entries[out].append(work)

        locks = Mock(LOCK_EX=2, LOCK_NB=4, F_DUPFD_CLOEXEC=1030)
        locks.fcntl.side_effect = [100, 101] * 2
        with patch.dict(sys.modules, {"fcntl": locks}), \
                patch.object(os, "O_DIRECTORY", 1, create=True), \
                patch.object(os, "O_NOFOLLOW", 2, create=True), \
                patch.object(os, "open", return_value=3), patch.object(os, "close"), \
                patch.object(os, "fstat", return_value=Mock(st_dev=1, st_ino=9)), \
                patch.object(Path, "lstat", status), patch.object(Path, "mkdir", create), \
                patch.object(Path, "iterdir", lambda p: iter(entries.get(p, []))), \
                patch.object(Path, "open", unittest.mock.mock_open()) as opened, \
                patch.object(Path, "read_text") as read:
            for mode in ("x", "w"):
                guard.preflight(out, work)
                with guard.ExitStack() as stack:
                    roots, _ = guard.lock_folders(stack, out, work)
                    guard.check(roots, {})
                    stamp = {"roots": {str(k): v for k, v in roots.items()}, "dirs": guard.layout(out, work)}
                    empty = not any(work.iterdir()) and all(p == work for p in out.iterdir())
                    guard.claim(marker, stamp, empty)
                    opened.assert_called_with(mode)
                    if mode == "x":
                        entries[out].extend([out / "vmlinux", out / "rootfs.ext4"])
                        entries[work].extend([marker, work / "builder"])
                        entries[work / "builder"] = []
                        stamp["dirs"] = guard.layout(out, work)
                        read.return_value = guard.json.dumps(stamp)
            self.assertEqual(locks.flock.call_count, 4)
            read.return_value = "null"
            with self.assertRaisesRegex(RuntimeError, "interrupted"):
                guard.claim(marker, stamp, False)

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


class GuestCompatibility(unittest.TestCase):
    @unittest.skipUnless(sys.platform == "linux", "Linux descriptor inheritance")
    def test_shell_hook_can_use_a_single_digit_descriptor(self):
        import fcntl

        # Stand-ins for the directories. Only duplication and inheritance
        # use real descriptors, all pointing to the test's stdout.
        with guard.ExitStack() as stack:
            with patch.object(Path, "mkdir"), patch.object(guard, "identity", return_value=[1, 9]), \
                    patch.object(os, "open", side_effect=lambda *_: os.dup(1)), \
                    patch.object(os, "fstat", return_value=Mock(st_dev=1, st_ino=9)), \
                    patch.object(fcntl, "flock"):
                _, fds = guard.lock_folders(stack, Path("out"), Path("work"))
            # Simulate a hook which allocates six descriptors before /bin/sh.
            stub = """
import os, sys
for fd in sys.argv[1:]:
    os.fstat(int(fd))
for _ in range(6):
    hook = os.dup(1)
assert hook < 10
os.set_inheritable(hook, True)
os.execv("/bin/sh", ["sh", "-c", f"printf ok >&{hook}"])
"""
            result = subprocess.run(
                ["bash", "--noprofile", "--norc", "-c", 'exec "$@"', "stub",
                 sys.executable, "-I", "-c", stub, *map(str, fds)],
                pass_fds=fds, capture_output=True, timeout=10, check=True, env={"PATH": os.defpath},
            )
            self.assertEqual(result.stdout, b"ok")

    def test_bootstrap_repeats_after_the_service_takes_ownership_of_host(self):
        bash = os.environ.get("GUEST_TEST_BASH", "") if os.name == "nt" else "/bin/bash"
        if not Path(bash).is_file():
            self.skipTest("needs Bash")
        script = (GUEST.parent / "aws" / "bootstrap.sh").read_text()
        start = script.index("make_guest_image() {")
        function = script[start:script.index("\n}", start) + 2]
        # Run just the function with shell builtins and no external commands.
        self.assertEqual(function.count('"$REPO/deploy/guest/build.sh"'), 1)
        function = function.replace('"$REPO/deploy/guest/build.sh"', "stub_build")
        function = function.replace('"$DATA/guest-build.log"', "/dev/null")
        stubs = """
set -euo pipefail
PATH=/no-commands
DATA=/fixture
exec 3>&1
log() { :; }
grep() { :; }
die() { exit 23; }
install() { printf 'install %s\\n' "$*"; }
stub_build() {
  printf 'build %s %s\\n' "$1" "$WORK" >&3
  [[ $1 != "$DATA/host/"* && $WORK != "$DATA/host/"* || $owner == root ]] || return 1
  [[ $state == clean ]]
}
owner=root
state=clean
"""
        sequence = """
make_guest_image
owner=service
make_guest_image
state=interrupted
make_guest_image
"""
        result = subprocess.run([bash, "--noprofile", "--norc", "-s"], text=True,
                                env={"PATH": os.defpath}, input=stubs + function + sequence,
                                capture_output=True, timeout=10)
        self.assertEqual(result.returncode, 23, result.stderr)
        out = "/fixture/cache/guest-build"
        build = f"build {out} {out}/work"
        installed = [build, "install -d /fixture/host/kernels /fixture/host/images",
                     f"install -m 644 {out}/vmlinux /fixture/host/kernels/vmlinux",
                     f"install -m 644 {out}/rootfs.ext4 /fixture/host/images/ai6529-guest.ext4"]
        self.assertEqual(result.stdout.splitlines(), installed * 2 + [build])
