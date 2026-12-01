/* SPDX-License-Identifier: MIT */
#include <stdlib.h>
#include <string.h>
#include "observe.h"

int main(int argc, char **argv)
{
  (void)argv;
  int count = argc > 1 ? 4 : 1;
  for (int repeat = 0; repeat < 3; ++repeat)
    {
      observe(Before);
      char *buffers[4] = {NULL};
      int passed = 1;
      volatile unsigned char byte = 42;
      for (int i = 0; i < count; ++i)
        {
          buffers[i] = malloc(128);
          if (buffers[i])
            {
              memset(buffers[i], byte, 128);
            }
          else
            {
              passed = 0;
              break;
            }
        }

      observe(Live);
      for (int i = 0; i < count; ++i)
        {
          if (buffers[i])
            {
              for (int b = 0; b < 128; ++b)
                {
                  passed &= buffers[i][b] == 42;
                }
            }

          free(buffers[i]);
        }

      observe(After);
      if (!passed)
        {
          return 1;
        }
    }

  return 0;
}
