"""Opt-in multi-process test for the installed Python binding. Uses a temporary DB."""

import json
import os
import sqlite3
import subprocess
import sys
import tempfile
import time
from contextlib import closing
from pathlib import Path

from agent_harness import Harness

SCOPE = {"workspace": "stress", "principal": "test", "channel": "topic"}
JOB = {"key": dict(SCOPE, name="資料"), "run": "stress:1"}
STEPS = [{"id": f"s{i}", "input": f"資料/{i} ß 🔍"} for i in range(1000)]
# Map zero-based positions to distinct child exit codes.
BEFORE_DISPATCH, BEFORE_WRITE, AFTER_WRITE = 31, 32, 33
CRASHES = {30: BEFORE_DISPATCH, 305: BEFORE_WRITE, 708: AFTER_WRITE}
WORKERS = 4


def run(db, op, **params):
    return db.run(dict(JOB, op=op, **params))


def record(root, i, claim):
    if i:
        assert (root / str(i - 1)).is_file(), "out-of-order write"
    output = claim["step"]["input"] + " | " + claim["effectId"]
    # An external write must fail on double execution, even with a new effect ID.
    with (root / str(i)).open("x", encoding="utf-8") as receipt:
        json.dump(output, receipt)
    return output


def worker(root, worker_id):
    db = Harness(root / "jobs.sqlite")
    run(db, "startWorkflow", steps=STEPS)
    (root / f"ready{worker_id}").touch()
    deadline = time.monotonic() + 60
    while not (root / "go").exists():
        if time.monotonic() >= deadline:
            raise TimeoutError("start barrier")
        time.sleep(0.005)
    while time.monotonic() < deadline:
        try:
            claim = run(db, "claimStep")
        except RuntimeError as error:
            if "unresolved turn" not in str(error):
                raise
            time.sleep(0.003)
            continue
        if claim is None:
            return
        i = int(claim["step"]["id"][1:])
        assert claim["step"] == STEPS[i]
        marker = root / f"crash{i}"
        crash = CRASHES.get(i) if not marker.exists() else None
        if crash:
            marker.touch(exist_ok=False)
        if crash == BEFORE_DISPATCH:
            os._exit(crash)
        run(db, "updateStep", ticket=claim["ticket"], action="dispatch")
        if crash == BEFORE_WRITE:
            os._exit(crash)
        output = record(root, i, claim)
        if crash == AFTER_WRITE:
            os._exit(crash)
        run(
            db,
            "updateStep",
            ticket=claim["ticket"],
            action={"complete": {"output": output}},
        )
    raise TimeoutError("worker did not finish")


def reconcile(db, root, code, recovered):
    # Called only after the parent observed the original worker's termination.
    pending = run(db, "pendingStep")
    i = int(pending["id"][1:])
    assert CRASHES[i] == code and i not in recovered
    assert pending["dispatched"] == (code != BEFORE_DISPATCH)
    recovered[i] = pending["effectId"]
    path = root / str(i)
    if code == AFTER_WRITE:
        output = json.loads(path.read_text(encoding="utf-8"))
        assert output == STEPS[i]["input"] + " | " + pending["effectId"]
        action = {"complete": {"output": output}}
    else:
        assert not path.exists()
        action = "release" if code == BEFORE_DISPATCH else "retryAfterNoEffect"
    run(db, "updateStep", ticket=pending["ticket"], action=action)


def verify(db, root, recovered):
    assert recovered.keys() == CRASHES.keys()
    states = run(db, "workflow")
    ids = set()
    for i, (step, state) in enumerate(zip(STEPS, states, strict=True)):
        output = json.loads((root / str(i)).read_text(encoding="utf-8"))
        effect_id = output.split(" | ")[1]
        assert output == step["input"] + " | " + effect_id
        assert effect_id and effect_id not in ids
        ids.add(effect_id)
        if i in recovered:
            assert effect_id == recovered[i]
        assert state == {"id": step["id"], "state": {"kind": "done", "output": output}}
    assert run(db, "claimStep") is None and run(db, "pendingStep") is None
    assert db.run(dict(op="unfinishedWorkflows", **SCOPE)) == []
    with closing(sqlite3.connect(root / "jobs.sqlite")) as con:
        assert con.execute("PRAGMA integrity_check").fetchall() == [("ok",)]
        assert con.execute("PRAGMA foreign_key_check").fetchall() == []
    print(
        f"Verified {len(ids)} steps, {len(recovered)} crash recoveries and SQLite integrity"
    )


def exercise(root):
    db = Harness(root / "jobs.sqlite")
    children = []
    deadline = time.monotonic() + 80

    def launch():
        children.append(
            subprocess.Popen(
                [sys.executable, "-I", __file__, str(root), str(len(children))]
            )
        )

    try:
        for _ in range(WORKERS):
            launch()
        while len(list(root.glob("ready*"))) < WORKERS:
            assert all(p.poll() is None for p in children)
            if time.monotonic() >= deadline:
                raise TimeoutError("process startup")
            time.sleep(0.01)
        (root / "go").touch()
        stopped = set()
        recovered = {}
        while len(stopped) < len(children):
            if time.monotonic() >= deadline:
                raise TimeoutError("process completion")
            for child in children.copy():
                if child in stopped or child.poll() is None:
                    continue
                stopped.add(child)
                if child.returncode:
                    assert child.returncode in CRASHES.values(), child.returncode
                    reconcile(db, root, child.returncode, recovered)
                    launch()
            time.sleep(0.005)
        verify(db, root, recovered)
    finally:
        for child in children:
            if child.poll() is None:
                child.kill()
            child.wait()


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("enable assertions for this test")
    if len(sys.argv) == 3:
        worker(Path(sys.argv[1]), int(sys.argv[2]))
    else:
        with tempfile.TemporaryDirectory() as directory:
            exercise(Path(directory))
