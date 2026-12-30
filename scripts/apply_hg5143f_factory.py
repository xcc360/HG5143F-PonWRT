#!/usr/bin/env python3
"""Idempotently apply the HG5143F read-only factory backup port to crysister/bcm685xx-factory.

Usage:
    python scripts/apply_hg5143f_factory.py <path-to-upstream-checkout>

All modifications are guarded so repeated runs are no-ops. No flash writes are added.
"""
import pathlib
import sys


def patch_once(path: pathlib.Path, old: str, new: str, label: str) -> int:
    text = path.read_text(encoding="utf-8")
    if new in text:
        return 0
    if old not in text:
        raise SystemExit(f"PATCH ANCHOR MISSING [{label}]: {path}")
    path.write_text(text.replace(old, new, 1), encoding="utf-8")
    return 1


def main() -> int:
    if len(sys.argv) != 2:
        raise SystemExit("usage: apply_hg5143f_factory.py <upstream-dir>")
    root = pathlib.Path(sys.argv[1])
    assets = pathlib.Path(__file__).resolve().parent.parent / "assets" / "factory" / "src"
    src = root / "src"
    if not (src / "main.rs").is_file():
        raise SystemExit(f"not a bcm685xx-factory checkout: {root}")

    changes = 0

    # 1. Add the HG5143F backend source file.
    dst = src / "hg5143f.rs"
    wanted = (assets / "hg5143f.rs").read_bytes()
    if not dst.exists() or dst.read_bytes() != wanted:
        dst.write_bytes(wanted)
        changes += 1
        print("add src/hg5143f.rs")

    # 2. Declare module in lib.rs.
    changes += patch_once(
        src / "lib.rs",
        "pub mod crc;\n",
        "pub mod crc;\n#[cfg(target_os = \"linux\")]\npub mod hg5143f;\n",
        "lib.rs module",
    )

    # 3. Accept HG5143F logical magic in inspect/extract.
    changes += patch_once(
        src / "layout.rs",
        """    if &img[..16] != FACTORY_MAGIC {
        return Err(format!(
            "Invalid factory magic: {:?}",
            String::from_utf8_lossy(&img[..16])
        ));
    }
""",
        """    let is_tewa = &img[..16] == FACTORY_MAGIC;
    let is_hg5143f = &img[..16] == b"HG5143FFAC\\0\\0\\0\\0\\0\\0";
    if !is_tewa && !is_hg5143f {
        return Err(format!(
            "Invalid factory magic: {:?}",
            String::from_utf8_lossy(&img[..16])
        ));
    }
""",
        "layout.rs magic",
    )
    changes += patch_once(
        src / "layout.rs",
        """        s.push_str(&format!(
            "Factory image status : {}\\n",
            if self.valid { "VALID" } else { "INVALID" }
        ));
""",
        """        s.push_str(&format!(
            "Factory image status : {}\\n",
            if self.valid { "VALID" } else { "INVALID" }
        ));
        s.push_str(&format!(
            "Image format         : {}\\n",
            if self.generator.contains("HG5143F") {
                "HG5143F (64 KiB logical, ubi2:2 factory)"
            } else {
                "TEWA-1108V (64 KiB fixed-layout)"
            }
        ));
""",
        "layout.rs report",
    )

    # 4. Extend usage text.
    changes += patch_once(
        src / "main.rs",
        "  bcm685xx-factory backup -o <factory.bin> [--raw-dir <dir>] [--extract-dir <dir>] [--mac <MAC>]\\n\\",
        "  bcm685xx-factory backup -o <factory.bin> [--board auto|hg5143f] [--raw-dir <dir>] [--extract-dir <dir>] [--mac <MAC>]\\n\\"
        + "\n"
        + "  bcm685xx-factory hg5143f-check          # read-only HG5143F ubi2:2 factory volume check\\n\\",
        "main.rs usage",
    )
    changes += patch_once(
        src / "main.rs",
        r"  backup        On-router live backup (auto-detects stock loader+bob+data OR OpenWrt factory UBI)\n",
        r"  backup        On-router live backup (auto-detects stock, OpenWrt factory UBI, or HG5143F ubi2:2)\n"
        + "\n"
        + r"  hg5143f-check Read-only HG5143F factory geometry / UBIFS verification (no flash write)\n",
        "main.rs subcommands",
    )

    # 5. Route backup to the HG5143F backend when detected or requested.
    changes += patch_once(
        src / "main.rs",
        """    let mac_override = opt_value(args, "--mac")?;

    let res = bcm685xx_factory::live::backup_from_live_system(
        raw_dir.as_deref(),
        mac_override.as_deref(),
    )?;
""",
        """    let mac_override = opt_value(args, "--mac")?;
    let board = opt_value(args, "--board")?.unwrap_or_else(|| "auto".to_string());

    let res = if board == "hg5143f"
        || (board == "auto" && bcm685xx_factory::hg5143f::detect_hg5143f().is_ok())
    {
        bcm685xx_factory::hg5143f::backup_hg5143f(raw_dir.as_deref(), extract_dir.as_deref())?
    } else if board == "auto" || board == "stock" {
        bcm685xx_factory::live::backup_from_live_system(
            raw_dir.as_deref(),
            mac_override.as_deref(),
        )?
    } else {
        return Err(format!(
            "unsupported --board {board:?} (supported: auto, stock, hg5143f)"
        ));
    };
""",
        "main.rs backup dispatch",
    )

    # 6. Add read-only hg5143f-check subcommand.
    changes += patch_once(
        src / "main.rs",
        """#[cfg(not(target_os = "linux"))]
fn cmd_backup(_args: &[String]) -> Result<String, String> {
    Err("`backup` requires running on a Linux BCM685xx router; use `build` offline on non-Linux hosts".to_string())
}
""",
        """#[cfg(not(target_os = "linux"))]
fn cmd_backup(_args: &[String]) -> Result<String, String> {
    Err("`backup` requires running on a Linux BCM685xx router; use `build` offline on non-Linux hosts".to_string())
}

#[cfg(target_os = "linux")]
fn cmd_hg5143f_check() -> Result<String, String> {
    use bcm685xx_factory::hg5143f::{detect_hg5143f, HG5143F_FACTORY_VOL_SIZE, HG5143F_VOL_DEV};
    let gate = detect_hg5143f()?;
    let raw = fs::read(HG5143F_VOL_DEV)
        .map_err(|e| format!("Failed reading {HG5143F_VOL_DEV}: {e}"))?;
    if raw.len() != HG5143F_FACTORY_VOL_SIZE {
        return Err(format!(
            "factory volume read {} B != {} B",
            raw.len(),
            HG5143F_FACTORY_VOL_SIZE
        ));
    }
    if raw.iter().all(|&b| b == 0xFF || b == 0x00) {
        return Err("factory volume appears erased".to_string());
    }
    let files = bcm685xx_factory::ubifs::parse_ubifs(&raw)
        .map_err(|e| format!("UBIFS parse failed: {e}"))?;
    let mut out = format!(
        "HG5143F factory read-only check\\n{gate}\\nUBIFS files: {}\\n",
        files.len()
    );
    for (rel, data) in &files {
        out.push_str(&format!("  {rel} ({} B)\\n", data.len()));
    }
    out.push_str("FLASH WRITE: DISABLED (read-only backup backend)\\n");
    Ok(out)
}

#[cfg(not(target_os = "linux"))]
fn cmd_hg5143f_check() -> Result<String, String> {
    Err("`hg5143f-check` requires running on a Linux HG5143F router".to_string())
}
""",
        "main.rs check command",
    )
    changes += patch_once(
        src / "main.rs",
        '        Some("backup") => cmd_backup(&args[1..]),\n',
        '        Some("backup") => cmd_backup(&args[1..]),\n        Some("hg5143f-check") => cmd_hg5143f_check(),\n',
        "main.rs dispatch",
    )

    # 7. Version bump to identify the HG5143F build.
    changes += patch_once(
        root / "Cargo.toml",
        'version = "0.1.0"\n',
        'version = "0.1.1-hg5143f"\n',
        "Cargo.toml version",
    )

    print(f"applied {changes} change(s)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
