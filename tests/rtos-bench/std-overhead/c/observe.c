/* SPDX-License-Identifier: MIT */
#include <malloc.h>
#include <stdint.h>
#include <unistd.h>

/* Sample first. The fixed hexadecimal record uses one raw write and no
 * formatter or stdio. Only the separate heap builds link this function. */
void std_overhead_observe(unsigned int phase)
{
  static const char digits[] = "0123456789abcdef";
  char record[] = "HEAP 0 00000000\n";
  uint32_t used = mallinfo().uordblks;
  record[5] += phase;
  for (int index = 14; index >= 7; --index)
    {
      record[index] = digits[used & 15];
      used >>= 4;
    }

  (void)write(STDOUT_FILENO, record, sizeof(record) - 1);
}
