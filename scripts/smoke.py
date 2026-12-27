"""Launch the native desktop build with a disposable profile on a CI runner."""
import os
from pathlib import Path
import subprocess
import tempfile

binary = Path("target/debug/minnow.exe" if os.name == "nt" else "target/debug/minnow")
with tempfile.TemporaryDirectory() as profile:
    env = dict(os.environ, XDG_DATA_HOME=profile, LOCALAPPDATA=profile, APPDATA=profile,
               G_DEBUG="fatal-criticals", GSK_RENDERER="cairo")
    with subprocess.Popen([binary], env=env) as app:
        try:
            status = app.wait(timeout=5)
        except subprocess.TimeoutExpired:
            app.terminate()
        else:
            raise SystemExit(f"Minnow exited during startup with status {status}")
