/* SPDX-License-Identifier: MIT */
#include <errno.h>
#include <fcntl.h>
#include <mqueue.h>
#include <string.h>
#include "observe.h"

int main(void)
{
  observe(Before);
  struct mq_attr attributes = {.mq_maxmsg = 4, .mq_msgsize = 16};
  mqd_t queue = mq_open("/std-case", O_RDWR | O_CREAT | O_EXCL | O_NONBLOCK,
                        0600, &attributes);
  if (queue == (mqd_t)-1)
    {
      return 1;
    }

  int passed = 1;
  char bytes[16];
  for (int index = 0; index < 4; ++index)
    {
      memset(bytes, index, sizeof(bytes));
      passed &= mq_send(queue, bytes, sizeof(bytes), 0) == 0;
    }

  observe(Live);
  memset(bytes, 9, sizeof(bytes));
  passed &= mq_send(queue, bytes, sizeof(bytes), 0) == -1 && errno == EAGAIN;

  char wanted[16];
  for (int index = 0; index < 4; ++index)
    {
      memset(wanted, index, sizeof(wanted));
      passed &= mq_receive(queue, bytes, sizeof(bytes), NULL) == sizeof(bytes)
                && memcmp(bytes, wanted, sizeof(wanted)) == 0;
    }

  passed &= mq_unlink("/std-case") == 0;
  passed &= mq_close(queue) == 0;
  observe(After);
  return !passed;
}
