// SPDX-License-Identifier: GPL-2.0-or-later
//! HG5143F (968560_HG5143F) read-only factory backup backend for bcm685xx-factory.
//!
//! TEWA-1108V stores a 64 KiB fixed-layout `TEWA1108VFAC` image built from
//! `loader` uEnv + `bob`/`data` UBI volumes. HG5143F has a completely different
//! stock layout: 4 physical MTD partitions (rootfsA/rootfsB/data/nvram) plus
//! `ubi2:2 factory` (5,586,944 B = 44 LEBs of 126,976 B) and `fhdata/factory_conf`.
//!
//! This backend NEVER writes flash. It reads `/dev/ubi2_2`, verifies its geometry,
//! unpacks the UBIFS contents, parses board identity from `factory_conf`, and
//! emits a 64 KiB logical `HG5143FFAC` image with header/payload CRC32 for
//! offline archiving. GPON Password is intentionally excluded.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use crate::crc::crc32_ieee;
use crate::layout::{
    FACTORY_HEADER_SIZE, FACTORY_IMAGE_SIZE, FACTORY_PAYLOAD_OFF, HDR_OFF_BOSA_CAL_LEN,
    HDR_OFF_CREATED_TS, HDR_OFF_FLAGS, HDR_OFF_GENERATOR, HDR_OFF_HEADER_CRC, HDR_OFF_IMAGE_SIZE,
    HDR_OFF_PAYLOAD_CRC, HDR_OFF_VERSION, OFF_BASE_MAC, OFF_BOARD_ID, OFF_BOB_FCSN,
    OFF_BOSA_CAL, OFF_DEVICE_MODEL, OFF_DEVICE_SN, OFF_GPON_SN, OFF_MAC_COUNT, OFF_MFG_DATE,
    OFF_OUI, OFF_PON_TYPE, SIZE_BOSA_CAL,
};
use crate::live::LiveBackupResult;
use crate::ubifs::parse_ubifs;

pub const HG5143F_FACTORY_MAGIC: &[u8; 16] = b"HG5143FFAC\0\0\0\0\0\0";
pub const HG5143F_FACTORY_VOL_SIZE: usize = 5_586_944;
pub const HG5143F_LEB_SIZE: usize = 126_976;
pub const HG5143F_LEB_COUNT: usize = 44;
pub const HG5143F_VOL_SYSFS: &str = "/sys/class/ubi/ubi2_2";
pub const HG5143F_VOL_DEV: &str = "/dev/ubi2_2";
const GENERATOR_TAG: &[u8] = b"bcm685xx-factory v0.1.0 (HG5143F)";

#[derive(Debug, Clone, Default)]
pub struct Hg5143fFactoryConf {
    pub brmac: String,
    pub internetmac: String,
    pub tr069mac: String,
    pub voipmac: String,
    pub serial_number: String,
    pub gpon_sn: String,
    pub pon_flag: String,
    pub pon_mode: String,
    pub vendor_code: String,
    pub transceiver_serial: String,
    pub transceiver_type: String,
    pub manufacturer_oui: String,
    pub factory_date: String,
}

/// Parse the UCI-style `fhdata/factory_conf` text used by FiberHome HG5143F.
/// GPON Password is deliberately ignored and never retained.
pub fn parse_factory_conf(text: &str) -> Result<Hg5143fFactoryConf, String> {
    let mut f = Hg5143fFactoryConf::default();
    let mut key: Option<String> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix("config key '") {
            key = rest.split('\'').next().map(|s| s.to_string());
        } else if let Some(rest) = line.strip_prefix("option value '") {
            let value = rest.split('\'').next().unwrap_or("").to_string();
            if let Some(k) = key.take() {
                match k.as_str() {
                    "brmac" => f.brmac = value,
                    "internetmac" => f.internetmac = value,
                    "tr069mac" => f.tr069mac = value,
                    "voipmac" => f.voipmac = value,
                    "SerialNumber" => f.serial_number = value,
                    "GponSN" => f.gpon_sn = value,
                    "pon_flag" => f.pon_flag = value,
                    "pon_mode" => f.pon_mode = value,
                    "VendorCode" => f.vendor_code = value,
                    "transceiver_serial" => f.transceiver_serial = value,
                    "transceiver_type" => f.transceiver_type = value,
                    "ManufacturerOUI" => f.manufacturer_oui = value,
                    "factory_date" => f.factory_date = value,
                    _ => {}
                }
            }
        }
    }
    if f.brmac.is_empty() || f.gpon_sn.is_empty() {
        return Err("factory_conf missing brmac or GponSN".to_string());
    }
    Ok(f)
}

fn sys_trim(path: &str) -> Option<String> {
    fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

/// Read-only geometry/identity gate for HG5143F.
pub fn detect_hg5143f() -> Result<String, String> {
    let name = sys_trim(&format!("{HG5143F_VOL_SYSFS}/name"))
        .ok_or("HG5143F gate: /sys/class/ubi/ubi2_2/name unavailable")?;
    if name != "factory" {
        return Err(format!("HG5143F gate: ubi2_2 name is {name:?}, expected \"factory\""));
    }
    let bytes = sys_trim(&format!("{HG5143F_VOL_SYSFS}/data_bytes"))
        .and_then(|s| s.parse::<usize>().ok())
        .ok_or("HG5143F gate: ubi2_2/data_bytes unavailable")?;
    if bytes != HG5143F_FACTORY_VOL_SIZE {
        return Err(format!(
            "HG5143F gate: factory volume {bytes} B != {} B ({} LEBs)",
            HG5143F_FACTORY_VOL_SIZE, HG5143F_LEB_COUNT
        ));
    }
    let mtd = fs::read_to_string("/proc/mtd").unwrap_or_default();
    for expected in ["rootfsA", "rootfsB", "\"data\"", "\"nvram\""] {
        if !mtd.contains(expected) {
            return Err(format!("HG5143F gate: /proc/mtd missing {expected}"));
        }
    }
    if mtd.contains("\"loader\"") {
        return Err("HG5143F gate: TEWA loader partition present, not HG5143F".to_string());
    }
    let nvram = fs::read("/proc/device-tree/brcm_nvram").unwrap_or_default();
    if !nvram.windows(14).any(|w| w == b"968560_HG5143F") {
        return Err("HG5143F gate: brcm_nvram missing 968560_HG5143F".to_string());
    }
    Ok(format!(
        "HG5143F factory volume OK: {HG5143F_VOL_DEV} ({bytes} B, {} LEBs x {} B)",
        HG5143F_LEB_COUNT, HG5143F_LEB_SIZE
    ))
}

fn put_u32(buf: &mut [u8], off: usize, val: u32) {
    buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
}

fn put_u64(buf: &mut [u8], off: usize, val: u64) {
    buf[off..off + 8].copy_from_slice(&val.to_le_bytes());
}

fn put_ascii(buf: &mut [u8], off: usize, size: usize, value: &str) {
    let enc: Vec<u8> = value.trim().bytes().filter(|b| b.is_ascii()).take(size - 1).collect();
    buf[off..off + size].fill(0);
    buf[off..off + enc.len()].copy_from_slice(&enc);
}

fn parse_mac(s: &str) -> Option<[u8; 6]> {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 6 {
        return None;
    }
    let mut out = [0u8; 6];
    for (i, p) in parts.iter().enumerate() {
        out[i] = u8::from_str_radix(p, 16).ok()?;
    }
    Some(out)
}

/// Compose a 64 KiB logical HG5143F factory image with CRC32 header/payload.
pub fn build_logical_image(
    conf: &Hg5143fFactoryConf,
    bosa_cal: &[u8],
    timestamp: u64,
) -> Result<Vec<u8>, String> {
    let mut img = vec![0xFFu8; FACTORY_IMAGE_SIZE];
    img[..FACTORY_HEADER_SIZE].fill(0);

    let mac = parse_mac(&conf.brmac).ok_or_else(|| format!("invalid brmac: {}", conf.brmac))?;
    img[OFF_BASE_MAC..OFF_BASE_MAC + 6].copy_from_slice(&mac);
    put_u32(&mut img, OFF_MAC_COUNT, 12);

    // HG5143F GponSN is exactly 16 ASCII chars; the adjacent field starts at 0x1030,
    // so this slot can hold all 16 bytes without a NUL terminator.
    let sn = conf.gpon_sn.trim().as_bytes();
    let sn_len = sn.len().min(16);
    img[OFF_GPON_SN..OFF_GPON_SN + 16].fill(0);
    img[OFF_GPON_SN..OFF_GPON_SN + sn_len].copy_from_slice(&sn[..sn_len]);
    put_ascii(&mut img, OFF_DEVICE_SN, 32, &conf.serial_number);
    put_ascii(&mut img, OFF_BOARD_ID, 32, "968560_HG5143F");
    put_ascii(&mut img, OFF_DEVICE_MODEL, 16, "HG5143F");
    put_ascii(&mut img, OFF_OUI, 16, &conf.manufacturer_oui);
    put_ascii(&mut img, OFF_PON_TYPE, 16, &conf.pon_flag);
    put_ascii(&mut img, OFF_BOB_FCSN, 32, &conf.transceiver_serial);
    put_ascii(&mut img, OFF_MFG_DATE, 16, &conf.factory_date);

    let cal_len = bosa_cal.len().min(SIZE_BOSA_CAL);
    img[OFF_BOSA_CAL..OFF_BOSA_CAL + cal_len].copy_from_slice(&bosa_cal[..cal_len]);

    let payload_crc = crc32_ieee(&img[FACTORY_PAYLOAD_OFF..]);
    img[..16].copy_from_slice(HG5143F_FACTORY_MAGIC);
    put_u32(&mut img, HDR_OFF_VERSION, 1);
    put_u32(&mut img, HDR_OFF_IMAGE_SIZE, FACTORY_IMAGE_SIZE as u32);
    put_u32(&mut img, HDR_OFF_PAYLOAD_CRC, payload_crc);
    put_u32(&mut img, HDR_OFF_HEADER_CRC, 0);
    put_u32(&mut img, HDR_OFF_FLAGS, 0x0000_0001);
    put_u32(&mut img, HDR_OFF_BOSA_CAL_LEN, cal_len as u32);
    put_u64(&mut img, HDR_OFF_CREATED_TS, timestamp);
    let tag_len = GENERATOR_TAG.len().min(63);
    img[HDR_OFF_GENERATOR..HDR_OFF_GENERATOR + tag_len]
        .copy_from_slice(&GENERATOR_TAG[..tag_len]);
    let header_crc = crc32_ieee(&img[..FACTORY_HEADER_SIZE]);
    put_u32(&mut img, HDR_OFF_HEADER_CRC, header_crc);
    Ok(img)
}

fn find_conf_in(files: &BTreeMap<String, Vec<u8>>) -> Option<String> {
    for (k, v) in files {
        if k.ends_with("factory_conf") {
            return Some(String::from_utf8_lossy(v).to_string());
        }
    }
    None
}

/// Read-only live backup of the HG5143F factory UBI volume.
/// Returns the raw volume via `--raw-dir`, unpacked UBIFS files via `--extract-dir`,
/// and a validated 64 KiB logical factory image written by the caller to `-o`.
pub fn backup_hg5143f(
    raw_dir: Option<&Path>,
    extract_dir: Option<&Path>,
) -> Result<LiveBackupResult, String> {
    let gate = detect_hg5143f()?;
    let raw = fs::read(HG5143F_VOL_DEV)
        .map_err(|e| format!("Failed reading {HG5143F_VOL_DEV}: {e}"))?;
    if raw.len() != HG5143F_FACTORY_VOL_SIZE {
        return Err(format!(
            "factory volume read {} B != {} B; refusing partial backup",
            raw.len(),
            HG5143F_FACTORY_VOL_SIZE
        ));
    }
    if raw.iter().all(|&b| b == 0xFF || b == 0x00) {
        return Err("factory volume appears erased; refusing backup".to_string());
    }

    let mut sources = vec![gate];
    if let Some(dir) = raw_dir {
        fs::create_dir_all(dir)
            .map_err(|e| format!("Failed creating raw dir {}: {e}", dir.display()))?;
        fs::write(dir.join("factory-ubi2_2.bin"), &raw)
            .map_err(|e| format!("Failed writing raw factory volume: {e}"))?;
        sources.push(format!("raw={}/factory-ubi2_2.bin", dir.display()));
    }

    let files = parse_ubifs(&raw).map_err(|e| format!("UBIFS parse failed: {e}"))?;
    if let Some(dir) = extract_dir {
        fs::create_dir_all(dir)
            .map_err(|e| format!("Failed creating extract dir {}: {e}", dir.display()))?;
        for (rel, data) in &files {
            if rel.contains("..") || rel.starts_with('/') {
                continue;
            }
            let dest = dir.join(rel);
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
            }
            fs::write(&dest, data)
                .map_err(|e| format!("Failed writing {}: {e}", dest.display()))?;
        }
        sources.push(format!("unpacked={} files into {}", files.len(), dir.display()));
    } else {
        sources.push(format!("unpacked={} files (UBIFS)", files.len()));
    }

    let conf_text = find_conf_in(&files)
        .or_else(|| fs::read_to_string("/fhdata/factory_conf").ok())
        .ok_or("factory_conf not found in UBIFS or /fhdata/factory_conf")?;
    let conf = parse_factory_conf(&conf_text)?;
    sources.push(format!(
        "identity=brmac={} GponSN={} (GPON Password excluded)",
        conf.brmac, conf.gpon_sn
    ));

    let bosa_cal = files
        .iter()
        .find(|(k, _)| k.ends_with("GN2XL95_datas") || k.ends_with("bosa_cal"))
        .map(|(_, v)| v.as_slice())
        .unwrap_or(&[]);
    let image = build_logical_image(&conf, bosa_cal, 0)?;

    Ok(LiveBackupResult {
        mode: "hg5143f-readonly (ubi2:2 factory + factory_conf)",
        sources,
        image,
    })
}
