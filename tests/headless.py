"""Smoke test terminal enrollment without a desktop, network or real credentials."""
import os
from pathlib import Path
import pty
import select
import subprocess
import sys
import tempfile
import tomllib

binary = str(Path(sys.argv[1]).resolve())
root = Path(__file__).resolve().parents[1]
with tempfile.TemporaryDirectory() as tmp:
    d = Path(tmp)
    text = (root / "examples/config.toml").read_text()
    text = text.replace("automation@example.org", "demo@example.invalid")
    text = text.replace("/usr/local/bin/bw", str(d / "bw"))
    text = text.replace('type = "keyring"', f'type = "local"\ndirectory = "{d}/private"')
    config = d / "config.toml"
    config.write_text(text)
    config.chmod(0o600)
    parsed = tomllib.loads(text)
    stub = (root / "tests/fake-bw.sh").read_text().replace("MODE_HERE", "ok")
    for label, value in {"USER": parsed["client_id"][5:], "ORG": parsed["organization"],
                         "COL": parsed["collection"], "ITEM": parsed["items"]["demo"]["id"]}.items():
        stub = stub.replace(f"@{label}@", value)
    (d / "bw").write_text(stub)
    (d / "bw").chmod(0o700)
    cmd = [binary, "--config", str(config)]
    child, fd = pty.fork()
    if child == 0:
        os.execve(binary, cmd + ["enroll"], {"PATH": "/usr/bin:/bin"})
    seen = b""
    for prompt, value in [(b"client_secret only: ", b"private-test"),
                          (b"master password: ", b"p@ss word ")]:
        while prompt not in seen:
            if not select.select([fd], [], [], 10)[0]:
                raise TimeoutError("prompt unavailable")
            seen += os.read(fd, 1024)
        os.write(fd, value + b"\n")
    assert os.waitpid(child, 0)[1] == 0
    os.close(fd)
    assert b"private-test" not in seen
    subprocess.run(cmd + ["check"], check=True, env={})
    subprocess.run(cmd + ["run", "demo", "--", "/bin/sh", "-c",
                          'test "$(cat)" = field-marker'], check=True, env={})
    subprocess.run(cmd + ["forget"], check=True, env={})
    assert not list((d / "private").iterdir())
    assert subprocess.run(cmd + ["check"], capture_output=True, env={}).returncode != 0
    print("Headless lifecycle passed")
