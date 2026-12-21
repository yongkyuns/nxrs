/* SPDX-License-Identifier: MIT */
/* Retain the temporary board initialization thread's stack watermark and
 * QMI read configuration for inspection after USB NuttShell is available.
 * Link only in the boot test. */
#include <nuttx/config.h>
#include <nuttx/arch.h>
#include <nuttx/sched.h>
#include <sched.h>
#include <stdint.h>

volatile uint32_t pil_board_stack[2];
volatile uint32_t pil_xip_state[6];

static void record_xip(volatile uint32_t *state)
{
  /* RP2350 QMI M0_TIMING, M0_RFMT and M0_RCMD are consecutive words. */

  volatile const uint32_t *m0 = (volatile const uint32_t *)0x400d000c;
  state[0] = m0[0];
  state[1] = m0[1];
  state[2] = m0[2];
}

void __real_board_late_initialize(void);
void __wrap_board_late_initialize(void)
{
  record_xip(pil_xip_state);
  __real_board_late_initialize();
  record_xip(pil_xip_state + 3);
  struct tcb_s *tcb = nxsched_get_tcb(gettid());
  if (tcb != NULL)
    {
      pil_board_stack[0] = tcb->adj_stack_size;
      pil_board_stack[1] = up_check_tcbstack(tcb, tcb->adj_stack_size);
    }
}
