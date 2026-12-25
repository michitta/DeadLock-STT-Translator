import argparse
import hashlib
import shutil
import struct
import subprocess
import tempfile
import tomllib
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile

from notices import write_notices
from panorama import build_template

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = ROOT / "VC3/Cargo.toml"
OUTPUT = ROOT / "VC3/bin"
CACHE = ROOT / ".deps"
UPSTREAM = "DeadlockTranslate-0.7.7"
RELEASE = "https://github.com/jinganwushideng/deadlock-translate/releases/download/v0.7.7"
WEIGHTS = "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1"
VAD = "https://huggingface.co/ggml-org/whisper-vad/resolve/9ffd54a1e1ee413ddf265af9913beaf518d1639b"
RUNTIME = f"{UPSTREAM}-win-x64.zip"
ORIGINAL_SOURCE = f"{UPSTREAM}-source.zip"
DOWNLOADS = {
    RUNTIME: (
        f"{RELEASE}/{RUNTIME}",
        "8b8ab2713a207fef200c168f1038b9d4612122f31f025c6ba071d9a16510109c",
    ),
    ORIGINAL_SOURCE: (
        f"{RELEASE}/{ORIGINAL_SOURCE}",
        "84f290d7d91af98deacaf675e8b7004324043698c46c8ffe6a9b8bf212f42bf5",
    ),
    "ggml-small-q5_1.bin": (
        f"{WEIGHTS}/ggml-small-q5_1.bin",
        "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb",
    ),
    "ggml-large-v3-q5_0.bin": (
        f"{WEIGHTS}/ggml-large-v3-q5_0.bin",
        "d75795ecff3f83b5faa89d1900604ad8c780abd5739fae406de19f23ecd98ad1",
    ),
    "silero-vad.bin": (
        f"{VAD}/ggml-silero-v6.2.0.bin",
        "2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987",
    ),
}
LIBRARIES = (
    "ggml-base-whisper.dll", "ggml-cpu-whisper.dll", "ggml-vulkan-whisper.dll",
    "ggml-whisper.dll", "whisper.dll",
)
DOCUMENTS = (
    "README.md", "docs/deadlock-voice.png", "SECURITY.md", "CHANGELOG.md", "NOTICE", "LICENSE",
    "THIRD-PARTY-NOTICES.md", "licenses/Apache-2.0.txt", "licenses/MIT.txt", "VC3/assets/OFL.txt",
)
SOURCE_FILES = (
    ".gitattributes", ".gitignore", ".github/workflows/check.yml", "build.ps1", "team.js", "team.test.js",
    "tools/package.py", "tools/notices.py", "tools/panorama.py", "data/deadlock-ru.tsv",
    "VC3/Cargo.lock", "VC3/Cargo.toml", "VC3/assets/Vollkorn.ttf", "VC3/assets/seal.svg",
    "VC3/assets/up.svg", "VC3/assets/down.svg",
    "VC3/assets/plus.svg", "VC3/assets/minus.svg", "VC3/assets/power.svg", "VC3/assets/divider.svg",
)


def sha256(path: Path) -> str:
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def fetch(name: str, offline: bool) -> Path:
    url, expected = DOWNLOADS[name]
    path = CACHE / name
    if not path.exists():
        if offline:
            raise FileNotFoundError(f"Missing offline dependency: {path}")
        print(f"Downloading {name}", flush=True)
        with tempfile.TemporaryDirectory(dir=CACHE) as temporary:
            download = Path(temporary) / name
            subprocess.run([
                "curl.exe", "--disable", "--fail", "--location", "--silent", "--show-error",
                "--proto", "=https", "--proto-redir", "=https", "--retry", "2",
                "--output", str(download), url,
            ], check=True)
            if sha256(download) != expected:
                raise ValueError(f"SHA-256 mismatch for download: {name}")
            download.replace(path)
    elif sha256(path) != expected:
        raise ValueError(f"SHA-256 mismatch in cache: {path}. Remove this file and rebuild.")
    return path


def prepare_runtime(offline: bool) -> None:
    gpu = OUTPUT / "GPU"
    gpu.mkdir(parents=True, exist_ok=True)
    CACHE.mkdir(exist_ok=True)
    for name in DOWNLOADS:
        source = fetch(name, offline)
        if name.endswith(".bin"):
            destination = gpu / name
            if not destination.exists() or sha256(destination) != DOWNLOADS[name][1]:
                shutil.copyfile(source, destination)
    with ZipFile(CACHE / RUNTIME) as archive:
        original = archive.read(f"{UPSTREAM}/dlt_translate_dir.vpk")
        template = build_template(original, (ROOT / "team.js").read_bytes())
        (OUTPUT / "team.template").write_bytes(template)
        for library in LIBRARIES:
            entry = f"{UPSTREAM}/voice/runtimes/vulkan/win-x64/{library}"
            with archive.open(entry) as source, (gpu / library).open("wb") as destination:
                shutil.copyfileobj(source, destination)
    shutil.copyfile(ROOT / "data/deadlock-ru.tsv", gpu / "deadlock-ru.tsv")
    write_notices(MANIFEST, OUTPUT / "THIRD-PARTY-RUST.txt", offline)


def source_archive(destination: Path) -> None:
    files = [ROOT / name for name in SOURCE_FILES + DOCUMENTS]
    files.extend(sorted((ROOT / "VC3/src").rglob("*.rs")))
    with ZipFile(destination, "w", compression=ZIP_DEFLATED) as archive:
        for path in files:
            if not path.resolve().is_relative_to(ROOT) or path.is_symlink():
                raise ValueError(f"Unexpected source link: {path}")
            archive.write(path, path.relative_to(ROOT).as_posix())

        # Retain the Panorama sources, their build inputs and original legal notices.
        # Do not ship the unrelated desktop applications or their installer scripts.
        with ZipFile(CACHE / ORIGINAL_SOURCE) as upstream:
            required = {
                "LICENSE", "NOTICE", "THIRD-PARTY-NOTICES.md", "version.json", "build-info.json",
                "scripts/prepare_mod.py", "scripts/native_bubble_layout.py", "scripts/vpk.py",
                "scripts/build_hero_labels.py", "scripts/term_extensions.py", "scripts/build.ps1",
                "scripts/build_identity.py", "mod/panorama/scripts/dlt_chat.js",
                "mod/panorama/styles/dlt_chat.css", "mod/panorama/styles/dlt_native_bubble.css",
                "mod/panorama/styles/dlt_toast.css",
            }
            required.update(n for n in upstream.namelist() if n.startswith("mod/panorama/"))
            for name in sorted(required):
                archive.writestr(f"third-party/panorama/{name}", upstream.read(name))


def payload(sources: Path) -> dict[str, Path]:
    files = {name: ROOT / name for name in DOCUMENTS}
    for name in ("Calls.exe", "team.template", "THIRD-PARTY-RUST.txt"):
        files[name] = OUTPUT / name
    models = [name for name in DOWNLOADS if name.endswith(".bin")]
    for name in ("SpeechGpu.exe", "deadlock-ru.tsv", *LIBRARIES, *models):
        files[f"GPU/{name}"] = OUTPUT / "GPU" / name
    files[sources.name] = sources
    return files


def assemble(stub: Path, destination: Path, files: dict[str, Path]) -> None:
    rows = []
    with destination.open("wb") as package:
        with stub.open("rb") as executable:
            shutil.copyfileobj(executable, package)
        for relative, path in files.items():
            digest = hashlib.sha256()
            start = package.tell()
            with path.open("rb") as source:
                while chunk := source.read(1024 * 1024):
                    digest.update(chunk)
                    package.write(chunk)
            if path.name in DOWNLOADS and digest.hexdigest() != DOWNLOADS[path.name][1]:
                raise ValueError(f"Unexpected payload: {relative}")
            name = relative.replace("/", "\\")
            rows.append(f"{digest.hexdigest()}\t{package.tell() - start}\t{name}\n")
        manifest = "".join(rows).encode("utf-8")
        package.write(manifest)
        package.write(struct.pack("<Q8s", len(manifest), b"DVPKG001"))


def main() -> None:
    parser = argparse.ArgumentParser(description="Package the Windows x64 release built by build.ps1")
    parser.add_argument("--stub", type=Path, required=True)
    parser.add_argument("--dist", type=Path, default=ROOT / "dist")
    parser.add_argument("--offline", action="store_true")
    options = parser.parse_args()
    if (OUTPUT / "Pair").exists() or (ROOT / "Pair").exists():
        parser.error("Do not package a live installation")
    version = tomllib.loads(MANIFEST.read_text(encoding="utf-8"))["package"]["version"]
    destination = options.dist / f"v{version}"
    destination.mkdir(parents=True, exist_ok=True)
    prepare_runtime(options.offline)
    with tempfile.TemporaryDirectory(dir=destination) as temporary:
        sources = Path(temporary) / "DeadlockVoice-source.zip"
        setup = Path(temporary) / "DeadlockVoice-Setup.exe"
        sums = Path(temporary) / "SHA256SUMS.txt"
        source_archive(sources)
        assemble(options.stub, setup, payload(sources))
        checksums = "".join(f"{sha256(path)}  {path.name}\n" for path in (setup, sources))
        sums.write_text(checksums, encoding="ascii", newline="\n")
        for path in (setup, sources, sums):
            path.replace(destination / path.name)
    print(f"{destination}\n{checksums}")


if __name__ == "__main__":
    main()
