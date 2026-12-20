#include "arch/xtensa/src/common/xtensa.h"
#include <arch/xtensa/xtensa_coproc.h>
#include <arch/chip/tie.h>
_Static_assert((XCHAL_CP_MASK & (1 << 3)) != 0 && XCHAL_CP3_SA_SIZE > 0,
               "ESP32-S3 numerical SDK needs saved cop_ai context");

int execution_vector_enabled(void)
{
  return (xtensa_get_cpenable() & (1 << 3)) != 0;
}

void execution_vector_set(int enabled)
{
  if (enabled)
    {
      xtensa_coproc_enable(1 << 3);
    }
  else
    {
      xtensa_coproc_disable(1 << 3);
    }
}
