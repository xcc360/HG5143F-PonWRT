#!/usr/bin/env python3
"""Idempotently add the HG5143F SBI/NVRAM safety audit & splice binary to
crysister/bcm685xx-migration-tools.

Must be run AFTER scripts/apply_hg5143f_migration.py (provides lib hg5143f).
All other binaries are left unchanged.
"""
import pathlib
import shutil
import sys


def main() -> int:
    if len(sys.argv) != 2:
        raise SystemExit("usage: apply_hg5143f_sbi.py <upstream-checkout-dir>")
    root = pathlib.Path(sys.argv[1])
    repo = pathlib.Path(__file__).resolve().parent.parent
    src = root / "src"
    if not (src / "hg5143f.rs").is_file():
        raise SystemExit("run scripts/apply_hg5143f_migration.py first")

    backend = repo / "assets" / "migration-tools" / "src" / "hg5143f_sbi.rs"
    dst = src / "hg5143f_sbi.rs"
    if not dst.exists() or dst.read_bytes() != backend.read_bytes():
        shutil.copyfile(backend, dst)
        print("[OK]   src/hg5143f_sbi.rs")
    else:
        print("[SKIP] src/hg5143f_sbi.rs already current")

    cargo = root / "Cargo.toml"
    text = cargo.read_text(encoding="utf-8")
    marker = 'name = "bcm685xx-migration-tools-hg5143f-sbi"'
    if marker not in text:
        block = """
[[bin]]
name = "bcm685xx-migration-tools-hg5143f-sbi"
path = "src/hg5143f_sbi.rs"
"""
        cargo.write_text(text.rstrip() + "\n" + block, encoding="utf-8")
        print("[OK]   Cargo.toml: HG5143F SBI/NVRAM binary")
    else:
        print("[SKIP] Cargo.toml already patched")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
