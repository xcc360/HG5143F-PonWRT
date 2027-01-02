#!/usr/bin/env python3
"""Idempotently port crysister/bcm685xx-migration-tools to FiberHome HG5143F.

Usage: python scripts/apply_hg5143f_migration.py <upstream-checkout-dir>

Adds a `hg5143f` board profile, a read-only live `--check` backend, and
hard gates on every flash-modifying command. The backend source is taken
from assets/migration-tools/src/hg5143f.rs (single source of truth).
"""
import pathlib
import shutil
import sys


def apply_once(path: pathlib.Path, old: str, new: str, label: str) -> None:
    text = path.read_text(encoding="utf-8")
    if new in text:
        print(f"[SKIP] {label} (already applied)")
        return
    if old not in text:
        raise SystemExit(f"[FAIL] anchor not found for {label} in {path}")
    path.write_text(text.replace(old, new, 1), encoding="utf-8")
    print(f"[OK]   {label}")


def main() -> None:
    if len(sys.argv) != 2:
        raise SystemExit("usage: apply_hg5143f_migration.py <upstream-checkout-dir>")
    upstream = pathlib.Path(sys.argv[1]).resolve()
    src = upstream / "src"
    repo = pathlib.Path(__file__).resolve().parent.parent
    backend = repo / "assets" / "migration-tools" / "src" / "hg5143f.rs"
    if not (src / "board.rs").is_file() or not backend.is_file():
        raise SystemExit(f"missing upstream src or backend asset: {upstream} / {backend}")

    # 1. Install/refresh the HG5143F backend module.
    shutil.copyfile(backend, src / "hg5143f.rs")
    print("[OK]   src/hg5143f.rs <- assets/migration-tools/src/hg5143f.rs")

    # 2. lib.rs: expose module.
    apply_once(
        src / "lib.rs",
        "pub mod g3000t;\n",
        "pub mod g3000t;\npub mod hg5143f;\n",
        "lib.rs: pub mod hg5143f",
    )

    # 3. board.rs: new board profile + detection + CLI help/tests.
    board = src / "board.rs"
    apply_once(
        board,
        "    SonyG3000t,\n}",
        r"""    SonyG3000t,
    /// FiberHome HG5143F (BCM68560_B1, CFE 1.0.38, 4 physical MTD + A/B UBI).
    Hg5143f,
}""",
        "board.rs: enum variant",
    )
    apply_once(
        board,
        '''            "sony-g3000t" | "g3000t" | "nsd-g3000t" | "bcm6858" | "bcm96858" => {
                Ok(Self::SonyG3000t)
            }''',
        '''            "sony-g3000t" | "g3000t" | "nsd-g3000t" | "bcm6858" | "bcm96858" => {
                Ok(Self::SonyG3000t)
            }
            "hg5143f" | "fiberhome-hg5143f" | "968560_hg5143f" => Ok(Self::Hg5143f),''',
        "board.rs: from_cli_str",
    )
    apply_once(
        board,
        r'''                "Unknown --board value \"{other}\"; expected \"tewa-1108v\", \"fiberhome-hg5382a3\", or \"sony-g3000t\""''',
        r'''                "Unknown --board value \"{other}\"; expected \"tewa-1108v\", \"fiberhome-hg5382a3\", \"sony-g3000t\", or \"hg5143f\""''',
        "board.rs: from_cli_str error",
    )
    apply_once(
        board,
        '            Self::SonyG3000t => "sony-g3000t",\n        }',
        '            Self::SonyG3000t => "sony-g3000t",\n            Self::Hg5143f => "hg5143f",\n        }',
        "board.rs: cli_id",
    )
    apply_once(
        board,
        '            Self::SonyG3000t => "Sony NSD-G3000T (Broadcom BCM68580_B0)",\n        }',
        '            Self::SonyG3000t => "Sony NSD-G3000T (Broadcom BCM68580_B0)",\n'
        '            Self::Hg5143f => "FiberHome HG5143F (Broadcom BCM68560_B1, CFE 1.0.38)",\n        }',
        "board.rs: display_name",
    )
    apply_once(
        board,
        '            Self::SonyG3000t => &["sony,nsd-g3000t", "brcm,bcm96858", "brcm,bcm6858"],\n        }',
        '            Self::SonyG3000t => &["sony,nsd-g3000t", "brcm,bcm96858", "brcm,bcm6858"],\n'
        '            Self::Hg5143f => &["brcm,brcm-v8A", "brcm,bcm96856", "brcm,bcm6856"],\n        }',
        "board.rs: expected_compats",
    )
    apply_once(
        board,
        '''            Self::SonyG3000t => &[
                "tianyi,tewa-1108v",
                "fiberhome,hg5382a3",
                "brcm,bcm6856",
            ],
        }''',
        '''            Self::SonyG3000t => &[
                "tianyi,tewa-1108v",
                "fiberhome,hg5382a3",
                "brcm,bcm6856",
            ],
            Self::Hg5143f => &[
                "tianyi,tewa-1108v",
                "fiberhome,hg5382a3",
                "sony,nsd-g3000t",
                "brcm,bcm6858",
            ],
        }''',
        "board.rs: forbidden_compats",
    )
    apply_once(
        board,
        '            Self::SonyG3000t => &["BCM6858", "G3000T", "968580"],\n        }',
        '            Self::SonyG3000t => &["BCM6858", "G3000T", "968580"],\n'
        '            Self::Hg5143f => &["BCM6856", "968560_HG5143F", "HG5143F"],\n        }',
        "board.rs: expected_model_tokens",
    )
    apply_once(
        board,
        '        if set.contains("loader") && set.contains("image") {',
        '''        if ["rootfsA", "rootfsB", "data", "nvram"]
            .iter()
            .all(|name| set.contains(name))
        {
            return Some(Self::Hg5143f);
        }
        if set.contains("loader") && set.contains("image") {''',
        "board.rs: detect_from_mtd_names",
    )
    apply_once(
        board,
        '''            "Unable to auto-detect board from /proc/mtd or Device Tree; pass --board tewa-1108v, fiberhome-hg5382a3, or sony-g3000t"''',
        '''            "Unable to auto-detect board from /proc/mtd or Device Tree; pass --board tewa-1108v, fiberhome-hg5382a3, sony-g3000t or hg5143f"''',
        "board.rs: detect_live error",
    )
    apply_once(
        board,
        "    #[test]\n    fn parses_cli_board_names_and_dt_compat() {",
        '''    #[test]
    fn detects_hg5143f_from_four_physical_mtd_names() {
        let names = ["rootfsA", "rootfsB", "data", "nvram"];
        assert_eq!(
            BoardProfile::detect_from_mtd_names(names),
            Some(BoardProfile::Hg5143f)
        );
    }

    #[test]
    fn parses_cli_board_names_and_dt_compat() {''',
        "board.rs: hg5143f detection test",
    )

    # 4. main.rs: wire read-only check, gate all write paths.
    main = src / "main.rs"
    apply_once(
        main,
        "    use bcm685xx_migration_tools::g3000t::{self, BootflagAction};\n",
        "    use bcm685xx_migration_tools::g3000t::{self, BootflagAction};\n"
        "    use bcm685xx_migration_tools::hg5143f;\n",
        "main.rs: use hg5143f",
    )
    apply_once(
        main,
        '''            BoardProfile::SonyG3000t => {
                let devs = ubi::discover_all_ubi().unwrap_or_default();
                (
                    multi_ubi_table_html(&devs),
                    g3000t::live::backup_exists(),
                    "",
                    "hidden",
                )
            }
        };''',
        '''            BoardProfile::SonyG3000t => {
                let devs = ubi::discover_all_ubi().unwrap_or_default();
                (
                    multi_ubi_table_html(&devs),
                    g3000t::live::backup_exists(),
                    "",
                    "hidden",
                )
            }
            BoardProfile::Hg5143f => {
                let devs = ubi::discover_all_ubi().unwrap_or_default();
                (multi_ubi_table_html(&devs), false, "hidden", "hidden")
            }
        };''',
        "main.rs: web index match",
    )
    apply_once(
        main,
        '''            BoardProfile::SonyG3000t => {
                let devs = ubi::discover_all_ubi().unwrap_or_default();
                let count: usize = devs.iter().map(|d| d.volumes.len()).sum();
                let avail = devs.first().map(|d| d.info.avail_eraseblocks);
                (avail, count, g3000t::live::backup_exists())
            }
        };''',
        '''            BoardProfile::SonyG3000t => {
                let devs = ubi::discover_all_ubi().unwrap_or_default();
                let count: usize = devs.iter().map(|d| d.volumes.len()).sum();
                let avail = devs.first().map(|d| d.info.avail_eraseblocks);
                (avail, count, g3000t::live::backup_exists())
            }
            BoardProfile::Hg5143f => {
                let devs = ubi::discover_all_ubi().unwrap_or_default();
                let count: usize = devs.iter().map(|d| d.volumes.len()).sum();
                let avail = devs.first().map(|d| d.info.avail_eraseblocks);
                (avail, count, false)
            }
        };''',
        "main.rs: api_status match",
    )
    apply_once(
        main,
        '''            BoardProfile::SonyG3000t => (
                g3000t::G3000T_MTD0_BACKUP_PATH,
                "g3000t-mtd0-backup.bin".to_string(),
            ),
        };''',
        '''            BoardProfile::SonyG3000t => (
                g3000t::G3000T_MTD0_BACKUP_PATH,
                "g3000t-mtd0-backup.bin".to_string(),
            ),
            BoardProfile::Hg5143f => ("", "hg5143f-no-preflash-backup.txt".to_string()),
        };''',
        "main.rs: download_pre_flash match",
    )
    apply_once(
        main,
        '''                        format!("G3000T migration task exited unexpectedly: {err}"),
                    ),
                }
            }
        };''',
        '''                        format!("G3000T migration task exited unexpectedly: {err}"),
                    ),
                }
            }
            BoardProfile::Hg5143f => {
                json_message(StatusCode::FORBIDDEN, false, hg5143f::write_gate_error())
            }
        };''',
        "main.rs: api_flash gate",
    )
    apply_once(
        main,
        '''                        format!("G3000T rollback task exited unexpectedly: {err}"),
                    ),
                }
            }
        };''',
        '''                        format!("G3000T rollback task exited unexpectedly: {err}"),
                    ),
                }
            }
            BoardProfile::Hg5143f => {
                json_message(StatusCode::FORBIDDEN, false, hg5143f::write_gate_error())
            }
        };''',
        "main.rs: api_rollback gate",
    )
    apply_once(
        main,
        '"--board requires <tewa-1108v|fiberhome-hg5382a3|sony-g3000t>"',
        '"--board requires <tewa-1108v|fiberhome-hg5382a3|sony-g3000t|hg5143f>"',
        "main.rs: --board arg help",
    )
    apply_once(
        main,
        "force board (tewa-1108v | fiberhome-hg5382a3 | sony-g3000t; default auto)",
        "force board (tewa-1108v | fiberhome-hg5382a3 | sony-g3000t | hg5143f; default auto)",
        "main.rs: usage text",
    )
    apply_once(
        main,
        '''            Command::SetBootflag { action } => {
                let report = g3000t::live::set_bootflag(action)?;''',
        '''            Command::SetBootflag { action } => {
                if BoardProfile::detect_live(None).ok() == Some(BoardProfile::Hg5143f) {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        hg5143f::write_gate_error(),
                    )
                    .into());
                }
                let report = g3000t::live::set_bootflag(action)?;''',
        "main.rs: set-bootflag gate",
    )
    apply_once(
        main,
        '                    BoardProfile::SonyG3000t => print!("{}", g3000t::live::check_system()?),\n                }',
        '                    BoardProfile::SonyG3000t => print!("{}", g3000t::live::check_system()?),\n'
        '                    BoardProfile::Hg5143f => print!("{}", hg5143f::check_system()?),\n                }',
        "main.rs: --check dispatch",
    )
    apply_once(
        main,
        '''                        print!(
                            "{}",
                            g3000t::live::dry_run(
                                uboot_data.as_deref(),
                                stage1_data.as_deref(),
                                force_otp_unverified
                            )?
                        );
                    }
                }''',
        '''                        print!(
                            "{}",
                            g3000t::live::dry_run(
                                uboot_data.as_deref(),
                                stage1_data.as_deref(),
                                force_otp_unverified
                            )?
                        );
                    }
                    BoardProfile::Hg5143f => {
                        print!("{}", hg5143f::check_system()?);
                    }
                }''',
        "main.rs: --dry-run dispatch",
    )
    apply_once(
        main,
        '''                        println!("mtd12 backup SHA-256: {}", report.mtd12_backup_sha256);
                    }
                }''',
        '''                        println!("mtd12 backup SHA-256: {}", report.mtd12_backup_sha256);
                    }
                    BoardProfile::Hg5143f => {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            hg5143f::write_gate_error(),
                        )
                        .into());
                    }
                }''',
        "main.rs: --install gate",
    )
    apply_once(
        main,
        '''                    BoardProfile::SonyG3000t => {
                        let report = g3000t::live::rollback()?;
                        println!("{}", report.message);
                    }
                }''',
        '''                    BoardProfile::SonyG3000t => {
                        let report = g3000t::live::rollback()?;
                        println!("{}", report.message);
                    }
                    BoardProfile::Hg5143f => {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            hg5143f::write_gate_error(),
                        )
                        .into());
                    }
                }''',
        "main.rs: --uninstall gate",
    )
    apply_once(
        main,
        '''            Command::Serve { listen, board } => {
                let profile =
                    BoardProfile::detect_live(board).unwrap_or(BoardProfile::Tewa1108v);''',
        '''            Command::Serve { listen, board } => {
                let profile =
                    BoardProfile::detect_live(board).unwrap_or(BoardProfile::Tewa1108v);
                if profile == BoardProfile::Hg5143f {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        hg5143f::write_gate_error(),
                    )
                    .into());
                }''',
        "main.rs: --listen gate",
    )
    print("[DONE] HG5143F migration-tools patch applied cleanly")


if __name__ == "__main__":
    main()
