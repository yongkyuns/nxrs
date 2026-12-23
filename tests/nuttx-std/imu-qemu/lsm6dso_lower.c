/* Test-only LSM6DSO register and tagged FIFO model. */

#include "imu_fixture.h"
#include <errno.h>
#include <string.h>

#define WHO_AM_I     0x0f
#define CTRL1_XL     0x10
#define CTRL2_G      0x11
#define CTRL3_C      0x12
#define FIFO_CTRL1   0x07
#define FIFO_CTRL2   0x08
#define FIFO_CTRL3   0x09
#define FIFO_CTRL4   0x0a
#define INT1_CTRL    0x0d
#define FIFO_STATUS1 0x3a
#define FIFO_DATA    0x78
#define WORD_BYTES   7

const char sensor_name[] = "lsm6dso";
const uint8_t sensor_address = 0x6a;
const size_t sensor_read_prefix = 1;

static uint8_t registers[128];
static uint8_t fifo[FRAMES * 2 * WORD_BYTES];
static size_t fifo_offset;
static size_t fifo_words;
static bool overflow;

static void clear_fifo(void)
{
  fifo_offset = 0;
  fifo_words = 0;
  overflow = false;
}

static void reset_sensor(void)
{
  memset(registers, 0, sizeof(registers));
  registers[WHO_AM_I] = 0x6c;
  clear_fifo();
}

static bool config_register(uint8_t reg)
{
  return (reg >= FIFO_CTRL1 && reg <= FIFO_CTRL4) || reg == INT1_CTRL ||
         (reg >= CTRL1_XL && reg <= CTRL3_C);
}

int sensor_install(void)
{
  reset_sensor();
  return 0;
}

int sensor_write(uint8_t reg, const uint8_t *data, size_t len)
{
  if (len != 1 || !config_register(reg))
    {
      return -EINVAL;
    }
  if (reg == CTRL3_C && data[0] == 1)
    {
      reset_sensor(); /* SW_RESET self-clears. */
    }
  else
    {
      registers[reg] = data[0];
      if (reg == FIFO_CTRL4 && (data[0] & 7) == 0)
        {
          clear_fifo();
        }
    }
  return 0;
}

int sensor_read(uint8_t reg, uint8_t *data, size_t len)
{
  if (reg == FIFO_STATUS1 && len == 2)
    {
      data[0] = fifo_words & 255;
      data[1] = (fifo_words >> 8) | (overflow ? 0x40 : 0) |
                (fifo_words >= registers[FIFO_CTRL1] ? 0x80 : 0);
    }
  else if (reg == FIFO_DATA && len == WORD_BYTES && fifo_words > 0)
    {
      memcpy(data, fifo + fifo_offset, len);
      fifo_offset += len;
      fifo_words--;
    }
  else if (len == 1 && (reg == WHO_AM_I || config_register(reg)))
    {
      *data = registers[reg];
    }
  else
    {
      return -EINVAL;
    }
  return 0;
}

bool sensor_ready(void)
{
  /* Periodic acquisition needs no GPIO registration or notification. */
  return true;
}

static void encode_word(uint8_t *word, uint8_t sensor, uint8_t slot,
                        const int16_t axes[3])
{
  uint8_t tag = (sensor << 3) | ((slot & 3) << 1);
  word[0] = tag | __builtin_parity(tag);
  for (int i = 0; i < 3; i++)
    {
      uint16_t raw = (uint16_t)axes[i];
      word[1 + i * 2] = raw & 255;
      word[2 + i * 2] = raw >> 8;
    }
}

int sensor_force_irq(bool high)
{
  /* This fixture uses periodic FIFO readiness, without an IRQ. */
  (void)high;
  return 0;
}

int sensor_push(const int16_t (*samples)[6], size_t count, bool full)
{
  /* Verify 104 Hz, +/-4 g, +/-2000 dps and continuous tagged FIFO. */
  if (fifo_words != 0 || overflow || registers[CTRL3_C] != 0x44 ||
      registers[CTRL1_XL] != 0x48 || registers[CTRL2_G] != 0x4c ||
      registers[FIFO_CTRL1] != 4 || registers[FIFO_CTRL2] != 0 ||
      registers[FIFO_CTRL3] != 0x44 || registers[FIFO_CTRL4] != 6 ||
      registers[INT1_CTRL] != 0x38)
    {
      return -EINVAL;
    }

  fifo_offset = 0;
  overflow = full;
  if (!full)
    {
      for (size_t i = 0; i < count; i++)
        {
          encode_word(fifo + i * 2 * WORD_BYTES, 1, i, samples[i]);
          encode_word(fifo + (i * 2 + 1) * WORD_BYTES, 2, i, samples[i] + 3);
        }
      fifo_words = count * 2;
    }
  return 0;
}

bool sensor_idle(void)
{
  return fifo_words == 0 && !overflow && registers[CTRL1_XL] == 0 &&
         registers[CTRL2_G] == 0 && registers[FIFO_CTRL4] == 0 &&
         registers[INT1_CTRL] == 0;
}
