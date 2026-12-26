/* Directional poll witness for the tracker-sim qualification command. */
#include <nuttx/config.h>
#include <sys/stat.h>
#include <errno.h>
#include <fcntl.h>
#include <stdint.h>
#include <time.h>
#include <unistd.h>

extern int acquisition_event_poll_device(int device, int writable, int timeout_ms);

static int check_poll_direction(int fd)
{
  char bytes[64] = {0};
  size_t used = 0;
  while (used < CONFIG_DEV_FIFO_SIZE)
    {
      ssize_t written = write(fd, bytes, sizeof(bytes));
      if (written <= 0) return -EIO;
      used += written;
    }

  /* A full O_RDWR FIFO is readable throughout the write-only wait. */
  if (write(fd, bytes, 1) != -1 || errno != EAGAIN ||
      acquisition_event_poll_device(fd, 0, 0) != 1)
    return -EIO;

  struct timespec start;
  struct timespec end;
  if (clock_gettime(CLOCK_MONOTONIC, &start) != 0 ||
      acquisition_event_poll_device(fd, 1, 20) != 0 ||
      clock_gettime(CLOCK_MONOTONIC, &end) != 0)
    return -EIO;
  int64_t elapsed_ns = (end.tv_sec - start.tv_sec) * INT64_C(1000000000) +
                       (end.tv_nsec - start.tv_nsec);
  if (elapsed_ns < 19 * 1000000) return -ETIMEDOUT;

  while (used > 0)
    {
      ssize_t drained = read(fd, bytes, sizeof(bytes));
      if (drained <= 0 || (size_t)drained > used) return -EIO;
      used -= drained;
    }
  return acquisition_event_poll_device(fd, 1, 0) == 1 &&
         acquisition_event_poll_device(fd, 0, 0) == 0 ? 0 : -EIO;
}

int tracker_sim_poll_direction(void)
{
  const char *path = "/dev/tracker-gnss-poll";
  if (mkfifo(path, 0600) != 0) return -errno;
  int fd = open(path, O_RDWR | O_NONBLOCK);
  int result = fd < 0 ? -errno : check_poll_direction(fd);
  if (fd >= 0 && close(fd) != 0 && result == 0) result = -errno;
  if (unlink(path) != 0 && result == 0) result = -errno;
  return result;
}
