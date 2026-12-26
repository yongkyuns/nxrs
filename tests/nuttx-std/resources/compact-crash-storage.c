/* MPS2-AN521 SIL only: emulate a four-word retained slot in SSRAM1 beyond
 * the loaded image. The NuttX heap occupies SSRAM2/3 and QEMU retains this
 * unused range during system reset. No RP2350 hardware is emulated here.
 */
#include <nuttx/crashdump.h>
#include <syslog.h>
#include <stddef.h>

struct crash_slot up_crashdump_slot(unsigned int cpu)
{
  return (struct crash_slot){(volatile struct crash_record *)0x103ffff0,
                             NULL};
}

void up_crashdump_report_reset(void)
{
  syslog(LOG_INFO, "MPS2 compact crash fixture boot\n");
}
