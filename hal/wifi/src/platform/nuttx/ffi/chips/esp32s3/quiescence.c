#include <nuttx/config.h>

/* This driver uses the native poll-thread shutdown barrier. Other drivers and
 * execution configurations need their own qualification before admission.
 */
int wifi_quiescence_available(void)
{
#if defined(CONFIG_ESPRESSIF_WIFI_STATION) && \
    !defined(CONFIG_ESPRESSIF_WIFI_SOFTAP)
  return 1;
#else
  return 0;
#endif
}
