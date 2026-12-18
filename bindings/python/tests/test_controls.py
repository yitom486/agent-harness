import unittest
from turnforge import control_session


class Controls(unittest.TestCase):
    def test_owns_session(self):
        state = {"sessionId": "s", "controls": {"fork": "tip"}}
        call = control_session(state, {"op": "fork"}, lambda method, p: (method, p))
        self.assertEqual(call, ("session/fork", {"sessionId": "s"}))
        with self.assertRaises(ValueError):
            control_session(state, {"op": "fork", "checkpoint": "x"}, self.fail)
