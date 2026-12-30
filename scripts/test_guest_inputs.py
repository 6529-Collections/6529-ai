"""Exercise guest cache and copyright decisions with in-memory fixtures."""

import importlib.util
from io import BytesIO
from pathlib import Path
import tarfile
import unittest
from unittest.mock import MagicMock

GUEST = Path(__file__).resolve().parents[1] / "deploy" / "guest"
spec = importlib.util.spec_from_file_location("guest_inputs", GUEST / "inputs.py")
inputs = importlib.util.module_from_spec(spec)
spec.loader.exec_module(inputs)


def file(data):
    path = MagicMock()
    path.is_symlink.return_value = False
    path.is_file.return_value = True
    path.stat.return_value.st_size = len(data)
    path.read_bytes.return_value = data
    path.open.side_effect = lambda mode: BytesIO(data)
    return path


def collect(entries, *names):
    stream = BytesIO()
    with tarfile.open(fileobj=stream, mode="w") as archive:
        for path, value in entries:
            member = tarfile.TarInfo("./usr/share/doc/" + path)
            if isinstance(value, bytes):
                member.size = len(value)
                archive.addfile(member, BytesIO(value))
            else:
                member.type, member.linkname = value
                archive.addfile(member)
    stream.seek(0)
    with tarfile.open(fileobj=stream, mode="r:") as archive:
        return {name: source.read() for name, source in inputs.copyrights(archive, names)}


def folder(files):
    root, manifest, directory = MagicMock(), MagicMock(), MagicMock()
    root.__truediv__.side_effect = {"manifest.txt": manifest, "copyright": directory}.__getitem__
    manifest.read_text.return_value = "linux example\npackages:\n  base 1\n  alias 1\n"
    directory.is_symlink.return_value = False
    directory.iterdir.side_effect = lambda: [Path(name) for name in files]
    directory.__truediv__.side_effect = lambda key: files[str(key)]
    return root


class GuestInputs(unittest.TestCase):
    def test_cache_depends_on_source_config_recipe_and_builder(self):
        items = [b"linux", b"config", b"recipe"]
        key = inputs.cache_key("x86_64", "builder", *map(file, items))
        image, config = file(b"kernel"), file(b"effective config")
        stamp = file(inputs.record(key, image, config).encode())
        self.assertTrue(inputs.reusable(key, image, config, stamp))
        for i in range(len(items)):
            changed = items.copy()
            changed[i] += b" updated"
            other = inputs.cache_key("x86_64", "builder", *map(file, changed))
            self.assertFalse(inputs.reusable(other, image, config, stamp))
        for arch, base in (("aarch64", "builder"), ("x86_64", "other")):
            other = inputs.cache_key(arch, base, *map(file, items))
            self.assertFalse(inputs.reusable(other, image, config, stamp))

    def test_incomplete_or_changed_outputs_never_hit(self):
        image, config = file(b"kernel"), file(b"config")
        stamp = file(inputs.record("key", image, config).encode())
        for i in range(3):
            missing, link = file(b"missing"), file(b"link")
            missing.is_file.return_value = False
            link.is_symlink.return_value = True
            for bad in (missing, link, file(b""), file(b"changed")):
                outputs = [image, config, stamp]
                outputs[i] = bad
                self.assertFalse(inputs.reusable("key", *outputs))
        with self.assertRaises(ValueError):
            inputs.record("key", image, file(b""))

    def test_package_names_survive_directory_file_and_hard_links(self):
        entries = [
            ("libgcc-s1", (tarfile.SYMTYPE, "gcc-14-base")),
            ("second", (tarfile.SYMTYPE, "libgcc-s1")),
            ("hard/copyright", (tarfile.LNKTYPE, "./usr/share/doc/gcc-14-base/copyright")),
            ("other/copyright", (tarfile.SYMTYPE, "../second/copyright")),
            ("gcc-14-base/copyright", b"notice"),
        ]
        names = ["gcc-14-base", "libgcc-s1", "second", "hard", "other"]
        self.assertEqual(collect(entries, *names), dict.fromkeys(names, b"notice"))

    def test_missing_ambiguous_or_external_notices_stop_collection(self):
        for entries in (
            [], [("base/copyright", b"")],
            [("base", (tarfile.SYMTYPE, "../elsewhere"))],
            [("base", (tarfile.SYMTYPE, "/elsewhere"))],
            [("base", (tarfile.SYMTYPE, "second")), ("second", (tarfile.SYMTYPE, "base"))],
            [("base/copyright", (tarfile.LNKTYPE, "./other/copyright"))],
            [("base/copyright", (tarfile.FIFOTYPE, ""))],
            [("base/copyright", (tarfile.LNKTYPE, "./usr/share/doc/other/copyright")),
             ("other/copyright", (tarfile.SYMTYPE, "../base/copyright"))],
            [("base/./copyright", b"one"), ("base/copyright", b"two")],
            [("base", (tarfile.SYMTYPE, "missing/../other")), ("other/copyright", b"text")],
            [("base/copyright", b"one"), ("base/copyright", b"two")],
        ):
            with self.subTest(entries=entries), self.assertRaises(ValueError):
                collect(entries, "base")

    def test_errors_identify_the_package_or_manifest(self):
        with self.assertRaisesRegex(ValueError, "base links outside"):
            collect([("base/copyright", (tarfile.LNKTYPE, "./other/copyright"))], "base")
        root = folder({})
        manifest = root / "manifest.txt"
        manifest.__str__.return_value = "arm/manifest.txt"
        for body in ("linux example", "packages:\npackages:"):
            manifest.read_text.return_value = body
            with self.assertRaisesRegex(ValueError, "arm/manifest.txt"):
                inputs.verify([root])

    def test_package_list_bounds_output_names(self):
        self.assertEqual(inputs.packages(["libc6 1", "g++ 2"]), {"libc6", "g++"})
        for rows in ([], ["../escape 1"], ["/absolute 1"], ["missing-version"]):
            with self.assertRaises(ValueError):
                inputs.packages(rows)

    def test_verify_each_image_before_combining_licenses(self):
        first = folder({"base": file(b"text"), "alias": file(b"text")})
        inputs.verify([first, folder({"base": file(b"text"), "alias": file(b"text")})])
        for other in ({"base": file(b"text")}, {"base": file(b"text"), "alias": file(b"different")}):
            with self.assertRaises(ValueError):
                inputs.verify([first, folder(other)])

    def test_scripts_guard_cache_and_publish_helpers(self):
        build = (GUEST / "build.sh").read_text()
        for call in ('guard check "$SRC"', 'guard remove "$SRC"', 'inputs reuse', 'inputs save'):
            self.assertEqual(build.count(call), 1, call)
        self.assertLess(build.index('guard check "$SRC"'), build.index("inputs reuse"))
        self.assertLess(build.index('guard remove "$SRC"'), build.index("in_builder make"))
        self.assertLess(build.index("the kernel build failed"), build.index("inputs save"))
        self.assertIn('"$KERNEL_TAR" "$KERNEL_CONFIG" "$REPO/deploy/guest/build.sh"', build)
        self.assertIn('inputs collect "$ROOT_TAR" "$WORK/packages.txt"', build)
        source = (GUEST / "source.sh").read_text()
        self.assertLess(source.index('verify "$X86" "$ARM"'), source.index('mkdir -p "$REL"'))
        self.assertIn('cp "$REPO/deploy/guest/inputs.py"', source)
