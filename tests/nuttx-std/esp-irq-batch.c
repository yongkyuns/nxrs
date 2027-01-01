/* Exercise the native decoder with a pending interrupt snapshot. */

#include <assert.h>
#include <stdint.h>
#include <stdio.h>

#define IRAM_ATTR
#define ESP_NCPUINTS 32
#define irqwarn(...) ((void)0)

static uint32_t initial[2], selected[2];
static uint32_t cleared;
static unsigned dispatched;
static int switch_context;

static int this_cpu(void)
{
  return 0;
}

static int esp_cpuint_to_irq(int bit, int cpu)
{
  assert(cpu == 0);
  return bit == 2 ? -1 : bit;
}

static void xtensa_intclear(int bit)
{
  assert((cleared & (1u << bit)) == 0);
  cleared |= 1u << bit;
}

static uint32_t *xtensa_irq_dispatch(int irq, uint32_t *regs)
{
  dispatched++;
  assert(irq == 3 || irq == 7);
  if (irq == 3 && switch_context)
    {
      assert(regs == initial);
      return selected;
    }

  return regs;
}

/* FUNCTION */

int main(void)
{
  const uint32_t first = 1u << 3;
  const uint32_t second = 1u << 7;
  uint32_t pending = (1u << 2) | first | second;

  /* Preserve the normal batch and acknowledge an unmapped source. */

  assert(xtensa_int_decode(&pending, initial) == initial);
  assert(pending == 0 && dispatched == 2);
  assert(cleared == ((1u << 2) | first | second));

  /* A context switch must leave the other request pending, whether the
   * selected task masks this interrupt level or enables it.
   */

  for (unsigned intlevel = 0; intlevel <= 1; intlevel++)
    {
      selected[0] = intlevel;
      pending = first | second;
      cleared = dispatched = 0;
      switch_context = 1;
      assert(xtensa_int_decode(&pending, initial) == selected);
      if (pending != second || cleared != first || dispatched != 1)
        {
          fputs("interrupt dispatched before selected context restored\n",
                stderr);
          return 1;
        }

      /* Model the next exception once the selected context permits it. */

      selected[0] = 0;
      assert(xtensa_int_decode(&pending, selected) == selected);
      assert(pending == 0 && cleared == (first | second) && dispatched == 2);
    }

  return 0;
}
