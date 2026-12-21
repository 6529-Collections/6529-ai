"""Package native test builds without models, engines, a VM or a developer identity."""
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile


def run(*args, **kwargs):
    return subprocess.run(args, check=True, timeout=300, **kwargs)


def reject(cli, reason, home, *args):
    output = subprocess.run([cli, "update", *args], check=False, timeout=60,
                            capture_output=True, text=True, env={**os.environ, "HOME": str(home)})
    if output.returncode != 1 or reason not in output.stderr:
        sys.exit(f"Unexpected decision from update {args[0]}: {output.stderr}")


def package(repo, target, out, version, base):
    for name in ("Cargo.toml", "Cargo.lock"):
        contents = Path(name).read_text()
        if name == "Cargo.toml":
            contents = contents.replace(f'version = "{base}"', f'version = "{version}"', 1)
        else:
            contents, count = re.subn(
                r'(?m)^(name = "ai-[^"]+"\nversion = ")' + re.escape(base) + '"$',
                lambda match: match[1] + version + '"', contents)
            if not count:
                sys.exit("No workspace versions in Cargo.lock")
        (repo / name).write_text(contents)
    subprocess.run(["cargo", "build", "--locked", "-p", "ai-cli", "-p", "ai-service",
                    "-p", "ai-mac-app"], cwd=repo, env={**os.environ, "CARGO_TARGET_DIR": str(target)},
                   check=True, timeout=2400)
    stage = out / "stage/macos-arm64"
    (stage / "bin").mkdir(parents=True)
    (stage / "build-info.json").write_text('{"qualification":true}\n')
    for name in ("6529-ai-app", "6529-ai-cli", "6529-ai"):
        dest = stage / "bin" / name
        shutil.copy2(target / "debug" / name, dest)
        run("/usr/bin/codesign", "--force", "--sign", "-", dest)
    run("bash", "deploy/release/package-macos.sh", cwd=repo, env={**os.environ, "OUT": str(out)})
    image = out / "dist" / f"6529-ai-{version}-macos-arm64.dmg"
    mount = out / "mount"
    mount.mkdir()
    run("/usr/bin/hdiutil", "attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint", mount, image)
    app = out / "6529 AI.app"
    try:
        run("/usr/bin/ditto", mount / app.name, app)
    finally:
        run("/usr/bin/hdiutil", "detach", "-force", mount)
    run("/usr/bin/codesign", "--force", "--sign", "-", app)
    run("/usr/bin/codesign", "--verify", "--deep", "--strict", app)
    cli = app / "Contents/Resources/6529-ai/bin/6529-ai-cli"
    reject(cli, "Gatekeeper", out, "check-disk-image", image)
    reject(cli, "no Developer ID team", out, "install-ready")
    program = cli.with_name("6529-ai")
    if run(program, "--version", capture_output=True, text=True).stdout.strip() != f"6529-ai {version}":
        sys.exit("The packaged service reported the wrong version.")
    print(f"Packaged {version}. Gatekeeper and Developer ID checks rejected the test release.", flush=True)


def main():
    if sys.platform != "darwin" or platform.machine() != "arm64":
        sys.exit("This test needs an Apple silicon Mac.")
    with tempfile.TemporaryDirectory(prefix="AI α ") as tmp:
        root = Path(tmp)
        repo = root / "source"
        repo.mkdir()
        archive = root / "source.tar"
        run("git", "archive", "--format=tar", "-o", archive, "HEAD")
        run("tar", "-xf", archive, "-C", repo)
        base = re.search(r'(?m)^version = "([^"]+)"', Path("Cargo.toml").read_text())[1]
        for version in ("0.0.901", "0.0.902", "0.0.905"):
            package(repo, root / "target", root / version, version, base)
        # A previous run could have left another image at the old mountpoint.
        prior = root / "updater/work/mnt"
        prior.mkdir(parents=True)
        image = root / "0.0.901/dist/6529-ai-0.0.901-macos-arm64.dmg"
        run("/usr/bin/hdiutil", "attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint", prior, image)
        device = prior.stat().st_dev
        try:
            result = run("cargo", "test", "-p", "ai-cli", "--locked", "--bin", "6529-ai-cli",
                         "--", "--ignored", "--exact", "updater::macos::tests::packages", "--nocapture",
                         env={**os.environ, "AI_TEST_BUNDLES": tmp}, text=True, stdout=subprocess.PIPE)
            if prior.stat().st_dev != device or not (prior / "6529 AI.app").exists():
                sys.exit("The updater disturbed the previously mounted image.")
            if list(prior.parent.glob("mount-*")):
                sys.exit("The updater left its own mountpoint behind.")
            print("The original image remained mounted throughout both attempts.")
        finally:
            if prior.exists() and prior.stat().st_dev == device and device != prior.parent.stat().st_dev:
                run("/usr/bin/hdiutil", "detach", prior)
        print(result.stdout, flush=True)
        if "test result: ok. 1 passed;" not in result.stdout:
            sys.exit("The packaged test did not run.")


if __name__ == "__main__":
    main()
