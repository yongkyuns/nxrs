/* Admission for the qualified ESP32-S3 RNG providers. */
#include <nuttx/config.h>
#include <stdbool.h>

#if defined(CONFIG_BUILD_FLAT) && defined(CONFIG_ESP32S3_QEMU_IMAGE) && \
    defined(CONFIG_ESP32S3_RNG) && defined(CONFIG_DEV_RANDOM)
extern bool esp32s3_qemu_entropy_available(void);
#endif

bool tls_rng_admitted(void)
{
#if defined(CONFIG_BUILD_FLAT) && defined(CONFIG_ESP32S3_RNG) && \
    defined(CONFIG_DEV_RANDOM) && \
    (defined(CONFIG_ESPRESSIF_WIFI) || defined(CONFIG_ESPRESSIF_BLE)) && \
    !defined(CONFIG_PM) && !defined(CONFIG_ESPRESSIF_AUTO_SLEEP) && \
    !defined(CONFIG_ESP32S3_AUTO_SLEEP)
  return true;
#elif defined(CONFIG_BUILD_FLAT) && defined(CONFIG_ESP32S3_QEMU_IMAGE) && \
      defined(CONFIG_ESP32S3_RNG) && defined(CONFIG_DEV_RANDOM)
  return esp32s3_qemu_entropy_available();
#else
  return false;
#endif
}
