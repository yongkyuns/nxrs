/* Exercise the patched MMCSD CRC and checked SPI transfer helpers. */
#include <assert.h>
#include <errno.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define FAR
#define OK 0
#define CONFIG_SPI_EXCHANGE_CHECKED 1
#define IS_SD(type) ((type) != 0)

struct spi_dev_s;
struct spi_ops_s
{
  int (*exchange_checked)(struct spi_dev_s *, const void *, void *, size_t);
};
struct spi_dev_s
{
  struct spi_ops_s *ops;
  uint16_t wire_crc;
  unsigned received;
  unsigned checked, sent, received_blocks;
  int error;
};
struct mmcsd_slot_s
{
  struct spi_dev_s *spi;
  uint8_t type;
};

static uint8_t SPI_SEND(struct spi_dev_s *spi, int byte)
{
  assert(byte == 0xff && spi->received < 2);
  return spi->received++ == 0 ? spi->wire_crc >> 8 : spi->wire_crc & 0xff;
}

static int checked(struct spi_dev_s *spi, const void *tx, void *rx,
                   size_t bytes)
{
  assert((tx != NULL) != (rx != NULL) && bytes == 9);
  spi->checked++;
  return spi->error;
}

#define SPI_SNDBLOCK(spi, tx, bytes) ((void)(tx), (void)(bytes), (spi)->sent++)
#define SPI_RECVBLOCK(spi, rx, bytes) ((void)(rx), (void)(bytes), (spi)->received_blocks++)

/* Native SDIO attach expects status, not the allocated CPU IRQ number. */
struct sdio_dev_s { int unused; };
struct esp32s3_dev_s { struct sdio_dev_s dev; int slot; };
#define ESP32S3_PERIPH_SDIO_HOST 30
#define ESP_IRQ_TRIGGER_LEVEL 0
#define ESP32S3_IRQ_SDIO_HOST 38
#define ESP32S3_SDMMC_INTMASK 1
#define ESP32S3_SDMMC_RINTSTS 2
#define ESP32S3_SDMMC_CTRL 3
#define SDMMC_INT_ALL(slot) (0xffffffffu - (unsigned)(slot))
#define SDMMC_CTRL_INTENABLE 1
#define SDCARD_INT_CDET 1
static int irq_result, irq_enabled;
static int esp32s3_interrupt(int irq, void *context, void *arg)
{
  (void)irq; (void)context; (void)arg;
  return 0;
}
static int esp_setup_irq(int source, int priority, int type,
                         int (*handler)(int, void *, void *), void *arg)
{
  assert(source == 30 && priority == 1 && type == 0 && handler && arg);
  return irq_result;
}
static void esp32s3_putreg(uint32_t value, uint32_t reg)
{
  (void)value; (void)reg;
}
static uint32_t esp32s3_getreg(uint32_t reg)
{
  (void)reg;
  return 0;
}
static void up_enable_irq(int irq) { assert(irq == 38); irq_enabled++; }

#include "mmcsd-integrity-functions.h"

int main(void)
{
  const uint8_t cmd0[5] = {0x40, 0, 0, 0, 0};
  const uint8_t cmd8[5] = {0x48, 0, 0, 1, 0xaa};
  const uint8_t acmd41[5] = {0x69, 0x40, 0, 0, 0};
  uint8_t data[] = "123456789";
  struct spi_ops_s ops = { checked };
  struct spi_dev_s spi = {.ops = &ops, .wire_crc = 0x31c3};
  struct mmcsd_slot_s slot = {.spi = &spi, .type = 1};

  assert(mmcsd_cmdcrc(cmd0) == 0x95);
  assert(mmcsd_cmdcrc(cmd8) == 0x87);
  assert(mmcsd_cmdcrc(acmd41) == 0x77);
  assert(mmcsd_readcrc(&slot, data, 9) == OK);
  spi.received = 0;
  data[0] ^= 1;
  assert(mmcsd_readcrc(&slot, data, 9) == -EILSEQ);

  spi.error = -ETIMEDOUT;
  assert(mmcsd_exchangeblock(&spi, NULL, data, 9) == -ETIMEDOUT);
  assert(mmcsd_exchangeblock(&spi, data, NULL, 9) == -ETIMEDOUT);
  assert(spi.checked == 2 && spi.sent == 0 && spi.received_blocks == 0);
  ops.exchange_checked = NULL;
  assert(mmcsd_exchangeblock(&spi, NULL, data, 9) == OK);
  assert(mmcsd_exchangeblock(&spi, data, NULL, 9) == OK);
  assert(spi.sent == 1 && spi.received_blocks == 1);

  struct esp32s3_dev_s sdio = {.slot = 1};
  irq_result = 8;
  assert(esp32s3_attach(&sdio.dev) == OK && irq_enabled == 1);
  irq_result = -EAGAIN;
  assert(esp32s3_attach(&sdio.dev) == -EAGAIN && irq_enabled == 1);
  return 0;
}
