// SPDX-License-Identifier: GPL-2.0-or-later
//! HG5143F (968560_HG5143F / CFE 1.0.38) backend for bcm685xx-migration-tools.
//!
//! The TEWA-1108V backend in `src/uenv.rs` patches 5 MCB/SPL magics and two
//! uEnv records inside a 2 MiB `loader` partition. HG5143F has NO uEnv and NO
//! U-Boot `loader` partition: its CFE lives in `mtd3 "nvram"` (1 MiB), and
//! active slot selection lives in `brcm_blparms: boot_image=0|1` injected by
//! CFE into `/proc/device-tree`.
//!
//! This module implements the read-only `--check` gate on offline backups and
//! defines the geometry for a CFE-preserving A/B migration. Installing a
//! chainloaded U-Boot MUST be gated on serial verification of how CFE parses
//! the `cferam/vmlinux.lz` UBI volume and how `boot_image` can be switched.

use std::fs;
use std::path::Path;

pub const MTD_ROOTFS_A_SIZE: usize = 0x04f0_0000;
pub const MTD_ROOTFS_B_SIZE: usize = 0x04f0_0000;
pub const MTD_DATA_SIZE: usize = 0x0600_0000;
pub const MTD_NVRAM_SIZE: usize = 0x0010_0000;

pub const PEB_SIZE: usize = 0x0002_0000;
pub const PAGE_SIZE: usize = 0x0000_0800;
pub const UBI_EC_MAGIC: u32 = 0x5542_4923; // "UBI#"
pub const UBI_EC_VERSION: u8 = 1;
pub const UBI_VID_HDR_OFFSET: u32 = 0x800;
pub const UBI_DATA_OFFSET: u32 = 0x1000;

pub const FACTORY_VOL_SIZE: usize = 5_586_944; // 44 LEBs * 126976
pub const CFE_EXPECTED_VERSION: &str = "1.0.38-163.243";
pub const BOARD_NAME: &str = "968560_HG5143F";

#[derive(Debug, Clone)]
pub struct Hg5143fCheck {
    pub mtd_sizes_ok: bool,
    pub ubi_headers_ok: bool,
    pub boot_image: Option<u8>,
    pub factory_size_ok: bool,
    pub cfe_version_ok: bool,
    pub board_name_ok: bool,
}

impl Hg5143fCheck {
    pub fn all_green(&self) -> bool {
        self.mtd_sizes_ok
            && self.ubi_headers_ok
            && self.boot_image.is_some()
            && self.factory_size_ok
            && self.cfe_version_ok
            && self.board_name_ok
    }
}

fn read_u32_be(data: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(off..off + 4)?.try_into().ok()?))
}

fn valid_ubi_container(data: &[u8]) -> bool {
    data.len() >= 64
        && read_u32_be(data, 0) == Some(UBI_EC_MAGIC)
        && data[4] == UBI_EC_VERSION
        && read_u32_be(data, 0x10) == Some(UBI_VID_HDR_OFFSET)
        && read_u32_be(data, 0x14) == Some(UBI_DATA_OFFSET)
}

/// Read-only offline gate against `E:\路由器刷机\ONT\HG5143F\Org`.
pub fn check_backup(org_dir: &Path) -> Result<Hg5143fCheck, String> {
    let expected = [
        ("mtd0_rootfsA.bin", MTD_ROOTFS_A_SIZE),
        ("mtd1_rootfsB.bin", MTD_ROOTFS_B_SIZE),
        ("mtd2_data.bin", MTD_DATA_SIZE),
        ("mtd3_nvram.bin", MTD_NVRAM_SIZE),
    ];
    let mut sizes_ok = true;
    let mut ubi_ok = true;
    for (name, size) in expected {
        let p = org_dir.join(name);
        let data = fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
        if data.len() != size {
            sizes_ok = false;
        }
        if name.starts_with("mtd0") || name.starts_with("mtd1") {
            if !valid_ubi_container(&data) {
                ubi_ok = false;
            }
        }
    }

    let factory = fs::read(org_dir.join("ubi2_2_factory.bin"))
        .map_err(|e| format!("ubi2_2_factory.bin: {e}"))?;

    let analysis = org_dir.join("analysis");
    let blparms = fs::read(analysis.join("dt_blparms.txt"))
        .map_err(|e| format!("dt_blparms.txt: {e}"))?;
    let blparms = String::from_utf8_lossy(&blparms);
    let boot_image = blparms
        .split(|c: char| c == '\0' || c.is_whitespace())
        .find_map(|tok| tok.strip_prefix("boot_image="))
        .and_then(|v| v.parse::<u8>().ok())
        .filter(|v| *v <= 1);

    let boot = fs::read_to_string(analysis.join("bootupmessages.txt"))
        .map_err(|e| format!("bootupmessages.txt: {e}"))?;
    let nvram = fs::read_to_string(analysis.join("dt_nvram.txt"))
        .map_err(|e| format!("dt_nvram.txt: {e}"))?;

    Ok(Hg5143fCheck {
        mtd_sizes_ok: sizes_ok,
        ubi_headers_ok: ubi_ok,
        boot_image,
        factory_size_ok: factory.len() == FACTORY_VOL_SIZE,
        cfe_version_ok: boot.contains(CFE_EXPECTED_VERSION),
        board_name_ok: nvram.contains(BOARD_NAME),
    })
}

/// Gate before any flash write on the device.
pub fn check_device_gate(cmd_output: &str) -> Result<(), String> {
    let required = [
        "mtd0: 04f00000 00020000 \"rootfsA\"",
        "mtd1: 04f00000 00020000 \"rootfsB\"",
        "mtd2: 06000000 00020000 \"data\"",
        "mtd3: 00100000 00020000 \"nvram\"",
    ];
    for line in required {
        if !cmd_output.contains(line) {
            return Err(format!("MTD gate failed, missing: {line}"));
        }
    }
    if !cmd_output.contains("boot_image=") {
        return Err("brcm_blparms missing boot_image".to_string());
    }
    Ok(())
}
