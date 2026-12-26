/* MAX30208 I2C model: one signed conversion becomes ready 15 ms after start. */
#include <nuttx/config.h>
#include <nuttx/i2c/i2c_master.h>
#include <nuttx/mutex.h>
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <string.h>
#include <time.h>

static mutex_t g_lock = NXMUTEX_INITIALIZER;
static uint8_t g_regs[256];
static int16_t g_raw;
static bool g_ready;
static uint64_t g_start_us;
static uint64_t g_complete_us;
static unsigned g_transfers;

static uint64_t now_us(void)
{
  struct timespec now;
  clock_gettime(CLOCK_MONOTONIC, &now);
  return (uint64_t)now.tv_sec * 1000000 + now.tv_nsec / 1000;
}

static void complete(void)
{
  if ((g_regs[0x14] & 1) != 0 && now_us() >= g_complete_us)
    {
      g_regs[0x14] &= ~1;
      g_regs[7] = g_ready ? 1 : 0;
    }
}

void temperature_fixture_reset(int16_t raw, bool ready)
{
  nxmutex_lock(&g_lock);
  memset(g_regs, 0, sizeof(g_regs));
  g_regs[0xff] = 0x30;
  g_raw = raw;
  g_ready = ready;
  g_start_us = 0;
  g_complete_us = 0;
  g_transfers = 0;
  nxmutex_unlock(&g_lock);
}

unsigned temperature_fixture_transfers(void)
{
  nxmutex_lock(&g_lock);
  unsigned count = g_transfers;
  nxmutex_unlock(&g_lock);
  return count;
}

void temperature_fixture_times(uint64_t times[2])
{
  nxmutex_lock(&g_lock);
  times[0] = g_start_us;
  times[1] = g_complete_us;
  nxmutex_unlock(&g_lock);
}

bool temperature_fixture_idle(void)
{
  nxmutex_lock(&g_lock);
  complete();
  bool idle = (g_regs[0x14] & 1) == 0 && g_regs[1] == 0 && g_regs[7] == 0;
  nxmutex_unlock(&g_lock);
  return idle;
}

static int transfer(struct i2c_master_s *dev, struct i2c_msg_s *msgs, int count)
{
  if (count < 1 || msgs[0].addr != 0x50 || msgs[0].length < 1)
    {
      return -ENXIO;
    }
  nxmutex_lock(&g_lock);
  g_transfers++;
  complete();
  uint8_t reg = msgs[0].buffer[0];
  int ret = 0;
  if (count == 1 && msgs[0].length == 2)
    {
      uint8_t value = msgs[0].buffer[1];
      if (reg == 0x0a && (value & 0x10) != 0)
        {
          g_regs[7] = 0;
          value &= ~0x10;
        }
      if (reg == 0x14 && value == 0xc1)
        {
          g_start_us = now_us();
          g_complete_us = g_start_us + 15000;
        }
      g_regs[reg] = value;
    }
  else if (count == 2 && msgs[0].length == 1 && msgs[1].addr == 0x50 &&
           (msgs[1].flags & I2C_M_READ) != 0)
    {
      if (reg == 8 && msgs[1].length == 2 && g_regs[7] == 1)
        {
          msgs[1].buffer[0] = (uint16_t)g_raw >> 8;
          msgs[1].buffer[1] = (uint8_t)g_raw;
          g_regs[7] = 0;
        }
      else if ((unsigned)reg + msgs[1].length <= sizeof(g_regs))
        {
          memcpy(msgs[1].buffer, &g_regs[reg], msgs[1].length);
        }
      else
        {
          ret = -EINVAL;
        }
    }
  else
    {
      ret = -EINVAL;
    }
  nxmutex_unlock(&g_lock);
  return ret;
}

static const struct i2c_ops_s g_ops = { .transfer = transfer };
static struct i2c_master_s g_i2c = { .ops = &g_ops };

int temperature_fixture_register(int bus)
{
  temperature_fixture_reset(7250, true);
  return i2c_register(&g_i2c, bus);
}

int nsh_main(int argc, char *argv[]);
int temperature_sim_init(int argc, char *argv[])
{
  int ret = temperature_fixture_register(1);
  return ret < 0 ? ret : nsh_main(argc, argv);
}
