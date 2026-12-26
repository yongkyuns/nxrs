/* SPDX-License-Identifier: MIT */
/* CoreS3 fixture: verify CPU1 bring-up and physical SPI2 MOSI loopback. */
#include <errno.h>
#include <nuttx/kmalloc.h>
#include <nuttx/spi/spi.h>
#include <sched.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "../../../nuttx/arch/xtensa/src/esp32s3/esp32s3_spi.h"
#include "../../../nuttx/arch/xtensa/src/esp32s3/hardware/esp32s3_gpio_sigmap.h"
#include "../../../nuttx/arch/xtensa/src/common/espressif/esp_gpio.h"

#define TEST_BYTES 6000
#define GUARD 0xa7

static int startup_result = -EIO;

void __real_board_late_initialize(void);
int __real_nxrs_wifi_test_credentials(uint8_t ssid[32], uint8_t password[63],
                                      uint32_t *ssid_length,
                                      uint32_t *password_length);
int esp_wireless_init(void);
int esp_wireless_deinit(void);

void __wrap_board_late_initialize(void)
{
  cpu_set_t previous;
  cpu_set_t core1;
  cpu_set_t actual;
  int ret = sched_getaffinity(0, sizeof(previous), &previous);
  if (ret < 0)
    {
      __real_board_late_initialize();
      return;
    }

  CPU_ZERO(&core1);
  CPU_SET(1, &core1);
  ret = sched_setaffinity(0, sizeof(core1), &core1);
  bool cpu1 = ret == 0 && sched_getcpu() == 1;

  /* The PSRAM profile does not select the legacy flash cache interrupt.
   * Explicitly exercise its first/last-user lifecycle on the pinned CPU.
   */

  int route_result = 0;
  if (cpu1)
    {
      for (unsigned i = 0; i < 4 && route_result == 0; i++)
        {
          route_result = esp_wireless_init();
          if (route_result == 0)
            {
              route_result = esp_wireless_deinit();
            }
        }
    }

  /* Test first/last registration before the board starts radio producers. */

  __real_board_late_initialize();

  if (route_result == 0 && cpu1 && sched_getcpu() == 1 &&
      sched_getaffinity(0, sizeof(actual), &actual) == 0 &&
      CPU_EQUAL(&actual, &core1))
    {
      startup_result = 0;
    }

  if (route_result < 0)
    {
      startup_result = route_result;
    }

  if (sched_setaffinity(0, sizeof(previous), &previous) < 0)
    {
      startup_result = -errno;
    }
}

/* Verify memory placement as well as contents. These are the ESP32-S3
 * SOC_DMA_* and SOC_EXTRAM_DATA_* ranges from the pinned SDK's soc.h.
 */
static bool internal_ram(const void *ptr)
{
  return (uintptr_t)ptr >= 0x3fc88000 && (uintptr_t)ptr < 0x3fd00000;
}

static bool external_ram(const void *ptr)
{
  return (uintptr_t)ptr >= 0x3c000000 && (uintptr_t)ptr < 0x3e000000;
}

static uint8_t pattern(size_t i)
{
  return (uint8_t)((i * 37) ^ (i >> 4) ^ 0x5b);
}

static int exchange(struct spi_dev_s *spi, uint8_t *tx, uint8_t *rx,
                    size_t length, unsigned offset, unsigned bits)
{
  uint8_t *source = tx ? tx + 4 + offset : NULL;
  uint8_t *destination = rx + 4 + offset;
  memset(rx, GUARD, TEST_BYTES + 12);
  if (tx)
    {
      for (size_t i = 0; i < length; i++)
        {
          source[i] = pattern(i);
        }
    }

  SPI_SETBITS(spi, bits);
  SPI_EXCHANGE(spi, source, destination, length / (bits / 8));
  for (size_t i = 0; i < length; i++)
    {
      if (destination[i] != (tx ? pattern(i) : 0))
        {
          printf("SPI DMA mismatch at %zu: %02x\n", i, destination[i]);
          return -EIO;
        }
    }

  for (size_t i = 0; i < 4 + offset; i++)
    {
      if (rx[i] != GUARD)
        {
          return -EOVERFLOW;
        }
    }

  for (size_t i = 4 + offset + length; i < TEST_BYTES + 12; i++)
    {
      if (rx[i] != GUARD)
        {
          return -EOVERFLOW;
        }
    }

  return 0;
}

static int spi_loopback(void)
{
  static const size_t sizes[] = {65, 67, 2556, 2561, 4091, 4092,
                                 4095, 4096, 5120, TEST_BYTES};
  uint8_t *external_tx = malloc(TEST_BYTES + 12);
  uint8_t *external_rx = malloc(TEST_BYTES + 12);
  uint8_t *internal_tx = kmm_malloc(TEST_BYTES + 12);
  uint8_t *internal_rx = kmm_malloc(TEST_BYTES + 12);
  struct spi_dev_s *spi = NULL;
  int result = -ENOMEM;
  unsigned count = 0;

  if (!external_ram(external_tx) || !external_ram(external_rx) ||
      !internal_ram(internal_tx) || !internal_ram(internal_rx))
    {
      goto out;
    }

  spi = esp32s3_spibus_initialize(2);
  if (spi == NULL)
    {
      result = -ENODEV;
      goto out;
    }

  result = SPI_LOCK(spi, true);
  if (result < 0)
    {
      goto out;
    }

  /* No LCD or SD chip is selected. Connect the output pin's input path
   * to the SPI2 MISO signal and restore the original disconnected input.
   */

  esp_configgpio(CONFIG_ESP32S3_SPI2_MOSIPIN, INPUT | OUTPUT);
  esp_gpio_matrix_out(CONFIG_ESP32S3_SPI2_MOSIPIN, FSPID_OUT_IDX, false, false);
  esp_gpio_matrix_in(CONFIG_ESP32S3_SPI2_MOSIPIN, FSPIQ_IN_IDX, false);
  SPI_SETFREQUENCY(spi, 1000000);
  SPI_SETMODE(spi, SPIDEV_MODE0);

  struct
  {
    uint8_t *tx;
    uint8_t *rx;
  } cases[] =
  {
    {external_tx, external_rx}, {internal_tx, external_rx},
    {external_tx, internal_rx}, {internal_tx, internal_rx},
    {external_rx, external_rx}, {internal_rx, internal_rx},
    {NULL, external_rx}, {NULL, internal_rx},
  };

  for (unsigned repeat = 0; repeat < 2 && result == 0; repeat++)
    {
      for (unsigned kind = 0; kind < sizeof(cases) / sizeof(cases[0]) &&
           result == 0; kind++)
        {
          for (unsigned i = 0; i < sizeof(sizes) / sizeof(sizes[0]); i++)
            {
              unsigned offset = repeat;
              unsigned bits = (sizes[i] % 2 == 0 && repeat == 0) ? 16 : 8;
              result = exchange(spi, cases[kind].tx, cases[kind].rx,
                                sizes[i], offset, bits);
              if (result < 0)
                {
                  printf("SPI DMA case %u length %zu offset %u bits %u\n",
                         kind, sizes[i], offset, bits);
                  break;
                }

              count++;
            }
        }
    }

  esp_gpio_matrix_in(MATRIX_DETACH_IN_LOW_PIN, FSPIQ_IN_IDX, false);
  esp_configgpio(CONFIG_ESP32S3_SPI2_MOSIPIN, OUTPUT);
  esp_gpio_matrix_out(CONFIG_ESP32S3_SPI2_MOSIPIN, FSPID_OUT_IDX, false, false);
  SPI_SETBITS(spi, 8);
  SPI_LOCK(spi, false);

out:
  if (spi != NULL)
    {
      int release = esp32s3_spibus_uninitialize(spi);
      if (result == 0)
        {
          result = release;
        }
    }

  free(external_tx);
  free(external_rx);
  kmm_free(internal_tx);
  kmm_free(internal_rx);
  printf("ESP32-S3 SPI DMA loopback: %u cases, result %d\n", count, result);
  return result;
}

int __wrap_nxrs_wifi_test_credentials(uint8_t ssid[32], uint8_t password[63],
                                       uint32_t *ssid_length,
                                       uint32_t *password_length)
{
  /* The host opens the console and supplies credentials before checking the
   * result. This keeps the boot-time qualification markers observable.
   */

  int ret = __real_nxrs_wifi_test_credentials(ssid, password, ssid_length,
                                              password_length);
  if (ret != 0)
    {
      return ret;
    }

  printf("ESP32-S3 CPU1 radio startup: %d\n", startup_result);
  if (startup_result < 0)
    {
      return -startup_result;
    }

  ret = spi_loopback();
  return ret < 0 ? -ret : 0;
}
