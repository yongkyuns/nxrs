/* Exercise the pinned receive handler with an empty or populated UART FIFO. */
#include <assert.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>

#define FAR
#define CONFIG_SERIAL_TERMIOS 1
typedef unsigned int sbuf_size_t;

struct uart_buffer_s
{
  sbuf_size_t head, tail, size;
  char *buffer;
};

struct uart_ops_s { bool recvbuf, receive; };
typedef struct
{
  struct uart_buffer_s recv;
  struct uart_ops_s *ops;
  unsigned int minrecv;
} uart_dev_t;

static unsigned int pending, notified;
static bool uart_rxavailable(uart_dev_t *dev)
{
  (void)dev;
  return pending > 0;
}

static int uart_receive(uart_dev_t *dev, unsigned int *status)
{
  (void)dev;
  *status = 0;
  pending--;
  return 'A';
}

static ssize_t uart_recvbuf(uart_dev_t *dev, char *buffer, size_t size)
{
  (void)dev;
  (void)buffer;
  (void)size;
  assert(false);
  return 0;
}

static void uart_datareceived(uart_dev_t *dev)
{
  (void)dev;
  notified++;
}

#include "serial-rx-function.h"

int main(void)
{
  char buffer[8];
  struct uart_ops_s ops = { false, true };
  uart_dev_t dev = { .recv = { 7, 7, sizeof(buffer), buffer }, .ops = &ops };

  uart_recvchars(&dev);
#ifdef EXPECT_EMPTY_NOTIFICATION
  assert(notified == 1);
#else
  assert(notified == 0);
#endif
  notified = 0;
  pending = 1;
  uart_recvchars(&dev);
  assert(notified == 1 && dev.recv.head == 0 && buffer[7] == 'A');

  /* Preserve the threshold for an actual blocking read. */
  notified = 0;
  dev.minrecv = 2;
  uart_recvchars(&dev);
  assert(notified == 0);
  pending = 1;
  uart_recvchars(&dev);
  assert(notified == 1 && dev.recv.head == 1 && buffer[0] == 'A');
  return 0;
}
