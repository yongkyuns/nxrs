/* Device models only. NuttX owns each character device and its ioctl ABI. */
#include <nuttx/config.h>
#include <nuttx/analog/adc.h>
#include <nuttx/analog/ioctl.h>
#include <nuttx/fs/fs.h>
#include <nuttx/ioexpander/gpio.h>
#include <nuttx/irq.h>
#include <nuttx/mtd/mtd.h>
#include <nuttx/timers/pwm.h>
#include <nuttx/timers/watchdog.h>
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

/* Connect a simulated output to a rising-edge input. Each edge is driven
 * explicitly by the Rust qualification, so a delayed poll cannot miss a
 * short pulse or accidentally read the next low level. */
static struct gpio_dev_s irq_pin;
static bool pin_level;
static bool irq_enabled;
static pin_interrupt_t irq_callback;

static int gpio_read_model(struct gpio_dev_s *dev, bool *value)
{
  irqstate_t flags = enter_critical_section();
  *value = pin_level;
  leave_critical_section(flags);
  return 0;
}

static int gpio_write_model(struct gpio_dev_s *dev, bool value)
{
  irqstate_t flags = enter_critical_section();
  bool rising = value && !pin_level;
  pin_level = value;
  if (rising && irq_enabled && irq_callback != NULL)
    {
      irq_callback(&irq_pin, 0);
    }
  leave_critical_section(flags);
  return 0;
}

static int gpio_attach_model(struct gpio_dev_s *dev, pin_interrupt_t callback)
{
  irqstate_t flags = enter_critical_section();
  irq_callback = callback;
  leave_critical_section(flags);
  return 0;
}

static int gpio_enable_model(struct gpio_dev_s *dev, bool enable)
{
  irqstate_t flags = enter_critical_section();
  irq_enabled = enable;
  leave_critical_section(flags);
  return 0;
}

static const struct gpio_operations_s output_ops =
{
  .go_read = gpio_read_model,
  .go_write = gpio_write_model,
};
static struct gpio_dev_s output_pin =
{
  .gp_pintype = GPIO_OUTPUT_PIN,
  .gp_ops = &output_ops,
};
static const struct gpio_operations_s irq_ops =
{
  .go_read = gpio_read_model,
  .go_attach = gpio_attach_model,
  .go_enable = gpio_enable_model,
};
static struct gpio_dev_s irq_pin =
{
  .gp_pintype = GPIO_INTERRUPT_RISING_PIN,
  .gp_ops = &irq_ops,
};

static uint8_t memory[2 * 64 * 1024];
static const struct adc_callback_s *adc_callback;
static unsigned int scan;

static int adc_bind(struct adc_dev_s *dev, const struct adc_callback_s *callback)
{
  adc_callback = callback;
  return 0;
}

static void adc_reset(struct adc_dev_s *dev) {}
static int adc_setup(struct adc_dev_s *dev) { return 0; }
static void adc_shutdown(struct adc_dev_s *dev) {}
static void adc_rxint(struct adc_dev_s *dev, bool enable) {}

static int adc_ioctl(struct adc_dev_s *dev, int cmd, unsigned long arg)
{
  if (cmd != ANIOC_TRIGGER)
    {
      return -ENOTTY;
    }

  ++scan;
  int ret = adc_callback->au_receive(dev, 0, 1000 + scan);
  if (ret >= 0)
    {
      ret = adc_callback->au_receive(dev, 1, -1000 - (int)scan);
    }
  return ret;
}

static const struct adc_ops_s adc_ops =
{
  .ao_bind = adc_bind,
  .ao_reset = adc_reset,
  .ao_setup = adc_setup,
  .ao_shutdown = adc_shutdown,
  .ao_rxint = adc_rxint,
  .ao_ioctl = adc_ioctl,
};
static struct adc_dev_s adc = { .ad_ops = &adc_ops };

static int pwm_setup(struct pwm_lowerhalf_s *dev) { return 0; }
static int pwm_stop(struct pwm_lowerhalf_s *dev) { return 0; }

static int pwm_start(struct pwm_lowerhalf_s *dev, const struct pwm_info_s *info)
{
  if (info->frequency != 25 ||
      (info->channels[0].duty != 32768 && info->channels[0].duty != 16384))
    {
      return -EINVAL;
    }
  printf("PERIPHERAL_PWM duty=%u\n", (unsigned int)info->channels[0].duty);
  return 0;
}

static int pwm_ioctl(struct pwm_lowerhalf_s *dev, int cmd, unsigned long arg)
{
  return -ENOTTY;
}

static const struct pwm_ops_s pwm_ops =
{
  .setup = pwm_setup,
  .shutdown = pwm_stop,
  .start = pwm_start,
  .stop = pwm_stop,
  .ioctl = pwm_ioctl,
};
static struct pwm_lowerhalf_s pwm = { .ops = &pwm_ops };

static bool watchdog_active;
static uint32_t watchdog_timeout;

static int watchdog_start_model(struct watchdog_lowerhalf_s *dev)
{
  if (watchdog_timeout != 5000 || watchdog_active)
    {
      return -EINVAL;
    }
  watchdog_active = true;
  printf("PERIPHERAL_WATCHDOG start=%u\n", (unsigned int)watchdog_timeout);
  return 0;
}

static int watchdog_stop_model(struct watchdog_lowerhalf_s *dev)
{
  watchdog_active = false;
  printf("PERIPHERAL_WATCHDOG stop\n");
  return 0;
}

static int watchdog_feed_model(struct watchdog_lowerhalf_s *dev)
{
  if (!watchdog_active)
    {
      return -EINVAL;
    }
  printf("PERIPHERAL_WATCHDOG feed\n");
  return 0;
}

static int watchdog_status_model(struct watchdog_lowerhalf_s *dev,
                                 struct watchdog_status_s *status)
{
  status->flags = WDFLAGS_RESET | (watchdog_active ? WDFLAGS_ACTIVE : 0);
  status->timeout = watchdog_timeout;
  status->timeleft = watchdog_active ? watchdog_timeout : 0;
  return 0;
}

static int watchdog_timeout_model(struct watchdog_lowerhalf_s *dev, uint32_t ms)
{
  watchdog_timeout = ms;
  return 0;
}

static const struct watchdog_ops_s watchdog_ops =
{
  .start = watchdog_start_model,
  .stop = watchdog_stop_model,
  .keepalive = watchdog_feed_model,
  .getstatus = watchdog_status_model,
  .settimeout = watchdog_timeout_model,
};
static struct watchdog_lowerhalf_s watchdog = { .ops = &watchdog_ops };

int nsh_main(int argc, char *argv[]);

int peripheral_sim_init(int argc, char *argv[])
{
  int ret = gpio_pin_register(&output_pin, 4);
  if (ret >= 0)
    {
      ret = gpio_pin_register(&irq_pin, 5);
    }
  if (ret < 0)
    {
      return ret;
    }

  memset(memory, 0xff, sizeof(memory));
  struct mtd_dev_s *mtd = rammtd_initialize(memory, sizeof(memory));
  if (mtd == NULL)
    {
      return -ENOMEM;
    }

  const size_t partition_blocks = sizeof(memory) / 2 / CONFIG_RAMMTD_BLOCKSIZE;
  ret = register_mtddriver("/dev/peripheral-raw", mtd, 0666, NULL);
  if (ret >= 0)
    {
      ret = register_mtdpartition("/dev/peripheral-flash", 0666,
                                  "/dev/peripheral-raw", 0, partition_blocks);
    }
  if (ret >= 0)
    {
      ret = register_mtdpartition("/dev/peripheral-mapped", 0666,
                                  "/dev/peripheral-raw", partition_blocks,
                                  partition_blocks);
    }
  if (ret >= 0)
    {
      ret = adc_register("/dev/adc0", &adc);
    }
  if (ret >= 0)
    {
      ret = pwm_register("/dev/pwm0", &pwm);
    }
  if (ret < 0 || watchdog_register("/dev/watchdog0", &watchdog) == NULL)
    {
      printf("PERIPHERAL_REGISTER_FAIL %d\n", ret);
      return -EIO;
    }
  return nsh_main(argc, argv);
}
