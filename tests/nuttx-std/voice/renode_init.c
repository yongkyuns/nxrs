/* Register the same MTD interface on a host-supplied external backing region. */
#include <nuttx/config.h>
#include <builtin/builtin.h>
#include <stdio.h>
#include "recording_fixture.h"

int nsh_main(int argc, char *argv[]);
#ifdef CONFIG_BLUETOOTH_UART_SHIM
int wearable_peer_register(void);
#endif

int voice_renode_init(int argc, char *argv[])
{
  int ret = recording_fixture_register((uint8_t *)0x60000000, 16384,
                                   (uint8_t *)0x60004000, 65536,
                                   "voice.history-id", "/dev/voice-flash",
                                   "/dev/voice-records");
  if (ret < 0)
    {
      printf("voice-lab storage registration failed: %d\n", ret);
      return ret;
    }

#ifdef CONFIG_BLUETOOTH_UART_SHIM
  ret = wearable_peer_register();
  if (ret < 0)
    {
      return ret;
    }
#endif

  char *args[] = { "voice_wearable", NULL };
  if (exec_builtin(args[0], args, NULL) < 0)
    {
      return -errno;
    }

  return nsh_main(argc, argv);
}
