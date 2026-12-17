/* Target poll/pipe ABI only. Rust owns waits, cancellation and device policy. */
#include <nuttx/config.h>
#include <poll.h>
#include <fcntl.h>
#include <unistd.h>
#include <errno.h>
#include <stddef.h>
#include <time.h>

/* The Rust binding calls clock_gettime directly using this native layout. */
_Static_assert(CLOCK_MONOTONIC == 1, "CLOCK_MONOTONIC ABI");
_Static_assert(sizeof(time_t) == 8 &&
               offsetof(struct timespec, tv_nsec) == 8 &&
               sizeof(((struct timespec *)0)->tv_nsec) == sizeof(long),
               "timespec ABI");

int acquisition_event_pipe(int descriptors[2])
{
  return pipe2(descriptors, O_NONBLOCK | O_CLOEXEC);
}

int acquisition_nonblocking_flag(void) { return O_NONBLOCK; }

int acquisition_event_poll_io(int device, int cancel, int writable, int timeout_ms)
{
  struct pollfd fds[2] = {
    { .fd = device, .events = POLLIN | (writable ? POLLOUT : 0) },
    { .fd = cancel, .events = POLLIN }
  };
  int result = poll(fds, 2, timeout_ms);
  if (result < 0) return -1;
  if (fds[1].revents & POLLIN) return 0;
  if ((fds[0].revents | fds[1].revents) & (POLLERR | POLLHUP | POLLNVAL))
    { errno = EIO; return -1; }
  if (fds[0].revents & (POLLIN | POLLOUT)) return 1;
  if (result == 0) return 2;
  errno = EINTR;
  return -1;
}

int acquisition_event_poll(int device, int cancel, int timeout_ms)
{
  return acquisition_event_poll_io(device, cancel, 0, timeout_ms);
}

int acquisition_event_poll_device(int device, int writable, int timeout_ms)
{
  short interest = writable ? POLLOUT : POLLIN;
  struct pollfd fd = { .fd = device, .events = interest };
  int result = poll(&fd, 1, timeout_ms);
  if (result <= 0) return result;
  if (fd.revents & (POLLERR | POLLHUP | POLLNVAL))
    { errno = EIO; return -1; }
  if (fd.revents & interest) return 1;
  errno = EINTR;
  return -1;
}

int acquisition_event_wait(int device, int cancel)
{
  return acquisition_event_poll(device, cancel, -1);
}

/* One descriptor and a caller-supplied timeout; Rust owns the cadence. */
int acquisition_event_tick(int cancel, int timeout_ms)
{
  struct pollfd fd = { .fd = cancel, .events = POLLIN };
  int result = poll(&fd, 1, timeout_ms);
  if (result < 0) return -1;
  if (fd.revents & POLLIN) return 0;
  if (fd.revents & (POLLERR | POLLHUP | POLLNVAL))
    { errno = EIO; return -1; }
  if (result == 0) return 1;
  errno = EINTR;
  return -1;
}
