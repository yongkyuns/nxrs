#include <nuttx/config.h>
#include <nuttx/audio/audio.h>

#include <stddef.h>
#include <stdint.h>
#include <sys/ioctl.h>

#include "status.h"

#if !defined(CONFIG_AUDIO_I2S) || \
    !defined(CONFIG_ESPRESSIF_I2S0_RX) || \
    !defined(CONFIG_ESPRESSIF_I2S0_ROLE_MASTER) || \
    !defined(CONFIG_ESPRESSIF_I2S0_DATA_BIT_WIDTH_32BIT) || \
    CONFIG_ESPRESSIF_I2S0_SAMPLE_RATE != 16000 || \
    defined(CONFIG_ESPRESSIF_I2S0_TX) || defined(CONFIG_AUDIO_MULTI_SESSION) || \
    defined(CONFIG_AUDIO_EXCLUDE_STOP) || !defined(CONFIG_PIPES) || \
    CONFIG_DEV_PIPE_SIZE == 0
#  error "Microphone capture needs receive-only ESP32-S3 audio and cancellation pipes"
#endif

_Static_assert(CONFIG_ESPRESSIF_I2S_MAXINFLIGHT >= 4,
               "Keep room for new and completing audio buffers");
int audio_capture_alloc(int fd, uint16_t bytes, uintptr_t *buffer)
{
  /* NuttX allocates the samples inline after the APB header. Reserve padding
   * so the sample pointer and size meet ESP32-S3 external GDMA alignment.
   * FREEBUFFER still receives the original APB allocation.
   */

  struct ap_buffer_s *apb = NULL;
  struct audio_buf_desc_s desc = {0};
  int ret;

  if (bytes == 0 || bytes > UINT16_MAX - 63 || (bytes & 63) != 0)
    {
      return -1;
    }

  desc.numbytes = bytes + 63;
  desc.u.pbuffer = &apb;
  ret = status(ioctl(fd, AUDIOIOC_ALLOCBUFFER, (unsigned long)&desc));
  if (ret != 0)
    {
      return ret;
    }

  if (apb == NULL)
    {
      return -1;
    }

  apb->samp = (uint8_t *)(((uintptr_t)apb->samp + 63) & ~(uintptr_t)63);
  apb->nmaxbytes = bytes;
  *buffer = (uintptr_t)apb;
  return 0;
}
