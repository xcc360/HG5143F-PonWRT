#!/usr/bin/env python3
"""Offline verification of HG5143F porting constants against Org backups."""
import os
import re
import struct
import sys
import tarfile

ORG = r"E:\路由器刷机\ONT\HG5143F\Org"
ANALYSIS = os.path.join(ORG, "analysis")

EXPECTED = {
    "mtd0_rootfsA.bin": 0x04F00000,
    "mtd1_rootfsB.bin": 0x04F00000,
    "mtd2_data.bin": 0x06000000,
    "mtd3_nvram.bin": 0x00100000,
}
PEB = 0x20000
PAGE = 0x800
LEB = 126976
FACTORY_SIZE = 5586944

results = []


def check(name, ok, detail=""):
    results.append((name, bool(ok), detail))
    print(f"[{'PASS' if ok else 'FAIL'}] {name}" + (f"  {detail}" if detail else ""))


for fn, size in EXPECTED.items():
    p = os.path.join(ORG, fn)
    actual = os.path.getsize(p) if os.path.exists(p) else -1
    check(f"size {fn}", actual == size, f"0x{actual:x} vs 0x{size:x}")

for fn in ("mtd0_rootfsA.bin", "mtd1_rootfsB.bin"):
    with open(os.path.join(ORG, fn), "rb") as f:
        ec = f.read(64)
    magic, = struct.unpack(">I", ec[0:4])
    vid_off, = struct.unpack(">I", ec[0x10:0x14])
    data_off, = struct.unpack(">I", ec[0x14:0x18])
    check(f"UBI# EC header {fn}",
          magic == 0x55424923 and ec[4] == 1 and vid_off == 0x800 and data_off == 0x1000,
          f"magic={magic:08x} ver={ec[4]} vid=0x{vid_off:x} data=0x{data_off:x}")

with open(os.path.join(ANALYSIS, "dt_blparms.txt"), "rb") as f:
    bl = f.read().rstrip(b"\x00").decode("ascii", "replace")
check("boot_image=1 in brcm_blparms", "boot_image=1" in bl, bl[:96])

with open(os.path.join(ANALYSIS, "dt_nvram.txt"), "rb") as f:
    nv = f.read().decode("ascii", "replace")
check("board name 968560_HG5143F", "968560_HG5143F" in nv)
check("CFE TFTP 192.168.1.1", "e=192.168.1.1:ffffff00" in nv)

with open(os.path.join(ANALYSIS, "bootupmessages.txt"), "r", encoding="utf-8", errors="replace") as f:
    boot = f.read()
for needle, label in [
    ("1.0.38-163.243", "CFE version"),
    ('0x000000100000-0x000005000000 : "rootfsA"', "rootfsA range"),
    ('0x000005000000-0x000009f00000 : "rootfsB"', "rootfsB range"),
    ('0x000009f00000-0x00000ff00000 : "data"', "data range"),
    ('0x000000000000-0x000000100000 : "nvram"', "nvram range"),
    ("BCH-8", "NAND ECC"),
]:
    check(label, needle in boot)

with open(os.path.join(ORG, "ubi2_2_factory.bin"), "rb") as f:
    fac = f.read()
check("factory volume size", len(fac) == FACTORY_SIZE,
      f"{len(fac)} = {len(fac)/LEB:.0f} LEBs")

with tarfile.open(os.path.join(ORG, "config_backup.tar.gz"), "r:gz") as tf:
    txt = tf.extractfile("fhdata/factory_conf").read().decode("utf-8", "replace")
    dtxt = tf.extractfile("fhconf/data/.kernel_nvram.setting").read().decode("utf-8", "replace")
check("factory_conf brmac 68:9A:21:8E:E3:D0", "68:9A:21:8E:E3:D0" in txt)
check("factory_conf GPON SN", "46485454C012DA3B" in txt)
check("wifi nvram devid=0x4494", "devid=0x4494" in dtxt)

mem_path = os.path.join(ANALYSIS, "dt_live", "proc", "device-tree", "memory@00000000", "reg")
if os.path.exists(mem_path):
    reg = open(mem_path, "rb").read()
    base, size = struct.unpack(">QQ", reg[:16])
    check("live memory reg", base == 0 and size >= 0x1C000000,
          f"base=0x{base:x} size=0x{size:x} ({size/1048576:.0f} MiB)")
else:
    check("live memory reg", False, "dt_live not extracted")

print("\n=== Summary ===")
print(f"{sum(1 for _, ok, _ in results if ok)}/{len(results)} checks passed")
sys.exit(0 if all(ok for _, ok, _ in results) else 1)
