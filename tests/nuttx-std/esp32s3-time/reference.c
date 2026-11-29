/* Fixture-only independent TIMG1 timer1 observation. System clock control
 * stays in the public Rust time HAL. No group reset or watchdog modification.
 */
#include <nuttx/config.h>
#include <nuttx/irq.h>
#include <stdint.h>

#include "esp_private/esp_clk.h"
#include "soc/soc.h"
#include "soc/system_reg.h"
#include "soc/timer_group_reg.h"

#if !defined(CONFIG_ARCH_CHIP_ESP32S3) || defined(CONFIG_ESP32S3_TIMER3) || \
    defined(CONFIG_PM) || defined(CONFIG_ESPRESSIF_AUTO_SLEEP) || \
    defined(CONFIG_ESP32S3_AUTO_SLEEP) || defined(CONFIG_SMP) || \
    defined(CONFIG_SCHED_TICKLESS)
#  error "The fixture reserves TIMG1 timer1 on the awake, uniprocessor image"
#endif

_Static_assert(CONFIG_USEC_PER_TICK == 1000, "fixture requires the 1 ms product tick");

int esp_time_reference_start(void)
{
  if (esp_clk_apb_freq() != 80000000 ||
      (REG_READ(SYSTEM_PERIP_RST_EN0_REG) & SYSTEM_TIMERGROUP1_RST) != 0 ||
      (REG_READ(TIMG_T1CONFIG_REG(1)) & TIMG_T1_EN) != 0)
    return -1;

  REG_SET_BIT(SYSTEM_PERIP_CLK_EN0_REG, SYSTEM_TIMERGROUP1_CLK_EN);
  REG_WRITE(TIMG_T1CONFIG_REG(1), TIMG_T1_INCREASE | (80u << TIMG_T1_DIVIDER_S));
  REG_CLR_BIT(TIMG_INT_ENA_TIMERS_REG(1), TIMG_T1_INT_ENA);
  REG_WRITE(TIMG_INT_CLR_TIMERS_REG(1), TIMG_T1_INT_CLR);
  REG_WRITE(TIMG_T1LOADLO_REG(1), 0);
  REG_WRITE(TIMG_T1LOADHI_REG(1), 0);
  REG_WRITE(TIMG_T1LOAD_REG(1), 1);
  REG_SET_BIT(TIMG_T1CONFIG_REG(1), TIMG_T1_EN);
  return 0;
}

uint64_t esp_time_reference_ns(void)
{
  irqstate_t flags = enter_critical_section();
  REG_WRITE(TIMG_T1UPDATE_REG(1), 1);
  uint64_t count = REG_READ(TIMG_T1HI_REG(1)) & TIMG_T1_HI_M;
  count = (count << 32) | REG_READ(TIMG_T1LO_REG(1));
  leave_critical_section(flags);
  return count * 1000u;
}

void esp_time_reference_stop(void)
{
  REG_CLR_BIT(TIMG_T1CONFIG_REG(1), TIMG_T1_EN);
  /* The group clock may also serve the watchdog; leave it enabled. */
}
