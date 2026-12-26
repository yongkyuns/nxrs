/* SPDX-License-Identifier: Apache-2.0 */
#ifndef CORES3_I2C_H
#define CORES3_I2C_H
#include <nuttx/i2c/i2c_master.h>

static inline int cores3_set_bits(struct i2c_master_s *bus, uint8_t address, uint8_t reg,
                    uint8_t mask, uint8_t bits)
{
  struct i2c_config_s config =
    {
      .frequency = I2C_SPEED_STANDARD,
      .address = address,
      .addrlen = 7,
    };
  uint8_t data[2] = {reg};
  int ret = i2c_writeread(bus, &config, &reg, 1, &data[1], 1);

  if (ret < 0)
    {
      return ret;
    }

  data[1] = (data[1] & ~mask) | bits;
  return i2c_write(bus, &config, data, sizeof(data));
}

#endif
