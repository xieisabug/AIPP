"""Exercise the Unix helper's pipe protocol without accessing a real display."""
import io
import json
import os
import runpy
import sys
import unittest
from contextlib import redirect_stdout
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import MagicMock, patch


def run_helper(requests, modules, platform="linux", wayland=False):
    program = Path(__file__).with_name("desktop.py")
    source = io.StringIO("".join(json.dumps(req) + "\n" for req in requests))
    replies = io.StringIO()
    with patch.dict(sys.modules, modules), patch.object(sys, "platform", platform), \
            patch.dict(os.environ, {"WAYLAND_DISPLAY": "wayland-0" if wayland else "", "XDG_SESSION_TYPE": ""}), \
            patch.object(sys, "argv", [str(program), "run"]), patch.object(sys, "stdin", source), \
            redirect_stdout(replies):
        runpy.run_path(str(program))
    return [json.loads(line) for line in replies.getvalue().splitlines()]


class DesktopTests(unittest.TestCase):
    def setUp(self):
        self.gi = MagicMock()
        self.repo = self.gi.repository
        self.modules = {"gi": self.gi, "gi.repository": self.repo}
        self.screen = self.repo.Gdk.Screen.get_default()
        self.screen.get_monitor_geometry.return_value = SimpleNamespace(x=-400, y=0, width=400, height=300)
        self.repo.Atspi.get_desktop().get_child_count.return_value = 0
        self.lock = self.repo.Gio.bus_get_sync().call_sync().unpack
        self.capture = self.repo.Gdk.pixbuf_get_from_window
        self.capture.return_value.save_to_bufferv.return_value = (True, b"test")

    def test_x11_lock_before_and_during_capture(self):
        self.lock.side_effect = [[True], [False], [True], [False], [False]]
        responses = run_helper([{"op": "frame"}] * 3, self.modules)
        self.assertEqual(responses[:2], [{"pause": True}, {"pause": True}])
        self.assertEqual(self.capture.call_count, 2)
        self.assertEqual(responses[2]["image"], "dGVzdA==")
        self.assertEqual(responses[2]["area"]["x"], -400)

    def test_mac_secure_field_does_not_capture(self):
        quartz, ax, kit = MagicMock(), MagicMock(), MagicMock()
        quartz.CGSessionCopyCurrentDictionary.return_value = {"CGSSessionScreenIsLocked": False}
        ax.AXUIElementCopyAttributeValue.side_effect = [(0, object()), (0, "AXSecureTextField")]
        result = run_helper([{"op": "frame"}], {
            "Quartz": quartz, "ApplicationServices": ax, "AppKit": kit
        }, platform="darwin")
        self.assertEqual(result, [{"pause": True}])
        quartz.CGDisplayCreateImage.assert_not_called()

    def test_wayland_uses_selected_stream_and_declines_input(self):
        dbus = MagicMock()
        self.modules.update({"dbus": dbus, "dbus.mainloop": dbus.mainloop,
                             "dbus.mainloop.glib": dbus.mainloop.glib})
        bus = dbus.SessionBus()
        bus.get_unique_name.return_value = ":1.17"
        responses = iter([{"session_handle": "/session/1"}, {}, {"streams": [(17, {})]}])
        def register(callback, **kwargs):
            callback(0, next(responses))
            return MagicMock()
        bus.add_signal_receiver.side_effect = register
        dbus.Interface().OpenPipeWireRemote().take.return_value = 9
        launch = self.repo.Gst.parse_launch
        sample = launch.return_value.get_by_name().emit()
        sample.get_caps().get_structure().get_value.side_effect = [800, 600]
        sample.get_buffer().extract_dup.return_value = b"test"
        result = run_helper([{"op": "frame"}, {"op": "act", "kind": "click"}],
                            self.modules, wayland=True)
        self.assertIn("fd=9 path=17", launch.call_args.args[0])
        self.assertEqual(result[0]["area"]["width"], 800)
        self.assertEqual(result[0]["nodes"], [])
        self.assertEqual(result[1], {})


if __name__ == "__main__":
    unittest.main()
