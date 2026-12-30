/* HG5143F stage-2 boot command (appended to board/broadcom/bcmbca/board.c) */
#include <command.h>
#include <env.h>
#include <vsprintf.h>

#define HG5143F_LOAD_ADDR	0x08000000
#define HG5143F_STOCK_BOOTARGS \
	"coherent_pool=4M cpuidle_sysfs_switch pci=pcie_bus_safe"

/*
 * Boot one A/B UBI slot. slot=0 -> rootfsA, slot=1 -> rootfsB.
 * Uses run_command() so the exact UBI/FIT command set can be adjusted from
 * the serial console without recompiling.
 */
static int hg5143f_boot_slot(int slot)
{
	const char *part = slot ? "rootfsB" : "rootfsA";
	char cmd[512];

	snprintf(cmd, sizeof(cmd), "ubi part %s", part);
	if (run_command(cmd, 0) != 0) {
		printf("HG5143F: ubi part %s failed\n", part);
		return -1;
	}

	/* The ported kernel must be packaged as a FIT in the cferam volume.
	 * Stock CFE expects raw/compressed vmlinux.lz, so this step is only
	 * valid after the kernel-side port produces a FIT image.
	 */
	snprintf(cmd, sizeof(cmd), "ubi read 0x%08x cferam", HG5143F_LOAD_ADDR);
	if (run_command(cmd, 0) != 0) {
		printf("HG5143F: ubi read cferam failed\n");
		return -1;
	}

	env_set("bootargs", HG5143F_STOCK_BOOTARGS);
	snprintf(cmd, sizeof(cmd), "bootm 0x%08x", HG5143F_LOAD_ADDR);
	return run_command(cmd, 0);
}

/*
 * 'hg5143f_boot' bootcommand:
 *   - hg5143f_slot env selects 0 (rootfsA) or 1 (rootfsB, default)
 *   - if the selected slot fails, automatically try the other slot
 *   - never touches mtd3 "nvram" (CFE + board identity)
 */
static int do_hg5143f_boot(struct cmd_tbl *cmdtp, int flag, int argc,
			   char *const argv[])
{
	const char *s = env_get("hg5143f_slot");
	int slot = 1;
	int alt;

	if (s)
		slot = (simple_strtol(s, NULL, 10) == 0) ? 0 : 1;

	printf("HG5143F: booting slot %d (%s)\n", slot, slot ? "rootfsB" : "rootfsA");
	if (hg5143f_boot_slot(slot) == 0)
		return 0;

	alt = slot ? 0 : 1;
	printf("HG5143F: slot %d failed, falling back to slot %d\n", slot, alt);
	return hg5143f_boot_slot(alt);
}

U_BOOT_CMD(
	hg5143f_boot, 2, 0, do_hg5143f_boot,
	"boot HG5143F A/B UBI slot with automatic rollback",
	""
);
