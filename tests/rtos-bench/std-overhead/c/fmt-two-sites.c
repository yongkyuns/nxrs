/* SPDX-License-Identifier: MIT */
#include <stdio.h>
#include <string.h>

int main(void)
{
  char bytes[32];
  volatile unsigned int value = 42;
  int written = snprintf(bytes, sizeof(bytes), "samples=%u", value);
  int first = written == 10 && memcmp(bytes, "samples=42", 11) == 0;
  volatile unsigned int other = 31;
  written = snprintf(bytes, sizeof(bytes), "dropped=%u", other);
  int second = written == 10 && memcmp(bytes, "dropped=31", 11) == 0;
  return !(first && second);
}
