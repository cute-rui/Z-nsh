"""Launch the packaged Linux UI on a disposable X display with software rendering."""
from collections import Counter
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import traceback

from Xlib import X
from Xlib.display import Display
from Xlib.error import BadDrawable, BadMatch, BadWindow
from Xlib.protocol.event import ClientMessage


# These eight colors fall in separate bins with room for JPEG rounding.
# Each of the first two rows must be painted in the default 1280 x 800 grid.
patches = [(3, 0, 0), (0, 3, 0), (0, 0, 3), (3, 0, 3),
           (3, 3, 0), (0, 3, 3), (3, 1, 0), (1, 0, 3)]


def create_library(folder):
    folder.mkdir()
    sources = []
    for rgb in patches + [(1, 1, 1)]:
        color = "".join(f"{32 + 64 * c:02x}" for c in rgb)
        sources.append(subprocess.check_output(
            ["convert", "-size", "160x120", "xc:#" + color, "jpeg:-"]))
    for index in reversed(range(100_000)):
        (folder / f"img-{index:05}.jpg").write_bytes(sources[min(index, len(patches))])


def visible_patches(display):
    # Sample only the image area on the Linux x86_64 Xvfb runner.
    # Ignore labels and small icons in the grid.
    root = display.screen().root
    for window in root.query_tree().children:
        if window.get_attributes().map_state != X.IsViewable:
            continue
        size = window.get_geometry()
        if size.width < 1000 or size.height < 700:
            continue
        # A GTK window may have its own ARGB visual even on a 24-bit
        # screen. Sample the visible pixels of the root at its position.
        image = root.get_image(size.x + 240, size.y + 220, 730, 470,
                               X.ZPixmap, 0xffffffff)
        stride, remainder = divmod(len(image.data), 470)
        # X11 pads packed BGR scanlines to a multiple of four bytes.
        pixel = {730 * 4: 4, (730 * 3 + 3) // 4 * 4: 3}.get(stride)
        if image.depth not in (24, 32) or remainder or pixel is None:
            raise RuntimeError(f"Unsupported X11 image depth {image.depth}, {len(image.data)} bytes")
        data = image.data
        bins = Counter((data[i + 2] >> 6, data[i + 1] >> 6, data[i] >> 6)
                       for y in range(0, 470, 8)
                       for i in range(y * stride, y * stride + 730 * pixel, 8 * pixel))
        return sum(bins[color] >= 64 for color in patches)
    return 0


def measure_grid(app, folder, launch):
    # Use the last observation before catalog creation as an upper bound on
    # time to paint. Include the shell's event polling and texture uploads.
    previous = launch
    while True:
        observed = time.monotonic()
        if (folder / ".znsh").exists():
            break
        if app.poll() is not None or time.monotonic() - launch >= 12:
            raise RuntimeError("The packaged workstation did not open the folder")
        previous = observed
        time.sleep(0.003)
    display = Display()
    first = None
    count = 0
    try:
        while app.poll() is None and time.monotonic() - previous < 8:
            try:
                count = visible_patches(display)
            except (BadWindow, BadDrawable, BadMatch):
                # A temporary surface disappeared during window enumeration.
                time.sleep(0.018)
                continue
            elapsed = round((time.monotonic() - previous) * 1000)
            if count and first is None:
                first = elapsed
            if count == len(patches):
                break
            time.sleep(0.018)
    finally:
        display.close()
    return dict(inputFiles=100000, firstPaintMs=first, visibleImages=count,
                twoRowsMs=elapsed if count == len(patches) else None, targetMs=1000,
                fromLaunchMs=round((time.monotonic() - launch) * 1000))


def close_app(app, session_end):
    if app.poll() is not None:
        raise RuntimeError("Workstation exited before the close request")
    if session_end:
        # Reproduce the session shutdown that used to hit gtk_widget_unparent.
        app.terminate()
        method = "SIGTERM"
    else:
        display = Display()
        method = "WM_DELETE_WINDOW"
        try:
            delete = display.intern_atom(method)
            for window in display.screen().root.query_tree().children:
                if window.get_attributes().map_state != X.IsViewable:
                    continue
                if delete not in (window.get_wm_protocols() or []):
                    continue
                if window.get_geometry().width < 930:
                    continue
                window.send_event(ClientMessage(
                    window=window, client_type=display.intern_atom("WM_PROTOCOLS"),
                    data=(32, [delete, X.CurrentTime, 0, 0, 0])))
                display.sync()
                break
            else:
                raise RuntimeError("No closeable workstation window")
        finally:
            display.close()
    code = app.wait(timeout=10)
    if code != 0:
        raise RuntimeError(f"Workstation exited with {code} following {method}")
    return dict(method=method, exitCode=code, fatalCriticals=True)


out = Path(os.environ["RUNNER_TEMP"]) / "display"
out.mkdir(exist_ok=True)
binary = Path.cwd() / "Imagingworkstation"


def second_launch(app, binary, home, env, library):
    library.mkdir()
    path = library / "Opened from another process.jpg"
    subprocess.run(["convert", "-size", "80x64", "gradient:red-blue", str(path)], check=True)
    subprocess.run([str(binary), "--znsh-open", str(path)], env=env, cwd=home,
                   timeout=10, check=True)
    deadline = time.monotonic() + 8
    while time.monotonic() < deadline and app.poll() is None:
        if (library / ".znsh/library.db").is_file():
            print("The first window opened a file from the second launch", flush=True)
            return
        time.sleep(0.05)
    raise RuntimeError("Second launch did not reach the running workstation")


def measure(scale, font):
    with tempfile.TemporaryDirectory() as home:
        env = dict(os.environ, HOME=home, XDG_CACHE_HOME=home+"/cache", XDG_CONFIG_HOME=home+"/config",
                   XDG_DATA_HOME=home+"/data", GDK_SCALE=str(scale), GDK_DPI_SCALE=font,
                   GDK_BACKEND="x11", GSK_RENDERER="cairo", LIBGL_ALWAYS_SOFTWARE="1",
                   GTK_A11Y="atspi", G_DEBUG="fatal-criticals")
        command = [str(binary)]
        library = Path(home) / "Studio trial"
        large = font == "1.5"
        if large:
            create_library(library)
            command.extend(["--znsh-open", str(library)])
        if scale == 2:
            library.mkdir()
            subprocess.run(["convert", "-size", "80x64", "gradient:green-blue", str(library / "Lens 1.jpg")], check=True)
            command.extend(["--znsh-open", str(library / "Lens 1.jpg")])
        started = time.monotonic()
        app = subprocess.Popen(command, env=env, cwd=home)
        try:
            if large:
                grid = measure_grid(app, library, started)
                print(json.dumps(grid), flush=True)
                (out / "catalog-display.json").write_text(json.dumps(grid, indent=2))
                try:
                    subprocess.run([sys.executable, Path(__file__).with_name("linux-accessibility.py"),
                                    str(app.pid)], check=True, timeout=45)
                except subprocess.SubprocessError:
                    traceback.print_exc()
                    failures.append("AT-SPI activation")
            seen = None
            while not large and time.monotonic() - started < 12:
                if app.poll() is not None:
                    raise SystemExit(f"Package exited before launch ({app.returncode})")
                tree = subprocess.check_output(["xwininfo", "-root", "-tree"], text=True)
                if "workstation" in tree.lower():
                    seen = round((time.monotonic() - started) * 1000)
                    break
                time.sleep(0.05)
            if not large and seen is None:
                print(tree)
                raise SystemExit("No workstation window")
            # Wait for fonts and deferred content, then keep a visual artifact.
            time.sleep(1.5)
            if app.poll() is not None:
                raise SystemExit("Package closed after showing its window")
            if scale == 2 and not (library / ".znsh/library.db").is_file():
                raise SystemExit("File argument did not open its containing library")
            image = out / f"scale-{scale}-font-{font}.png"
            surface = Path(home) / "display.png"
            subprocess.run(["import", "-silent", "-window", "root", str(surface)], check=True, timeout=20)
            subprocess.run(["convert", str(surface), "-trim", "+repage", str(image)], check=True, timeout=20)
            width, height, colors = map(int, subprocess.check_output(
                ["identify", "-format", "%w %h %k", str(image)]).split())
            # The unconfigured Linux host can open at phone width and leave
            # just a sliver of usable space between the two tool panels.
            if width < 930 * scale or height < 590 * scale:
                raise SystemExit(f"Clipped workstation at {scale}x: {width}x{height}")
            if colors < 32:
                raise SystemExit("Blank workstation surface")
            timing = dict(grid=grid) if large else dict(windowMs=seen, targetMs=4000)
            entry = dict(**timing, gdkScale=scale, gdkDpiScale=font,
                         width=width, height=height, colors=colors)
            if scale == 1 and not large:
                try:
                    second_launch(app, binary, home, env, library)
                    entry["secondLaunch"] = True
                except (RuntimeError, subprocess.SubprocessError):
                    traceback.print_exc()
                    failures.append("second launch")
            entry["close"] = close_app(app, session_end=large)
            return entry
        finally:
            if app.poll() is None:
                app.terminate()
                try:
                    app.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    app.kill()
                    app.wait()


report = []
failures = []
for scale, font in [(1, "1"), (1, "1.5"), (2, "1")]:
    try:
        entry = measure(scale, font)
        print(json.dumps(entry), flush=True)
        if scale == 1 and font == "1" and entry["windowMs"] > entry["targetMs"]:
            failures.append("first Linux window exceeded 4 seconds")
        grid = entry.get("grid")
        if grid and (grid["twoRowsMs"] is None or grid["twoRowsMs"] > grid["targetMs"]):
            failures.append("first two rows exceeded one second")
    except (Exception, SystemExit) as error:
        traceback.print_exc()
        entry = dict(gdkScale=scale, gdkDpiScale=font, error=str(error))
        failures.append(f"display {scale}x, font {font}")
    report.append(entry)
    (out / "launch.json").write_text(json.dumps(report, indent=2))
if failures:
    raise SystemExit("Failed Linux checks — " + ", ".join(failures))
