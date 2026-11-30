/* Test-only receiver PPS lower half. Its ordinary GPIO upper half captures the
 * edge timestamp; the product sees the normal GPIO/TIM-TP/NAV-PVT path.
 * Compile this wrapper instead of dashboard_init.c, alongside devices.c.
 */
#include <nuttx/config.h>
#include <nuttx/clock.h>
#include <nuttx/ioexpander/gpio.h>
#include <nuttx/irq.h>
#include <nuttx/wdog.h>
#include <stdint.h>
#include <stdio.h>
#include <time.h>

#if defined(CONFIG_SMP) || !defined(CONFIG_DEV_GPIO_EDGE_TIMESTAMP)
#  error "The PPS witness requires single-core GPIO edge timestamps"
#endif
#if !defined(CONFIG_ESP32S3_SYSTIMER_CLOCK) || \
    !defined(CONFIG_CLOCK_TIMEKEEPING) || !defined(CONFIG_CLOCK_ADJTIME) || \
    defined(CONFIG_RTC_HIRES)
#  error "The offline witness requires the qualified adjustable monotonic clock"
#endif

/* QTest only controls whether the synthetic receiver emits an edge. It never
 * sets realtime, supplies an application clock reference, or changes trust.
 * Every edge snapshot is published by the sequence word after its other fields.
 */
volatile uint32_t tracker_pps_enabled;
volatile uint32_t tracker_pps_tick;
volatile uint32_t tracker_pps_sequence;
volatile uint32_t tracker_pps_edge_us[2];
volatile uint32_t tracker_pps_open_us[2];
volatile uint32_t tracker_pps_open_realtime[2];
/* A test-only monotonic read: 1=requested, 2=ready, 3=failed. The host has one
 * outstanding request. After publishing ready, the native writer leaves both
 * timestamp words unchanged until another request, so reading a 64-bit value
 * from the 32-bit target is coherent. This never sets clock or application trust.
 */
volatile uint32_t tracker_pps_clock_state;
volatile uint32_t tracker_pps_clock_us[2];

static struct wdog_s g_timer;
static pin_interrupt_t g_callback;
static bool g_registered;

static void store64(volatile uint32_t out[2], uint64_t value)
{
  out[0] = (uint32_t)value;
  out[1] = (uint32_t)(value >> 32);
}

static int pps_read(struct gpio_dev_s *dev, bool *value)
{
  (void)dev;
  *value = false;
  return 0;
}

static int pps_attach(struct gpio_dev_s *dev, pin_interrupt_t callback)
{
  (void)dev;
  irqstate_t flags = enter_critical_section();
  g_callback = callback;
  leave_critical_section(flags);
  return 0;
}

static void pps_tick(wdparm_t arg)
{
  struct gpio_dev_s *dev = (void *)(uintptr_t)arg;
  if (!g_registered)
    {
      return;
    }

  if (__atomic_load_n(&tracker_pps_enabled, __ATOMIC_ACQUIRE) && g_callback)
    {
      /* NuttX's normal callback stores CLOCK_MONOTONIC and increments its
       * edge sequence before notifying readers. No Rust runs in the ISR.
       */
      g_callback(dev, 0);
      store64(tracker_pps_edge_us, (uint64_t)dev->int_time.tv_sec * 1000000 +
                                 dev->int_time.tv_nsec / 1000);
      __atomic_store_n(&tracker_pps_sequence, dev->int_count, __ATOMIC_RELEASE);
    }

  if (__atomic_load_n(&tracker_pps_clock_state, __ATOMIC_ACQUIRE) == 1)
    {
      struct timespec now;
      if (clock_gettime(CLOCK_MONOTONIC, &now) < 0)
        {
          __atomic_store_n(&tracker_pps_clock_state, 3, __ATOMIC_RELEASE);
        }
      else
        {
          store64(tracker_pps_clock_us, (uint64_t)now.tv_sec * 1000000 +
                                       now.tv_nsec / 1000);
          __atomic_store_n(&tracker_pps_clock_state, 2, __ATOMIC_RELEASE);
        }
    }

  /* This ISR is the only writer; publishing needs no read/modify/write loop. */
  __atomic_store_n(&tracker_pps_tick, tracker_pps_tick + 1, __ATOMIC_RELEASE);
  wd_start(&g_timer, MSEC2TICK(1000), pps_tick, arg);
}

static int pps_enable(struct gpio_dev_s *dev, bool enabled)
{
  irqstate_t flags = enter_critical_section();
  g_registered = enabled;
  wd_cancel(&g_timer);
  int ret = 0;
  if (enabled)
    {
      /* Read-only startup evidence distinguishes a newly created unknown
       * controller from a native wall clock which survived tracker restart.
       * These calls run in the GPIO registration task, not interrupt context.
       */
      struct timespec mono;
      struct timespec realtime;
      clock_gettime(CLOCK_MONOTONIC, &mono);
      clock_gettime(CLOCK_REALTIME, &realtime);
      store64(tracker_pps_open_us, (uint64_t)mono.tv_sec * 1000000 +
                                 mono.tv_nsec / 1000);
      store64(tracker_pps_open_realtime, realtime.tv_sec);
      ret = wd_start(&g_timer, MSEC2TICK(1000), pps_tick,
                     (wdparm_t)(uintptr_t)dev);
    }
  leave_critical_section(flags);
  return ret;
}

static const struct gpio_operations_s g_pps_ops =
{
  .go_read = pps_read,
  .go_attach = pps_attach,
  .go_enable = pps_enable,
};

static struct gpio_dev_s g_pps =
{
  .gp_pintype = GPIO_INTERRUPT_RISING_PIN,
  .gp_ops = &g_pps_ops,
};

#define tracker_sim_init tracker_dashboard_init
#include "dashboard_init.c"
#undef tracker_sim_init

int tracker_sim_init(int argc, char *argv[])
{
  int ret = gpio_pin_register_byname(&g_pps, "gpio-sim-imu");
  if (ret < 0)
    {
      printf("tracker simulator initialization failed: %d (register PPS)\n", ret);
      return ret;
    }
  return tracker_dashboard_init(argc, argv);
}
