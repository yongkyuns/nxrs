/* Test-only NuttX I2C/SPI lower halves shared by the sensor models. */

#include "imu_fixture.h"
#include <nuttx/config.h>
#include <nuttx/irq.h>
#ifdef CONFIG_SPI_DRIVER
#  include <nuttx/mutex.h>
#  include <nuttx/spi/spi.h>
#  include <nuttx/spi/spi_transfer.h>
#else
#  include <nuttx/i2c/i2c_master.h>
#endif
#include <errno.h>
#include <stdio.h>
#include <string.h>

#ifdef CONFIG_SMP
#  error "The IMU fixture uses a single-core critical section"
#endif
#if defined(CONFIG_SPI_DRIVER) == defined(CONFIG_I2C_DRIVER)
#  error "Select exactly one fixture bus"
#endif

#ifdef CONFIG_SPI_DRIVER

static mutex_t spi_mutex = NXMUTEX_INITIALIZER;
static bool spi_locked;
static bool spi_selected;
static bool spi_fault;
static size_t spi_transactions;

static int spi_lock(struct spi_dev_s *dev, bool lock)
{
  (void)dev;
  if (lock)
    {
      int ret = nxmutex_lock(&spi_mutex);
      if (ret == 0)
        {
          spi_locked = true;
        }
      return ret;
    }
  spi_locked = false;
  return nxmutex_unlock(&spi_mutex);
}

static void spi_select(struct spi_dev_s *dev, uint32_t id, bool selected)
{
  (void)dev;
  spi_fault |= id != SPIDEV_USER(0) || !spi_locked;
  spi_selected = selected;
}

static uint32_t spi_frequency(struct spi_dev_s *dev, uint32_t frequency)
{
  (void)dev;
  spi_fault |= frequency != 4000000;
  return frequency;
}

static void spi_mode(struct spi_dev_s *dev, enum spi_mode_e mode)
{
  (void)dev;
  spi_fault |= mode != SPIDEV_MODE3;
}

static void spi_bits(struct spi_dev_s *dev, int bits)
{
  (void)dev;
  spi_fault |= bits != 8;
}

static void spi_exchange(struct spi_dev_s *dev, const void *tx, void *rx,
                         size_t length)
{
  (void)dev;
  const uint8_t *bytes = tx;
  uint8_t *result = rx;
  irqstate_t flags = enter_critical_section();
  int ret = -EINVAL;
  if (spi_locked && spi_selected && bytes && result && length > 1)
    {
      memset(result, 0, length);
      if (bytes[0] & 0x80)
        {
          /* Each mock sensor declares its wire-format read prefix. */
          if (length > sensor_read_prefix &&
              (sensor_read_prefix == 1 || bytes[1] == 0))
            {
              ret = sensor_read(bytes[0] & 0x7f, result + sensor_read_prefix,
                                length - sensor_read_prefix);
            }
        }
      else
        {
          ret = sensor_write(bytes[0], bytes + 1, length - 1);
        }
    }
  if (ret < 0)
    {
      spi_fault = true;
      if (result)
        {
          memset(result, 0xff, length);
        }
    }
  else
    {
      spi_transactions++;
    }
  leave_critical_section(flags);
}

static const struct spi_ops_s spi_ops =
{
  .lock = spi_lock,
  .select = spi_select,
  .setfrequency = spi_frequency,
  .setmode = spi_mode,
  .setbits = spi_bits,
  .exchange = spi_exchange,
};
static struct spi_dev_s bus = { .ops = &spi_ops };

static int install_bus(void)
{
  int ret = spi_register(&bus, 2);
  if (ret >= 0)
    {
      printf("IMU_FIXTURE sensor=%s bus=spi path=/dev/spi2\n", sensor_name);
    }
  return ret;
}

static bool bus_ready(void)
{
  return spi_transactions > 0 && !spi_fault;
}

static bool bus_idle(void)
{
  return !spi_locked && !spi_selected && !spi_fault;
}

#else

static bool bus_open;

static int bus_setup(struct i2c_master_s *dev)
{
  (void)dev;
  irqstate_t flags = enter_critical_section();
  bus_open = true;
  leave_critical_section(flags);
  return 0;
}

static int bus_shutdown(struct i2c_master_s *dev)
{
  (void)dev;
  irqstate_t flags = enter_critical_section();
  bus_open = false;
  leave_critical_section(flags);
  return 0;
}

static int transfer(struct i2c_master_s *dev, struct i2c_msg_s *msgs,
                    int count)
{
  (void)dev;
  if (count != 1 && count != 2)
    {
      return -EINVAL;
    }

  for (int i = 0; i < count; i++)
    {
      if (msgs[i].addr != sensor_address || msgs[i].frequency != I2C_SPEED_FAST ||
          msgs[i].buffer == NULL || msgs[i].length <= 0 ||
          msgs[i].length > 64)
        {
          return -EINVAL;
        }
    }

  irqstate_t flags = enter_critical_section();
  int ret = -EINVAL;
  if (bus_open && count == 1 && msgs[0].flags == 0 && msgs[0].length > 1)
    {
      ret = sensor_write(msgs[0].buffer[0], msgs[0].buffer + 1,
                            msgs[0].length - 1);
    }
  else if (bus_open && count == 2 && msgs[0].flags == I2C_M_NOSTOP &&
           msgs[0].length == 1 && msgs[1].flags == I2C_M_READ)
    {
      ret = sensor_read(msgs[0].buffer[0], msgs[1].buffer, msgs[1].length);
    }

  leave_critical_section(flags);
  return ret;
}

static const struct i2c_ops_s bus_ops =
{
  .transfer = transfer,
  .setup = bus_setup,
  .shutdown = bus_shutdown,
};

static struct i2c_master_s bus =
{
  .ops = &bus_ops,
};

static int install_bus(void)
{
  int ret = i2c_register(&bus, 0);
  if (ret >= 0)
    {
      printf("IMU_FIXTURE sensor=%s bus=i2c path=/dev/i2c0\n", sensor_name);
    }
  return ret;
}

static bool bus_ready(void)
{
  return bus_open;
}

static bool bus_idle(void)
{
  return !bus_open;
}

#endif

int imu_fixture_install(void)
{
  int ret = install_bus();
  return ret < 0 ? ret : sensor_install();
}

bool imu_fixture_ready(void)
{
  irqstate_t flags = enter_critical_section();
  bool ready = bus_ready() && sensor_ready();
  leave_critical_section(flags);
  return ready;
}

int imu_fixture_force_irq(bool high)
{
  irqstate_t flags = enter_critical_section();
  int ret = bus_ready() ? sensor_force_irq(high) : -EINVAL;
  leave_critical_section(flags);
  return ret;
}

static int push(const int16_t (*samples)[6], size_t count, bool full)
{
  irqstate_t flags = enter_critical_section();
  int ret = bus_ready() ? sensor_push(samples, count, full) : -EINVAL;
  leave_critical_section(flags);
  return ret;
}

int imu_fixture_push(bool full)
{
  int16_t samples[FRAMES][6];
  if (full)
    {
      return push(NULL, 0, true);
    }
  for (int i = 0; i < FRAMES; i++)
    {
      fixture_axes(i, samples[i]);
    }
  return push(samples, FRAMES, false);
}

int imu_fixture_push_samples(const int16_t (*samples)[6], size_t count)
{
  if (samples == NULL || count == 0 || count > FRAMES)
    {
      return -EINVAL;
    }
  return push(samples, count, false);
}

bool imu_fixture_idle(void)
{
  irqstate_t flags = enter_critical_section();
  bool idle = bus_idle() && sensor_idle();
  leave_critical_section(flags);
  return idle;
}
