"""Package a native release build and its license notices."""

import json
import platform
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

REVIEWED = {
    "0BSD", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "BSL-1.0", "CC0-1.0",
    "ISC", "MIT", "MIT-0", "MPL-2.0", "Unicode-3.0", "Unlicense", "Zlib",
    "(Apache-2.0 OR MIT) AND BSD-3-Clause",
    "(MIT OR Apache-2.0) AND Unicode-3.0",
    "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT",
    "Apache-2.0 OR GPL-2.0-only",  # self_cell uses the Apache option.
}


def notices(output, host):
    metadata = json.loads(subprocess.check_output([
        "cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", host
    ]))
    extra = Path("packaging/THIRD-PARTY.txt").read_text(encoding="utf-8")
    texts = {}
    for crate in metadata["packages"]:
        if not crate["source"]:
            continue
        name = f"{crate['name']} {crate['version']}"
        root = Path(crate["manifest_path"]).parent
        license_id = crate["license"]
        if not license_id:
            raise ValueError(f"Review license for {name}")
        alternatives = license_id.replace("/", " OR ").split(" OR ")
        if license_id not in REVIEWED and any(term.strip() not in REVIEWED for term in alternatives):
            raise ValueError(f"Review {name} before release: {license_id}")
        print(f"{name} | {license_id}", file=output)
        found = False
        for path in sorted(root.rglob("*")):
            if not path.name.lower().startswith(("license", "licence", "copying", "notice", "copyright", "ofl.")):
                continue
            if path.is_file() and path.suffix.lower() not in (".rs", ".py", ".js", ".png"):
                text = path.read_text(encoding="utf-8", errors="replace").strip()
                if text:
                    texts.setdefault(text, []).append(f"{name}/{path.relative_to(root).as_posix()}")
                    found = True
        if not found and "Apache-2.0" not in license_id and name not in extra:
            raise ValueError(f"Missing attribution for {name}")
    print("\n" + extra, file=output)
    for text, sources in texts.items():
        print("\n".join(sources), text, "", sep="\n\n", file=output)


def main():
    windows = sys.platform == "win32"
    if sys.platform not in ("win32", "linux") or platform.machine().lower() not in ("x86_64", "amd64"):
        raise SystemExit("Expected x86-64 Windows or Linux")
    name = "nexus-" + ("windows" if windows else "linux") + "-x86_64"
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp) / name
        folder.mkdir()
        for program in ("nexus", "nexus-init", "nexus-validate"):
            shutil.copy(Path("target/release") / (program + (".exe" if windows else "")), folder)
        shutil.copy("LICENSE", folder)
        shutil.copy("README.md", folder)
        shutil.copytree("assets/readme", folder / "assets/readme")
        with (folder / "THIRD-PARTY.txt").open("w", encoding="utf-8") as output:
            notices(output, "x86_64-pc-windows-msvc" if windows else "x86_64-unknown-linux-gnu")
        shutil.make_archive("packages/" + name, "zip" if windows else "gztar", tmp, name)


if __name__ == "__main__":
    main()
