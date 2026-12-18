#!/usr/bin/env python3
"""Restricted single-manager CapRover adapter. Keep policy, state and script root-owned."""

import urllib.request, urllib.error, hashlib, http.client, json, os, re, secrets, socket, socketserver, ssl, struct
import subprocess, tempfile, threading, time, uuid
from pathlib import Path

BASE = Path("/etc/vws")
STATE = Path("/var/lib/vws")
HOOK = Path("/captain/vws")
CONTROL = HOOK / "control.sock"
VM = "vws-local:0.4.1"


def digest(data):
    return hashlib.sha256(data).hexdigest()


def save(path, obj):
    with tempfile.NamedTemporaryFile(dir=path.parent, mode="w", delete=False) as f:
        json.dump(obj, f)
        f.flush()
        os.fsync(f.fileno())
    os.replace(f.name, path)


def docker(*args, data=None):
    proc = subprocess.run(
        ["docker", *args],
        input=data,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        timeout=30,
    )
    if proc.returncode:
        raise RuntimeError("docker " + args[0] + " failed")
    return proc.stdout.decode().strip()


def api(path="", body=None):
    host = settings["captain"]
    conn = http.client.HTTPSConnection(host, timeout=60)
    conn.sock = ssl.create_default_context().wrap_socket(
        socket.create_connection(("127.0.0.1", 443), timeout=60), server_hostname=host
    )
    try:
        conn.request(
            "GET" if body is None else "PATCH",
            "/api/v2/user/apps/appDefinitions/" + path,
            None if body is None else json.dumps(body),
            {
                "x-namespace": "captain",
                "Content-Type": "application/json",
                "x-captain-auth": (BASE / "token").read_text().strip(),
            },
        )
        result = json.load(conn.getresponse())
        if result["status"] != 100:
            raise RuntimeError("captain rejected request")
        return result.get("data")
    finally:
        conn.close()


def unreachable(origin):
    if not origin or not origin.startswith("https://"):
        return False
    try:
        with urllib.request.urlopen(origin + "/alive", timeout=4) as r:
            return r.status >= 500
    except urllib.error.HTTPError as exc:
        return exc.code >= 500
    except urllib.error.URLError as exc:
        return not isinstance(exc.reason, ssl.SSLError)
    except TimeoutError:
        return True


def stage_device(app, directory):
    """Persist one random installation identity per app, private to this manager."""
    path = STATE / (app + ".device")
    if not path.exists():
        save(path, str(uuid.uuid4()))
    device = uuid.UUID(json.loads(path.read_text()))
    if device.version != 4:
        raise ValueError("invalid device ID")
    target = Path(directory) / "device-id"
    target.write_text(str(device))
    target.chmod(0o400)
    if os.geteuid() == 0:
        os.chown(target, 10001, 10001)


def fetch(app, policy):
    # A separate, short-lived mount for every fetch. No secret bytes in task logs.
    job = "vws-job-" + secrets.token_hex(10)
    with (
        tempfile.TemporaryDirectory(dir="/run") as directory,
        socket.socket(socket.AF_UNIX) as sock,
    ):
        dest = directory + "/receive"
        sock.bind(dest)
        os.chown(dest, 10001, 10001)
        os.chmod(dest, 0o600)
        os.chmod(directory, 0o711)
        sock.listen(1)
        cmd = [
            "service",
            "create",
            "--detach",
            "--no-resolve-image",
            "--name",
            job,
            "--constraint",
            "node.id==" + settings["node"],
            "--restart-condition",
            "none",
            "--read-only",
            "--cap-drop",
            "ALL",
            "--limit-memory",
            "512M",
            "--limit-cpu",
            "1",
            "--user",
            "10001:10001",
            "--log-driver",
            "none",
            "--mount",
            f"type=bind,source={directory},target=/delivery,readonly",
        ]
        if "fixture" in policy:
            # Disposable transport tests only. Selection comes from root policy, never the request.
            cmd += [
                "--secret",
                "source=" + policy["fixture"] + ",target=fixture,uid=10001,mode=0400",
                "--entrypoint",
                "/bin/sh",
                VM,
                "-ec",
                "exec /usr/local/bin/vws deliver /delivery/receive < /run/secrets/fixture",
            ]
        else:
            stage_device(app, directory)
            cmd += [
                "--env", "VWS_DEVICE_ID_FILE=/delivery/device-id",
                "--mount",
                "type=bind,source=/opt/vws/bw,target=/opt/bw/bw,readonly",
            ]
            for key in ("config.toml", "client_secret", "master_password"):
                cmd += [
                    "--secret",
                    f"source={policy['inputs'][key]},target={key},uid=10001,mode=0400",
                ]
            cmd += [
                VM,
                "run",
                policy["alias"],
                "--",
                "/usr/local/bin/vws",
                "deliver",
                "/delivery/receive",
            ]
        sid = docker(*cmd)
        try:
            sock.settimeout(2)
            deadline = time.monotonic() + 115
            while True:
                try:
                    connection = sock.accept()[0]
                    break
                except TimeoutError:
                    ids = docker("service", "ps", "--no-trunc", "-q", sid).splitlines()
                    if time.monotonic() > deadline or (
                        ids
                        and docker("inspect", "-f", "{{.Status.State}}", ids[0])
                        in ("failed", "rejected", "shutdown", "complete")
                    ):
                        raise RuntimeError("fetch job failed")
            with connection as conn:
                conn.settimeout(5)
                value = conn.makefile("rb").read(65537)
                if not value or len(value) > 65536:
                    raise ValueError("size")
                return value
        finally:
            docker("service", "rm", sid)


class App:
    def __init__(self, name, policy):
        self.name, self.p = name, policy
        self.path = STATE / (name + ".json")
        self.ticket = HOOK / (name + ".json")
        self.lock = threading.Lock()
        self.busy = False
        self.again = False
        self.pending = None
        self.state = json.loads(self.path.read_text()) if self.path.exists() else {}
        assert re.fullmatch("[a-z0-9-]+", name)
        assert policy["mode"] in ("swarm", "environment")
        assert re.fullmatch("[A-Z_][A-Z0-9_]*", policy["key"])
        assert re.fullmatch("[a-zA-Z0-9._-]+", policy["file"])

    def hook(self):
        params = dict(
            app=self.name,
            file=self.p["file"],
            key=self.p["key"],
            allowOffline=self.p.get("allow_helper_outage", False),
        )
        return (
            (BASE / "predeploy.js")
            .read_text()
            .replace("__VWS_POLICY__", json.dumps(params))
        )

    def approved(self):
        return bool(
            self.state
            and not self.p.get("revoked")
            and time.time() < self.state["time"] + self.p.get("freshness", 86400)
        )

    def commit(self, value, binding):
        self.state = dict(
            time=time.time(), digest=digest(value), binding=binding, mode=self.p["mode"]
        )
        save(self.path, self.state)
        save(
            self.ticket,
            dict(
                binding=binding,
                until=int(1000 * (self.state["time"] + self.p.get("freshness", 86400))),
            ),
        )

    def definition(self):
        app = next(a for a in api()["appDefinitions"] if a["appName"] == self.name)
        if not app["notExposeAsWebApp"] or app.get("ports"):
            raise ValueError("private pilot required")
        return app

    def update(self, app, override, env, binding):
        current = self.definition()
        for field in (
            "serviceUpdateOverride",
            "envVars",
            "instanceCount",
            "preDeployFunction",
        ):
            if app.get(field) != current.get(field):
                raise RuntimeError("concurrent edit")
        self.pending = binding
        try:
            api(
                "update/",
                dict(
                    appName=self.name,
                    preDeployFunction=self.hook(),
                    serviceUpdateOverride=json.dumps(override),
                    envVars=env,
                    instanceCount=app["instanceCount"] or 1,
                ),
            )
        finally:
            self.pending = None

    def live(self, binding, count):
        # Inspect running containers, never trust the CapRover build response.
        ids = docker(
            "ps",
            "-q",
            "--filter",
            "label=com.docker.swarm.service.name=" + self.p["service"],
        ).split()
        if not ids or len(ids) != count:
            return False
        for cid in ids:
            task = docker(
                "inspect",
                "-f",
                '{{index .Config.Labels "com.docker.swarm.task.id"}}',
                cid,
            )
            spec = json.loads(
                docker("inspect", "-f", "{{json .Spec.ContainerSpec}}", task)
            )
            if binding.startswith("s:"):
                if not any(
                    s["SecretID"] == binding[2:] and s["File"]["Name"] == self.p["file"]
                    for s in spec.get("Secrets") or []
                ):
                    return False
                if any(
                    x.startswith(self.p["key"] + "=") for x in spec.get("Env") or []
                ):
                    return False
            else:
                if not any(
                    x.startswith(self.p["key"] + "=")
                    and "e:" + digest(x.split("=", 1)[1].encode()) == binding
                    for x in spec.get("Env") or []
                ):
                    return False
            docker("exec", cid, *self.p["check"])
        return True

    def wait(self, binding, count):
        for _ in range(24):
            try:
                if self.live(binding, count):
                    return True
            except (RuntimeError, subprocess.TimeoutExpired):
                pass
            time.sleep(1)
        return False

    def previous_works(self, previous, before):
        # Prove the previous value is still usable *before* restoring the binding.
        if (
            not self.approved()
            or self.p.get("retired")
            or not self.p.get("probe_network")
        ):
            return False
        sid = None
        if previous.startswith("e:"):
            raw = next(
                (r["value"].encode() for r in before if r["key"] == self.p["key"]), None
            )
            if raw is None or "e:" + digest(raw) != previous:
                return False
            name = "vws-rollback-" + secrets.token_hex(8)
            sid = docker("secret", "create", name, "-", data=raw)
        else:
            name = docker(
                "secret", "inspect", "--format", "{{.Spec.Name}}", previous[2:]
            )
            if not name.startswith("vws-" + self.name + "-"):
                return False
        service = None
        try:
            service = docker(
                "service",
                "create",
                "--detach",
                "--no-resolve-image",
                "--restart-condition",
                "none",
                "--cap-drop",
                "ALL",
                "--read-only",
                "--user",
                "10001:10001",
                "--log-driver",
                "none",
                "--constraint",
                "node.id==" + settings["node"],
                "--network",
                self.p["probe_network"],
                "--limit-memory",
                "128M",
                "--limit-cpu",
                "0.5",
                "--name",
                "vws-preflight-" + secrets.token_hex(8),
                "--secret",
                f"source={name},target={self.p['file']},uid=10001,mode=0400",
                "--entrypoint",
                self.p["check"][0],
                self.p["probe_image"],
                *self.p["check"][1:],
            )
            for _ in range(30):
                ids = docker("service", "ps", "-q", "--no-trunc", service).splitlines()
                if ids:
                    status = docker("inspect", "-f", "{{.Status.State}}", ids[0])
                    if status == "complete":
                        return True
                    if status in ("failed", "rejected", "shutdown"):
                        return False
                time.sleep(1)
            return False
        finally:
            if service:
                docker("service", "rm", service)
            if sid:
                docker("secret", "rm", sid)

    def rollout(self, value):
        app = self.definition()
        if not app["instanceCount"] and not self.p.get("initial_start"):
            return "deny"
        count = app["instanceCount"] or 1
        old = json.loads(app.get("serviceUpdateOverride") or "{}")
        before = app.get("envVars") or []
        override = json.loads(json.dumps(old))
        task = override.setdefault("TaskTemplate", {})
        spec = task.setdefault("ContainerSpec", {})
        spec["Secrets"] = [
            s for s in spec.get("Secrets") or [] if s["File"]["Name"] != self.p["file"]
        ]
        env = [e for e in before if e["key"] != self.p["key"]]
        if self.p["mode"] == "swarm":
            name = "vws-" + self.name + "-" + secrets.token_hex(8)
            sid = docker("secret", "create", name, "-", data=value)
            spec["Secrets"].append(
                dict(
                    SecretID=sid,
                    SecretName=name,
                    File=dict(Name=self.p["file"], UID="10001", GID="10001", Mode=256),
                )
            )
            binding = "s:" + sid
        else:
            env.append(dict(key=self.p["key"], value=value.decode()))
            binding = "e:" + digest(value)
        previous = self.state.get("binding")
        try:
            self.update(app, override, env, binding)
            if not self.wait(binding, count):
                raise RuntimeError("unhealthy")
        except Exception:
            self.ticket.unlink(missing_ok=True)
            current = self.definition()
            if (
                current.get("envVars") != env
                or json.loads(current.get("serviceUpdateOverride") or "{}") != override
            ):
                raise RuntimeError("concurrent change or update refused") from None
            if previous and self.previous_works(previous, before):
                self.update(current, old, before, previous)
                if self.wait(previous, count):
                    if binding.startswith("s:"):
                        docker("secret", "rm", binding[2:])
                    return "rollback"
            self.ticket.unlink(missing_ok=True)
            raise
        self.commit(value, binding)
        if previous and previous.startswith("s:") and previous != binding:
            docker("secret", "rm", previous[2:])
        return "updated"

    def sync(self, gate=None):
        if self.p.get("paused"):
            self.ticket.unlink(missing_ok=True)
            return "deny"
        if self.p.get("revoked"):
            self.ticket.unlink(missing_ok=True)
            if not gate and self.p.get("stop_on_revoke"):
                docker("service", "scale", self.p["service"] + "=0")
            return "revoked"
        if gate and self.pending == gate:
            return "allow"
        with self.lock:
            if self.busy:
                if gate:
                    return "deny"
                self.again = True
                return "queued"
            self.busy = True
        try:
            while True:
                result = self.step(gate)
                with self.lock:
                    repeat, self.again = self.again, False
                    if not repeat or gate or result == "rollback":
                        self.busy = False
                        if repeat and gate:
                            self.schedule()
                        return result
        except BaseException:
            with self.lock:
                self.busy = self.again = False
            raise

    def schedule(self):
        timer = threading.Timer(5, self.sync)
        timer.daemon = True
        timer.start()

    def step(self, gate):
        try:
            value = fetch(self.name, self.p)
        except Exception:
            # An arbitrary authorization error is not a verified outage.
            if (
                self.approved()
                and not self.p.get("strict")
                and unreachable(self.p.get("vault"))
            ):
                if gate:
                    return "allow" if gate == self.state["binding"] else "deny"
                return "cached"
            self.ticket.unlink(missing_ok=True)
            raise
        same = (
            self.state.get("digest") == digest(value)
            and self.state.get("mode") == self.p["mode"]
        )
        if gate:
            if same and self.state["binding"] == gate:
                self.commit(value, gate)
                return "allow"
            if not same:
                # Defer any write until Captain has left the pre-deploy hook.
                self.schedule()
            return "deny"
        if same:
            app = self.definition()
            if not app["instanceCount"]:
                return "deny"
            if self.live(self.state["binding"], app["instanceCount"]):
                self.commit(value, self.state["binding"])
                return "unchanged"
        return self.rollout(value)


class Handler(socketserver.StreamRequestHandler):
    timeout = 6

    def handle(self):
        response = "deny"
        name = "unknown"
        try:
            _, uid, _ = struct.unpack(
                "3i", self.request.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12)
            )
            parts = self.rfile.readline(200).decode().split()
            app = apps[parts[1]]
            name = app.name
            if len(parts) == 2 and parts[0] == "sync" and uid in (0, 10001):
                response = app.sync()
            elif len(parts) == 3 and parts[0] == "gate" and uid == 0:
                response = app.sync(parts[2])
        except Exception as exc:
            print(name, "error", type(exc).__name__, flush=True)
        print(
            ("<3>" if response in ("deny", "revoked", "rollback", "cached") else "")
            + name,
            response,
            flush=True,
        )
        self.wfile.write((response + "\n").encode())


if __name__ == "__main__":
    os.umask(0o077)
    settings = json.loads((BASE / "policy.json").read_text())
    apps = {name: App(name, p) for name, p in settings["apps"].items()}
    CONTROL.unlink(missing_ok=True)
    with socketserver.ThreadingUnixStreamServer(str(CONTROL), Handler) as server:
        os.chown(CONTROL, 0, 10001)
        os.chmod(CONTROL, 0o660)
        server.serve_forever()
