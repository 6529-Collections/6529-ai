"""Exercise a localhost TLS listener without installing a trust setting on the Mac."""

from contextlib import contextmanager
import ctypes
import errno
import hashlib
import ipaddress
import json
import os
from pathlib import Path
import plistlib
import re
import resource
import socket
import ssl
import stat
import subprocess
import sys
import threading
import time
import traceback

OPENSSL = "/opt/homebrew/opt/openssl@3/bin/openssl"
SECURITY = "/usr/bin/security"
LOOPBACK = socket.gethostbyname("localhost")
CASES = ("interrupted", "assertion", "success")


def worker_line(result):
    match = re.search(rb"^TLS worker line ([1-9][0-9]{0,5})$", result.stderr, re.M)
    return int(match[1]) if match else None


def report_stage(name, case="all", result=None):
    """Report source lines without copying paths, command arguments or tracebacks to CI."""
    try:
        yield
    except BaseException as error:
        lines = [n for frame, n in traceback.walk_tb(error.__traceback__) if frame.f_code.co_filename == __file__]
        line = lines[-1]
        if name == "worker":
            print(f"TLS worker line {line}", file=sys.stderr, flush=True)
        else:
            message = f"TLS {name} failed, case {case}, test-macos-tls.py line {line}"
            if result is not None:
                message += f", worker exit {result.returncode}"
                if child := worker_line(result):
                    message += f", worker line {child}"
            print(message, flush=True)
        raise


stage = contextmanager(report_stage)


def run(*args):
    return subprocess.run(args, stdin=subprocess.DEVNULL, capture_output=True, timeout=20)


def trust_digest(domain):
    """Read the user or admin trust settings. Keep only the digest."""
    security = ctypes.CDLL("/System/Library/Frameworks/Security.framework/Security")
    cf = ctypes.CDLL("/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation")
    pointer = ctypes.c_void_p
    export = security.SecTrustSettingsCreateExternalRepresentation
    export.argtypes = [ctypes.c_uint32, ctypes.POINTER(pointer)]
    export.restype = ctypes.c_int32
    cf.CFDataGetLength.argtypes = [pointer]
    cf.CFDataGetLength.restype = ctypes.c_long
    cf.CFDataGetBytePtr.argtypes = [pointer]
    cf.CFDataGetBytePtr.restype = pointer
    cf.CFRelease.argtypes = [pointer]
    cf.CFRelease.restype = None
    data = pointer()
    status = export(domain, ctypes.byref(data))
    if status == -25263:  # errSecNoTrustSettings
        assert not data.value
        return "absent"
    assert status == 0 and data.value
    try:
        size = cf.CFDataGetLength(data)
        assert 0 < size < 4_000_000
        settings = plistlib.loads(ctypes.string_at(cf.CFDataGetBytePtr(data), size))
        assert settings["trustVersion"] == 1 and isinstance(settings["trustList"], dict)
        return hashlib.sha256(plistlib.dumps(settings, fmt=plistlib.FMT_BINARY)).hexdigest()
    finally:
        cf.CFRelease(data)


def snapshot():
    return [trust_digest(0), trust_digest(1)]


def check_keychains(pin):
    for scope in ((), ("/Library/Keychains/System.keychain",)):
        result = run(SECURITY, "find-certificate", "-a", "-p", "-c", "localhost", *scope)
        assert result.returncode == 0 or (result.returncode == 44 and not result.stdout)
        certs = re.findall(rb"-----BEGIN CERTIFICATE-----.*?-----END CERTIFICATE-----", result.stdout, re.S)
        assert not result.stdout.strip() or certs
        for pem in certs:
            assert hashlib.sha256(ssl.PEM_cert_to_DER_cert(pem.decode())).hexdigest() != pin


def generate(folder):
    key, cert = folder / "key.pem", folder / "leaf.pem"
    expires = int(time.time()) + 600
    result = run(
        OPENSSL, "req", "-x509", "-sha256", "-newkey", "rsa:3072", "-noenc",
        "-keyout", key, "-out", cert, "-subj", "/CN=localhost",
        "-not_after", time.strftime("%Y%m%d%H%M%SZ", time.gmtime(expires)),
        "-addext", "subjectAltName=DNS:localhost", "-addext", "basicConstraints=critical,CA:FALSE",
        "-addext", "extendedKeyUsage=serverAuth", "-addext", "keyUsage=critical,digitalSignature,keyEncipherment",
    )
    result.check_returncode()
    assert stat.S_IMODE(key.stat().st_mode) == 0o600
    dates = run(OPENSSL, "x509", "-in", cert, "-noout", "-dates")
    dates.check_returncode()
    start, end = [ssl.cert_time_to_seconds(line.split("=", 1)[1]) for line in dates.stdout.decode().splitlines()]
    assert start <= time.time() < end == expires and 0 < end - start <= 600
    pin = hashlib.sha256(ssl.PEM_cert_to_DER_cert(cert.read_text())).hexdigest()
    (folder / "digest").write_text(pin)
    check_keychains(pin)
    for name in ("localhost", "wrong.invalid"):
        verdict = run(SECURITY, "verify-cert", "-L", "-p", "ssl", "-n", name, "-c", cert)
        assert verdict.returncode > 0
    return cert, key, pin


def exchange(listener, server, client, hostname, digest):
    def serve():
        with listener.accept()[0] as conn:
            conn.settimeout(5)
            try:
                with server.wrap_socket(conn, server_side=True) as secure:
                    secure.sendall(b"ok")
            except ssl.SSLError:
                if hostname == "localhost":
                    raise

    thread = threading.Thread(target=serve)
    thread.start()
    try:
        with socket.create_connection(listener.getsockname(), timeout=5) as sock:
            try:
                with client.wrap_socket(sock, server_hostname=hostname) as secure:
                    assert hostname == "localhost"
                    assert hashlib.sha256(secure.getpeercert(binary_form=True)).hexdigest() == digest
                    assert secure.recv(2) == b"ok"
            except ssl.SSLCertVerificationError as error:
                assert hostname == "wrong.invalid" and error.verify_code == 62
                print("Wrong hostname rejected", flush=True)
    finally:
        thread.join(timeout=10)
        assert not thread.is_alive()


def worker(folder):
    assert folder.resolve(strict=True) == folder and not list(folder.iterdir())
    cert, key, digest = generate(folder)
    with socket.socket() as listener:
        listener.settimeout(5)
        listener.bind((LOOPBACK, 0))
        (folder / "port").write_text(str(listener.getsockname()[1]))
        listener.listen()
        if folder.name == "interrupted":
            os._exit(42)
        server = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
        server.load_cert_chain(cert, key)
        key.unlink()
        client = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
        client.load_verify_locations(cafile=str(cert))
        for name in ("localhost", "wrong.invalid"):
            exchange(listener, server, client, name, digest)
        if folder.name == "assertion":
            raise AssertionError("deliberate fixture failure")


def cleanup(folder, before):
    assert folder.resolve(strict=True) == folder and folder.stat().st_uid == os.getuid()
    cert, key, port = folder / "leaf.pem", folder / "key.pem", folder / "port"
    key.unlink(missing_ok=True)
    cert.unlink(missing_ok=True)
    assert not os.path.lexists(key) and not os.path.lexists(cert)
    if port.exists():
        with socket.socket() as probe:
            probe.settimeout(3)
            assert probe.connect_ex((LOOPBACK, int(port.read_text()))) == errno.ECONNREFUSED
    if (folder / "digest").exists():
        check_keychains((folder / "digest").read_text())
    assert snapshot() == before


def exercise(root):
    with stage("baseline"):
        root.mkdir(mode=0o700)
        before = snapshot()
        (root / "baseline").write_text(json.dumps(before))
    for case in CASES:
        folder = root / case
        with stage("prepare", case):
            folder.mkdir(mode=0o700)
        try:
            with stage("launch", case):
                result = subprocess.run(
                    [sys.executable, "-IB", __file__, case], stdin=subprocess.DEVNULL,
                    stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=60,
                )
            with stage("exercise", case, result):
                assert (folder / "port").is_file() and (folder / "leaf.pem").is_file()
                if case == "interrupted":
                    assert result.returncode == 42 and (folder / "key.pem").is_file()
                else:
                    assert result.stdout == b"Wrong hostname rejected\n"
                    assert not (folder / "key.pem").exists()
                    if case == "assertion":
                        assert result.returncode == 1 and result.stderr.endswith(b"AssertionError: deliberate fixture failure\n")
                        assert worker_line(result) is not None
                    else:
                        assert result.returncode == 0 and not result.stderr
            print("TLS check passed", case, flush=True)
        finally:
            with stage("cleanup", case):
                cleanup(folder, before)
                cleanup(folder, before)
            print("Cleanup passed twice", case, flush=True)


def prepare():
    if not (__debug__ and sys.flags.isolated and sys.dont_write_bytecode):
        sys.exit("Run with python3 -IB and leave assertions on.")
    assert sys.platform == "darwin" and os.getuid() == os.geteuid() != 0
    assert os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
    assert ipaddress.ip_address(LOOPBACK).is_loopback
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    os.umask(0o077)
    root = Path(os.environ["RUNNER_TEMP"]).resolve(strict=True) / "mac-tls-check"
    assert root.resolve() == root
    mode, = sys.argv[1:]
    return root, mode


def main():
    with stage("worker" if len(sys.argv) == 2 and sys.argv[1] in CASES else "setup"):
        root, mode = prepare()
    if mode in CASES:
        with stage("worker", mode):
            worker(root / mode)
    elif mode == "exercise":
        exercise(root)
    elif mode == "check":
        with stage("read baseline"):
            before = json.loads((root / "baseline").read_text())
        for case in CASES:
            with stage("check", case):
                folder = root / case
                if folder.exists():
                    cleanup(folder, before)
        pins = set()
        for case in CASES:
            with stage("check records", case):
                pin = (root / case / "digest").read_text()
                assert pin not in pins and re.fullmatch("[0-9a-f]{64}", pin)
                pins.add(pin)
                assert (root / case / "port").is_file()
        print("Listener, key, certificate and trust checks passed")
    else:
        sys.exit("Choose exercise or check.")


if __name__ == "__main__":
    main()
