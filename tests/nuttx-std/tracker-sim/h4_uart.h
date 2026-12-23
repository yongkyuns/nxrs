/* Test device registration shared by the instruction and NuttX SIM runners. */
#ifndef FIXTURE_H4_UART_H
#define FIXTURE_H4_UART_H

#include <nuttx/config.h>

#ifdef CONFIG_RAM_UART
#  include <nuttx/serial/uart_ram.h>
#  include <stdbool.h>
#  include <stddef.h>

/* Both host transports observe these two 32-bit offsets after the data. */
_Static_assert(offsetof(struct uart_rambuf_s, wroff) == CONFIG_RAM_UART_BUFSIZE &&
               offsetof(struct uart_rambuf_s, rdoff) == CONFIG_RAM_UART_BUFSIZE + 4 &&
               sizeof(struct uart_rambuf_s) == CONFIG_RAM_UART_BUFSIZE + 8,
               "RAM UART layout must match the host peer");

static inline int h4_ram_uart_register(const char *device,
                                       struct uart_rambuf_s buffers[2])
{
  return uart_ram_register(device, buffers, false);
}
#endif

#ifdef CONFIG_BLUETOOTH_UART_SHIM
#  include <nuttx/wireless/bluetooth/bt_uart.h>
#  include <nuttx/wireless/bluetooth/bt_uart_shim.h>
#  include <errno.h>

/* Call after the selected host transport is ready. Controller registration
 * exchanges HCI packets before returning.
 */
static inline int h4_uart_register(const char *device)
{
  struct btuart_lowerhalf_s *lower = btuart_shim_getdevice(device);
  return lower ? btuart_register(lower) : -ENODEV;
}
#endif

#endif
