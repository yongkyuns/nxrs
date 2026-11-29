/* SPDX-License-Identifier: MIT */
/* Fixture-only reference: TIMG1 timer0, 40 MHz XTAL divided by two.
 *
 * Espressif QEMU esp-develop-9.2.2-20261109 maps both timer groups in
 * hw/xtensa/esp32s3.c. Its hw/timer/esp32s3_timg.c uses esp_timg.c, whose
 * 54-bit counter and capture registers are separate from esp_systimer.c.
 * Both models advance on QEMU virtual time; this is no physical frequency
 * measurement. The Rust fixture owns observation bounds and clock policy.
 *
 * Compile through --target-c-source with the configured ESP HAL headers.
 * No NuttX timer driver is selected: board_tim_init would claim this timer.
 * Initialize before starting readers and stop after joining them.
 */
#include <nuttx/config.h>
#include <nuttx/irq.h>
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>

#include "esp_private/periph_ctrl.h"
#include "soc/timer_group_reg.h"

#if !defined(CONFIG_ARCH_CHIP_ESP32S3) || \
    !defined(CONFIG_ESP32S3_QEMU_IMAGE) || !defined(CONFIG_BUILD_FLAT)
#  error "The reference requires the isolated ESP32-S3 QEMU flat image"
#endif

#if defined(CONFIG_ESP32S3_TIMER2) || defined(CONFIG_ESP32S3_TIMER3) || \
    defined(CONFIG_ESP32S3_MWDT1)
#  error "The reference requires exclusive ownership of timer group 1"
#endif

#if defined(CONFIG_SMP) || defined(CONFIG_PM) || defined(CONFIG_RTC) || \
    defined(CONFIG_SCHED_TICKLESS)
#  error "The reference is qualified only without SMP, PM, RTC or tickless"
#endif

_Static_assert(CONFIG_XTAL_FREQ == 40, "The reference requires a 40 MHz XTAL");

#define REFERENCE_GROUP 1
#define REFERENCE_DIVIDER 2u
#define REFERENCE_HZ (CONFIG_XTAL_FREQ * 1000000u / REFERENCE_DIVIDER)
#define REFERENCE_NS_PER_TICK (1000000000u / REFERENCE_HZ)
#define REFERENCE_CONFIG (TIMG_T0_INCREASE_M | TIMG_T0_USE_XTAL_M | \
                          (REFERENCE_DIVIDER << TIMG_T0_DIVIDER_S))

_Static_assert(1000000000u % REFERENCE_HZ == 0,
               "Reference conversion must preserve whole counter ticks");
_Static_assert(TIMG_T0_HI_V == 0x003fffffu,
               "Reference conversion requires the 54-bit timer counter");

static bool g_ready;

int timing_clock_initialize(void)
{
  irqstate_t flags = enter_critical_section();

  /* Refuse an unexpected running peripheral before changing its clock gate.
   * The group is otherwise unused in this explicit qualification profile.
   */
  if (g_ready ||
      (REG_READ(TIMG_T0CONFIG_REG(REFERENCE_GROUP)) & TIMG_T0_EN_M) ||
      (REG_READ(TIMG_T1CONFIG_REG(REFERENCE_GROUP)) & TIMG_T1_EN_M) ||
      (REG_READ(TIMG_WDTCONFIG0_REG(REFERENCE_GROUP)) & TIMG_WDT_EN_M) ||
      REG_READ(TIMG_INT_ENA_TIMERS_REG(REFERENCE_GROUP)) != 0)
    {
      leave_critical_section(flags);
      return -EBUSY;
    }

  periph_module_enable(PERIPH_TIMG1_MODULE);
  REG_WRITE(TIMG_T0CONFIG_REG(REFERENCE_GROUP), REFERENCE_CONFIG);
  REG_WRITE(TIMG_INT_CLR_TIMERS_REG(REFERENCE_GROUP), TIMG_T0_INT_CLR_M);
  REG_WRITE(TIMG_T0LOADLO_REG(REFERENCE_GROUP), 0);
  REG_WRITE(TIMG_T0LOADHI_REG(REFERENCE_GROUP), 0);
  REG_WRITE(TIMG_T0LOAD_REG(REFERENCE_GROUP), 1);
  REG_WRITE(TIMG_T0CONFIG_REG(REFERENCE_GROUP),
            REFERENCE_CONFIG | TIMG_T0_EN_M);
  g_ready = true;
  leave_critical_section(flags);
  return 0;
}

void timing_clock_stop(void)
{
  irqstate_t flags = enter_critical_section();
  if (g_ready)
    {
      REG_WRITE(TIMG_T0CONFIG_REG(REFERENCE_GROUP), REFERENCE_CONFIG);
      g_ready = false;
      periph_module_disable(PERIPH_TIMG1_MODULE);
    }
  leave_critical_section(flags);
}

uint64_t time_reference_ns(void)
{
  uint64_t result = UINT64_MAX;
  irqstate_t flags = enter_critical_section();
  if (g_ready)
    {
      /* Capture and both halves are indivisible with respect to the other
       * fixture thread. QEMU completes capture synchronously; fail closed
       * if it reports busy, rather than spin with interrupts disabled.
       */
      REG_WRITE(TIMG_T0UPDATE_REG(REFERENCE_GROUP), TIMG_T0_UPDATE_M);
      if ((REG_READ(TIMG_T0UPDATE_REG(REFERENCE_GROUP)) &
           TIMG_T0_UPDATE_M) == 0)
        {
          uint64_t high = REG_READ(TIMG_T0HI_REG(REFERENCE_GROUP)) &
                          TIMG_T0_HI_M;
          uint32_t low = REG_READ(TIMG_T0LO_REG(REFERENCE_GROUP));
          result = ((high << 32) | low) * REFERENCE_NS_PER_TICK;
        }
    }
  leave_critical_section(flags);
  /* UINT64_MAX makes an unavailable reference fail the Rust lifetime check. */
  return result;
}
