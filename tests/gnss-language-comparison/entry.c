/* The NuttX application makefile renames main to aidingbench_main. */
#include "contract.h"

int main(void)
{
  return bench_main();
}
