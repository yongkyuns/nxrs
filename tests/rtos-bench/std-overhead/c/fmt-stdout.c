/* SPDX-License-Identifier: MIT */
#include <stdio.h>
#include "observe.h"

int main(void)
{
  observe(Before);
  volatile unsigned int value = 42;
  int written = printf("samples=%u\n", value);
  observe(After);
  return written != 11;
}
