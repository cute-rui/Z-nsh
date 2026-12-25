"""Operate the installed workstation through the desktop accessibility bus."""
import sys
import time

import gi

gi.require_version("Atspi", "2.0")
from gi.repository import Atspi, GLib


def children(parent):
    for index in range(parent.get_child_count()):
        child = parent.get_child_at_index(index)
        if child is not None:
            yield child


def button(pid, name):
    deadline = time.monotonic() + 8
    observed = set()
    last_error = ""
    while time.monotonic() < deadline:
        for _ in range(100):
            if not GLib.MainContext.default().iteration(False):
                break
        try:
            for app in children(Atspi.get_desktop(0)):
                if app.get_process_id() != pid:
                    continue
                pending = [app]
                while pending:
                    node = pending.pop()
                    label = node.get_name()
                    if label:
                        observed.add(label[:48])
                    if label == name:
                        action = node.get_action_iface()
                        if action is not None:
                            for index in range(action.get_n_actions()):
                                if action.get_action_name(index) == "nsh.activate":
                                    return action, index
                    pending.extend(children(node))
        except GLib.Error as error:
            # The previous view can disappear while the new panel is mounting.
            last_error = str(error)
        time.sleep(0.05)
    raise RuntimeError(f"Missing accessible action {name!r} for {pid}. "
                       f"Observed {sorted(observed)[:36]}. {last_error}")


def exercise(pid):
    # Confirm each activation by looking up the resulting view. Never retry
    # a press when a reply is lost, as these controls toggle state.
    for name, after in [("Pause indexing", "Resume indexing"),
                        ("Focus", "Show panels"),
                        ("Show panels", "Search"),
                        ("Search", "Find"),
                        ("Folders", "Forward"),
                        ("Resume indexing", "Pause indexing")]:
        action, index = button(pid, name)
        if not action.do_action(index):
            raise RuntimeError(f"AT-SPI declined {name!r}")
        button(pid, after)
        print(f"AT-SPI activated {name!r} and found {after!r}", flush=True)


if __name__ == "__main__":
    Atspi.init()
    try:
        exercise(int(sys.argv[1]))
    finally:
        Atspi.exit()
