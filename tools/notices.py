import json
import subprocess
from pathlib import Path

NOTICE_NAMES = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")


def dependencies(manifest: Path, offline: bool) -> list[dict]:
    command = [
        "cargo", "metadata", "--format-version", "1", "--locked",
        "--filter-platform", "x86_64-pc-windows-msvc", "--manifest-path", str(manifest),
    ]
    if offline:
        command.append("--offline")
    metadata = json.loads(subprocess.check_output(command))
    graph = metadata["resolve"]
    edges = {node["id"]: node["deps"] for node in graph["nodes"]}
    pending = [graph["root"]]
    selected = set()
    while pending:
        current = pending.pop()
        if current in selected:
            continue
        selected.add(current)
        for dependency in edges[current]:
            if any(kind["kind"] is None for kind in dependency["dep_kinds"]):
                pending.append(dependency["pkg"])
    selected.remove(graph["root"])
    return [package for package in metadata["packages"] if package["id"] in selected]


def write_notices(manifest: Path, destination: Path, offline: bool) -> None:
    with destination.open("w", encoding="utf-8", newline="\n") as output:
        output.write("Rust dependencies for Windows x64 (normal edges, excluding build-only and test-only dependencies)\n")
        for package in dependencies(manifest, offline):
            name, version = package["name"], package["version"]
            folder = Path(package["manifest_path"]).parent
            files = sorted(path for path in folder.iterdir()
                           if path.is_file() and path.name.upper().startswith(NOTICE_NAMES))
            output.write(f"\n{'=' * 72}\n{name} {version} — {package['license']}\n")
            if not files:
                output.write(f"{package['repository']}\n")
                output.write(", ".join(package["authors"]) + "\n")
            for path in files:
                output.write(f"\n{path.name}\n{path.read_text(encoding='utf-8-sig')}\n")
