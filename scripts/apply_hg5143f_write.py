#!/usr/bin/env python3
"""Idempotently add the opt-in HG5143F flash-write binary to crysister/bcm685xx-migration-tools.

Must be run AFTER scripts/apply_hg5143f_migration.py.
The read-only `bcm685xx-migration-tools` binary is left unchanged.
"""
import pathlib
import shutil
import sys


def main() -> int:
    if len(sys.argv) != 2:
        raise SystemExit("usage: apply_hg5143f_write.py <upstream-checkout-dir>")
    root = pathlib.Path(sys.argv[1])
    repo = pathlib.Path(__file__).resolve().parent.parent
    src = root / "src"
    if not (src / "hg5143f.rs").is_file():
        raise SystemExit("run scripts/apply_hg5143f_migration.py first")

    backend = repo / "assets" / "migration-tools" / "src" / "hg5143f_write.rs"
    dst = src / "hg5143f_write.rs"
    if not dst.exists() or dst.read_bytes() != backend.read_bytes():
        shutil.copyfile(backend, dst)
        print("[OK]   src/hg5143f_write.rs")

    cargo = root / "Cargo.toml"
    text = cargo.read_text(encoding="utf-8")
    block = """
[features]
hg5143f-write = []

[[bin]]
name = "bcm685xx-migration-tools-hg5143f-write"
path = "src/hg5143f_write.rs"
required-features = ["hg5143f-write"]
"""
    if "bcm685xx-migration-tools-hg5143f-write" not in text:
        cargo.write_text(text.rstrip() + "\n" + block, encoding="utf-8")
        print("[OK]   Cargo.toml: opt-in write binary")
    else:
        print("[SKIP] Cargo.toml already patched")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
