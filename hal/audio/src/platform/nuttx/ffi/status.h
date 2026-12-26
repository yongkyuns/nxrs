#ifndef NXRS_AUDIO_CAPTURE_STATUS_H
#define NXRS_AUDIO_CAPTURE_STATUS_H

#include <errno.h>

/* Keep target errno values private. One means retryable. */

static inline int status(int result)
{
  if (result >= 0)
    {
      return 0;
    }

  return errno == EAGAIN || errno == EBUSY || errno == EINTR ? 1 : -1;
}

#endif
