"""Exercise the release installer against a throwaway HTTP release server and binary."""

import gzip
import hashlib
import io
import os
from pathlib import Path
import platform
import pty
import subprocess
import tarfile
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


INSTALLER = Path(__file__).resolve().with_name("install.sh")
SYSTEM = {"Linux": "unknown-linux-gnu", "Darwin": "apple-darwin"}
PROCESSOR = {"x86_64": "x86_64", "arm64": "aarch64", "aarch64": "aarch64"}
ASSET = f"orcargo-{PROCESSOR[platform.machine()]}-{SYSTEM[platform.system()]}.tar.gz"


def fake_binary(version):
    return f"#!/bin/sh\nprintf '%s\\n' 'orcargo {version}'\n".encode()


def archive(version):
    binary = fake_binary(version)
    stream = io.BytesIO()
    with tarfile.open(fileobj=stream, mode="w") as package:
        member = tarfile.TarInfo("orcargo")
        member.size, member.mode = len(binary), 0o755
        package.addfile(member, io.BytesIO(binary))
    return gzip.compress(stream.getvalue(), mtime=0)


class Releases(BaseHTTPRequestHandler):
    latest = "0.10.0"
    asset_version = latest
    corrupt_checksum = False
    stuck = False
    given_up = threading.Event()
    paths = []

    def do_GET(self):
        self.paths.append(self.path)
        tag = f"v{self.latest}"
        if self.path == "/releases/latest":
            self.send_response(302)
            self.send_header("Location", f"/releases/tag/{tag}")
            self.end_headers()
            return
        package = archive(self.asset_version)
        digest = "0" * 64 if self.corrupt_checksum else hashlib.sha256(package).hexdigest()
        responses = {
            f"/releases/tag/{tag}": b"Published release",
            f"/releases/download/{tag}/{ASSET}": package,
            f"/releases/download/{tag}/SHA256SUMS": f"{digest}  {ASSET}\n".encode(),
        }
        if self.path in responses:
            self.send_response(200)
            self.end_headers()
            if self.stuck and self.path.endswith(ASSET):
                # A connection that died: half of the file, and then nothing.
                self.wfile.write(package[: len(package) // 2])
                self.wfile.flush()
                self.given_up.wait()
                return
            self.wfile.write(responses[self.path])
        else:
            self.send_error(404)

    def log_message(self, *_):
        pass


def verify(server, folder):
    binary = folder / "orcargo"
    old = fake_binary("0.9.0")
    binary.write_bytes(old)
    binary.chmod(0o755)
    env = {**os.environ, "ORCARGO_FOLDER": str(folder),
           "ORCARGO_RELEASES": f"http://127.0.0.1:{server.server_port}/releases"}
    env.pop("ORCARGO_VERSION", None)

    def run(mode, answer=None):
        command = ["sh", str(INSTALLER), mode]
        if answer is None:
            return subprocess.run(command, env=env, stdin=subprocess.DEVNULL,
                                  capture_output=True, text=True, timeout=30)
        master, terminal = pty.openpty()
        try:
            with subprocess.Popen(command, env=env, stdin=terminal, stdout=subprocess.PIPE,
                                  stderr=subprocess.PIPE, text=True) as child:
                os.write(master, answer.encode() + b"\n")
                output, errors = child.communicate(timeout=30)
            return subprocess.CompletedProcess(command, child.returncode, output, errors)
        finally:
            os.close(terminal)
            os.close(master)

    check = run("--check")
    assert check.returncode == 0 and "0.10.0 is available" in check.stdout, check
    assert Releases.paths == ["/releases/latest", "/releases/tag/v0.10.0"]
    assert list(folder.iterdir()) == [binary] and binary.read_bytes() == old
    refused = run("--upgrade")
    assert refused.returncode != 0 and "in a terminal" in refused.stderr, refused
    declined = run("--upgrade", "no")
    assert declined.returncode != 0 and "declined" in declined.stderr and binary.read_bytes() == old

    Releases.corrupt_checksum = True
    damaged = run("--upgrade", "yes")
    assert damaged.returncode != 0 and "checksum" in damaged.stderr and binary.read_bytes() == old
    Releases.corrupt_checksum = False
    Releases.asset_version = "0.10.1"
    mismatch = run("--upgrade", "yes")
    assert mismatch.returncode != 0 and "release tag" in mismatch.stderr and binary.read_bytes() == old
    Releases.asset_version = Releases.latest

    approved = run("--upgrade", "yes")
    assert approved.returncode == 0 and binary.read_bytes() == fake_binary("0.10.0"), approved
    assert list(folder.iterdir()) == [binary]
    current = run("--upgrade")
    assert current.returncode == 0 and "No upgrade available" in current.stdout, current
    Releases.latest = "0.9.0"
    downgrade = run("--upgrade")
    assert downgrade.returncode == 0 and binary.read_bytes() == fake_binary("0.10.0"), downgrade
    Releases.asset_version = Releases.latest
    fresh = folder / "fresh"
    installed = subprocess.run(["sh", str(INSTALLER)],
                               env={**env, "ORCARGO_FOLDER": str(fresh), "ORCARGO_VERSION": "v0.9.0"},
                               capture_output=True, text=True, timeout=30)
    assert installed.returncode == 0 and (fresh / "orcargo").read_bytes() == old, installed

    Releases.stuck = True
    before = sorted(fresh.iterdir())
    try:
        stuck = subprocess.run(["sh", str(INSTALLER)],
                               env={**env, "ORCARGO_FOLDER": str(fresh), "ORCARGO_VERSION": "v0.9.0"},
                               capture_output=True, text=True, timeout=60)
    finally:
        Releases.given_up.set()
    assert stuck.returncode != 0 and "nothing was installed" in stuck.stderr, stuck
    assert sorted(fresh.iterdir()) == before and (fresh / "orcargo").read_bytes() == old
    print("A download that stops halfway ends with a message.")
    print("Read-only check, terminal approval, checksum, pinned version, atomic upgrade and downgrade protection passed.")


if __name__ == "__main__":
    with ThreadingHTTPServer(("127.0.0.1", 0), Releases) as server, tempfile.TemporaryDirectory() as folder:
        thread = threading.Thread(target=server.serve_forever)
        thread.start()
        try:
            verify(server, Path(folder))
        finally:
            server.shutdown()
            thread.join()
