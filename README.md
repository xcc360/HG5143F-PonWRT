# HG5143F-PonWRT（单机型自用）

本仓库只存放 **HG5143F 的板级适配资产、补丁脚本与 GitHub Actions 构建入口**，不存上游源码。构建时由 CI 拉取上游仓库，在编译期注入本仓库的配置、源码模块与补丁。

- **目标设备**：烽火 FiberHome HG5143F（移动版，板型 `968560_HG5143F` / `BCM6856X`，BCM68560_B1，CFE 1.0.38-163.243，512 MiB DDR，256 MiB SLC NAND，4 个物理 MTD + A/B UBI）。
- **上游仓库**：
  - [crysister/bcm685xx-uboot](https://github.com/crysister/bcm685xx-uboot)（二阶段 U-Boot，`CONFIG_TEXT_BASE=0x01000000`，依赖 CFE 先完成 DDR 初始化）
  - [crysister/bcm685xx-migration-tools](https://github.com/crysister/bcm685xx-migration-tools)（只读 `--check` / `--dry-run` 与门禁版刷机工具）
  - [crysister/bcm685xx-factory](https://github.com/crysister/bcm685xx-factory)（factory 分区只读备份工具）
- **CI 结构范式**：[xcc360/HG5585F-PonWRT](https://github.com/xcc360/HG5585F-PonWRT)（单机型、集中配置、脚本职责单一、配置/断言分离、构建产物带 SHA256）。
- **适配总方案**：[docs/适配总方案.md](docs/适配总方案.md)（C 方案：保留 CFE，U-Boot 二阶段链加载；三仓库适配清单与门禁）。
- **CFE 命令参考**：[docs/cfe_commands.txt](docs/cfe_commands.txt)。

## 核心策略：保留 CFE + 二阶段 U-Boot

- `bcm685xx-uboot` 的 `dram_init()` 不做 DDR 初始化，它是一份**二阶段 U-Boot**，必须由前级引导器先初始化 DDR。
- 本机 CFE 1.0.38 已完成 DDR 初始化并带 `r` / `f` / `w` / `ldt` 等 TFTP 与 flash 命令。
- 因此顺序固定为：**CFE 保持不动 → 链加载 U-Boot（先 RAM 试跑）→ 最后才考虑落盘**。任何写 flash 的操作都必须过门禁。

## WiFi / 内核 / OpenWrt 镜像

当前仓库聚焦 **bootloader、刷机工具链与 factory 备份**（对应"先能安全进、能回退"阶段）；OpenWrt/PonWrt 固件镜像构建与 HG5585F-PonWRT 的 `configs/` + `scripts/wf-*.sh` 体系对齐，待 U-Boot 与刷机通道实机验证后接入。

## 构建方式

打开 Actions，选择对应 workflow → `Run workflow`；push 相关路径时也会自动触发。

| Workflow | 产物 artifact | 说明 |
|---|---|---|
| **Build HG5143F stage-2 U-Boot** | `hg5143f-uboot` | 应用 `assets/uboot/**` 适配，`hg5143f_defconfig` + DTS，产出 U-Boot 二进制 |
| **Build HG5143F migration-tools** | `hg5143f-migration-tools` | 只读 `--check` / `--dry-run` 版本（写路径全部拒绝） |
| **Build HG5143F migration-tools WRITE build** | `hg5143f-migration-tools-write` | 显式 opt-in（`--features hg5143f-write`）的写版本 |
| **Build HG5143F SBI/NVRAM safety tool** | `hg5143f-sbi-tool` | mtd3「nvram」审计 / 候选生成 / PEB0 收窄写入工具（`bcm685xx-migration-tools-hg5143f-sbi`） |
| **Build HG5143F factory backup tool** | `hg5143f-factory` | factory 卷只读备份工具（`bcm685xx-factory-hg5143f`） |

## 目录结构

```
.github/workflows/
  build-uboot.yml                     二阶段 U-Boot 构建
  build-migration-tools.yml           只读刷机/检查工具构建
  build-migration-tools-write.yml     写版本工具构建（opt-in feature）
  build-migration-tools-sbi.yml       mtd3 SBI/NVRAM 审计与收窄写入工具
  build-factory.yml                   factory 只读备份工具
assets/
  uboot/                              hg5143f_defconfig / hg5143f.dts / boot cmd / recovery
  migration-tools/src/                hg5143f.rs（只读检查与门禁）、hg5143f_write.rs、hg5143f_sbi.rs
  factory/src/                        hg5143f.rs / hg5143f_layout.rs（factory 布局）
scripts/
  apply_hg5143f.py                    对 bcm685xx-uboot 打 HG5143F 适配补丁
  apply_hg5143f_migration.py          对 migration-tools 注入只读后端与写门禁
  apply_hg5143f_sbi.py                追加 SBI/NVRAM 二进制 target
  apply_hg5143f_write.py              追加 opt-in 写二进制 target
  apply_hg5143f_factory.py            对 bcm685xx-factory 注入 HG5143F 布局
docs/
  适配总方案.md                        三仓库适配总方案与风险分级
  cfe_commands.txt                    CFE 命令速查
tools/
  verify_hg5143f.py                   离线校验工具
```

## 安全门禁

- **只读优先**：`migration-tools` 默认二进制对 HG5143F 的所有写路径（`--install`、`--uninstall`、`--listen`、`set-bootflag`）直接返回 `PermissionDenied`。
- **写版本独立**：写能力只存在于 `hg5143f-write` feature 的独立二进制中，不会误触发。
- **mtd3 / SBI 工具**：
  - 默认 `--check` 完全只读，审计 cfe-v、NVRAM_DATA、6 个 SBI 镜像组、镜像 CRC；
  - `--execute` 必须同时带 `--ack-brick-risk --allow-nvram`，并满足 TTL 输入确认门（或用 `--override-serial-gate` 显式承认"无串口恢复"风险）；
  - 写入前先整片备份 mtd3 并逐字节 diff；若差异只在前 128 KiB（PEB0）则**只写 PEB0**（`nandwrite -p -o 0`），否则回退整片写入；候选与现状字节完全相同时拒绝写入。
- **CFE 不动**：在 U-Boot 链加载与回退通道实机验证前，禁止改写 CFE 本体。

## 修改速查

| 想改什么 | 改哪里 |
|---|---|
| U-Boot 板级配置 / DTS | `assets/uboot/hg5143f_defconfig`、`assets/uboot/hg5143f.dts` |
| U-Boot 启动命令 / 恢复逻辑 | `assets/uboot/hg5143f_boot_cmd.h`、`assets/uboot/hg5143f_recovery.h` |
| 只读检查项 / 写门禁 | `assets/migration-tools/src/hg5143f.rs` |
| 写版本行为 | `assets/migration-tools/src/hg5143f_write.rs` |
| mtd3 SBI/NVRAM 审计与收窄写入 | `assets/migration-tools/src/hg5143f_sbi.rs` |
| factory 分区布局 | `assets/factory/src/hg5143f_layout.rs` |
| 上游适配锚点（上游改动后修这里） | `scripts/apply_hg5143f*.py` |

## 维护注意

- 上游 `crysister/*` 为滚动 `main`；上游改动后若构建在 `Apply ... patches` 步失败，先看锚点，再更新对应 `scripts/apply_hg5143f*.py`。
- 本仓库只针对 HG5143F 单机型，不承载其他机型或别的仓库的文件。
