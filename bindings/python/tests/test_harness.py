import json
import subprocess
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from agent_harness import Cancellation, Harness

ROOT = Path(__file__).resolve().parents[3]
FIXTURE = ROOT / "tests/fixtures"


class HarnessTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.directory = Path(temp.name)
        self.path = self.directory / "db.sqlite"
        self.db = Harness(self.path)
        self.key = {
            "workspace": "work",
            "principal": "a",
            "name": "first",
            "channel": "topic",
        }
        self.engine = {
            "program": "node",
            "args": [str(FIXTURE / "node_modules/@yitom/acp-client/dist/sidecar.cjs")],
            "engineRuntime": "custom",
            "customCommand": "node",
            "customArgs": [str(FIXTURE / "agent.mjs"), temp.name],
            "dataDir": str(self.directory / "engine"),
            "cwd": temp.name,
            "timeouts": {"handshakeMs": 5000, "promptMs": 8000, "closeMs": 2000},
        }
        self.opts = {
            "profile": "local",
            "engine": self.engine,
            "workspace": "work",
            "principal": "a",
        }

    def test_queue_memory_and_replay(self):
        prompt = {
            "key": self.key,
            "engine": self.engine,
            "profile": "local",
            "request": "one",
            "input": "hello",
        }
        self.assertEqual(self.db.run(dict(prompt, op="enqueue"))["kind"], "queued")
        with self.db.share_acp(self.opts) as bridge:
            self.assertEqual(
                bridge.run({"op": "runNext", "key": self.key})["output"], "hello"
            )
            self.assertEqual(
                bridge.run(
                    {"op": "ask", "key": self.key, "request": "two", "input": "next"}
                ),
                "hello|next",
            )
        self.assertEqual(self.db.run(dict(prompt, op="ask")), "hello")
        stats = self.db.run({"op": "turnCounts", "key": self.key})
        self.assertEqual(stats["done"], 2)
        self.assertEqual(
            len((self.directory / "processes").read_text().splitlines()), 1
        )
        note = self.db.run(
            {"op": "remember", "key": self.key, "request": "one", "text": "中文メモ"}
        )
        query = {"op": "getMemory", "key": self.key, "id": note}
        with self.assertRaisesRegex(RuntimeError, "denied"):
            self.db.run(query)
        self.db.run(
            {
                "op": "setToolAccess",
                "key": self.key,
                "server": "agent-harness-memory",
                "tool": "memory_get",
                "allow": True,
            }
        )
        self.assertEqual(Harness(self.path).run(query)["text"], "中文メモ")

    def test_closed_bridge_and_scope(self):
        with self.db.share_acp(self.opts) as bridge:
            with self.assertRaisesRegex(RuntimeError, "denied"):
                bridge.run({"op": "runNext", "key": dict(self.key, principal="b")})
            with self.assertRaises(ValueError):
                bridge.run({"op": "runNext", "key": self.key, "profile": "spoof"})
        bridge.close()
        with self.assertRaisesRegex(RuntimeError, "closed"):
            bridge.run({"op": "runNext", "key": self.key})
        self.assertFalse((self.directory / "processes").exists())

    def test_explicit_cancellation(self):
        token = Cancellation()
        token.cancel()
        with self.assertRaisesRegex(RuntimeError, "cancelled"):
            self.db.run({"op": "history", "key": self.key}, token)
        with self.assertRaises(ValueError):
            self.db.run({"op": "history", "key": self.key, "unknown": True})

    def test_close_during_prompt(self):
        with ThreadPoolExecutor(1) as executor, self.db.share_acp(self.opts) as bridge:
            job = executor.submit(
                bridge.run,
                {"op": "ask", "key": self.key, "request": "1", "input": "wait"},
            )
            deadline = time.monotonic() + 5
            while not (self.directory / "waiting").exists():
                self.assertLess(time.monotonic(), deadline)
                time.sleep(0.02)
            bridge.close()
            with self.assertRaisesRegex(RuntimeError, "cancelled"):
                job.result(timeout=3)
        self.assertEqual(
            self.db.run({"op": "status", "key": self.key, "request": "1"})["kind"],
            "cancelled",
        )

    @unittest.skipUnless(
        (ROOT / "bindings/node/agent-harness.node").exists(),
        "build the Node binding first",
    )
    def test_read_from_node(self):
        self.db.run(
            {
                "op": "enqueue",
                "key": self.key,
                "engine": self.engine,
                "profile": "local",
                "request": "x",
                "input": "hello",
            }
        )
        output = subprocess.check_output(
            [
                "node",
                "-e",
                """
const {Harness}=require(process.argv[1])
const db=new Harness(process.argv[2])
db.run({op:'turnCounts',key:JSON.parse(process.argv[3])}).then(x=>console.log(JSON.stringify(x)))
""",
                str(ROOT / "bindings/node"),
                str(self.path),
                json.dumps(self.key),
            ],
            timeout=10,
        )
        self.assertEqual(json.loads(output)["queued"], 1)
