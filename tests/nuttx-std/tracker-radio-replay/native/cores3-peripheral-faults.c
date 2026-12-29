/* CoreS3 fixture: qualify native I2C recovery and the production touch worker.
 * The touch-only adapter delegates to the physical I2C0 controller. Other
 * devices keep their original physical bus and normal ownership.
 */
#include <errno.h>
#include <nuttx/i2c/i2c_master.h>
#include <nuttx/input/ft5x06.h>
#include <stdio.h>

static struct i2c_master_s *physical;
static unsigned int reads;
static bool checked;

int __real_ft5x06_register(struct i2c_master_s *bus,
                          const struct ft5x06_config_s *config, int minor);

static int verify_bus(void)
{
  struct i2c_config_s config =
    {
      .frequency = I2C_SPEED_STANDARD,
      .address = 0x34, /* CoreS3 AXP2101 PMIC */
      .addrlen = 7,
    };
  uint8_t reg = 0x03;
  uint8_t before = 0;
  uint8_t after = 0;
  int initial = i2c_writeread(physical, &config, &reg, 1, &before, 1);
  config.address = 0x7e; /* Unassigned on the CoreS3 board */
  int failure = i2c_read(physical, &config, &after, 1);
  config.address = 0x34;
  int recovered = i2c_writeread(physical, &config, &reg, 1, &after, 1);
  bool pass = initial >= 0 && failure < 0 && recovered >= 0 && before == after;
  printf("NXRS_NATIVE_I2C %s initial=%d nack=%d recovered=%d\n",
         pass ? "PASS" : "FAIL", initial, failure, recovered);
  return pass ? 0 : -EIO;
}

static int touch_transfer(struct i2c_master_s *bus,
                          struct i2c_msg_s *messages, int count)
{
  (void)bus;
  if (!checked)
    {
      checked = true;
      int result = verify_bus();
      if (result < 0)
        {
          return result;
        }
    }

  if (count == 2)
    {
      ++reads;
      /* One isolated error, then a four-poll outage while the other
       * peripherals continue acquisition. A normal read follows each.
       */
      if (reads == 4 || (reads >= 500 && reads <= 503))
        {
          if (reads != 501 && reads != 502)
            {
              printf("NXRS_TOUCH_INJECT read=%u\n", reads);
            }
          return -EIO;
        }
    }

  int ret = I2C_TRANSFER(physical, messages, count);
  if (count == 2 && (reads == 5 || reads == 504))
    {
      printf("NXRS_TOUCH_RECOVERY read=%u result=%d\n", reads, ret);
    }
  return ret;
}

static const struct i2c_ops_s touch_ops = { .transfer = touch_transfer };
static struct i2c_master_s touch_bus = { .ops = &touch_ops };

int __wrap_ft5x06_register(struct i2c_master_s *bus,
                          const struct ft5x06_config_s *config, int minor)
{
  physical = bus;
  return __real_ft5x06_register(&touch_bus, config, minor);
}
