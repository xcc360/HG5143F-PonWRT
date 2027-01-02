// SPDX-License-Identifier: GPL-2.0-or-later
//! HG5143F SBI / NVRAM safety audit & splice tool (G3000T/MARINER-derived).
//!
//! Ported from `crysister/bcm685xx-migration-tools` `g3000t.rs` algorithms and
//! parameterised for HG5143F's 1 MiB `mtd3 "nvram"` (CFE + 6 redundant SBI
//! boot-image groups), which were verified offline against `Org/mtd3_nvram.bin`:
//!   * primary `cfe-v`  @ 0x10570 (10 bytes, binary)
//!   * primary `NVRAM_DATA` @ 0x10580 (1024 B, Broadcom CRC32 @ 0x3fc)
//!   * 6 CRC-valid `nVrAmDaT` factory-default mirror blocks (0x2f808 ... 0xc6808)
//!   * 6 CRC-valid Broadcom 60-byte SBI headers (0x11000 ... 0xa9000) with
//!     `cfe-v` at SBI + 0x5ac, each followed by one `nVrAmDaT` mirror
//!
//! IMPORTANT HG5143F DIFFERENCE vs G3000T:
//! The 6 `nVrAmDaT` mirrors hold factory-default NVRAM (bootline 0xff,
//! board_id "96856", MAC 02:10:18:01:00:01), NOT copies of the live primary
//! NVRAM. This tool therefore updates ONLY the primary `NVRAM_DATA` for
//! `p=` / `d=` changes and preserves all factory mirrors verbatim.
//!
//! SAFETY: every command is DRY-RUN by default. Writing `/dev/mtd3` requires
//! `--execute --serial-rx-confirmed --ack-brick-risk --allow-nvram` plus an
//! automatic full 1 MiB pre-write backup and readback verification.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use bcm685xx_migration_tools::hash::{bcm_crc32, sha256_hex};
use bcm685xx_migration_tools::hg5143f::check_device_gate;

pub const MTD3_SIZE: usize = 0x0010_0000; // 1 MiB
pub const CFE_VER_OFFSET: usize = 0x01_0570;
pub const CFE_VER_LEN: usize = 10;
pub const CFE_VER_MAGIC: &[u8; 5] = b"cfe-v";
pub const NVRAM_PRIMARY_OFFSET: usize = 0x01_0580;
pub const NVRAM_SIZE: usize = 0x400; // 1024 B
pub const NVRAM_CRC_OFFSET: usize = 0x3fc;
pub const NVRAM_MIRROR_MAGIC: &[u8; 8] = b"nVrAmDaT";
pub const NVRAM_MIRROR_OFFSETS: &[usize] =
    &[0x2f808, 0x4d808, 0x6c008, 0x8a008, 0xa8808, 0xc6808];

pub const SBI_OFFSETS: &[usize] =
    &[0x11000, 0x30000, 0x4e000, 0x6c800, 0x8a800, 0xa9000];
pub const SBI_MAGIC_1: u32 = 0x0002_ce92;
pub const SBI_MAGIC_2: u32 = 0x0002_3769;
pub const SBI_UNAUTH_HDR_MIN_LEN: usize = 0x1c; // 28 B
pub const SBI_TOTAL_HDR_LEN: usize = 0x3c; // 60 B (28 B unauth + 32 B auth)
pub const SBI_CFE_VER_REL: usize = 0x5ac;
pub const SBI_MAX_TOTAL_LEN: usize = 0x1baa8; // verified across all 6 slots

const USAGE: &str = "\
bcm685xx-migration-tools-hg5143f-sbi (HG5143F SBI/NVRAM safety tool)

USAGE:
  --check [--image <mtd3.bin>]                     full read-only audit (default)
  --set-boot-image <0|1> [--set-boot-delay <0..9>]
      [--out <candidate.bin>] [--execute]
      --serial-rx-confirmed --ack-brick-risk --allow-nvram
  --stage1-splice <stage1.bin> --slot <0..5>
      [--out <candidate.bin>] [--execute]
      --serial-rx-confirmed --ack-brick-risk --allow-nvram

NOTES:
  * Without --execute, nothing is written to flash. --out (dry-run) only writes
    a candidate file to the given path for offline inspection.
  * --image allows offline auditing of Org/mtd3_nvram.bin (no device needed).
  * HG5143F factory nVrAmDaT mirrors are default templates; they are preserved
    untouched by --set-boot-image / --set-boot-delay.
  * WRITE SCOPE: if every changed byte lies inside the first 128 KiB PEB
    (0x0..0x20000, where cfe-v/NVRAM_DATA live), --execute only erases and
    rewrites PEB 0 (1 block) instead of the whole 8-block mtd3. Otherwise it
    falls back to a full 1 MiB rewrite and says so.
  * Gate alternatives: --serial-rx-confirmed (TTL PC->ONT verified) OR
    --override-serial-gate (explicitly accepts that no serial recovery exists;
    still requires --ack-brick-risk --allow-nvram). The latter is honest and
    never pretends TTL was tested.
";

#[derive(Debug, Clone)]
struct BcmNvram {
    raw: [u8; NVRAM_SIZE],
    version: u32,
    bootline: String,
    board_id: String,
    base_mac: [u8; 6],
    stored_crc: u32,
    calc_crc: u32,
}

impl BcmNvram {
    fn crc_valid(&self) -> bool {
        self.stored_crc == self.calc_crc
    }
    fn mac_string(&self) -> String {
        self.base_mac
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join(":")
    }
}

#[derive(Debug, Clone)]
struct SbiHeaderInfo {
    offset: usize,
    version: u32,
    mode: u32,
    hdr_len: u32,
    total_len: u32,
    hdr_crc: u32,
    auth_hdr_len: u32,
}

fn le32(buf: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(buf.get(off..off + 4)?.try_into().ok()?))
}

fn c_string_lossy(slice: &[u8]) -> String {
    let end = slice.iter().position(|&b| b == 0 || b == 0xff).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).trim_end_matches('\r').to_string()
}

fn parse_nvram_block(data: &[u8]) -> Result<BcmNvram, String> {
    if data.len() < NVRAM_SIZE {
        return Err(format!("NVRAM_DATA too short ({} B; expected {NVRAM_SIZE})", data.len()));
    }
    let mut raw = [0u8; NVRAM_SIZE];
    raw.copy_from_slice(&data[..NVRAM_SIZE]);
    let stored_crc = le32(&raw, NVRAM_CRC_OFFSET).unwrap();
    let mut zeroed = raw;
    zeroed[NVRAM_CRC_OFFSET..NVRAM_SIZE].fill(0);
    let calc_crc = bcm_crc32(&zeroed);
    let version = le32(&raw, 0).unwrap();
    let bootline = c_string_lossy(&raw[4..0x104]);
    let board_id = c_string_lossy(&raw[0x104..0x114]);
    let mut base_mac = [0u8; 6];
    base_mac.copy_from_slice(&raw[0x120..0x126]);
    Ok(BcmNvram { raw, version, bootline, board_id, base_mac, stored_crc, calc_crc })
}

fn validate_sbi_header_at(buf: &[u8], offset: usize) -> Result<SbiHeaderInfo, String> {
    if offset + SBI_TOTAL_HDR_LEN > buf.len() {
        return Err(format!("buffer too short for SBI header at 0x{offset:x}"));
    }
    let m1 = le32(buf, offset).unwrap();
    let m2 = le32(buf, offset + 4).unwrap();
    if m1 != SBI_MAGIC_1 || m2 != SBI_MAGIC_2 {
        return Err(format!(
            "SBI magic mismatch at 0x{offset:x}: 0x{m1:08x}/0x{m2:08x}"
        ));
    }
    let version = le32(buf, offset + 8).unwrap();
    let mode = le32(buf, offset + 12).unwrap();
    let hdr_len = le32(buf, offset + 16).unwrap();
    let total_len = le32(buf, offset + 20).unwrap();
    let stored_crc = le32(buf, offset + 24).unwrap();
    let auth_hdr_len = le32(buf, offset + 0x20).unwrap();
    if (hdr_len as usize) < SBI_UNAUTH_HDR_MIN_LEN || (total_len as usize) < SBI_TOTAL_HDR_LEN {
        return Err(format!("invalid SBI lengths at 0x{offset:x}: hdr=0x{hdr_len:x} total=0x{total_len:x}"));
    }
    if offset + (total_len as usize) > buf.len() {
        return Err(format!("SBI total_len 0x{total_len:x} at 0x{offset:x} exceeds image"));
    }
    let calc_crc = bcm_crc32(&buf[offset..offset + 0x18]);
    if stored_crc != calc_crc {
        return Err(format!(
            "SBI header CRC32 mismatch at 0x{offset:x}: stored 0x{stored_crc:08x}, calc 0x{calc_crc:08x}"
        ));
    }
    Ok(SbiHeaderInfo { offset, version, mode, hdr_len, total_len, hdr_crc: stored_crc, auth_hdr_len })
}

fn format_cfe_ver(buf: &[u8]) -> String {
    if buf.len() < CFE_VER_LEN || !buf.starts_with(CFE_VER_MAGIC) {
        return format!("<invalid: {}>", bcm685xx_migration_tools::hash::hex_lower(buf));
    }
    // Verified against live `/proc/device-tree/brcm_cfever`:
    // 63 66 65 76 2d 01 00 26 a3 f3 -> "cfe-v 1.0.38-163.243"
    format!("cfe-v {}.{}.{}-{}.{} (raw {})",
        buf[5], buf[6], buf[7], buf[8], buf[9],
        bcm685xx_migration_tools::hash::hex_lower(buf))
}

fn scan_mtd3(buf: &[u8]) -> Result<String, String> {
    if buf.len() != MTD3_SIZE {
        return Err(format!("mtd3 image size {} != {} (1 MiB)", buf.len(), MTD3_SIZE));
    }
    let mut out = String::new();
    out.push_str("HG5143F mtd3 \"nvram\" SBI/NVRAM audit (G3000T/MARINER-derived)\n");
    out.push_str(&format!("  image size   : {} B (0x{:x})\n", buf.len(), buf.len()));
    out.push_str(&format!("  image sha256 : {}\n", sha256_hex(buf)));

    let cfe_ver = &buf[CFE_VER_OFFSET..CFE_VER_OFFSET + CFE_VER_LEN];
    out.push_str(&format!(
        "  primary cfe-v @0x{:x}: {} [{}]\n",
        CFE_VER_OFFSET,
        format_cfe_ver(cfe_ver),
        if cfe_ver.starts_with(CFE_VER_MAGIC) { "OK" } else { "FAIL" }
    ));

    let primary = parse_nvram_block(&buf[NVRAM_PRIMARY_OFFSET..NVRAM_PRIMARY_OFFSET + NVRAM_SIZE])?;
    out.push_str(&format!(
        "  primary NVRAM_DATA @0x{:x}: version={} CRC32=0x{:08x} [{}]\n",
        NVRAM_PRIMARY_OFFSET, primary.version, primary.stored_crc,
        if primary.crc_valid() { "OK" } else { "FAIL" }
    ));
    out.push_str(&format!("    bootline : {}\n", primary.bootline));
    out.push_str(&format!("    board_id : {}\n", primary.board_id));
    out.push_str(&format!("    base MAC : {} (NVRAM field; live ONT MAC comes from factory volume)\n", primary.mac_string()));

    // Scan every `nVrAmDaT` mirror (CRC validation filters .rodata string hits).
    let mut mirrors = Vec::new();
    let mut pos = 0usize;
    while pos + NVRAM_MIRROR_MAGIC.len() + NVRAM_SIZE <= buf.len() {
        let Some(rel) = buf[pos..].windows(NVRAM_MIRROR_MAGIC.len()).position(|w| w == NVRAM_MIRROR_MAGIC) else {
            break;
        };
        let tag_off = pos + rel;
        let data_off = tag_off + NVRAM_MIRROR_MAGIC.len();
        if let Ok(nv) = parse_nvram_block(&buf[data_off..data_off + NVRAM_SIZE])
            && nv.crc_valid()
        {
            mirrors.push((data_off, nv));
        }
        pos = tag_off + NVRAM_MIRROR_MAGIC.len();
    }
    out.push_str(&format!("  nVrAmDaT CRC-valid mirrors: {}\n", mirrors.len()));
    for (off, nv) in &mirrors {
        let factory_default = nv.bootline.is_empty() && nv.board_id == "96856";
        out.push_str(&format!(
            "    @0x{:06x} ver={} CRC32=0x{:08x} board_id={:<14} mac={} [{}]\n",
            off, nv.version, nv.stored_crc, nv.board_id, nv.mac_string(),
            if factory_default { "FACTORY-DEFAULT" } else { "ACTIVE-CLONE" }
        ));
    }
    let mut mirror_ok = mirrors.len() == NVRAM_MIRROR_OFFSETS.len();
    for (expected, actual) in NVRAM_MIRROR_OFFSETS.iter().zip(mirrors.iter()) {
        if *expected != actual.0 {
            mirror_ok = false;
        }
    }
    out.push_str(&format!("  canonical mirror layout [{}]\n", if mirror_ok { "OK" } else { "WARN" }));

    out.push_str(&format!("  SBI boot-image groups: {}\n", SBI_OFFSETS.len()));
    let mut sbi_ok = true;
    for (idx, &off) in SBI_OFFSETS.iter().enumerate() {
        match validate_sbi_header_at(buf, off) {
            Ok(h) => {
                let ver = &buf[off + SBI_CFE_VER_REL..off + SBI_CFE_VER_REL + CFE_VER_LEN];
                let cfe_same = ver == cfe_ver;
                if !cfe_same {
                    sbi_ok = false;
                }
                let auth_zero = buf[off + 0x24..off + SBI_TOTAL_HDR_LEN].iter().all(|&b| b == 0);
                out.push_str(&format!(
                    "    group {idx} @0x{:06x}: ver={} mode={} hdr=0x{:x} total=0x{:x} \
                     CRC32=0x{:08x} [{}] auth_len=0x{:x} auth_zero={} cfe-v@+0x5ac={}\n",
                    off, h.version, h.mode, h.hdr_len, h.total_len, h.hdr_crc,
                    if h.total_len as usize <= SBI_MAX_TOTAL_LEN { "OK" } else { "WARN" },
                    h.auth_hdr_len, auth_zero,
                    if cfe_same { "MATCH" } else { "MISMATCH" }
                ));
            }
            Err(e) => {
                sbi_ok = false;
                out.push_str(&format!("    group {idx} @0x{:06x}: FAIL ({e})\n", off));
            }
        }
    }
    let cfe_ok = cfe_ver.starts_with(CFE_VER_MAGIC);
    let nvram_ok = primary.crc_valid();
    let overall = cfe_ok && nvram_ok && mirror_ok && sbi_ok;
    out.push_str(&format!(
        "  RESULT: {} (cfe_v={} primary_nvram={} mirrors={} sbi={})\n",
        if overall { "PASS" } else { "FAIL" },
        if cfe_ok { "OK" } else { "FAIL" },
        if nvram_ok { "OK" } else { "FAIL" },
        if mirror_ok { "OK" } else { "WARN" },
        if sbi_ok { "OK" } else { "FAIL" }
    ));
    Ok(out)
}

/// Equal-length token replacement inside bootline (raw[4..0x104]) so all field
/// offsets stay byte-for-byte identical; then recompute Broadcom CRC32.
fn set_bootline_param(nv: &mut BcmNvram, key: &[u8], digit: u8, label: &str) -> Result<String, String> {
    if !digit.is_ascii_digit() {
        return Err(format!("{label} must be a single digit"));
    }
    let field = &mut nv.raw[4..0x104];
    let mut found = 0usize;
    let mut old = None;
    let mut i = 0usize;
    while i + key.len() + 2 <= field.len() {
        if &field[i..i + key.len()] == key && field[i + key.len()] == b'=' {
            let vpos = i + key.len() + 1;
            let old_byte = field[vpos];
            if !old_byte.is_ascii_digit() {
                return Err(format!("{label}= has non-digit value {:?}", old_byte as char));
            }
            old = Some(old_byte as char);
            field[vpos] = digit;
            found += 1;
            i = vpos + 1;
        } else {
            i += 1;
        }
    }
    if found != 1 {
        return Err(format!("expected exactly one {label}= token in bootline, found {found}"));
    }
    let mut zeroed = nv.raw;
    zeroed[NVRAM_CRC_OFFSET..NVRAM_SIZE].fill(0);
    let new_crc = bcm_crc32(&zeroed);
    nv.raw[NVRAM_CRC_OFFSET..NVRAM_SIZE].copy_from_slice(&new_crc.to_le_bytes());
    nv.stored_crc = new_crc;
    nv.calc_crc = new_crc;
    nv.bootline = c_string_lossy(&nv.raw[4..0x104]);
    Ok(format!("{label}={} -> {} (CRC32 0x{:08x})", old.unwrap(), digit as char, new_crc))
}

fn yes_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn value_flag(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a == flag).and_then(|p| args.get(p + 1).cloned())
}

fn read_source(args: &[String]) -> Result<(Vec<u8>, String), String> {
    if let Some(path) = value_flag(args, "--image") {
        let buf = fs::read(&path).map_err(|e| format!("read {path}: {e}"))?;
        Ok((buf, format!("offline image {path}")))
    } else {
        let proc_mtd = fs::read_to_string("/proc/mtd")
            .map_err(|e| format!("read /proc/mtd: {e}"))?;
        let blparms = fs::read("/proc/device-tree/brcm_blparms")
            .map(|v| String::from_utf8_lossy(&v).to_string())
            .unwrap_or_default();
        check_device_gate(&format!("{proc_mtd}\n{blparms}"))?;
        if !proc_mtd.contains("\"nvram\"") {
            return Err("HG5143F mtd3 \"nvram\" not found in /proc/mtd".to_string());
        }
        let buf = fs::read("/dev/mtd3").map_err(|e| format!("read /dev/mtd3: {e}"))?;
        Ok((buf, "live /dev/mtd3".to_string()))
    }
}

fn write_gate(args: &[String]) -> Result<bool, String> {
    if !yes_flag(args, "--execute") {
        return Ok(false);
    }
    if !yes_flag(args, "--serial-rx-confirmed") {
        if yes_flag(args, "--override-serial-gate") {
            eprintln!(
                "WARNING: --override-serial-gate in use: TTL PC->ONT input has NOT been \
                 confirmed. If this write fails there is no serial recovery; a brick is final."
            );
        } else {
            return Err(
                "--serial-rx-confirmed required: TTL PC->ONT input channel is read-only; \
                 no CFE recovery path exists if mtd3 write fails (or pass \
                 --override-serial-gate to explicitly accept that risk)".to_string()
            );
        }
    }
    if !yes_flag(args, "--ack-brick-risk") {
        return Err("--ack-brick-risk required: mtd3 holds CFE/DDR init code".to_string());
    }
    if !yes_flag(args, "--allow-nvram") {
        return Err("--allow-nvram required to write mtd3 \"nvram\"".to_string());
    }
    if value_flag(args, "--image").is_some() {
        return Err("--execute cannot target an offline --image; omit --image to write /dev/mtd3".to_string());
    }
    Ok(true)
}

fn write_flash(candidate: &[u8], args: &[String]) -> Result<(), String> {
    if candidate.len() != MTD3_SIZE {
        return Err(format!("candidate size {} != {}", candidate.len(), MTD3_SIZE));
    }
    const PEB0_SIZE: usize = 0x2_0000;
    let backup_dir = value_flag(args, "--backup-dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/tmp/hg5143f-sbi-backup"));
    fs::create_dir_all(&backup_dir)
        .map_err(|e| format!("create {}: {e}", backup_dir.display()))?;
    let backup = backup_dir.join("mtd3-nvram-prewrite.bin");
    let cand = backup_dir.join("mtd3-nvram-candidate.bin");
    let verify = backup_dir.join("mtd3-nvram-readback.bin");

    println!("[1/4] backing up full 1 MiB /dev/mtd3 ...");
    run_cmd("dd", &[ "if=/dev/mtd3", &format!("of={}", backup.display()), "bs=131072", "count=8" ])?;
    if fs::metadata(&backup).map_err(|e| e.to_string())?.len() as usize != MTD3_SIZE {
        return Err("pre-write backup size mismatch; aborting".to_string());
    }
    let orig = fs::read(&backup).map_err(|e| e.to_string())?;
    if orig.len() != MTD3_SIZE {
        return Err("pre-write backup read size mismatch; aborting".to_string());
    }
    // Narrow write: compute the changed byte span vs the just-taken backup.
    let mut last_diff: Option<usize> = None;
    for i in 0..MTD3_SIZE {
        if orig[i] != candidate[i] {
            last_diff = Some(i);
        }
    }
    let peb0_only = match last_diff {
        Some(last) => last < PEB0_SIZE,
        None => {
            return Err("candidate is identical to current flash contents; refusing to write".to_string());
        }
    };
    if peb0_only {
        let peb0_path = backup_dir.join("mtd3-peb0-write.bin");
        fs::write(&peb0_path, &candidate[..PEB0_SIZE])
            .map_err(|e| format!("write {}: {e}", peb0_path.display()))?;
        println!("      backup OK: {}", backup.display());
        println!("[2/4] scope: PEB0 only (0x0..0x{PEB0_SIZE:x}); writing 128 KiB via nandwrite -p -o 0 ...");
        run_cmd("nandwrite", &["-p", "-o", "0", "/dev/mtd3", &peb0_path.to_string_lossy()])?;
        let _ = fs::remove_file(&peb0_path);
    } else {
        fs::write(&cand, candidate).map_err(|e| format!("write {}: {e}", cand.display()))?;
        println!("      backup OK: {}", backup.display());
        println!("[2/4] scope: FULL mtd3 (changes extend past PEB0); writing 1 MiB via nandwrite -p -o 0 ...");
        run_cmd("nandwrite", &["-p", "-o", "0", "/dev/mtd3", &cand.to_string_lossy()])?;
        let _ = fs::remove_file(&cand);
    }
    println!("[3/4] readback verification ...");
    run_cmd("dd", &[ "if=/dev/mtd3", &format!("of={}", verify.display()), "bs=131072", "count=8" ])?;
    let rb = fs::read(&verify).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&verify);
    if rb != candidate {
        return Err(format!(
            "READBACK MISMATCH: restore from {} immediately (do NOT reboot)",
            backup.display()
        ));
    }
    let mut log = fs::OpenOptions::new()
        .create(true).append(true).open(backup_dir.join("sbi-write-log.txt"))
        .map_err(|e| e.to_string())?;
    writeln!(log, "sha256={} backup={}", sha256_hex(candidate), backup.display())
        .map_err(|e| e.to_string())?;
    println!("[4/4] VERIFIED. Pre-write backup retained at {}", backup.display());
    Ok(())
}

fn run_cmd(prog: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(prog)
        .args(args)
        .output()
        .map_err(|e| format!("exec {prog}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{prog} {} failed: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn finish(candidate: Vec<u8>, orig_sha: &str, args: &[String]) -> Result<(), String> {
    let execute = write_gate(args)?;
    println!("  candidate sha256 : {}", sha256_hex(&candidate));
    println!("  original  sha256 : {orig_sha}");
    println!("  mode             : {}", if execute { "EXECUTE" } else { "DRY-RUN" });
    if let Some(out) = value_flag(args, "--out") {
        let p = Path::new(&out);
        fs::write(p, &candidate).map_err(|e| format!("write {out}: {e}"))?;
        println!("  candidate written: {out} (NOT flash)");
    }
    if !execute {
        println!("DRY-RUN only: pass --execute --serial-rx-confirmed --ack-brick-risk --allow-nvram to flash /dev/mtd3 (or --override-serial-gate instead of --serial-rx-confirmed).");
        return Ok(());
    }
    write_flash(&candidate, args)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || yes_flag(&args, "--help") || yes_flag(&args, "-h") {
        print!("{USAGE}");
        return;
    }
    let result = if yes_flag(&args, "--check") || value_flag(&args, "--image").is_some() {
        let (buf, src) = match read_source(&args) {
            Ok(v) => v,
            Err(e) => { eprintln!("ERROR: {e}"); std::process::exit(1); }
        };
        println!("source: {src}");
        match scan_mtd3(&buf) {
            Ok(report) => print!("{report}"),
            Err(e) => { eprintln!("ERROR: {e}"); std::process::exit(1); }
        }
        Ok(())
    } else if yes_flag(&args, "--set-boot-image") || yes_flag(&args, "--set-boot-delay") {
        run_param_change(&args)
    } else if let Some(stage1) = value_flag(&args, "--stage1-splice") {
        run_splice(&args, &stage1)
    } else {
        Err(format!("unknown command\n{USAGE}"))
    };
    if let Err(e) = result {
        eprintln!("ERROR: {e}");
        std::process::exit(1);
    }
}

fn run_param_change(args: &[String]) -> Result<(), String> {
    let img = value_flag(args, "--set-boot-image");
    let dly = value_flag(args, "--set-boot-delay");
    if img.is_none() && dly.is_none() {
        return Err("missing --set-boot-image <0|1> or --set-boot-delay <0..9>".to_string());
    }
    let (buf, src) = read_source(args)?;
    println!("source: {src}");
    let orig_sha = sha256_hex(&buf);
    let mut candidate = buf.clone();
    let mut nv = parse_nvram_block(&candidate[NVRAM_PRIMARY_OFFSET..NVRAM_PRIMARY_OFFSET + NVRAM_SIZE])?;
    if !nv.crc_valid() {
        return Err("primary NVRAM_DATA CRC invalid; refusing to modify".to_string());
    }
    if let Some(v) = img {
        let d = v.as_bytes().first().copied().ok_or("empty --set-boot-image")?;
        if v.len() != 1 || d != b'0' && d != b'1' {
            return Err("--set-boot-image must be 0 or 1".to_string());
        }
        println!("  {}", set_bootline_param(&mut nv, b"p", d, "p")?);
    }
    if let Some(v) = dly {
        let d = v.as_bytes().first().copied().ok_or("empty --set-boot-delay")?;
        if v.len() != 1 || !d.is_ascii_digit() {
            return Err("--set-boot-delay must be 0..9".to_string());
        }
        println!("  {}", set_bootline_param(&mut nv, b"d", d, "d")?);
    }
    candidate[NVRAM_PRIMARY_OFFSET..NVRAM_PRIMARY_OFFSET + NVRAM_SIZE]
        .copy_from_slice(&nv.raw);
    println!("  new bootline : {}", nv.bootline);
    let audit = scan_mtd3(&candidate)?;
    if !audit.contains("RESULT: PASS") {
        return Err(format!("candidate failed self-audit:\n{audit}"));
    }
    finish(candidate, &orig_sha, args)
}

fn run_splice(args: &[String], stage1_path: &str) -> Result<(), String> {
    let stage1 = fs::read(stage1_path).map_err(|e| format!("read {stage1_path}: {e}"))?;
    let sbi = validate_sbi_header_at(&stage1, 0)
        .map_err(|e| format!("Stage-1 input must be a standalone SBI image with header @0: {e}"))?;
    let total = sbi.total_len as usize;
    if total > SBI_MAX_TOTAL_LEN {
        return Err(format!("SBI total_len 0x{total:x} exceeds slot budget 0x{SBI_MAX_TOTAL_LEN:x}"));
    }
    let (live, src) = read_source(args)?;
    println!("source: {src}");
    let orig_sha = sha256_hex(&live);
    println!("Stage-1 input  : {} ({} B, SBI ver={} mode={} total=0x{total:x} CRC32=0x{:08x})",
        stage1_path, stage1.len(), sbi.version, sbi.mode, sbi.hdr_crc);

    // Slot feasibility matrix (all 6 SBI slots + factory mirrors + primary NVRAM).
    println!("slot feasibility (must not overlap primary NVRAM or any nVrAmDaT mirror):");
    for (idx, &off) in SBI_OFFSETS.iter().enumerate() {
        let end = off + total;
        let overlaps_primary = off < NVRAM_PRIMARY_OFFSET + NVRAM_SIZE && end > CFE_VER_OFFSET;
        let overlaps_mirror = NVRAM_MIRROR_OFFSETS.iter().any(|&m| {
            let s = m - NVRAM_MIRROR_MAGIC.len();
            off < m + NVRAM_SIZE && end > s
        });
        let fits = end <= MTD3_SIZE && !overlaps_primary && !overlaps_mirror;
        println!("  slot {idx} @0x{off:06x}..0x{end:06x}: {}", if fits { "OK" } else { "BLOCKED" });
    }

    let slot_str = match value_flag(args, "--slot") {
        Some(v) => v,
        None => {
            println!("DRY-RUN only: pass --slot <0..5> to generate a splice candidate.");
            return Ok(());
        }
    };
    let slot: usize = slot_str.parse().map_err(|_| "--slot must be 0..5".to_string())?;
    if slot >= SBI_OFFSETS.len() {
        return Err("--slot out of range (0..5)".to_string());
    }
    let off = SBI_OFFSETS[slot];
    let end = off + total;
    if end > MTD3_SIZE || off < NVRAM_PRIMARY_OFFSET + NVRAM_SIZE
        || NVRAM_MIRROR_OFFSETS.iter().any(|&m| {
            let s = m - NVRAM_MIRROR_MAGIC.len();
            off < m + NVRAM_SIZE && end > s
        })
    {
        return Err(format!("slot {slot} overlaps protected primary NVRAM or factory mirror"));
    }

    let mut candidate = live.clone();
    candidate[off..end].copy_from_slice(&stage1[..total]);
    println!("  spliced slot {slot} @0x{off:06x} with {} B (preserved cfe-v, primary NVRAM, 6 mirrors, other 5 SBI groups)",
        total);
    let audit = scan_mtd3(&candidate)?;
    if !audit.contains("RESULT: PASS") {
        return Err(format!("candidate failed self-audit:\n{audit}"));
    }
    finish(candidate, &orig_sha, args)
}
