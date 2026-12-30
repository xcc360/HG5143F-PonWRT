// SPDX-License-Identifier: GPL-2.0-or-later
//! HG5143F (968560_HG5143F / CFE 1.0.38) backend for bcm685xx-migration-tools.
//!
//! The TEWA-1108V backend in `src/uenv.rs` patches 5 MCB/SPL magics and two
//! uEnv records inside a 2 MiB `loader` partition. HG5143F has NO uEnv and NO
//! U-Boot `loader` partition: CFE lives in `mtd3 "nvram"` (1 MiB), and active
//! slot selection is `brcm_blparms: boot_image=0|1` injected by CFE into
//! `/proc/device-tree`.
//!
//! This port implements read-only `--check` on the live device and an offline
//! backup gate. ALL flash-write commands are hard-gated off until serial RX is
//! restored and CFE's `cferam/vmlinux.lz` UBI boot path is verified on hardware.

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

/// Refuse every flash-modifying command on HG5143F in this build.
pub fn write_gate_error() -> String {
    "HG5143F flash writes are DISABLED in this build: TTL RX channel is read-only and \
     the CFE A/B boot path (cferam/vmlinux.lz + boot_image) is not yet verified on hardware. \
     Use --check (read-only) only; restore serial input and complete the U-Boot RAM trial first."
        .to_string()
}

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

fn read_dt_prop(path: &str) -> Option<String> {
    let raw = fs::read(path).ok()?;
    let text = String::from_utf8_lossy(&raw);
    Some(text.trim_end_matches(|c: char| c == '\0' || c.is_whitespace()).to_string())
}

fn parse_boot_image(blparms: &str) -> Option<u8> {
    blparms
        .split(|c: char| c == '\0' || c.is_whitespace())
        .find_map(|tok| tok.strip_prefix("boot_image="))
        .and_then(|v| v.parse::<u8>().ok())
        .filter(|v| *v <= 1)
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
    let blparms = fs::read_to_string(analysis.join("dt_blparms.txt"))
        .map_err(|e| format!("dt_blparms.txt: {e}"))?;
    let boot_image = parse_boot_image(&blparms);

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

/// Live read-only `--check` report for HG5143F.
#[cfg(target_os = "linux")]
pub fn check_system() -> Result<String, String> {
    let mut out = String::new();
    out.push_str("board: FiberHome HG5143F (Broadcom BCM68560_B1, CFE 1.0.38)\n");
    out.push_str(&format!(
        "kernel: {}\n",
        read_dt_prop("/proc/sys/kernel/osrelease").unwrap_or_else(|| "unknown".to_string())
    ));
    out.push_str(&format!("uid: {}\n", unsafe { libc::geteuid() }));

    let all = crate::mtd::discover_partitions()
        .map_err(|e| format!("Reading /proc/mtd failed: {e}"))?;
    let physical = crate::mtd::physical_partitions(&all);
    out.push_str(&format!(
        "physical MTD partitions: {} (skipped {} gluebi)\n",
        physical.len(),
        all.len().saturating_sub(physical.len())
    ));
    let expected = [
        ("rootfsA", MTD_ROOTFS_A_SIZE),
        ("rootfsB", MTD_ROOTFS_B_SIZE),
        ("data", MTD_DATA_SIZE),
        ("nvram", MTD_NVRAM_SIZE),
    ];
    let mut geometry_ok = physical.len() == 4;
    for (name, size) in expected {
        let found = physical.iter().find(|p| p.name == name);
        match found {
            Some(p) => {
                let ok = p.size == size as u64 && p.erase_size == PEB_SIZE as u64;
                if !ok {
                    geometry_ok = false;
                }
                out.push_str(&format!(
                    "  mtd{}: \"{}\" size={} MiB erase={} KiB writable={} {}\n",
                    p.index,
                    p.name,
                    p.size / (1024 * 1024),
                    p.erase_size / 1024,
                    if p.writeable() { "yes" } else { "no" },
                    if ok { "OK" } else { "GEOMETRY MISMATCH" }
                ));
            }
            None => {
                geometry_ok = false;
                out.push_str(&format!("  MISSING: \"{name}\"\n"));
            }
        }
    }

    // brcm_cfever is 10 binary bytes: "cfe-v" + [1, 0, 38, 163, 243] = 1.0.38-163.243
    let cfe_raw = fs::read("/proc/device-tree/brcm_cfever").ok();
    let cfe = match cfe_raw.as_deref() {
        Some(raw) if raw.len() >= 10 && raw.starts_with(b"cfe-v") => {
            let version = format!("{}.{}.{}-{}.{}", raw[5], raw[6], raw[7], raw[8], raw[9]);
            if version == CFE_EXPECTED_VERSION {
                format!("OK (cfe-v {version})")
            } else {
                format!("UNEXPECTED (cfe-v {version})")
            }
        }
        Some(raw) => format!("UNEXPECTED ({} bytes)", raw.len()),
        None => "ERROR: /proc/device-tree/brcm_cfever unavailable".to_string(),
    };
    out.push_str(&format!("cfe: {cfe}\n"));

    let blparms = read_dt_prop("/proc/device-tree/brcm_blparms").unwrap_or_default();
    out.push_str(&format!(
        "boot_image: {}\n",
        parse_boot_image(&blparms)
            .map(|v| v.to_string())
            .unwrap_or_else(|| "ERROR: boot_image not found in brcm_blparms".to_string())
    ));

    let nvram = read_dt_prop("/proc/device-tree/brcm_nvram").unwrap_or_default();
    out.push_str(&format!(
        "board identity: {}\n",
        if nvram.contains(BOARD_NAME) {
            format!("OK ({BOARD_NAME})")
        } else {
            "ERROR: 968560_HG5143F not found in brcm_nvram".to_string()
        }
    ));
    // #address-cells=2, #size-cells=2: reg = start(8B) + size(8B), size = 0x20000000
    let mem = fs::read("/proc/device-tree/memory@00000000/reg")
        .ok()
        .and_then(|r| {
            let size = if r.len() >= 16 {
                u32::from_be_bytes(r[12..16].try_into().ok()?) as u64
            } else if r.len() >= 8 {
                u32::from_be_bytes(r[4..8].try_into().ok()?) as u64
            } else {
                return None;
            };
            Some(format!("{} MiB DDR3 (CFE dynamic /memory)", size / (1024 * 1024)))
        })
        .unwrap_or_else(|| "unknown".to_string());
    out.push_str(&format!("memory: {mem}\n"));

    match crate::ubi::discover_all_ubi() {
        Ok(devs) => {
            out.push_str(&format!("attached UBI devices: {}\n", devs.len()));
            for d in &devs {
                out.push_str(&format!(
                    "  ubi{} (mtd{}): leb={} KiB avail_pebs={} total_pebs={} bad_pebs={}\n",
                    d.dev_index,
                    d.info.mtd_num.unwrap_or(0),
                    d.info.leb_size / 1024,
                    d.info.avail_eraseblocks,
                    d.info.total_eraseblocks,
                    d.info.bad_peb_count
                ));
                for v in &d.volumes {
                    out.push_str(&format!(
                        "    ubi{}_{}: \"{}\" type={} data={:.2} MiB reserved_ebs={}\n",
                        d.dev_index,
                        v.vol_id,
                        v.name,
                        v.vol_type,
                        v.data_bytes as f64 / (1024.0 * 1024.0),
                        v.reserved_ebs
                    ));
                }
            }
        }
        Err(e) => out.push_str(&format!("ubi: ERROR: {e}\n")),
    }

    out.push_str(&format!(
        "geometry gate: {}\n",
        if geometry_ok { "OK" } else { "FAILED" }
    ));
    out.push_str("FLASH WRITE: DISABLED (read-only HG5143F port; serial RX gate pending)\n");
    out.push_str(&write_gate_error());
    out.push('\n');
    Ok(out)
}
