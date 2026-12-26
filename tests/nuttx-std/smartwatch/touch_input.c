/* Test-only injection through NuttX's registered UINPUT touch device. */
#include <nuttx/input/touchscreen.h>
#include <errno.h>
#include <stdbool.h>
#include <unistd.h>

int smartwatch_lab_touch(int fd, bool pressed, int16_t x, int16_t y)
{
  struct touch_sample_s sample =
    {
      .npoints = 1,
      .point = {{.id = 1,
                 .flags = TOUCH_ID_VALID |
                          (pressed ? (TOUCH_DOWN | TOUCH_POS_VALID) : TOUCH_UP),
                 .x = x,
                 .y = y}},
    };
  ssize_t ret = write(fd, &sample, sizeof(sample));
  if (ret < 0)
    {
      return -errno;
    }

  return (size_t)ret == sizeof(sample) ? 0 : -EIO;
}
