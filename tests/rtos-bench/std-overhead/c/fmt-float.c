/* SPDX-License-Identifier: MIT */
#include <stdio.h>
#include <string.h>

int main(void)
{
  char bytes[32];
  volatile float value = 42.125f;
  int written = snprintf(bytes, sizeof(bytes), "value=%.3f", (double)value);
  return !(written == 12 && memcmp(bytes, "value=42.125", 13) == 0);
}
