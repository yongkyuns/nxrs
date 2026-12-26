#include <nuttx/config.h>
#include <nuttx/audio/audio.h>

#include <stddef.h>
#include <stdint.h>
#include <sys/ioctl.h>

#include "status.h"

int audio_capture_alloc(int fd, uint16_t bytes, uintptr_t *buffer)
{
  struct ap_buffer_s *apb = NULL;
  struct audio_buf_desc_s desc = {0};
  int ret;

  desc.numbytes = bytes;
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

  *buffer = (uintptr_t)apb;
  return 0;
}
