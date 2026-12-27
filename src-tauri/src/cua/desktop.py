"""Single-scope desktop helper for the CUA host. JSON lines over private pipes only."""
import base64
import hashlib
import json
import os
import sys
import time

MAC = sys.platform == "darwin"
PORTAL = not MAC and bool(os.getenv("WAYLAND_DISPLAY") or os.getenv("XDG_SESSION_TYPE") == "wayland")
OWNER = os.getppid()
PROBE = sys.argv[1] == "probe"


def area(x, y, w, h):
    return dict(x=int(x), y=int(y), width=int(w), height=int(h))


class ScanBudget:
    """Guard traversal of very large or cyclic accessibility trees."""

    def __init__(self):
        self.deadline = time.monotonic() + 1.5
        self.remaining = 2 * 1024 * 1024

    def reserve(self, size):
        self.remaining -= size
        return self.remaining >= 0 and time.monotonic() < self.deadline


def node(pid, path, label, rect, focused):
    x, y, w, h = map(int, rect)
    key = hashlib.sha256(repr((int(pid), path, label, rect)).encode()).hexdigest()
    return dict(name=label, rect=[x, y, w, h], key=key,
                center=[x + w // 2, y + h // 2], focused=bool(focused))


if MAC:
    import Quartz as Q
    import ApplicationServices as AX
    from AppKit import NSBitmapImageRep, NSBitmapImageFileTypePNG, NSWorkspace

    display = Q.CGMainDisplayID()

    def geometry():
        box = Q.CGDisplayBounds(display)
        return area(box.origin.x, box.origin.y, box.size.width, box.size.height)

    def attr(el, key):
        code, value = AX.AXUIElementCopyAttributeValue(el, key, None)
        return value if code == 0 else None

    def controls():
        session = Q.CGSessionCopyCurrentDictionary()
        if not session or session.get("CGSSessionScreenIsLocked") or not Q.CGPreflightScreenCaptureAccess():
            return None
        app = NSWorkspace.sharedWorkspace().frontmostApplication()
        pid = app.processIdentifier()
        root = AX.AXUIElementCreateApplication(pid)
        focused = attr(root, "AXFocusedUIElement")
        if focused and attr(focused, "AXSubrole") == "AXSecureTextField":
            return None
        if pid == OWNER:
            return []
        window = attr(root, "AXFocusedWindow")
        todo = [(window, ())] if window else []
        out = []
        budget = ScanBudget()
        while todo and budget.reserve(0):
            el, path = todo.pop()
            if attr(el, "AXSubrole") == "AXSecureTextField":
                continue
            children = attr(el, "AXChildren") or []
            for i, child in enumerate(children):
                if not budget.reserve(256 + len(path) * 8):
                    return out
                todo.append((child, path + (i,)))
            label = str(attr(el, "AXTitle") or attr(el, "AXDescription") or "")
            if not budget.reserve(len(label.encode("utf8"))):
                return out
            position, size = attr(el, "AXPosition"), attr(el, "AXSize")
            if not position or not size or not (label or el == focused):
                continue
            ok, pos = AX.AXValueGetValue(position, AX.kAXValueCGPointType, None)
            valid, dim = AX.AXValueGetValue(size, AX.kAXValueCGSizeType, None)
            if ok and valid:
                out.append((node(pid, path, label, [pos.x, pos.y, dim.width, dim.height], el == focused), el))
        return out

    def snapshot():
        if Q.CGMainDisplayID() != display:
            raise RuntimeError("Display changed")
        image = Q.CGDisplayCreateImage(display)
        if not image:
            raise RuntimeError("Screen Recording permission required")
        bitmap = NSBitmapImageRep.alloc().initWithCGImage_(image)
        return bytes(bitmap.representationUsingType_properties_(NSBitmapImageFileTypePNG, {}))

    def act(el, item, request):
        kind, value = request["kind"], request.get("value")
        if kind == "click":
            return dict(applied=AX.AXUIElementPerformAction(el, "AXPress") == 0)
        if kind == "type" and attr(el, "AXRole") in ("AXTextField", "AXTextArea") and attr(el, "AXValue") == "":
            return dict(applied=AX.AXUIElementSetAttributeValue(el, "AXValue", value) == 0)
        if kind == "focus" and request["foreground"]:
            return dict(applied=AX.AXUIElementSetAttributeValue(el, "AXFocused", True) == 0)
        if not request["foreground"]:
            return dict(foreground=True)
        if not item["focused"]:
            return {}
        pid = AX.AXUIElementGetPid(el, None)[1]
        if pid != NSWorkspace.sharedWorkspace().frontmostApplication().processIdentifier():
            return {}
        if kind.startswith("scroll_"):
            dx, dy = SCROLL[kind]
            event = Q.CGEventCreateScrollWheelEvent(None, Q.kCGScrollEventUnitLine, 2, -dy * 6, -dx * 6)
            Q.CGEventSetLocation(event, tuple(item["center"]))
            Q.CGEventPostToPid(pid, event)
            return dict(applied=True)
        if kind == "key":
            parts = value.lower().split("+")
            code = {"a": 0, "c": 8, "f": 3, "z": 6, "r": 15, "tab": 48, "enter": 36,
                    "escape": 53, "space": 49, "left": 123, "right": 124, "up": 126,
                    "down": 125, "pageup": 116, "pagedown": 121, "home": 115, "end": 119,
                    "=": 24, "-": 27}.get(parts[-1])
            if code is None:
                return {}
            flags = Q.kCGEventFlagMaskCommand if "ctrl" in parts or "alt" in parts else 0
            if "shift" in parts:
                flags |= Q.kCGEventFlagMaskShift
            for pressed in [True, False]:
                event = Q.CGEventCreateKeyboardEvent(None, code, pressed)
                Q.CGEventSetFlags(event, flags)
                Q.CGEventPostToPid(pid, event)
            return dict(applied=True)
        return {}

elif PORTAL:
    import gi
    import dbus
    import dbus.mainloop.glib
    gi.require_version("Gst", "1.0")
    from gi.repository import GLib, Gst
    Gst.init(None)
    if not Gst.ElementFactory.find("pipewiresrc") or not Gst.ElementFactory.find("pngenc"):
        raise RuntimeError("Missing PipeWire/GStreamer")
    dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
    bus = dbus.SessionBus()
    service = "org.freedesktop.portal.Desktop"
    obj = bus.get_object(service, "/org/freedesktop/portal/desktop")
    cast = dbus.Interface(obj, "org.freedesktop.portal.ScreenCast")

    def request(method, *args, **options):
        import uuid
        token = "aipp" + uuid.uuid4().hex
        sender = bus.get_unique_name()[1:].replace(".", "_")
        path = "/org/freedesktop/portal/desktop/request/" + sender + "/" + token
        loop = GLib.MainLoop()
        response = []

        def received(status, results):
            response.append((status, results))
            loop.quit()

        signal = bus.add_signal_receiver(received, signal_name="Response", path=path,
                                         dbus_interface="org.freedesktop.portal.Request", bus_name=service)
        method(*args, dict(options, handle_token=token))
        GLib.timeout_add_seconds(85, lambda: loop.quit())
        loop.run()
        signal.remove()
        if not response or response[0][0]:
            raise RuntimeError("ScreenCast permission unavailable")
        return response[0][1]

    if not PROBE:
        import uuid
        session = dbus.ObjectPath(request(cast.CreateSession, session_handle_token="aipp" + uuid.uuid4().hex)["session_handle"])
        request(cast.SelectSources, session, types=dbus.UInt32(1), multiple=dbus.Boolean(False))
        stream_id, info = request(cast.Start, session, "")["streams"][0]
        fd = cast.OpenPipeWireRemote(session, {}).take()
        pipeline = Gst.parse_launch(f"pipewiresrc fd={int(fd)} path={int(stream_id)} ! videoconvert ! pngenc ! appsink name=frames max-buffers=1 drop=true sync=false")
        pipeline.set_state(Gst.State.PLAYING)
        sink = pipeline.get_by_name("frames")
    size = (1280, 720)

    def geometry():
        return area(0, 0, *size)

    def snapshot():
        global size
        sample = sink.emit("try-pull-sample", 5 * Gst.SECOND)
        if not sample:
            raise RuntimeError("PipeWire stream unavailable")
        caps = sample.get_caps().get_structure(0)
        size = caps.get_value("width"), caps.get_value("height")
        data = sample.get_buffer()
        return data.extract_dup(0, data.get_size())

    def controls():
        return []

else:
    import gi
    gi.require_version("Gdk", "3.0")
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi, Gdk, Gio, GLib
    Atspi.init()
    screen = Gdk.Screen.get_default()
    root = screen.get_root_window()
    monitor = screen.get_primary_monitor()
    bus = Gio.bus_get_sync(Gio.BusType.SESSION, None)

    def geometry():
        box = screen.get_monitor_geometry(monitor)
        return area(box.x, box.y, box.width, box.height)

    def controls():
        try:
            locked = bus.call_sync("org.freedesktop.ScreenSaver", "/org/freedesktop/ScreenSaver",
                                   "org.freedesktop.ScreenSaver", "GetActive", None, None,
                                   Gio.DBusCallFlags.NONE, 500, None).unpack()[0]
        except GLib.Error:
            return None
        if locked:
            return None
        out = []
        budget = ScanBudget()
        desktop = Atspi.get_desktop(0)
        for i in range(desktop.get_child_count()):
            app = desktop.get_child_at_index(i)
            try:
                pid = app.get_process_id()
                if pid == OWNER:
                    continue
                for j in range(app.get_child_count()):
                    window = app.get_child_at_index(j)
                    if not window.get_state_set().contains(Atspi.StateType.ACTIVE):
                        continue
                    todo = [(window, (i, j))]
                    while todo:
                        if not budget.reserve(0):
                            return out
                        el, path = todo.pop()
                        states = el.get_state_set()
                        focused = states.contains(Atspi.StateType.FOCUSED)
                        if el.get_role() == Atspi.Role.PASSWORD_TEXT:
                            if focused:
                                return None
                            continue
                        for k in range(el.get_child_count()):
                            if not budget.reserve(256 + len(path) * 8):
                                return out
                            todo.append((el.get_child_at_index(k), path + (k,)))
                        if not states.contains(Atspi.StateType.SHOWING):
                            continue
                        label = el.get_name() or ""
                        if not (label or focused):
                            continue
                        if not budget.reserve(len(label.encode("utf8"))):
                            return out
                        box = el.get_extents(Atspi.CoordType.SCREEN)
                        if box.width > 0 and box.height > 0:
                            out.append((node(pid, path, label, [box.x, box.y, box.width, box.height], focused), el))
            except GLib.Error:
                continue
        return out

    def snapshot():
        g = geometry()
        pix = Gdk.pixbuf_get_from_window(root, g["x"], g["y"], g["width"], g["height"])
        return pix.save_to_bufferv("png", [], [])[1]

    def act(el, item, request):
        if request["kind"] == "click":
            for i in range(el.get_n_actions()):
                if el.get_action_name(i).lower() in ("press", "click", "activate", "toggle"):
                    return dict(applied=bool(el.do_action(i)))
        if request["kind"] == "type" and el.get_character_count() == 0:
            return dict(applied=bool(el.set_text_contents(request["value"])))
        if not request["foreground"]:
            return dict(foreground=True)
        if request["kind"] == "focus":
            return dict(applied=bool(el.grab_focus()))
        if item["focused"] and request["kind"].startswith("scroll_"):
            dx, dy = SCROLL[request["kind"]]
            return dict(applied=bool(el.scroll_to(Atspi.ScrollType.TOP_EDGE if dy < 0 else Atspi.ScrollType.BOTTOM_EDGE))) if not dx else {}
        return {}

SCROLL = {"scroll_up": (0, -1), "scroll_down": (0, 1), "scroll_left": (-1, 0), "scroll_right": (1, 0)}
if PROBE:
    print(json.dumps(geometry()))
    sys.exit(0)

if MAC:
    if not Q.CGPreflightScreenCaptureAccess() and not Q.CGRequestScreenCaptureAccess():
        sys.exit(2)
    if not AX.AXIsProcessTrustedWithOptions({"AXTrustedCheckOptionPrompt": True}):
        sys.exit(2)

for line in sys.stdin:
    req = json.loads(line)
    items = controls()
    result = {}
    if req["op"] == "frame":
        if items is None:
            result = dict(pause=True)
        else:
            pixels = snapshot()
            if not PORTAL and controls() is None:
                result = dict(pause=True)
            else:
                result = dict(image=base64.b64encode(pixels).decode("ascii"), area=geometry(),
                              nodes=[n for n, el in items])
    elif req["op"] == "act" and items and not PORTAL:
        matches = [(n, el) for n, el in items if n["key"] == req["key"]]
        if len(matches) == 1:
            item, element = matches[0]
            result = act(element, item, req)
    print(json.dumps(result), flush=True)
