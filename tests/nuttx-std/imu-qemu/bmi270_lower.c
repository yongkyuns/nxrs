/* Test-only BMI270 register/FIFO model behind the NuttX bus and GPIO drivers. */

#include <nuttx/config.h>
#include <nuttx/ioexpander/gpio.h>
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
#  error "The BMI270 fixture uses a single-core critical section"
#endif
#if defined(CONFIG_SPI_DRIVER) == defined(CONFIG_I2C_DRIVER)
#  error "Select exactly one fixture bus"
#endif

#define CHIP_ID         0x00
#define STATUS          0x03
#define SENSOR_TIME     0x18
#define INT_STATUS      0x1d
#define INTERNAL_STATUS 0x21
#define FIFO_LENGTH     0x24
#define FIFO_DATA       0x26
#define ACC_CONF        0x40
#define FIFO_WATERMARK  0x46
#define FIFO_CONFIG     0x49
#define INT1_CONFIG     0x53
#define INT_LATCH       0x55
#define INT_MAP         0x58
#define INIT_CTRL       0x59
#define INIT_ADDR       0x5b
#define INIT_DATA       0x5e
#define POWER_CONF      0x7c
#define POWER_CTRL      0x7d
#define COMMAND         0x7e

#define UPLOAD_BYTES 8192
#define FRAME_BYTES  12
#define FRAMES       6
#define SAMPLE_TICKS 256 /* 25.6 kHz sensor clock at 100 Hz ODR. */

static uint8_t registers[128];
static uint8_t fifo[FRAMES * FRAME_BYTES];
static size_t uploaded;
static size_t fifo_offset;
static size_t fifo_count;
static uint32_t sensor_ticks;
static bool uploading;
static bool overflow;
static bool irq_enabled;
static pin_interrupt_t irq_handler;

static void reset_sensor(void)
{
  memset(registers, 0, sizeof(registers));
  registers[CHIP_ID] = 0x24;
  registers[POWER_CONF] = 1;
  uploaded = 0;
  uploading = false;
  fifo_offset = 0;
  fifo_count = 0;
  sensor_ticks = 0;
  overflow = false;
}

static bool int1_high(void)
{
  return (registers[INT1_CONFIG] & 8) != 0 &&
         (((registers[INT_MAP] & 1) != 0 && overflow) ||
          ((registers[INT_MAP] & 2) != 0 && registers[FIFO_WATERMARK] != 0 &&
           fifo_count >= registers[FIFO_WATERMARK]));
}

static bool config_range(uint8_t reg, size_t len)
{
  return (reg >= ACC_CONF && reg <= FIFO_CONFIG &&
          len <= (size_t)(FIFO_CONFIG + 1 - reg)) ||
         (len == 1 && (reg == INT1_CONFIG || reg == INT_LATCH ||
                       reg == INT_MAP || reg == POWER_CONF ||
                       reg == POWER_CTRL));
}

static int write_registers(uint8_t reg, const uint8_t *data, size_t len)
{
  if (reg == COMMAND && len == 1 && data[0] == 0xb6)
    {
      reset_sensor();
    }
  else if (reg == COMMAND && len == 1 && data[0] == 0xb0)
    {
      fifo_count = 0;
      fifo_offset = 0;
      overflow = false;
    }
  else if (reg == INIT_CTRL && len == 1 && data[0] == 0 && !uploading &&
           registers[INTERNAL_STATUS] == 0)
    {
      uploading = true;
    }
  else if (reg == INIT_ADDR && len == 2 && uploading)
    {
      memcpy(registers + reg, data, len);
    }
  else if (reg == INIT_DATA && uploading)
    {
      /* INIT_ADDR addresses 16-bit words. Verify contiguous, even chunks. */
      size_t offset = 2 * ((registers[INIT_ADDR] & 15) |
                           (registers[INIT_ADDR + 1] << 4));
      if (offset != uploaded || (len & 1) || len > UPLOAD_BYTES - uploaded)
        {
          return -EINVAL;
        }

      uploaded += len;
    }
  else if (reg == INIT_CTRL && len == 1 && data[0] == 1 && uploading &&
           uploaded == UPLOAD_BYTES)
    {
      uploading = false;
      registers[INIT_CTRL] = 1;
      registers[INTERNAL_STATUS] = 1;
    }
  else if (config_range(reg, len))
    {
      memcpy(registers + reg, data, len);
    }
  else
    {
      return -EINVAL;
    }

  return 0;
}

static int read_registers(uint8_t reg, uint8_t *data, size_t len)
{
  if (reg == STATUS && len == 1)
    {
      *data = (registers[POWER_CTRL] & 6) == 6 ? 0xc0 : 0;
    }
  else if (reg == SENSOR_TIME && (len == 3 || len == 14))
    {
      data[0] = sensor_ticks & 255;
      data[1] = (sensor_ticks >> 8) & 255;
      data[2] = (sensor_ticks >> 16) & 255;
      if (len == 14)
        {
          memset(data + 3, 0, len - 3);
          data[INT_STATUS - SENSOR_TIME] = overflow ? 1 : int1_high() ? 2 : 0;
          data[FIFO_LENGTH - SENSOR_TIME] = fifo_count & 255;
          data[FIFO_LENGTH + 1 - SENSOR_TIME] = fifo_count >> 8;
        }
    }
  else if (reg == FIFO_DATA && len <= fifo_count && len % FRAME_BYTES == 0)
    {
      memcpy(data, fifo + fifo_offset, len);
      fifo_offset += len;
      fifo_count -= len;
    }
  else if (config_range(reg, len) ||
           (len == 1 && (reg == CHIP_ID || reg == INIT_CTRL ||
                         reg == INTERNAL_STATUS)))
    {
      memcpy(data, registers + reg, len);
    }
  else
    {
      return -EINVAL;
    }

  return 0;
}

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
          /* The BMI270 adds one dummy byte after the read address. */
          if (length > 2 && bytes[1] == 0)
            {
              ret = read_registers(bytes[0] & 0x7f, result + 2, length - 2);
            }
        }
      else
        {
          ret = write_registers(bytes[0], bytes + 1, length - 1);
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
      puts("IMU_FIXTURE bus=spi path=/dev/spi2");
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
      if (msgs[i].addr != 0x68 || msgs[i].frequency != I2C_SPEED_FAST ||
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
      ret = write_registers(msgs[0].buffer[0], msgs[0].buffer + 1,
                            msgs[0].length - 1);
    }
  else if (bus_open && count == 2 && msgs[0].flags == I2C_M_NOSTOP &&
           msgs[0].length == 1 && msgs[1].flags == I2C_M_READ)
    {
      ret = read_registers(msgs[0].buffer[0], msgs[1].buffer, msgs[1].length);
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
      puts("IMU_FIXTURE bus=i2c path=/dev/i2c0");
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

static int gpio_read(struct gpio_dev_s *dev, bool *high)
{
  (void)dev;
  irqstate_t flags = enter_critical_section();
  *high = int1_high();
  leave_critical_section(flags);
  return 0;
}

static int gpio_attach(struct gpio_dev_s *dev, pin_interrupt_t callback)
{
  (void)dev;
  irqstate_t flags = enter_critical_section();
  irq_handler = callback;
  leave_critical_section(flags);
  return 0;
}

static int gpio_enable(struct gpio_dev_s *dev, bool enable)
{
  (void)dev;
  irqstate_t flags = enter_critical_section();
  irq_enabled = enable;
  leave_critical_section(flags);
  return 0;
}

static const struct gpio_operations_s irq_ops =
{
  .go_read = gpio_read,
  .go_attach = gpio_attach,
  .go_enable = gpio_enable,
};

static struct gpio_dev_s int1 =
{
  .gp_pintype = GPIO_INTERRUPT_RISING_PIN,
  .gp_ops = &irq_ops,
};

int bmi270_fixture_install(void)
{
  reset_sensor();
  int ret = install_bus();
  return ret < 0 ? ret : gpio_pin_register_byname(&int1, "gpio-sim-imu");
}

bool bmi270_fixture_irq_waiting(void)
{
  irqstate_t flags = enter_critical_section();
  /* Observe the upper half's waiter without retaining the pollfd. */
  bool waiting = int1.fds[0] != NULL;
  leave_critical_section(flags);
  return waiting;
}

int bmi270_fixture_push(bool full)
{
  irqstate_t flags = enter_critical_section();
  if (!bus_ready() || !irq_enabled || irq_handler == NULL || int1.fds[0] == NULL ||
      fifo_count != 0 ||
      overflow || registers[INTERNAL_STATUS] != 1 ||
      registers[POWER_CTRL] != 6 || registers[FIFO_CONFIG] != 0xc0 ||
      registers[INT_MAP] != 0x0b || registers[INT1_CONFIG] != 0x0a ||
      registers[FIFO_WATERMARK] != FRAME_BYTES)
    {
      leave_critical_section(flags);
      return -EINVAL;
    }

  fifo_offset = 0;
  overflow = full;
  if (!full)
    {
      for (int i = 0; i < FRAMES; i++)
        {
          const int16_t axes[] =
          {
            1024 + 128 * i, -2048 - 128 * i, 512 + 64 * i,
            -4096 - 256 * i, 2048 + 256 * i, 8192 - 512 * i,
          };
          for (size_t axis = 0; axis < sizeof(axes) / sizeof(axes[0]); axis++)
            {
              uint16_t raw = (uint16_t)axes[axis];
              fifo[i * FRAME_BYTES + 2 * axis] = raw & 255;
              fifo[i * FRAME_BYTES + 2 * axis + 1] = raw >> 8;
            }
        }

      fifo_count = sizeof(fifo);
      sensor_ticks += FRAMES * SAMPLE_TICKS;
    }

  /* Same callback the NuttX upper half installs on a physical pin. */
  irq_handler(&int1, 0);
  leave_critical_section(flags);
  return 0;
}

bool bmi270_fixture_idle(void)
{
  irqstate_t flags = enter_critical_section();
  bool idle = bus_idle() && !irq_enabled && fifo_count == 0 &&
              int1.fds[0] == NULL && int1.register_count == 0 &&
              registers[POWER_CTRL] == 0 && registers[INT_MAP] == 0 &&
              (registers[INT1_CONFIG] & 8) == 0;
  leave_critical_section(flags);
  return idle;
}
