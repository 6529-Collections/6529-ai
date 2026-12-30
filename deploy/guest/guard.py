"""Guard the dedicated Linux guest build folders in a private mount namespace."""

import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import signal
import stat
import subprocess
import sys
from contextlib import ExitStack

MARK = ".6529-guest"
REPO = Path(__file__).resolve().parents[2]


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def inventory(text):
    """Read every mount, retaining stacked mounts and their kernel IDs."""
    require(text.endswith("\n"), "incomplete mount inventory")
    points = {}
    for line in text.split("\n")[:-1]:
        fields = line.split(" ")
        require(len(fields) >= 10 and fields[-4] == "-" and all(fields)
                and fields[3].startswith("/") and fields[5].split(",")[0] in ("ro", "rw")
                and fields[0].isdecimal() and fields[1].isdecimal()
                and re.fullmatch(r"\d+:\d+", fields[2]), "invalid mount record")
        require(not any(s.startswith(("shared:", "master:", "propagate_from:"))
                        for s in fields[6:-4]), "mount namespace is not private")
        name = re.sub(r"\\(040|011|012|134)", lambda m: chr(int(m[1], 8)), fields[4])
        path = PurePosixPath(name)
        require(name.startswith("/") and not name.startswith("//") and str(path) == name
                and ".." not in path.parts and "\\" not in name and name.isprintable(),
                "ambiguous mount point")
        mid = int(fields[0])
        require(mid > 0 and mid not in points, "ambiguous mount ID")
        points[mid] = path
    require(PurePosixPath("/") in points.values(), "missing root mount")
    return points


def mounts(roots):
    points = inventory(Path("/proc/self/mountinfo").read_bytes().decode("utf-8"))
    return {mid: p for mid, p in points.items() if any(p.is_relative_to(root) for root in roots)}


def identity(path):
    info = path.lstat()
    require(stat.S_ISDIR(info.st_mode) and info.st_uid == 0
            and not info.st_mode & 0o022 and path.resolve(strict=True) == path,
            f"need a dedicated root-owned directory at {path}")
    return [info.st_dev, info.st_ino]


def layout(out, work):
    """Record the directories the next invocation may reuse or replace."""
    builder = work / "builder"
    result = {}
    for parent in (out, work, builder, builder / "build"):
        try:
            identity(parent)
        except FileNotFoundError:
            continue
        for child in parent.iterdir():
            if child == work / MARK:
                continue
            if parent == builder and child.name not in ("dev", "proc", "build"):
                continue
            info = child.lstat()
            if stat.S_ISDIR(info.st_mode):
                result[str(child)] = identity(child)
            else:
                require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1,
                        f"unexpected file at {child}")
    return result


def inspect(roots):
    for path, expected in roots.items():
        require(identity(path) == expected, f"{path} changed")
    return mounts(roots)


def check(roots, prior, target=None):
    require(not inspect(roots), "mount in guest build folders")
    if target is not None:
        try:
            current = identity(target)
        except FileNotFoundError:
            require(str(target) not in prior, f"missing guest directory at {target}")
            return False
        require(prior.get(str(target)) == current, f"unrecognized directory at {target}")
    return True


def use(roots, prior, target, remove):
    out, work = roots
    build = work / "builder" / "build"
    require(target in (work / "builder", out / "copyright", work / "doc", build / "pack")
            or (target.parent == build and re.fullmatch(r"linux-[0-9][0-9A-Za-z._-]*", target.name)),
            "unexpected build directory")
    if check(roots, prior, target):
        if remove:
            shutil.rmtree(target)
        else:
            return prior[str(target)]


def command(*args):
    subprocess.run(args, check=True)


def inside(roots, args):
    """Release only mounts acquired here and still visible under the same ID."""
    _, work = roots
    builder = work / "builder"
    owned = {}
    check(roots, {})
    original = identity(builder)
    failure = None
    try:
        for name, options in (("dev", ("--bind", "/dev")), ("proc", ("-t", "proc", "proc"))):
            target = builder / name
            identity(target)
            require(identity(builder) == original and inspect(roots) == owned, "mounts changed before setup")
            command("mount", *options, target)
            current = inspect(roots)
            added = current.keys() - owned.keys()
            require(len(added) == 1 and current == {**owned, next(iter(added)): target},
                    "unexpected mount after setup")
            owned[next(iter(added))] = target
        require(identity(builder) == original and inspect(roots) == owned, "mounts changed before chroot")
        command("chroot", builder, *args)
    except BaseException as exc:
        failure = exc
    finally:
        errors = []
        for mid, target in reversed(list(owned.items())):
            try:
                current = inspect(roots)
                require(identity(builder) == original and current.get(mid) == target
                        and sum(p.is_relative_to(target) or target.is_relative_to(p)
                                for p in current.values()) == 1,
                        f"mount changed at {target}")
                command("umount", target)
            except (OSError, RuntimeError, ValueError, SystemExit, subprocess.CalledProcessError) as exc:
                errors.append(str(exc))
        try:
            check(roots, {})
            require(identity(builder) == original, "builder changed during cleanup")
        except (OSError, RuntimeError, ValueError, SystemExit) as exc:
            errors.append(str(exc))
        if errors:
            print("Guest mount cleanup failed:", *errors, file=sys.stderr)
            if failure is None:
                raise RuntimeError("cannot verify guest mount cleanup")
    if failure is not None:
        raise failure


def claim(marker, stamp, empty):
    try:
        status = marker.lstat()
    except FileNotFoundError:
        require(empty, "unrecognized guest folders, choose empty directories")
        mode = "x"
    else:
        require(stat.S_ISREG(status.st_mode) and status.st_uid == 0 and status.st_nlink == 1
                and not status.st_mode & 0o022 and json.loads(marker.read_text()) == stamp,
                "guest folders changed or interrupted, use fresh directories")
        mode = "w"
    # A hard stop leaves no reusable stamp, even if the namespace disappeared.
    with marker.open(mode) as state:
        state.write("null\n")
        state.flush()
        os.fsync(state.fileno())


def preflight(out, work):
    require(not mounts([out, work]), "mount in guest build folders")
    try:
        (work / MARK).lstat()
    except FileNotFoundError:
        for path in (out, work):
            try:
                identity(path)
            except FileNotFoundError:
                continue
            require(all(p == work for p in path.iterdir()), "choose empty guest folders")
    else:
        identity(out)
        identity(work)


def lock_folders(stack, out, work):
    import fcntl

    roots = {}
    fds = []
    for path in (out, work):
        path.mkdir(mode=0o700, parents=True, exist_ok=True)
        roots[path] = identity(path)
        # Keep both locks in the build shell, but leave low descriptors
        # free for mmdebstrap hooks. Some /bin/sh versions only redirect
        # to a single digit. Duplicate into a free slot without overwriting one.
        opened = os.open(path, os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            fd = fcntl.fcntl(opened, fcntl.F_DUPFD_CLOEXEC, 100)
            stack.callback(os.close, fd)
        except OSError as error:
            raise OSError(
                f"cannot reserve a guest lock descriptor at 100 or above, check the open file limit: {error}"
            ) from error
        finally:
            os.close(opened)
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        info = os.fstat(fd)
        require([info.st_dev, info.st_ino] == roots[path], "guest folder changed before lock")
        fds.append(fd)
    return roots, fds


def begin(roots):
    """Claim only an empty pair or the exact layout of a completed build."""
    out, work = roots
    check(roots, {})
    marker = work / MARK
    prior = layout(out, work)
    stamp = {"roots": {str(k): v for k, v in roots.items()}, "dirs": prior}
    claim(marker, stamp, not any(work.iterdir()) and all(p == work for p in out.iterdir()))
    return marker, stamp


def run(output, custom, previous):
    namespace = os.readlink("/proc/self/ns/mnt")
    require(all(re.fullmatch(r"mnt:\[\d+\]", value) for value in (previous, namespace))
            and namespace != previous,
            "cannot verify a separate mount namespace")
    out = Path(output).absolute()
    work = Path(custom).absolute() if custom else out / "work"
    require(out != Path("/") and not out.is_relative_to(work)
            and (work == out / "work" or not work.is_relative_to(out)), "unsafe guest folder layout")
    for path in (out, work):
        require(path == path.resolve() and re.fullmatch(r"/[a-zA-Z0-9_./+-]+", str(path)),
                f"use an unambiguous guest folder path: {path}")
        for parent in path.parents:
            try:
                info = parent.lstat()
            except FileNotFoundError:
                continue
            require(info.st_uid == 0 and (not info.st_mode & 0o022 or info.st_mode & stat.S_ISVTX),
                    f"untrusted guest folder parent at {parent}")
    preflight(out, work)
    with ExitStack() as stack:
        roots, fds = lock_folders(stack, out, work)
        marker, stamp = begin(roots)
        stamp["namespace"] = namespace
        env = dict(os.environ, OUT=str(out), WORK=str(work), REPO=str(REPO),
                   GUEST_STATE=json.dumps(stamp), GUEST_LOCKS=json.dumps(fds))
        env.pop("GUEST_BUILDER", None)
        check(roots, {})
        with subprocess.Popen(["bash", "-euo", "pipefail", "-c",
                               'source "$REPO/deploy/guest/build.sh"; build_guest'],
                              pass_fds=fds, env=env, start_new_session=True) as child:
            try:
                code = child.wait()
                if code:
                    raise subprocess.CalledProcessError(code, "guest build")
            except BaseException:
                if child.poll() is None:
                    os.killpg(child.pid, signal.SIGTERM)
                    child.wait()
                try:
                    check(roots, {})
                except (OSError, RuntimeError) as exc:
                    print(f"Cannot verify the guest folders: {exc}", file=sys.stderr)
                raise
        check(roots, {})
        del stamp["namespace"]
        stamp["dirs"] = layout(out, work)
        marker.write_text(json.dumps(stamp) + "\n")


def main(action, *args):
    if action == "run":
        run(*args)
        return
    stamp = json.loads(os.environ["GUEST_STATE"])
    require(os.readlink("/proc/self/ns/mnt") == stamp["namespace"], "mount namespace changed")
    roots = {Path(k): v for k, v in stamp["roots"].items()}
    for expected, fd in zip(roots.values(), json.loads(os.environ["GUEST_LOCKS"]), strict=True):
        info = os.fstat(fd)
        require([info.st_dev, info.st_ino] == expected, "guest directory lock changed")
    builder = list(roots)[1] / "builder"
    prior = stamp["dirs"]
    if action == "created":
        check(roots, {})
        print(json.dumps(identity(builder)))
        return
    if "GUEST_BUILDER" in os.environ:
        pinned = json.loads(os.environ["GUEST_BUILDER"])
        require(identity(builder) == pinned, "builder changed")
        if os.environ.get("GUEST_REBUILT"):
            prior = {k: v for k, v in prior.items() if not Path(k).is_relative_to(builder)}
    if action == "inside":
        require("GUEST_BUILDER" in os.environ, "missing builder identity")
        inside(roots, args)
    elif action == "check" and not args:
        check(roots, stamp["dirs"])
    elif action in ("check", "remove") and len(args) == 1:
        result = use(roots, prior, Path(args[0]), action == "remove")
        if action == "check" and Path(args[0]) == builder:
            print(json.dumps(result))
    else:
        raise RuntimeError("unknown guest operation")


def interrupted(number, _frame):
    raise SystemExit(128 + number)


if __name__ == "__main__":
    for sig in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(sig, interrupted)
    try:
        main(*sys.argv[1:])
    except subprocess.CalledProcessError as error:
        sys.exit(error.returncode if error.returncode > 0 else 128 - error.returncode)
    except (OSError, ValueError, RuntimeError) as error:
        sys.exit(f"Guest build stopped: {error}")
