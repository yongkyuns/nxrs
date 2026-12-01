/* SPDX-License-Identifier: MIT */
#include <errno.h>
#include "observe.h"

int main(void)
{
  observe(Before);
  volatile int error = EINVAL;
  observe(Live);
  int passed = error == EINVAL;
  observe(After);
  return !passed;
}
