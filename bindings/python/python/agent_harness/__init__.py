"""In-process host bindings. Commands are privileged, never forward model input directly."""

import json
import os
import threading
from contextlib import AbstractContextManager

from . import _native

Cancellation = _native.Cancellation
__all__ = ["Cancellation", "Harness", "SharedAcp"]


def _encode(value: dict) -> str:
    return json.dumps(value, allow_nan=False, ensure_ascii=False)


class Harness:
    def __init__(self, path: str | os.PathLike[str]):
        self._path = os.fspath(path)

    def run(self, command: dict, token: Cancellation | None = None):
        return json.loads(
            _native.execute(self._path, _encode(command), token or Cancellation())
        )

    def share_acp(self, options: dict) -> "SharedAcp":
        return SharedAcp(self._path, options)


class SharedAcp(AbstractContextManager):
    """A single-owner bridge. Concurrent callers may supply separate cancellation tokens."""

    def __init__(self, path: str, options: dict):
        self._bridge = _native.Bridge(path, _encode(options))
        self._condition = threading.Condition()
        self._active = {}
        self._closing = False

    def run(self, command: dict, token: Cancellation | None = None):
        payload = _encode(command)
        ticket = object()
        token = token or Cancellation()
        with self._condition:
            if self._closing:
                raise RuntimeError("shared bridge closed")
            self._active[ticket] = token
        try:
            return json.loads(self._bridge.execute(payload, token))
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
