"""Launch the packaged Linux UI on a disposable X display with software rendering."""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time

out = Path(os.environ["RUNNER_TEMP"]) / "display"
out.mkdir(exist_ok=True)
binary = Path.cwd() / "Imagingworkstation"
report = []
for scale, font in [(1, "1"), (1, "1.5"), (2, "1")]:
    with tempfile.TemporaryDirectory() as home:
        env = dict(os.environ, HOME=home, XDG_CACHE_HOME=home+"/cache", XDG_CONFIG_HOME=home+"/config",
                   XDG_DATA_HOME=home+"/data", GDK_SCALE=str(scale), GDK_DPI_SCALE=font,
                   GDK_BACKEND="x11", GSK_RENDERER="cairo", LIBGL_ALWAYS_SOFTWARE="1")
        command = [str(binary)]
        library = Path(home) / "Studio trial"
        if scale == 2:
            library.mkdir()
            subprocess.run(["convert", "-size", "80x64", "gradient:green-blue", str(library / "Lens 1.jpg")], check=True)
            command.extend(["--znsh-open", str(library / "Lens 1.jpg")])
        started = time.monotonic()
        app = subprocess.Popen(command, env=env, cwd=home)
        try:
            seen = None
            while time.monotonic() - started < 12:
                if app.poll() is not None:
                    raise SystemExit(f"Package exited before launch ({app.returncode})")
                tree = subprocess.check_output(["xwininfo", "-root", "-tree"], text=True)
                if "workstation" in tree.lower():
                    seen = round((time.monotonic() - started) * 1000)
                    break
                time.sleep(0.05)
            if seen is None:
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
            report.append(dict(windowMs=seen, targetMs=4000, gdkScale=scale,
                               gdkDpiScale=font, width=width, height=height, colors=colors))
            print(json.dumps(report[-1]))
        finally:
            if app.poll() is None:
                app.terminate()
                try:
                    app.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    app.kill()
                    app.wait()
(out / "launch.json").write_text(json.dumps(report, indent=2))
if report[0]["windowMs"] > 4000:
    raise SystemExit("First Linux window exceeded the 4 s budget")
