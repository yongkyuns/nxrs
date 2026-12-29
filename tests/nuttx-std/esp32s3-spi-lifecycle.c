/* Exercise the actual patched controller lifecycle with injected lock errors. */
#include <assert.h>
#include <errno.h>
#include <stddef.h>
#include <stdint.h>
#include <time.h>

#define CONFIG_ESP32S3_SPI2 1
#define ESP32S3_SPI2 2
#define OK 0
#define DEBUGASSERT assert

struct spi_dev_s { int unused; };
struct spi_config { int id; };
struct esp32s3_spi_priv_s
{
  int lock;
  unsigned int refs;
  const struct spi_config *config;
  uint32_t actual;
  uint32_t nbits;
};
static struct esp32s3_spi_priv_s esp32s3_spi2_priv;
static int lock_error;
static int initialized;

static int nxmutex_lock(int *lock)
{
  if (lock_error)
    {
      return lock_error;
    }
  assert(!*lock);
  *lock = 1;
  return OK;
}

static void nxmutex_unlock(int *lock)
{
  assert(*lock);
  *lock = 0;
}

static int esp32s3_spi_init(struct spi_dev_s *dev)
{
  assert(dev && esp32s3_spi2_priv.lock && !initialized);
  initialized = 1;
  return OK;
}

static void esp32s3_spi_deinit(struct spi_dev_s *dev)
{
  assert(dev && esp32s3_spi2_priv.lock && initialized);
  initialized = 0;
}

#include "esp32s3-spi-lifecycle-functions.h"

#define SPI_CMD_REG(id) (id)
#define MSEC2TICK(ms) (ms)
#define CONFIG_ESP32S3_SPI_DMA 1
#define CONFIG_ESP32S3_SPI_DMATHRESHOLD 64
static uint32_t command;
static clock_t ticks, command_clear_at;
static unsigned int reads;
static int pio_result, dma_result;
static clock_t clock_systime_ticks(void) { return ticks++; }
static uint32_t getreg32(uintptr_t reg)
{
  (void)reg;
  ++reads;
  if (command_clear_at && ticks >= command_clear_at)
    {
      command = 0;
    }
  return command;
}
static int esp32s3_spi_poll_exchange(struct esp32s3_spi_priv_s *priv,
                                     const void *tx, void *rx, size_t count)
{ (void)priv; (void)tx; (void)rx; (void)count; return pio_result; }
static int esp32s3_spi_dma_exchange(struct esp32s3_spi_priv_s *priv,
                                    const void *tx, void *rx, uint32_t count)
{ (void)priv; (void)tx; (void)rx; (void)count; return dma_result; }
#include "esp32s3-spi-checked-functions.h"

int main(void)
{
  lock_error = -EINTR;
  assert(!esp32s3_spibus_initialize(ESP32S3_SPI2));
  assert(!initialized && esp32s3_spi2_priv.refs == 0);
  lock_error = 0;
  struct spi_dev_s *dev = esp32s3_spibus_initialize(ESP32S3_SPI2);
  assert(dev && initialized && esp32s3_spi2_priv.refs == 1);
  lock_error = -EINTR;
  assert(!esp32s3_spibus_initialize(ESP32S3_SPI2));
  assert(esp32s3_spibus_uninitialize(dev) == -EINTR);
  assert(initialized && esp32s3_spi2_priv.refs == 1);
  lock_error = 0;
  assert(esp32s3_spibus_uninitialize(dev) == OK);
  assert(!initialized && esp32s3_spi2_priv.refs == 0);
  assert(esp32s3_spibus_initialize(ESP32S3_SPI2) == dev);
  assert(esp32s3_spibus_uninitialize(dev) == OK);

  const struct spi_config config = { .id = 2 };
  esp32s3_spi2_priv.config = &config;
  esp32s3_spi2_priv.actual = 1000000;
  esp32s3_spi2_priv.nbits = 8;
  assert(esp32s3_spi_wait_command(&esp32s3_spi2_priv, 1, 0) == OK);
  assert(reads == 1 && ticks == 0);
  command = 1;
  assert(esp32s3_spi_wait_command(&esp32s3_spi2_priv, 1, 64) == -ETIMEDOUT);
  assert(ticks > 0 && ticks <= 55);
  ticks = 0;
  command_clear_at = 52;
  assert(esp32s3_spi_wait_command(&esp32s3_spi2_priv, 1, 64) == OK);
  command_clear_at = 0;
  command = 0;
  assert(esp32s3_spi_wait_command(&esp32s3_spi2_priv, 1, 0) == OK);
  pio_result = -EIO;
  dma_result = -ETIMEDOUT;
  assert(esp32s3_spi_exchange_checked(dev, NULL, NULL, 1) == -EIO);
  assert(esp32s3_spi_exchange_checked(dev, NULL, NULL, 65) == -ETIMEDOUT);
  pio_result = dma_result = 0;
  assert(esp32s3_spi_exchange_checked(dev, NULL, NULL, 1) == OK);
  assert(esp32s3_spi_exchange_checked(dev, NULL, NULL, 65) == OK);
  return 0;
}
