import json
import subprocess
import sys
import tempfile
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from turnforge import Cancellation, Harness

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
                "server": "turnforge-memory",
                "tool": "memory_get",
                "allow": True,
            }
        )
        saved = Harness(self.path).run(query)
        self.assertEqual(saved["text"], "中文メモ")
        self.assertEqual(saved["author"], "host")
        self.assertEqual(saved["revision"], 1)
        self.assertGreater(saved["createdAtMs"], 0)
        edit = dict(query, op="reviseMemory", request="one", revision=1, text="訂正")
        self.assertEqual(self.db.run(edit), 2)
        self.assertIsNone(self.db.run(edit))
        self.assertEqual(self.db.run(query)["text"], "訂正")
        delete = dict(query, op="forgetRevision", revision=1)
        self.assertFalse(self.db.run(delete))
        self.assertTrue(self.db.run(dict(delete, revision=2)))
        self.assertIsNone(self.db.run(query))

    def test_interactive_turn_and_queued_image(self):
        events = []

        def approve(permission):
            self.assertEqual(permission["request"], "verify")
            self.assertTrue(any(event["text"] == "before:" for event in events))
            return "yes"

        result = self.db.run(
            {
                "op": "ask",
                "key": self.key,
                "engine": self.engine,
                "profile": "local",
                "request": "verify",
                "input": "approve",
            },
            on_event=events.append,
            on_permission=approve,
        )
        self.assertEqual(result, "before:yes")
        self.assertEqual(events[-1]["kind"], "turn_ended")
        gif = {
            "mimeType": "image/gif",
            "data": "R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==",
        }
        with self.db.share_acp(self.opts) as bridge:
            bridge.run(
                {
                    "op": "enqueue",
                    "key": self.key,
                    "request": "photo",
                    "input": "",
                    "images": [gif],
                }
            )
            events.clear()
            turn = bridge.run(
                {"op": "runNext", "key": self.key}, on_event=events.append
            )
            self.assertEqual(turn["output"], gif["data"])
            self.assertEqual(turn["images"][0]["mimeType"], gif["mimeType"])
            self.assertTrue(all(e["request"] == "photo" for e in events))
            self.assertEqual(
                bridge.run(
                    {
                        "op": "ask",
                        "key": self.key,
                        "request": "auto",
                        "input": "approve",
                    },
                    auto_approve_permissions=True,
                ),
                "before:yes",
            )
            denied = bridge.run(
                {
                    "op": "ask",
                    "key": self.key,
                    "request": "decline",
                    "input": "approve",
                },
                on_permission=lambda p: "no",
            )
            self.assertEqual(denied, "before:no")

    def test_host_session_lifecycle(self):
        from types import SimpleNamespace

        turn = {"key": self.key, "profile": "local", "request": "sdk", "input": "hi"}
        session = SimpleNamespace(session_id="my-session")

        def open_session(resume):
            self.assertIsNone(resume)
            return session

        def execute(current, text):
            self.assertIs(current, session)
            return text + "!"

        self.assertEqual(self.db.run_session(turn, open_session, execute), "hi!")
        self.assertEqual(self.db.run_session(turn, self.fail, self.fail), "hi!")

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

    def test_graph_limit_is_shared_across_processes(self):
        scope = {"key": self.key, "run": "batch"}
        tasks = [{"id": str(i), "input": "work", "dependsOn": []} for i in range(5)]
        self.db.run(dict(scope, op="startGraph", tasks=tasks, parallelism=2))

        def claim(_):
            return subprocess.check_output(
                [
                    sys.executable,
                    "-I",
                    "-c",
                    """
import json, sys
from turnforge import Harness
db = Harness(sys.argv[1])
try:
    print(db.run(json.loads(sys.argv[2]))["step"]["id"])
except RuntimeError as error:
    if "unresolved turn" not in str(error):
        raise
    print("busy")
""",
                    str(self.path),
                    json.dumps(dict(scope, op="claimStep")),
                ],
                text=True,
                timeout=15,
            ).strip()

        with ThreadPoolExecutor(max_workers=5) as pool:
            self.assertCountEqual(
                pool.map(claim, range(5)), ["0", "1", "busy", "busy", "busy"]
            )
        active = self.db.run(dict(scope, op="pendingSteps"))
        self.assertEqual([item["id"] for item in active], ["0", "1"])

        # A different run has five worker slots but only one affordable dispatch.
        scope = {"key": self.key, "run": "budget"}
        policy = {
            "maxSteps": 5,
            "maxAttempts": 2,
            "maxDispatches": 5,
            "timeoutMs": 5000,
            "backoffMs": 100,
            "maxBackoffMs": 400,
            "tokens": {"total": 150, "perAttempt": 100},
        }
        self.db.run(
            dict(scope, op="startGraph", tasks=tasks, parallelism=5, policy=policy)
        )
        with ThreadPoolExecutor(max_workers=5) as pool:
            self.assertCountEqual(
                pool.map(claim, range(5)), ["0", "busy", "busy", "busy", "busy"]
            )
        (only,) = self.db.run(dict(scope, op="pendingSteps"))
        update = dict(scope, op="updateStep", ticket=only["ticket"])
        self.db.run(dict(update, action="dispatch"))
        self.db.run(dict(update, action={"complete": {"output": "saved"}}))
        usage = Harness(self.path).run(dict(scope, op="workflowUsage"))
        self.assertEqual(usage["reservedTokens"], 100)
        self.assertEqual(usage["dispatches"], 1)
        with self.assertRaisesRegex(RuntimeError, "budget exhausted"):
            self.db.run(dict(scope, op="claimStep"))

    @unittest.skipUnless(
        (ROOT / "bindings/node/turnforge.node").exists(),
        "build the Node binding first",
    )
    def test_workflow_resumes_across_languages(self):
        scope = {"key": self.key, "run": "pipeline"}
        steps = [{"id": name, "input": name} for name in ("first", "next")]
        self.db.run(dict(scope, op="startWorkflow", steps=steps))
        claim = self.db.run(dict(scope, op="claimStep"))
        self.db.run(
            dict(scope, op="updateStep", ticket=claim["ticket"], action="dispatch")
        )
        output = subprocess.check_output(
            [
                "node",
                "-e",
                """
const {Harness}=require(process.argv[1])
const db=new Harness(process.argv[2])
const scope=JSON.parse(process.argv[3])
async function finish() {
  const {ticket,effectId}=await db.run({...scope,op:'pendingStep'})
  await db.run({...scope,op:'updateStep',ticket,action:{complete:{output:'saved'}}})
  console.log(effectId)
}
finish()
""",
                str(ROOT / "bindings/node"),
                str(self.path),
                json.dumps(scope),
            ],
            timeout=10,
            text=True,
        )
        self.assertEqual(output.strip(), claim["effectId"])
        self.assertEqual(
            self.db.run(dict(scope, op="workflow"))[0]["state"]["output"], "saved"
        )
        next_step = self.db.run(dict(scope, op="claimStep"))
        self.assertEqual(next_step["step"]["id"], "next")
        with self.assertRaises(RuntimeError):
            self.db.run(
                dict(scope, op="updateStep", ticket=claim["ticket"], action="release")
            )

    @unittest.skipUnless(
        (ROOT / "bindings/node/turnforge.node").exists(),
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
