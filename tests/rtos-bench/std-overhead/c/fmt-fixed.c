/* SPDX-License-Identifier: MIT */
#include <stdio.h>
#include <string.h>
#include "observe.h"

int main(void)
{
  observe(Before);
  char bytes[32];
  volatile unsigned int value = 42;
  int written = snprintf(bytes, sizeof(bytes), "samples=%u", value);
  observe(Live);
  int passed = written == 10 && memcmp(bytes, "samples=42", 11) == 0;
  observe(After);
  return !passed;
}
