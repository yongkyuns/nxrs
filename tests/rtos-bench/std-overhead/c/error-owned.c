/* SPDX-License-Identifier: MIT */
#include <errno.h>
#include <stdlib.h>
#include <string.h>
#include "observe.h"

int main(void)
{
  observe(Before);
  volatile int error = EINVAL;
  char *message = strdup("invalid record");
  if (!message)
    {
      return 1;
    }

  observe(Live);
  int passed = error == EINVAL && strcmp(message, "invalid record") == 0;
  free(message);
  observe(After);
  return !passed;
}
