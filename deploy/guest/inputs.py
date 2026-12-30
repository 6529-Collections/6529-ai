"""Check guest kernel inputs and collect Debian notices from the guest archive."""

import hashlib
from pathlib import Path, PurePosixPath
import re
import shutil
import sys
import tarfile


def digest(path):
    sha = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            sha.update(chunk)
    return sha.hexdigest()


def cache_key(arch, base, *inputs):
    values = [arch, base, *(digest(path) for path in inputs)]
    return hashlib.sha256("\n".join(values).encode()).hexdigest()


def complete(path):
    return not path.is_symlink() and path.is_file() and path.stat().st_size > 0


def record(key, kernel, config):
    if not complete(kernel) or not complete(config):
        raise ValueError("incomplete kernel build")
    return f"{key}\n{digest(kernel)}\n{digest(config)}\n"


def reusable(key, kernel, config, stamp):
    if not all(map(complete, (kernel, config, stamp))):
        return False
    expected = record(key, kernel, config).encode()
    return stamp.stat().st_size == len(expected) and stamp.read_bytes() == expected


def packages(lines):
    names = set()
    for row in lines:
        fields = row.split()
        if len(fields) != 2 or not re.fullmatch(r"[a-z0-9][a-z0-9+.-]+", fields[0]):
            raise ValueError("invalid Debian package list")
        names.add(fields[0])
    if not names:
        raise ValueError("empty Debian package list")
    return names


DOC = PurePosixPath("usr/share/doc")


def notice(index, package):
    """Resolve links inside the archive. Never extract or open a link on the host."""
    pending = [package, "copyright"]
    path = DOC
    links = set()
    while pending:
        part = pending.pop(0)
        if part == "..":
            if path == DOC:
                raise ValueError(f"{package} links outside the guest docs")
            path = path.parent
            continue
        path /= part
        if path not in index:
            break
        member = index[path]
        if member is None or member.isdir():
            continue
        if member.issym() or member.islnk():
            if path in links or len(links) >= 40:
                raise ValueError(f"cyclic copyright link for {package}")
            links.add(path)
            target = PurePosixPath(member.linkname)
            if target.is_absolute() or not target.parts:
                raise ValueError(f"invalid copyright link for {package}")
            if member.islnk():
                # Tar hard links start at the archive root.
                if not target.is_relative_to(DOC):
                    raise ValueError(f"{package} links outside the guest docs")
                target = target.relative_to(DOC)
                path = DOC
            else:
                path = path.parent
            pending = list(target.parts) + pending
        elif member.isfile() and not pending and member.size:
            return member
        else:
            break
    raise ValueError(f"missing or invalid copyright for {package}")


def copyrights(archive, names):
    index = {}
    for member in archive:
        path = PurePosixPath(member.name)
        if path != DOC and path.is_relative_to(DOC):
            if index.get(path) is not None or ".." in path.parts:
                raise ValueError("ambiguous guest documentation path")
            index[path] = member
            # A tar can omit entries for directories that contain files.
            for parent in path.parents:
                if parent == DOC or parent in index:
                    break
                index[parent] = None
    for name in sorted(names):
        with archive.extractfile(notice(index, name)) as source:
            yield name, source


def verify(folders):
    seen = {}
    for folder in folders:
        path = folder / "manifest.txt"
        manifest = path.read_text().splitlines()
        if manifest.count("packages:") != 1:
            raise ValueError(f"expected one package list in {path}")
        names = packages(manifest[manifest.index("packages:") + 1:])
        directory = folder / "copyright"
        if directory.is_symlink() or {p.name for p in directory.iterdir()} != names:
            raise ValueError("guest copyright list differs from the package manifest")
        for name in sorted(names):
            entry = directory / name
            if not complete(entry):
                raise ValueError(f"invalid guest copyright for {name}")
            checksum = digest(entry)
            if seen.setdefault(name, checksum) != checksum:
                raise ValueError(f"the guest copyright files differ for {name}")


def main(action, *args):
    if action == "key":
        print(cache_key(*args[:2], *map(Path, args[2:])))
    elif action in ("reuse", "save"):
        key, image, directory = args
        src = Path(directory)
        kernel, config, stamp = src / image, src / ".config", src / ".guest-kernel"
        if action == "reuse":
            print("yes" if reusable(key, kernel, config, stamp) else "no")
        else:
            value = record(key, kernel, config)
            with stamp.open("x") as output:
                output.write(value)
    elif action == "collect":
        root, listing, destination = map(Path, args)
        names = packages(listing.read_text().splitlines())
        with tarfile.open(root, "r:") as archive:
            for name, source in copyrights(archive, names):
                with (destination / name).open("xb") as output:
                    shutil.copyfileobj(source, output)
                (destination / name).chmod(0o644)
    elif action == "verify":
        verify(map(Path, args))
    else:
        raise ValueError("unknown guest input check")


if __name__ == "__main__":
    try:
        main(*sys.argv[1:])
    except (OSError, ValueError, tarfile.TarError) as error:
        sys.exit(f"Guest input check failed: {error}")
