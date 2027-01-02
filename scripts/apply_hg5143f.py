#!/usr/bin/env python3
"""Apply HG5143F stage-2 U-Boot adaptation to crysister/bcm685xx-uboot.

Run from the root of a checkout of crysister/bcm685xx-uboot:

    python3 scripts/apply_hg5143f.py /path/to/this/repo

Idempotent: safe to re-run. Fails loudly if upstream structure changed.
"""
import re
import shutil
import sys
from pathlib import Path

ASSETS = Path(sys.argv[1]).resolve() / "assets" / "uboot"
ROOT = Path.cwd()

def must_replace(path: Path, old: str, new: str):
    text = path.read_text(encoding="utf-8")
    if new in text:
        print(f"[OK] already patched: {path}")
        return
    if old not in text:
        raise SystemExit(f"[ERROR] upstream anchor not found in {path}:\n{old!r}")
    path.write_text(text.replace(old, new, 1), encoding="utf-8")
    print(f"[PATCH] {path}")

# 1. defconfig + DTS
shutil.copy2(ASSETS / "hg5143f_defconfig", ROOT / "configs" / "hg5143f_defconfig")
shutil.copy2(ASSETS / "hg5143f.dts",
             ROOT / "dts/upstream/src/arm64/broadcom/bcmbca/hg5143f.dts")
print("[COPY] configs/hg5143f_defconfig")
print("[COPY] dts/upstream/src/arm64/broadcom/bcmbca/hg5143f.dts")

# 2. Kconfig: declare CONFIG_TARGET_HG5143F
kconfig = ROOT / "board/broadcom/bcmbca/Kconfig"
kt = kconfig.read_text(encoding="utf-8")
block = """
config TARGET_HG5143F
	bool "FiberHome HG5143F (968560_HG5143F)"
	depends on BCM6856
"""
if "config TARGET_HG5143F" not in kt:
    kconfig.write_text(kt.rstrip() + "\n" + block, encoding="utf-8")
    print("[PATCH] board/broadcom/bcmbca/Kconfig (+TARGET_HG5143F)")
else:
    print("[OK] already patched: board/broadcom/bcmbca/Kconfig")

# 3. board.c: guard TEWA-1108V pinmux/GPIO init, append hg5143f_boot command
board_c = ROOT / "board/broadcom/bcmbca/board.c"
bt = board_c.read_text(encoding="utf-8")
pat = re.compile(
    r"(int board_init\(void\)\s*\{\s*)#ifdef (CONFIG_BCM\w+)"
)
guarded = re.compile(
    r"int board_init\(void\)\s*\{\s*#if defined\((CONFIG_BCM\w+)\) && !defined\(CONFIG_TARGET_HG5143F\)"
)
if guarded.search(bt):
    print("[OK] already patched: board/broadcom/bcmbca/board.c (guard)")
elif pat.search(bt):
    bt = pat.sub(
        r"\1#if defined(\2) && !defined(CONFIG_TARGET_HG5143F)",
        bt,
        count=1,
    )
    board_c.write_text(bt, encoding="utf-8")
    print("[PATCH] board/broadcom/bcmbca/board.c (guard TEWA pinmux)")
else:
    raise SystemExit("[ERROR] board_init anchor not found in board.c")

cmd_src = (ASSETS / "hg5143f_boot_cmd.h").read_text(encoding="utf-8")
bt = board_c.read_text(encoding="utf-8")
if "do_hg5143f_boot" not in bt:
    board_c.write_text(bt.rstrip() + "\n\n" + cmd_src, encoding="utf-8")
    print("[PATCH] board/broadcom/bcmbca/board.c (+hg5143f_boot)")

print("[DONE] HG5143F adaptation applied")
