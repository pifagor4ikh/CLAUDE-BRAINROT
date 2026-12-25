"""Собирает бинарники плагина для Linux и macOS. Нужны cargo-zigbuild и zig."""

import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGETS = {
    "x86_64-unknown-linux-musl": "linux-x86_64",
    "aarch64-unknown-linux-musl": "linux-arm64",
    "aarch64-apple-darwin": "macos-arm64",
    "x86_64-apple-darwin": "macos-x86_64",
}

subprocess.run(["rustup", "target", "add", *TARGETS], check=True)
for target, name in TARGETS.items():
    subprocess.run(
        ["cargo-zigbuild", "zigbuild", "--release", "--locked", "--target", target, "--target-dir", "target/unix"],
        cwd=ROOT,
        check=True,
    )
    shutil.copyfile(ROOT / "target/unix" / target / "release/brainrot", ROOT / f"plugin/bin/brainrot-{name}")
