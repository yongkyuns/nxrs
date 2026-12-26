/* SPDX-License-Identifier: MIT */
#include <stdbool.h>
#include <stdio.h>
#include <string.h>

int main(void)
{
  char bytes[64];
  volatile unsigned int dropped = 42;
  volatile bool ready = true;
  const char *text = ready ? "true" : "false";
  int written = snprintf(bytes, sizeof(bytes), "Sample { dropped: %u, ready: %s }",
                         dropped, text);
  return !(dropped == 42 && ready && written == 35
           && memcmp(bytes, "Sample { dropped: 42, ready: true }", 36) == 0);
}
