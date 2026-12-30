"""Collects the licences of everything built into Zipwell.exe."""
import json, pathlib, subprocess, sys

root = pathlib.Path(__file__).parent.parent
meta = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--format-version", "1", "--filter-platform", "x86_64-pc-windows-gnu"], cwd=root))
out = ["Zipwell is built with the software below.\n",
       "=== UnRAR source code ===\n", (root / "vendor/unrar_sys/vendor/unrar/license.txt").read_text(encoding="utf-8", errors="replace")]
seen = {}
for p in sorted(meta["packages"], key=lambda p: p["name"]):
    if p["name"] == "zipwell":
        continue
    out.append(f"{p['name']} {p['version']}: {p['license'] or 'see its licence file'}")
    for f in sorted(pathlib.Path(p["manifest_path"]).parent.glob("*")):
        if f.is_file() and f.name.upper().startswith(("LICENSE", "LICENCE", "COPYING", "NOTICE")):
            seen.setdefault(f.read_text(encoding="utf-8", errors="replace").strip(), []).append(p["name"])
for text, names in seen.items():
    out.append(f"\n=== {', '.join(sorted(set(names)))} ===\n\n{text}")
pathlib.Path(sys.argv[1]).write_text("\n".join(out), encoding="utf-8-sig", newline="\r\n")
