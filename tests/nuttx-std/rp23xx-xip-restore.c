/* Exercise the patched RAM functions with simulated QMI and ROM operations. */
#include <assert.h>
#include <stdint.h>
#include <stddef.h>
#include <string.h>

#define CONFIG_RP23XX_FLASH_MTD_SAFE_XIP 1
#define RAM_CODE(name) name
#define QSPI_PAD_COUNT 6
#define QMI_M1_REG_COUNT 5
#define XIP_CACHE_SIZE 16384
#define XIP_CACHE_LINE_SIZE 8
#define XIP_CACHE_CLEAN_BASE 0x1000
#define RP23XX_QMI_M0_TIMING 0x10
#define RP23XX_QMI_M0_RFMT 0x14
#define RP23XX_QMI_M0_RCMD 0x18
#define RP23XX_QMI_M1_TIMING 0x20
#define RP23XX_PADS_QSPI_GPIO_QSPI_SCLK 0x40
#define RP23XX_XIP_CTRL_BASE 0x70
#define RP23XX_XIP_CTRL_WRITABLE_M1 0x400
#define RP23XX_QMI_FMT_PREFIX_LEN 0x1000
#define RP23XX_QMI_CMD_PREFIX_MASK 0xff
#define RP23XX_QMI_TIMING_CLKDIV_MASK 0xff
#define UP_DSB() ((void)0)
#define UP_ISB() ((void)0)

static uint32_t regs[32], initial[32];
static unsigned int selected, fallback, mismatch, selected_mode, selected_div;

static uint32_t getreg32(unsigned int address)
{
  assert(address / 4 < 32);
  return regs[address / 4];
}

static void putreg32(uint32_t value, unsigned int address)
{
  assert(address / 4 < 32);
  regs[address / 4] = value;
}

static void putreg8(uint8_t value, unsigned int address)
{
  assert(value == 0 && address >= XIP_CACHE_CLEAN_BASE);
}

static void noop(void) {}

static void exit_xip(void)
{
  memset(regs, 0, sizeof(regs));
}

static void select_mode(unsigned int mode, uint8_t div)
{
  selected++;
  selected_mode = mode;
  selected_div = div;
  regs[RP23XX_QMI_M0_TIMING / 4] = initial[RP23XX_QMI_M0_TIMING / 4];
  regs[RP23XX_QMI_M0_RFMT / 4] = initial[RP23XX_QMI_M0_RFMT / 4] ^ mismatch;
  regs[RP23XX_QMI_M0_RCMD / 4] = initial[RP23XX_QMI_M0_RCMD / 4];
}

static void cmd_xip(void)
{
  fallback++;
  regs[RP23XX_QMI_M0_RCMD / 4] = 3;
}

static struct
{
  void (*connect_internal_flash)(void);
  void (*flash_exit_xip)(void);
  void (*flash_flush_cache)(void);
  void (*xip_setup)(void);
  void (*flash_select_xip_read_mode)(unsigned int, uint8_t);
  void (*flash_enter_cmd_xip)(void);
} g_rom = {noop, exit_xip, noop, NULL, select_mode, cmd_xip};

#include "rp23xx-xip-restore.h"

static void exercise(unsigned int opcode, unsigned int format, int available,
                     unsigned int bad_format, int expected_mode)
{
  struct rp23xx_qspi_state_s state;
  unsigned int i;
  selected = fallback = 0;
  mismatch = bad_format;
  g_rom.flash_select_xip_read_mode = available ? select_mode : NULL;
  for (i = 0; i < 32; i++) regs[i] = i + 0x400;
  regs[RP23XX_QMI_M0_TIMING / 4] = 0x60007203;
  regs[RP23XX_QMI_M0_RFMT / 4] = format;
  regs[RP23XX_QMI_M0_RCMD / 4] = opcode;
  memcpy(initial, regs, sizeof(regs));

  rp23xx_flash_begin(&state);
  rp23xx_flash_end(&state);

  assert(selected == (unsigned int)(expected_mode >= 0));
  if (selected) assert(selected_mode == (unsigned int)expected_mode && selected_div == 3);
  assert(fallback == (unsigned int)(expected_mode < 0 || bad_format));
  for (i = 0; i < QSPI_PAD_COUNT; i++)
    assert(regs[RP23XX_PADS_QSPI_GPIO_QSPI_SCLK / 4 + i] ==
           initial[RP23XX_PADS_QSPI_GPIO_QSPI_SCLK / 4 + i]);
  for (i = 0; i < QMI_M1_REG_COUNT; i++)
    assert(regs[RP23XX_QMI_M1_TIMING / 4 + i] ==
           initial[RP23XX_QMI_M1_TIMING / 4 + i]);
}

int main(void)
{
  exercise(0x03, 0x1000, 1, 0, 0);
  exercise(0x0b, 0x1000, 1, 0, 1);
  exercise(0xbb, 0x1000, 1, 0, 2);
  exercise(0xeb, 0x492a8, 1, 0, 3);
  exercise(0xeb, 0x482a8, 1, 0, -1);
  exercise(0x99, 0x1000, 1, 0, -1);
  exercise(0xeb, 0x492a8, 0, 0, -1);
  exercise(0xeb, 0x492a8, 1, 1, 3);
  return 0;
}
