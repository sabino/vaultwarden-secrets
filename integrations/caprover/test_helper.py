import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
import threading
import helper as h


class Lifecycle(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        h.BASE = h.STATE = h.HOOK = Path(tmp.name)
        self.app = h.App("example", dict(file="login", key="LOGIN", mode="swarm"))
        self.app.commit(b"good", "s:known")

    def test_outage(self):
        with (
            patch.object(h, "fetch", side_effect=TimeoutError),
            patch.object(h, "unreachable", return_value=True),
        ):
            self.assertEqual(self.app.sync("s:known"), "allow")
            self.assertEqual(self.app.sync("s:other"), "deny")
            self.assertEqual(self.app.sync(), "cached")
            self.app.state["time"] -= 86401
            with self.assertRaises(TimeoutError):
                self.app.sync()
            self.app.p["freshness"] = 604800
            self.assertEqual(self.app.sync(), "cached")
            self.app.p["strict"] = True
            with self.assertRaises(TimeoutError):
                self.app.sync()

    def test_revoke(self):
        self.app.p["revoked"] = True
        with patch.object(h, "fetch") as f:
            self.assertEqual(self.app.sync("s:known"), "revoked")
            self.assertFalse(self.app.ticket.exists())
            f.assert_not_called()

    def test_concurrency(self):
        start, finish = threading.Event(), threading.Event()
        calls = []

        def work(gate):
            calls.append(1)
            start.set()
            finish.wait(timeout=4)
            return "unchanged"

        self.app.step = work
        thread = threading.Thread(target=self.app.sync)
        thread.start()
        self.assertTrue(start.wait(timeout=2))
        for _ in range(3):
            self.assertEqual(self.app.sync(), "queued")
        other = h.App("another", self.app.p)
        other.step = lambda gate: "updated"
        self.assertEqual(other.sync(), "updated")
        finish.set()
        thread.join(timeout=5)
        self.assertEqual(len(calls), 2)

    def test_gate(self):
        with (
            patch.object(h, "fetch", return_value=b"good"),
            patch.object(self.app, "schedule") as schedule,
        ):
            self.assertEqual(self.app.sync("s:known"), "allow")
            self.assertEqual(self.app.sync("s:wrong"), "deny")
            schedule.assert_not_called()
        with (
            patch.object(h, "fetch", return_value=b"changed"),
            patch.object(self.app, "schedule") as schedule,
        ):
            self.assertEqual(self.app.sync("s:known"), "deny")
            schedule.assert_called_once()

    def test_distinct_persistent_worker_ids(self):
        def stage(name):
            with tempfile.TemporaryDirectory() as directory:
                h.stage_device(name, directory)
                path = Path(directory) / "device-id"
                self.assertEqual(path.stat().st_mode & 0o777, 0o400)
                return path.read_text()

        first = stage("worker-a")
        self.assertEqual(first, stage("worker-a"))
        self.assertNotEqual(first, stage("worker-b"))
        (h.STATE / "worker-a.device").write_text("invalid")
        with self.assertRaises(ValueError):
            stage("worker-a")
