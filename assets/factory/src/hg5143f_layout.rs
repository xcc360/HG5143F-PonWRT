// SPDX-License-Identifier: GPL-2.0-or-later
//! HG5143F (968560_HG5143F) factory backend for bcm685xx-factory.
//!
//! TEWA-1108V uses a 64 KiB fixed-layout `factory.bin` built from loader uEnv
//! `ty*` keys. HG5143F instead stores its board identity in:
//!   - `ubi2:2 factory` (5,586,944 B = 44 LEBs, optical calibration / BOSA)
//!   - `fhdata/factory_conf` (UCI text: MACs, GPON SN/Password, SN, date)
//!   - `fhconf/data/.kernel_nvram.setting` (Broadcom wl board NVRAM)
//!
//! This module parses those sources and maps them onto the existing 64 KiB
//! logical factory layout used by `bcm685xx_factory.h`, so the U-Boot side can
//! consume one consistent structure after adapting its magic/validator.

pub const HG5143F_FACTORY_MAGIC: &[u8; 16] = b"HG5143FFAC\0\0\0\0\0";
pub const HG5143F_FACTORY_VOL_SIZE: usize = 5_586_944;
pub const HG5143F_LEB_SIZE: usize = 126_976;
pub const LOGICAL_IMAGE_SIZE: usize = 65_536;

// Logical 64 KiB field offsets (compatible with src/layout.rs)
pub const OFF_BASE_MAC: usize = 0x1000;
pub const OFF_MAC_COUNT: usize = 0x1008;
pub const OFF_GPON_SN: usize = 0x1020;
pub const OFF_DEVICE_SN: usize = 0x1030;
pub const OFF_BOARD_ID: usize = 0x1070;
pub const OFF_DEVICE_MODEL: usize = 0x1090;
pub const OFF_OUI: usize = 0x10B0;
pub const OFF_PON_TYPE: usize = 0x10D0;
pub const OFF_BOB_FCSN: usize = 0x1150;
pub const OFF_BOSA_CAL: usize = 0x2000;
pub const SIZE_BOSA_CAL: usize = 0x2000;

#[derive(Debug, Clone, Default)]
pub struct Hg5143fFactory {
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

/// Parse the UCI-style `fhdata/factory_conf` text.
pub fn parse_factory_conf(text: &str) -> Result<Hg5143fFactory, String> {
    let mut f = Hg5143fFactory::default();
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

/// Validate the raw UBI `factory` volume dumped from /dev/ubi2_2.
pub fn check_volume(data: &[u8]) -> Result<(), String> {
    if data.len() != HG5143F_FACTORY_VOL_SIZE {
        return Err(format!(
            "factory volume size {} != {} ({} LEBs)",
            data.len(),
            HG5143F_FACTORY_VOL_SIZE,
            HG5143F_FACTORY_VOL_SIZE / HG5143F_LEB_SIZE
        ));
    }
    if data.iter().all(|&b| b == 0xff || b == 0x00) {
        return Err("factory volume appears erased".to_string());
    }
    Ok(())
}

fn put_ascii(buf: &mut [u8], off: usize, len: usize, s: &str) {
    let bytes = s.as_bytes();
    let n = bytes.len().min(len.saturating_sub(1));
    buf[off..off + n].copy_from_slice(&bytes[..n]);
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

/// Build a 64 KiB logical factory image with the HG5143F magic.
/// GPON Password is intentionally NOT exported into the logical image.
pub fn build_logical(f: &Hg5143fFactory, bosa_cal: &[u8]) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; LOGICAL_IMAGE_SIZE];
    buf[..16].copy_from_slice(HG5143F_FACTORY_MAGIC);
    buf[0x10..0x14].copy_from_slice(&1u32.to_le_bytes()); // version
    buf[0x14..0x18].copy_from_slice(&(LOGICAL_IMAGE_SIZE as u32).to_le_bytes());

    let mac = parse_mac(&f.brmac).ok_or_else(|| format!("invalid brmac: {}", f.brmac))?;
    buf[OFF_BASE_MAC..OFF_BASE_MAC + 6].copy_from_slice(&mac);
    buf[OFF_MAC_COUNT..OFF_MAC_COUNT + 4].copy_from_slice(&12u32.to_le_bytes());

    put_ascii(&mut buf, OFF_GPON_SN, 16, &f.gpon_sn);
    put_ascii(&mut buf, OFF_DEVICE_SN, 32, &f.serial_number);
    put_ascii(&mut buf, OFF_BOARD_ID, 32, "968560_HG5143F");
    put_ascii(&mut buf, OFF_DEVICE_MODEL, 16, "HG5143F");
    put_ascii(&mut buf, OFF_OUI, 16, &f.manufacturer_oui);
    put_ascii(&mut buf, OFF_PON_TYPE, 16, &f.pon_flag);
    put_ascii(&mut buf, OFF_BOB_FCSN, 32, &f.transceiver_serial);

    let n = bosa_cal.len().min(SIZE_BOSA_CAL);
    buf[OFF_BOSA_CAL..OFF_BOSA_CAL + n].copy_from_slice(&bosa_cal[..n]);
    Ok(buf)
}
