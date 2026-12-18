"""In-process host bindings. Commands are privileged, never forward model input directly."""

import json
import os
import threading
from concurrent.futures import ThreadPoolExecutor
from contextlib import AbstractContextManager

from . import _native

Cancellation = _native.Cancellation
__all__ = ["Cancellation", "Harness", "SharedAcp", "control_session"]


def control_session(state, command, send):
    """Dispatch only on the host connection that supplied the current snapshot."""
    call = json.loads(_native.prepare_control(_encode(state), _encode(command)))
    return send(call["method"], call["params"])


def _encode(value: dict) -> str:
    return json.dumps(value, allow_nan=False, ensure_ascii=False)


def _invoke(start, token, on_event, on_permission, timeout, automatic):
    if not isinstance(automatic, bool):
        raise TypeError("auto_approve_permissions must be a boolean")
    if not automatic and on_event is None and on_permission is None:
        return json.loads(start(None))
    live = _native.Live(timeout if on_permission is not None else 0, automatic)
    with ThreadPoolExecutor(max_workers=1) as worker:
        result = worker.submit(start, live)
        try:
            while True:
                finished = result.done()
                raw = live.next_event()
                if raw is None:
                    if finished:
                        return json.loads(result.result())
                    continue
                event = json.loads(raw)
                if event["kind"] == "permission":
                    if not finished and on_permission is not None:
                        data = event["data"]
                        option = on_permission(dict(data, request=event["request"]))
                        live.respond(
                            data["id"], option if isinstance(option, str) else None
                        )
                elif on_event is not None:
                    on_event(event)
        except BaseException:
            if not result.done():
                token.cancel()
            raise


class Harness:
    def __init__(self, path: str | os.PathLike[str]):
        self._path = os.fspath(path)

    def run(
        self,
        command: dict,
        token: Cancellation | None = None,
        *,
        on_event=None,
        on_permission=None,
        permission_timeout_ms=30000,
        auto_approve_permissions=False,
    ):
        payload = _encode(command)
        token = token or Cancellation()
        return _invoke(
            lambda live: _native.execute(self._path, payload, token, live),
            token,
            on_event,
            on_permission,
            permission_timeout_ms,
            auto_approve_permissions,
        )

    def run_session(self, turn: dict, open_session, execute) -> str:
        """Host owns the session. Only execute may send the turn."""
        key = dict(turn["key"])
        payload = dict(turn, key=key, op="beginExternal")
        start = self.run(payload)
        if start["kind"] == "replay":
            return start["output"]
        receipt = {"key": key, "ticket": start["ticket"]}
        try:
            session = open_session(start["resume"])
            self.run(dict(receipt, op="bindExternal", thread=session.session_id))
        except BaseException:
            self.run(dict(receipt, op="recover", action="release"))
            raise
        output = execute(session, payload["input"])
        self.run(dict(receipt, op="recover", action={"complete": {"output": output}}))
        return output

    def share_acp(self, options: dict) -> "SharedAcp":
        return SharedAcp(self._path, options)


class SharedAcp(AbstractContextManager):
    """A single-owner bridge. Concurrent callers may supply separate cancellation tokens."""

    def __init__(self, path: str, options: dict):
        self._bridge = _native.Bridge(path, _encode(options))
        self._condition = threading.Condition()
        self._active = {}
        self._closing = False

    def run(
        self,
        command: dict,
        token: Cancellation | None = None,
        *,
        on_event=None,
        on_permission=None,
        permission_timeout_ms=30000,
        auto_approve_permissions=False,
    ):
        payload = _encode(command)
        ticket = object()
        token = token or Cancellation()
        with self._condition:
            if self._closing:
                raise RuntimeError("shared bridge closed")
            self._active[ticket] = token
        try:
            return _invoke(
                lambda live: self._bridge.execute(payload, token, live),
                token,
                on_event,
                on_permission,
                permission_timeout_ms,
                auto_approve_permissions,
            )
        finally:
            with self._condition:
                del self._active[ticket]
                self._condition.notify_all()

    def close(self) -> None:
        with self._condition:
            self._closing = True
            for token in self._active.values():
                token.cancel()
            self._condition.wait_for(lambda: not self._active)
            self._bridge.close()

    def __exit__(self, *exc_info):
        self.close()
