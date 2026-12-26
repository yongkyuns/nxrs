#include <nuttx/config.h>
#include <nuttx/audio/audio.h>

#include <errno.h>
#include <fcntl.h>
#include <mqueue.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/ioctl.h>

#include "status.h"

#if defined(CONFIG_AUDIO_MULTI_SESSION) || defined(CONFIG_AUDIO_EXCLUDE_STOP) || \
    !defined(CONFIG_PIPES) || CONFIG_DEV_PIPE_SIZE == 0
#  error "Microphone capture requires single-session audio, STOP and cancellation pipes"
#endif

_Static_assert(CONFIG_MQ_MAXMSGSIZE >= sizeof(struct audio_msg_s),
               "The message queue must fit a native audio notification");

/* START, STOP and ENQUEUE require the lower half's exact OK result. */

static int control_status(int ret)
{
  return ret > 0 ? -1 : status(ret);
}

int audio_capture_queue(const char *name, unsigned int capacity)
{
  struct mq_attr attr = {0};
  attr.mq_maxmsg = capacity;
  attr.mq_msgsize = sizeof(struct audio_msg_s);
  return mq_open(name, O_RDWR | O_CREAT | O_EXCL | O_NONBLOCK, 0600, &attr);
}

int audio_capture_unlink(const char *name)
{
  return status(mq_unlink(name));
}

int audio_capture_reserve(int fd)
{
  return status(ioctl(fd, AUDIOIOC_RESERVE, 0ul));
}

int audio_capture_release(int fd)
{
  return status(ioctl(fd, AUDIOIOC_RELEASE, 0ul));
}

int audio_capture_configure(int fd, uint32_t rate, uint8_t channels,
                            uint8_t bits)
{
  struct audio_caps_desc_s desc = {0};
  desc.caps.ac_len = sizeof(desc.caps);
  desc.caps.ac_type = AUDIO_TYPE_INPUT;
  desc.caps.ac_subtype = AUDIO_FMT_PCM;
  switch (bits)
    {
      case 16:
        desc.caps.ac_format.b[0] = AUDIO_SUBFMT_PCM_S16_LE;
        break;

      case 32:
        desc.caps.ac_format.b[0] = AUDIO_SUBFMT_PCM_S32_LE;
        break;

      default:
        return -1;
    }

  desc.caps.ac_channels = channels;
  desc.caps.ac_controls.hw[0] = rate & 0xffffu;
  desc.caps.ac_controls.b[2] = bits;
  desc.caps.ac_controls.b[3] = rate >> 16;
  return status(ioctl(fd, AUDIOIOC_CONFIGURE, (unsigned long)&desc));
}

int audio_capture_buffer_info(int fd, uint32_t *count, uint32_t *bytes)
{
  struct ap_buffer_info_s info = {0};
  int ret = ioctl(fd, AUDIOIOC_GETBUFFERINFO, (unsigned long)&info);
  if (ret < 0)
    {
      /* Existing lower halves report an unsupported buffer geometry ioctl
       * using ENOTTY, ENOSYS, or (audio_fake) EPERM.
       */

      if (errno == ENOTTY || errno == ENOSYS || errno == EPERM)
        {
          return 2;
        }

      return status(ret);
    }

  *count = info.nbuffers;
  *bytes = info.buffer_size;
  return 0;
}

int audio_capture_subscribe(int fd, int queue)
{
  return status(ioctl(fd, AUDIOIOC_REGISTERMQ, (unsigned long)queue));
}

int audio_capture_unsubscribe(int fd)
{
  return status(ioctl(fd, AUDIOIOC_UNREGISTERMQ, 0ul));
}

int audio_capture_start(int fd)
{
  return control_status(ioctl(fd, AUDIOIOC_START, 0ul));
}

int audio_capture_stop(int fd)
{
  int ret = ioctl(fd, AUDIOIOC_STOP, 0ul);
  return ret < 0 && errno == ETIMEDOUT ? 3 : control_status(ret);
}

int audio_capture_free(int fd, uintptr_t buffer)
{
  struct audio_buf_desc_s desc = {0};
  desc.u.buffer = (struct ap_buffer_s *)buffer;
  return status(ioctl(fd, AUDIOIOC_FREEBUFFER, (unsigned long)&desc));
}

int audio_capture_submit(int fd, uintptr_t buffer)
{
  struct audio_buf_desc_s desc = {0};
  struct ap_buffer_s *apb = (struct ap_buffer_s *)buffer;
  apb->curbyte = 0;
  apb->nbytes = 0;
  apb->flags &= ~(AUDIO_APB_FINAL | AUDIO_APB_DEQUEUED);
  desc.u.buffer = apb;
  return control_status(ioctl(fd, AUDIOIOC_ENQUEUEBUFFER, (unsigned long)&desc));
}

int audio_capture_event(int queue, uintptr_t *buffer)
{
  struct audio_msg_s message;
  ssize_t size = mq_receive(queue, (char *)&message, sizeof(message), NULL);
  if (size < 0)
    {
      return errno == EAGAIN || errno == EINTR ? 2 : -1;
    }

  if ((size_t)size != sizeof(message))
    {
      return -2;
    }

  switch (message.msg_id)
    {
      case AUDIO_MSG_DEQUEUE:
        *buffer = (uintptr_t)message.u.ptr;
        return 1;

      case AUDIO_MSG_COMPLETE:
        return 0;

      case AUDIO_MSG_IOERR:
        return -1;

      default:
        return -2;
    }
}

const uint8_t *audio_capture_samples(uintptr_t buffer, uint16_t bytes)
{
  const struct ap_buffer_s *apb = (const struct ap_buffer_s *)buffer;
  if (apb->curbyte != 0 || apb->nbytes != bytes || bytes > apb->nmaxbytes)
    {
      return NULL;
    }

  return apb->samp;
}
