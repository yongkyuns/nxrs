/* SPDX-License-Identifier: MIT */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "observe.h"

int main(void)
{
  observe(Before);
  volatile unsigned int value = 42;
  char *line;
  int written = asprintf(&line, "samples=%u", value);
  if (written < 0)
    {
      return 1;
    }

  observe(Live);
  int passed = written == 10 && memcmp(line, "samples=42", 11) == 0;
  free(line);
  observe(After);
  return !passed;
}
