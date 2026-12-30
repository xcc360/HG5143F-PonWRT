// SPDX-License-Identifier: GPL-2.0-or-later
//! HG5143F flash-write capable migration tool (opt-in build: `--features hg5143f-write`).
//!
//! This binary intentionally relaxes the read-only gate of the stock HG5143F
//! port so that an operator with working serial RX / CFE recovery can write an
//! image to an explicit physical MTD partition. It is NOT safe by default:
//!   * `--ack-brick-risk`        required (irreversible NAND write)
//!   * `--serial-rx-confirmed`   required (CFE input channel must work)
//!   * `--execute`               required (otherwise dry-run only)
//!   * `--allow-nvram`           required to touch mtd3 "nvram" (CFE/DDR code)
//!   * automatic pre-write backup of the exact target range before writing
//!
//! WARNING: HG5143F has no `loader` partition. CFE boots from a UBI image
//! (`vmlinux.lz` + `96856.dtb`) and selects A/B via `boot_image`. Writing a
//! bare U-Boot binary into rootfsA/rootfsB destroys that slot's UBI header;
//! writing mtd3 "nvram" destroys CFE/DDR init code and will hard-brick the
//! device with no恢复 path if serial RX is unavailable.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use bcm685xx_migration_tools::hg5143f::{check_device_gate, PEB_SIZE};

struct Target {
    index: usize,
    name: String,
    size: u64,
    erase_size: u64,
}

fn usage() -> &'static str {
    "bcm685xx-migration-tools-hg5143f-write (HG5143F flash-write build)\n\
\n\
USAGE:\n\
  --write-uboot <u-boot.bin> --target <mtd-name> [--offset <bytes>] \\\n\
      [--backup-dir <dir>] [--execute] \\\n\
      --ack-brick-risk --serial-rx-confirmed [--allow-nvram]\n\
\n\
  --check   read-only HG5143F geometry / UBI / CFE report\n\
\n\
SAFETY: without --execute, only a dry-run plan is printed. Without\n\
--serial-rx-confirmed and --ack-brick-risk, any write is refused.\n\
HG5143F has no loader partition: writing U-Boot into rootfsA/rootfsB or\n\
mtd3 \"nvram\" destroys the stock CFE/UBI boot path.\n"
}

fn pad_to_erase(data: &[u8], erase: usize) -> Vec<u8> {
    let rem = data.len() % erase;
    if rem == 0 {
        return data.to_vec();
    }
    let mut out = Vec::with_capacity(data.len() + (erase - rem));
    out.extend_from_slice(data);
    out.resize(out.len() + (erase - rem), 0xFF);
    out
}

fn fp_short(data: &[u8]) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut h = DefaultHasher::new();
    data.hash(&mut h);
    format!("{:016x}", h.finish())
}

fn discover_target(name: &str) -> Result<Target, String> {
    let proc_mtd = fs::read_to_string("/proc/mtd")
        .map_err(|e| format!("read /proc/mtd: {e}"))?;
    let blparms = fs::read("/proc/device-tree/brcm_blparms")
        .map(|v| String::from_utf8_lossy(&v).to_string())
        .unwrap_or_default();
    check_device_gate(&format!("{proc_mtd}\n{blparms}"))?;
    for line in proc_mtd.lines().skip(1) {
        let mut it = line.split_whitespace();
        let dev = it.next().unwrap_or("");
        let size_s = it.next().unwrap_or("");
        let erase_s = it.next().unwrap_or("");
        let label = it.next().unwrap_or("");
        let quoted = label.trim_start_matches('"').trim_end_matches('"');
        if quoted != name {
            continue;
        }
        let idx = dev.strip_prefix("mtd")
            .and_then(|s| s.trim_end_matches(':').parse::<usize>().ok())
            .ok_or_else(|| format!("invalid mtd index in {line:?}"))?;
        let size = u64::from_str_radix(size_s, 16).map_err(|e| e.to_string())?;
        let erase_size = u64::from_str_radix(erase_s, 16).map_err(|e| e.to_string())?;
        return Ok(Target { index: idx, name: quoted.to_string(), size, erase_size });
    }
    Err(format!("physical MTD partition {name:?} not found (expected rootfsA|rootfsB|data|nvram)"))
}

fn run_cmd(prog: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(prog)
        .args(args)
        .output()
        .map_err(|e| format!("exec {prog}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "{prog} {} failed ({}): {}",
            args.join(" "),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}

fn yes_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn value_flag(args: &[String], flag: &str) -> Option<String> {
    args.iter().position(|a| a == flag).and_then(|p| args.get(p + 1).cloned())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || yes_flag(&args, "--help") || yes_flag(&args, "-h") {
        print!("{}", usage());
        return;
    }
    if yes_flag(&args, "--check") {
        match bcm685xx_migration_tools::hg5143f::check_system() {
            Ok(report) => print!("{report}"),
            Err(e) => { eprintln!("ERROR: {e}"); std::process::exit(1); }
        }
        return;
    }
    let image = match value_flag(&args, "--write-uboot") {
        Some(v) => PathBuf::from(v),
        None => { eprintln!("ERROR: --write-uboot <file> is required\n{}", usage()); std::process::exit(1); }
    };
    let target_name = match value_flag(&args, "--target") {
        Some(v) => v,
        None => { eprintln!("ERROR: --target <mtd-name> is required"); std::process::exit(1); }
    };
    let execute = yes_flag(&args, "--execute");
    let ack = yes_flag(&args, "--ack-brick-risk");
    let serial = yes_flag(&args, "--serial-rx-confirmed");
    let allow_nvram = yes_flag(&args, "--allow-nvram");

    if let Err(e) = write_flow(&image, &target_name, &args, execute, ack, serial, allow_nvram) {
        eprintln!("ERROR: {e}");
        std::process::exit(1);
    }
}

#[allow(clippy::too_many_arguments)]
fn write_flow(
    image: &Path,
    target_name: &str,
    args: &[String],
    execute: bool,
    ack: bool,
    serial: bool,
    allow_nvram: bool,
) -> Result<(), String> {
    if !["rootfsA", "rootfsB", "data", "nvram"].contains(&target_name) {
        return Err(format!("--target {target_name:?} not in HG5143F physical MTD whitelist"));
    }
    if target_name == "nvram" && !allow_nvram {
        return Err("mtd3 \"nvram\" holds CFE/DDR init code; --allow-nvram required".to_string());
    }
    if !serial {
        return Err(
            "--serial-rx-confirmed required: TTL PC->ONT input channel is currently read-only; \
             without CFE access a failed flash write cannot be recovered".to_string()
        );
    }
    if !ack {
        return Err("--ack-brick-risk required: NAND write is irreversible on this device".to_string());
    }
    let target = discover_target(target_name)?;
    let erase = target.erase_size as usize;
    if erase != PEB_SIZE {
        return Err(format!("unexpected erase block {} (expected {})", erase, PEB_SIZE));
    }
    let offset = value_flag(args, "--offset")
        .map(|s| usize::from_str_radix(s.trim_start_matches("0x"), 16).map_err(|e| e.to_string()))
        .transpose()?
        .unwrap_or(0);
    if offset % erase != 0 {
        return Err(format!("--offset {offset} is not {erase}-byte erase-block aligned"));
    }

    let raw = fs::read(image).map_err(|e| format!("read {}: {e}", image.display()))?;
    if raw.is_empty() {
        return Err("image is empty".to_string());
    }
    let padded = pad_to_erase(&raw, erase);
    if (offset as u64) + (padded.len() as u64) > target.size {
        return Err(format!(
            "image {} B at offset {} exceeds mtd{} \"{}\" ({} B)",
            padded.len(), offset, target.index, target.name, target.size
        ));
    }
    let dev = format!("/dev/mtd{}", target.index);
    let backup_dir = value_flag(args, "--backup-dir").map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/tmp/hg5143f-prewrite-backup"));
    let backup = backup_dir.join(format!("mtd{}-{}-0x{:x}.bin", target.index, target.name, offset));
    let padded_path = backup_dir.join(format!("write-0x{:x}-{}B.bin", offset, padded.len()));
    let verify_path = backup_dir.join(format!("verify-0x{:x}-{}B.bin", offset, padded.len()));

    println!("HG5143F write plan:");
    println!("  target    : {dev} (\"{}\", {} MiB, erase {} KiB)",
        target.name, target.size / (1024 * 1024), erase / 1024);
    println!("  offset    : 0x{offset:x}");
    println!("  image     : {} ({} B, padded {} B, fp={})",
        image.display(), raw.len(), padded.len(), fp_short(&raw));
    println!("  backup    : {}", backup.display());
    println!("  mode      : {}", if execute { "EXECUTE" } else { "DRY-RUN" });

    if !execute {
        println!("DRY-RUN only: pass --execute to actually write flash.");
        return Ok(());
    }

    fs::create_dir_all(&backup_dir)
        .map_err(|e| format!("create {}: {e}", backup_dir.display()))?;
    let skip = offset / erase;
    let count = padded.len() / erase;
    println!("[1/4] backing up existing range ...");
    run_cmd("dd", &[
        &format!("if={dev}"), &format!("of={}", backup.display()),
        "bs=131072", &format!("skip={skip}"), &format!("count={count}"),
    ])?;
    let saved = fs::metadata(&backup).map_err(|e| e.to_string())?.len() as usize;
    if saved != padded.len() {
        return Err(format!("backup size {saved} != {}", padded.len()));
    }
    println!("      backup OK ({} B)", saved);

    fs::write(&padded_path, &padded)
        .map_err(|e| format!("write {}: {e}", padded_path.display()))?;
    println!("[2/4] writing padded image with nandwrite ...");
    let off_s = offset.to_string();
    run_cmd("nandwrite", &["-p", "-o", &off_s, &dev, &padded_path.to_string_lossy()])?;
    println!("      nandwrite OK");

    println!("[3/4] readback verification ...");
    run_cmd("dd", &[
        &format!("if={dev}"), &format!("of={}", verify_path.display()),
        "bs=131072", &format!("skip={skip}"), &format!("count={count}"),
    ])?;
    let readback = fs::read(&verify_path).map_err(|e| e.to_string())?;
    if readback != padded {
        let _ = fs::remove_file(&verify_path);
        return Err(format!(
            "READBACK MISMATCH: flash content differs from written image; backup kept at {}",
            backup.display()
        ));
    }
    let _ = fs::remove_file(&verify_path);
    let _ = fs::remove_file(&padded_path);

    let mut log = fs::OpenOptions::new()
        .create(true).append(true).open(backup_dir.join("write-log.txt"))
        .map_err(|e| e.to_string())?;
    writeln!(log, "target={dev} offset=0x{offset:x} size={} image={} fp={} backup={}",
        padded.len(), image.display(), fp_short(&raw), backup.display())
        .map_err(|e| e.to_string())?;
    println!("[4/4] VERIFIED. Pre-write backup retained at {}", backup.display());
    Ok(())
}
