/* Compose the ordinary watch with the native LCDDEV/UINPUT test models. */
#include <nuttx/board.h>
#include <nuttx/lcd/lcd.h>
#include <nuttx/lcd/lcd_dev.h>
#include <nuttx/config.h>
#include <builtin/builtin.h>
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdbool.h>
#include <sys/mount.h>
#include <unistd.h>
#include "recording_fixture.h"

int lcd_lab_set_storage(uint16_t *pixels);
int smartwatch_lab_touch(int fd, bool pressed, int16_t x, int16_t y);
int nsh_main(int argc, char *argv[]);
#ifdef CONFIG_BLUETOOTH_UART_SHIM
int wearable_peer_register(void);
#endif

static int touch_sample(const char *path, bool pressed, int16_t x, int16_t y)
{
  int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0666);
  if (fd < 0)
    {
      return -errno;
    }
  int ret = smartwatch_lab_touch(fd, pressed, x, y);
  close(fd);
  return ret;
}

int smartwatch_renode_init(int argc, char *argv[])
{
  int ret = lcd_lab_set_storage((uint16_t *)0x60020000);
  if (ret >= 0)
    {
      ret = board_lcd_initialize();
    }
  if (ret >= 0)
    {
      ret = lcddev_register(0);
    }
  if (ret >= 0)
    {
      ret = recording_fixture_register((uint8_t *)0x60000000, 16384,
                                       (uint8_t *)0x60004000, 8192,
                                       "watch.history-id", "/dev/watch-flash",
                                       "/dev/watch-records");
    }
  if (ret >= 0 && mount(NULL, "/watch-input", "tmpfs", 0, NULL) < 0)
    {
      ret = -errno;
    }
  if (ret >= 0)
    {
      ret = touch_sample("/watch-input/down", true, 120, 222);
    }
  if (ret >= 0)
    {
      ret = touch_sample("/watch-input/up", false, 120, 222);
    }
  if (ret < 0)
    {
      printf("watch-lab registration failed: %d\n", ret);
      return ret;
    }

#ifdef CONFIG_BLUETOOTH_UART_SHIM
  ret = touch_sample("/watch-input/sync-down", true, 120, 105);
  if (ret >= 0)
    {
      ret = touch_sample("/watch-input/sync-up", false, 120, 105);
    }
  if (ret >= 0)
    {
      ret = touch_sample("/watch-input/alerts-down", true, 170, 222);
    }
  if (ret >= 0)
    {
      ret = touch_sample("/watch-input/alerts-up", false, 170, 222);
    }
  if (ret >= 0)
    {
      ret = touch_sample("/watch-input/dismiss-down", true, 120, 70);
    }
  if (ret >= 0)
    {
      ret = touch_sample("/watch-input/dismiss-up", false, 120, 70);
    }
  if (ret >= 0)
    {
      ret = wearable_peer_register();
    }
  if (ret < 0)
    {
      return ret;
    }
#endif

  char *args[] = { "smartwatch", NULL };
  if (exec_builtin(args[0], args, NULL) < 0)
    {
      return -errno;
    }
  return nsh_main(argc, argv);
}
