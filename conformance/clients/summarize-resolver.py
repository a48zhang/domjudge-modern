"""Check log/window markers from the official visual client; redact fixture credentials."""
from pathlib import Path
import re
import subprocess
import sys

root = Path(sys.argv[1])
for file in root.rglob("*.log"):
    logs = file.read_text(encoding="utf-8", errors="replace")
    for secret in sys.argv[2:]:
        logs = logs.replace(secret, "<fixture-secret>")
    file.write_text(logs, encoding="utf-8")
console = (root / "console.log").read_text(encoding="utf-8")
trace = "\n".join(file.read_text(encoding="utf-8") for file in (root / "logs").glob("*.log"))
windows = (root / "windows.txt").read_text(encoding="utf-8") if (root / "windows.txt").exists() else ""
screenshot = root / "display.png"
raster = subprocess.run(["identify", "-format", "%k", str(screenshot)], capture_output=True, text=True) if screenshot.exists() else None
markers = {
    "resolution_trace": "Resolution steps:" in trace,
    "frozen_submission_step": "Select submission id 10000000-0000-7000-8000-000000000023" in trace,
    "resolver_window": bool(re.search(r'"[^"]*Resolver[^"]*"', windows,re.IGNORECASE)),
    "nonblank_screenshot": bool(raster and raster.returncode == 0 and int(raster.stdout) > 10),
}
print(f"\n{root.name}: {markers}")
for line in console.splitlines() + [line for line in trace.splitlines() if "Select submission id 10000000-0000-7000-8000-000000000023" in line or "WebSocket" in line]:
    if re.search(r'initializing resolver|playback time|total pauses|resolution steps|unjudged|10000000-0000-7000-8000-000000000023|warn|error|exception|403|404',line,re.IGNORECASE):
        print(line[:290])

sys.exit(not all(markers.values()))
