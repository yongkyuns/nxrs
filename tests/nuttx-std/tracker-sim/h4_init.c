/* H4 transport over the board's second UART for an external test peer. */
#include <stdio.h>
#include "h4_uart.h"

int nsh_main(int argc, char *argv[]);

int h4_test_register(void)
{
  return h4_uart_register("/dev/ttyS1");
}

int h4_test_init(int argc, char *argv[])
{
  int ret = h4_test_register();
  if (ret < 0)
    {
      printf("H4 registration failed: %d\n", ret);
      return ret;
    }

  puts("H4 controller ready");
  return nsh_main(argc, argv);
}
