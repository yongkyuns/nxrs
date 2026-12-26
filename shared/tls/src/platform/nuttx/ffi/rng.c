#include <fcntl.h>

int tls_entropy_open_flags(void)
{
  return O_NONBLOCK;
}
