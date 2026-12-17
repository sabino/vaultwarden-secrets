import os, pty, subprocess as sp, select, json, sys
from pathlib import Path

binary = sys.argv[1]
state = sp.check_output(["terraform", "-chdir=tf", "state", "pull"])
for name in [
    "operator",
    "admin",
    "alpha",
    "bravo",
    "dbpw",
    "fixtures/alpha.key",
    "fixtures/bravo.key",
]:
    assert Path(name).read_bytes().strip() not in state
assert not list(Path("tf").glob("*.tfstate*"))
print("Provisioning state omits all seven credential markers.")
ids = json.loads(
    sp.check_output(["terraform", "-chdir=fixtures", "output", "-json", "ids"])
)
for service in ("alpha", "bravo"):
    profile = Path(service + ".toml")
    if not profile.exists():
        sp.run(
            [
                binary,
                "provision",
                "--dir",
                "tf",
                "profile",
                service,
                "--bw",
                str(Path("bw-test").resolve()),
                "--out",
                str(profile),
            ],
            check=True,
        )
        with profile.open("a") as f:
            for name, item in ids.items():
                f.write(f'\n[items.{name}]\nid="{item}"\nfield="password"\n')
    cmd = [binary, "--config", str(profile)]
    if not Path(service + ".toml.store/account.enc").exists():
        pid, fd = pty.fork()
        if pid == 0:
            os.execve(binary, cmd + ["enroll"], {})
        seen = b""
        for prompt, filename in [
            (b"client_secret only: ", "fixtures/" + service + ".key"),
            (b"master password: ", service),
        ]:
            while prompt not in seen:
                assert select.select([fd], [], [], 10)[0]
                seen += os.read(fd, 1024)
            os.write(fd, Path(filename).read_bytes().strip() + b"\n")
        result = os.waitpid(pid, 0)[1]
        if result:
            sys.exit("enrollment failed: " + service)
        os.close(fd)
    for target in ids:
        proc = sp.run(
            cmd
            + [
                "run",
                target,
                "--",
                "/usr/bin/python3",
                "-c",
                f'import sys; assert sys.stdin.read()=="test-only-{target}";print("received")',
            ],
            capture_output=True,
            env={},
        )
        print(service, target, proc.returncode)
        if target == service:
            assert proc.returncode == 0 and proc.stdout == b"received\n"
        else:
            assert (
                proc.returncode != 0
                and proc.stdout == b""
                and b"bw get failed" in proc.stderr
            )
