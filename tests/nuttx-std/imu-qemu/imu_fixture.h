/* Test-only boundary between the shared NuttX bus and a sensor model. */
#ifndef IMU_FIXTURE_H
#define IMU_FIXTURE_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define FRAMES 6
extern const char sensor_name[];
extern const uint8_t sensor_address;
extern const size_t sensor_read_prefix;

int sensor_install(void);
bool sensor_ready(void);
int sensor_force_irq(bool high);
int sensor_push(const int16_t (*samples)[6], size_t count, bool full);
bool sensor_idle(void);
int sensor_read(uint8_t reg, uint8_t *data, size_t len);
int sensor_write(uint8_t reg, const uint8_t *data, size_t len);
int imu_fixture_push_samples(const int16_t (*samples)[6], size_t count);

/* The common signed sample pattern is encoded in each chip's wire format. */
static inline void fixture_axes(int i, int16_t axes[6])
{
  axes[0] = 1024 + 128 * i;
  axes[1] = -2048 - 128 * i;
  axes[2] = 512 + 64 * i;
  axes[3] = -4096 - 256 * i;
  axes[4] = 2048 + 256 * i;
  axes[5] = 8192 - 512 * i;
}

#endif
