/* SPDX-License-Identifier: GPL-2.0-or-later */
/*
 * FiberHome HG5143F board constants.
 * All values verified against Org backups (see port/verify_hg5143f.py).
 */
#ifndef __HG5143F_RECOVERY_H
#define __HG5143F_RECOVERY_H

#define HG5143F_BOARD_NAME	"968560_HG5143F"
#define HG5143F_CFE_VERSION	"1.0.38-163.243"

/* NAND geometry: Toshiba 256 MiB SLC, 128 KiB PEB, 2 KiB page, BCH-8 */
#define HG5143F_PEB_SIZE	0x00020000
#define HG5143F_PAGE_SIZE	0x00000800
#define HG5143F_LEB_SIZE	126976

/* Physical MTD layout (from bootupmessages.txt) */
#define HG5143F_MTD_NVRAM_OFF	0x00000000
#define HG5143F_MTD_NVRAM_SIZE	0x00100000
#define HG5143F_MTD_A_OFF	0x00100000
#define HG5143F_MTD_A_SIZE	0x04f00000
#define HG5143F_MTD_B_OFF	0x05000000
#define HG5143F_MTD_B_SIZE	0x04f00000
#define HG5143F_MTD_DATA_OFF	0x09f00000
#define HG5143F_MTD_DATA_SIZE	0x06000000

/* UBI volumes inside each rootfs slot (7 volumes) */
#define HG5143F_VOL_ROOTFS	"rootfs_ubifs"
#define HG5143F_VOL_CFERAM	"cferam"
#define HG5143F_VOL_APP	"app_ubifs"
#define HG5143F_VOL_FRAMEWORK	"Framework"
#define HG5143F_VOL_FELIX	"felix"
#define HG5143F_VOL_FILESTRUCT	"filestruct_full.bin"

/* UBI volumes inside mtd2 "data" (3 volumes); factory = 44 LEBs = 5,586,944 B */
#define HG5143F_VOL_FACTORY	"factory"
#define HG5143F_FACTORY_SIZE	5586944

/* Stage-2 load / kernel addresses (TEXT_BASE must match CFE load address) */
#define HG5143F_TEXT_BASE	0x01000000
#define HG5143F_LOAD_ADDR	0x08000000

/* Stock bootargs captured from /proc/device-tree/chosen/bootargs */
#define HG5143F_STOCK_BOOTARGS \
	"ubi.mtd=0,0,0,0 ubi.mtd=1,0,0,1 ubi.block=0,0 ubi.block=1,0 " \
	"rootfstype=squashfs coherent_pool=4M cpuidle_sysfs_switch pci=pcie_bus_safe"

/* GPIO/LED/reset pin numbers are NOT present in the stock DTB.
 * Measured candidates (must be verified with serial + kdrv_debug before use):
 *   GPIO 48 : PON LED indicator (fhrom/fhshell/flash_check.sh)
 *   Reset button / other LEDs : TBD
 */
#define HG5143F_GPIO_PON_LED	48
#define HG5143F_GPIO_RESET	(-1) /* TBD */

#endif /* __HG5143F_RECOVERY_H */
