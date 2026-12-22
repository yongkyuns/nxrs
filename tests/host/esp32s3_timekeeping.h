/* Mechanical host register dependencies for the actual periodic timer source.
 * The clock arithmetic and controls are compiled from NuttX, not modelled here.
 */
#include "clock_timekeeping.h"
#ifdef WITNESS_DISABLED
#  undef CONFIG_CLOCK_TIMEKEEPING
#endif
#define CONFIG_ESP32S3_SYSTIMER_CLOCK 1
#define CONFIG_ESP32S3_SYSTIMER_PERF 1
#define USEC_PER_TICK WITNESS_TICK_US
#define PERIPH_RCC_ACQUIRE_ATOMIC(module, count) for (int count = 0; count < 1; count++)
#define ESP_SOURCE2IRQ(source) (source)
#define inline_function __attribute__((always_inline)) inline
enum {
  SYSTIMER_UNIT0_OP_REG, SYSTIMER_UNIT0_VALUE_LO_REG,
  SYSTIMER_UNIT0_VALUE_HI_REG, SYSTIMER_INT_CLR_REG,
  SYSTEM_PERIP_CLK_EN0_REG, SYSTEM_PERIP_RST_EN0_REG, SYSTIMER_CONF_REG,
  SYSTIMER_TARGET0_CONF_REG, SYSTIMER_COMP0_LOAD_REG, SYSTIMER_INT_ENA_REG,
  SYSTIMER_TARGET0_INT_CLR, SYSTEM_SYSTIMER_CLK_EN,
  SYSTEM_SYSTIMER_RST, SYSTIMER_CLK_EN, SYSTIMER_TARGET0_PERIOD_MODE,
  SYSTIMER_TIMER_COMP0_LOAD, SYSTIMER_TIMER_UNIT0_CORE0_STALL_EN,
  SYSTIMER_TARGET0_INT_ENA, SYSTIMER_TARGET0_WORK_EN,
  SYSTIMER_TIMER_UNIT0_WORK_EN, ETS_SYSTIMER_TARGET0_INTR_SOURCE,
  ESP_IRQ_PRIORITY_1, ESP_IRQ_TRIGGER_LEVEL
};
#define SYSTIMER_TIMER_UNIT0_UPDATE (UINT32_C(1) << 30)
#define SYSTIMER_TIMER_UNIT0_VALUE_VALID (UINT32_C(1) << 29)
#define SYSTIMER_TARGET0_PERIOD_S 0
uint32_t getreg32(unsigned reg);
void modifyreg32(unsigned reg, uint32_t clear, uint32_t set);
void putreg32(uint32_t value, unsigned reg);
int esp_setup_irq(int source, int priority, int trigger,
                  int (*handler)(int, void *, void *), void *arg);
void up_enable_irq(int irq);
void nxsched_process_timer(void);
int up_timer_gettime(struct timespec *value);
void up_timer_initialize(void);
void up_perf_init(void *arg);
unsigned long up_perf_getfreq(void);
clock_t up_perf_gettime(void);
void up_perf_convert(clock_t elapsed, struct timespec *value);
void clock_inittimekeeping(const struct timespec *value);
void clock_update_wall_time(void);
int clock_probe_test_adjtime(const struct timeval *delta, struct timeval *previous);
