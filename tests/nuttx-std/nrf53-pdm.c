/* Register and callback model for the actual pinned nRF53 PDM lower half.
 * The model controls hardware time and IRQ delivery.  Native compilation
 * separately checks the real NuttX audio ABI; this test checks ownership.
 */
#include <assert.h>
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

#define FAR
#define OK 0
#define DEBUGASSERT(x) assert(x)
#define DEBUGVERIFY(x) assert((x) == 0)
#define UP_DMB() ((void)0)
#define HPWORK 0
#define SEM_PRIO_NONE 0
#define SEM_INITIALIZER(x) (x)
#define MSEC2TICK(x) (x)
#define NRF53_IRQ_PDM 54
#define NRF53_PDM0_BASE 0x50026000u
#define NRF53_TIMER2_BASE 0x50011000u
#define GPIO_PIN_MASK 31u
#define GPIO_PORT_MASK 32u
#define GPIO_DRIVE_MASK 0x1e00u
#define GPIO_MODE_MASK 0x180u
#define GPIO_PORT_DECODE(pin) (((pin) >> 5) & 1u)
#define GPIO_PIN_DECODE(pin) ((pin) & 31u)
#define GPIO_OUTPUT 0x8000u
#define GPIO_INPUT 0
#define GPIO_VALUE_ZERO 0

typedef int irqstate_t;
typedef int sem_t;
typedef uint32_t nrf53_pinset_t;
struct work_s { int unused; };
struct ap_buffer_s { uint16_t nmaxbytes, nbytes, curbyte; uint8_t *samp; };
struct audio_buf_desc_s
{
  uint16_t numbytes;
  union { struct ap_buffer_s *buffer; struct ap_buffer_s **pbuffer; } u;
};
struct audio_caps_s
{
  uint8_t ac_len, ac_type, ac_subtype, ac_channels;
  union { uint8_t b[2]; uint16_t hw; } ac_format;
  union { uint8_t b[4]; uint16_t hw[2]; uint32_t w; } ac_controls;
};
struct ap_buffer_info_s { uint16_t nbuffers, buffer_size; };
enum { AUDIO_TYPE_QUERY, AUDIO_TYPE_INPUT, AUDIO_FMT_PCM = 2,
       AUDIO_SUBFMT_PCM_S16_LE, AUDIO_SUBFMT_END, AUDIO_SAMP_RATE_16K,
       AUDIOIOC_GETBUFFERINFO, AUDIO_CALLBACK_DEQUEUE,
       AUDIO_CALLBACK_IOERR, AUDIO_CALLBACK_COMPLETE };
struct audio_lowerhalf_s;
struct audio_ops_s
{
  int (*getcaps)(struct audio_lowerhalf_s *, int, struct audio_caps_s *);
  int (*configure)(struct audio_lowerhalf_s *, const struct audio_caps_s *);
  int (*shutdown)(struct audio_lowerhalf_s *);
  int (*start)(struct audio_lowerhalf_s *);
  int (*stop)(struct audio_lowerhalf_s *);
  int (*pause)(struct audio_lowerhalf_s *);
  int (*resume)(struct audio_lowerhalf_s *);
  int (*allocbuffer)(struct audio_lowerhalf_s *, struct audio_buf_desc_s *);
  int (*freebuffer)(struct audio_lowerhalf_s *, struct audio_buf_desc_s *);
  int (*enqueuebuffer)(struct audio_lowerhalf_s *, struct ap_buffer_s *);
  int (*cancelbuffer)(struct audio_lowerhalf_s *, struct ap_buffer_s *);
  int (*ioctl)(struct audio_lowerhalf_s *, int, unsigned long);
  int (*reserve)(struct audio_lowerhalf_s *);
  int (*release)(struct audio_lowerhalf_s *);
};
struct audio_lowerhalf_s
{
  const struct audio_ops_s *ops;
  void (*upper)(void *, uint16_t, struct ap_buffer_s *, uint16_t);
  void *priv;
};

#include "nrf53-pdm-registers.h"

static uint32_t dma_data[4][160];
#define CONFIG_RAM_START ((uintptr_t)dma_data)
#define CONFIG_RAM_SIZE (sizeof(dma_data))
static uintptr_t regs[0x568 / 4], timer_regs[0x560 / 4];
static uint64_t time_us;
static bool timer_running, stop_requested;
static unsigned depth, scheduler_locked, starts, stops, fail_work;
static bool irq_enabled, in_irq;
static int (*irq_handler)(int, void *, void *);
static void *irq_arg;
static void (*queued_work)(void *);
static void *work_arg;
static void run_work(void);
static void sched_lock(void) { scheduler_locked++; }
static void sched_unlock(void) { assert(scheduler_locked > 0); scheduler_locked--; }

static irqstate_t enter_critical_section(void) { return depth++; }
static void leave_critical_section(irqstate_t old) { assert(depth == (unsigned)old + 1); depth--; }
static uintptr_t getreg32(uintptr_t reg)
{
  if (reg >= NRF53_PDM0_BASE) return regs[(reg - NRF53_PDM0_BASE) / 4];
  return timer_regs[(reg - NRF53_TIMER2_BASE) / 4];
}
static void putreg32(uintptr_t value, uintptr_t reg)
{
  if (reg < NRF53_PDM0_BASE)
    {
      uintptr_t offset = reg - NRF53_TIMER2_BASE;
      timer_regs[offset / 4] = value;
      if (offset == 0) timer_running = true;
      if (offset == 4) timer_running = false;
      if (offset == 0x0c) time_us = 0;
      if (offset == 0x40)
        {
          assert(timer_running);
          timer_regs[0x540 / 4] = (uint32_t)time_us;
        }
      return;
    }
  regs[(reg - NRF53_PDM0_BASE) / 4] = value;
  if (reg == NRF53_PDM_TASKS_START) { assert(timer_running); starts++; stop_requested = false; }
  if (reg == NRF53_PDM_TASKS_STOP) { stops++; stop_requested = true; }
}
static int irq_attach(int irq, int (*handler)(int, void *, void *), void *arg)
{ assert(irq == NRF53_IRQ_PDM); irq_handler = handler; irq_arg = arg; return 0; }
static void nrf53_clrpend(int irq) { assert(irq == NRF53_IRQ_PDM); }
static void up_enable_irq(int irq) { assert(irq == NRF53_IRQ_PDM); irq_enabled = true; }
static void up_disable_irq(int irq) { assert(irq == NRF53_IRQ_PDM); irq_enabled = false; }
static int nrf53_gpio_config(nrf53_pinset_t pin) { (void)pin; return 0; }
static int nrf53_gpio_unconfig(nrf53_pinset_t pin) { (void)pin; return 0; }
static int nxsem_reset(sem_t *sem, int count) { *sem = count; return 0; }
static int nxsem_set_protocol(sem_t *sem, int protocol) { (void)sem; assert(protocol == SEM_PRIO_NONE); return 0; }
static int nxsem_post(sem_t *sem) { (*sem)++; return 0; }
static int nxsem_tickwait_uninterruptible(sem_t *sem, unsigned timeout)
{ assert(depth == 0 && timeout == 100); run_work(); if (*sem == 0) return -ETIMEDOUT; (*sem)--; return 0; }
static int work_queue(int id, struct work_s *work, void (*handler)(void *), void *arg, int delay)
{
  (void)work; assert(id == HPWORK && delay == 0 && queued_work == NULL);
  if (fail_work) { fail_work--; return -EIO; }
  queued_work = handler; work_arg = arg; return 0;
}
static int apb_alloc(struct audio_buf_desc_s *desc) { (void)desc; return -ENOMEM; }
static void apb_free(struct ap_buffer_s *apb) { assert(apb != NULL && !in_irq); }

#include "nrf53-pdm-implementation.h"

static struct audio_lowerhalf_s *device;
static struct ap_buffer_s buffers[3];
static struct ap_buffer_s *received[3];
static unsigned full_count, cancelled, errors, complete;
static uint16_t expected_error = EOVERFLOW;
static uintptr_t hardware_pointer;
static bool hardware_running;

static void callback(void *arg, uint16_t reason, struct ap_buffer_s *apb, uint16_t status)
{
  (void)arg;
  assert(!in_irq && depth == 0 && scheduler_locked == 1);
  switch (reason)
    {
      case AUDIO_CALLBACK_DEQUEUE:
        assert(apb != NULL && (uintptr_t)apb->samp != hardware_pointer);
        if (status == OK)
          {
            struct audio_buf_desc_s desc = { .u.buffer = apb };
            assert(apb->nbytes == 640 && full_count < 3);
            /* Before publication neither premature free nor duplicate
             * requeue can acquire the APB, including an upper callback. */
            assert(device->ops->freebuffer(device, &desc) == -EBUSY);
            assert(device->ops->enqueuebuffer(device, apb) ==
                   (stop_requested ? -EPIPE : -EBUSY));
            received[full_count++] = apb;
          }
        else
          {
            assert(status == ECANCELED && apb->nbytes == 0 && !hardware_running);
            cancelled++;
          }
        break;
      case AUDIO_CALLBACK_IOERR:
        assert(apb == NULL && status == expected_error); errors++; break;
      case AUDIO_CALLBACK_COMPLETE:
        assert(apb == NULL && !hardware_running); complete++; break;
      default: assert(false);
    }
}

static void run_work(void)
{
  unsigned budget = 5;
  while (queued_work != NULL)
    {
      void (*fn)(void *) = queued_work;
      queued_work = NULL;
      assert(budget-- > 0);
      fn(work_arg);
    }
}

static void irq_event(unsigned ms, bool started, bool end, bool stopped)
{
  time_us = (uint64_t)ms * 1000;
  assert(irq_enabled);
  if (started || stopped)
    {
      /* END writes the old block; the next hardware pointer is latched
       * before STARTED, independent of whether its IRQ was serviced.
       */
      if (stopped) { hardware_pointer = 0; hardware_running = false; }
      else hardware_pointer = getreg32(NRF53_PDM_SAMPLE_PTR);
    }
  regs[0x100 / 4] = started;
  regs[0x104 / 4] = stopped;
  if (end) regs[0x108 / 4] = 1;
  if (!started && !stopped) return; /* END IRQ is deliberately disabled. */
  in_irq = true;
  assert(irq_handler(NRF53_IRQ_PDM, NULL, irq_arg) == 0);
  in_irq = false;
}

static void begin_session(unsigned submitted)
{
  struct audio_caps_s caps = { .ac_len = sizeof(caps), .ac_type = AUDIO_TYPE_INPUT,
                             .ac_subtype = AUDIO_FMT_PCM, .ac_channels = 1 };
  struct ap_buffer_info_s info;
  struct audio_buf_desc_s missing = { .numbytes = 640 };
  struct ap_buffer_s invalid = { .nmaxbytes = 639, .samp = (uint8_t *)dma_data[3] };
  unsigned count = starts;
  caps.ac_format.b[0] = AUDIO_SUBFMT_PCM_S16_LE;
  caps.ac_controls.hw[0] = 16000;
  caps.ac_controls.b[2] = 16;
  time_us = 0;
  full_count = cancelled = errors = complete = 0;
  assert(device->ops->reserve(device) == 0);
  assert(device->ops->reserve(device) == -EBUSY);
  caps.ac_channels = 2;
  assert(device->ops->configure(device, &caps) == -EINVAL);
  caps.ac_channels = 1;
  assert(device->ops->configure(device, &caps) == 0);
  assert(device->ops->ioctl(device, AUDIOIOC_GETBUFFERINFO, (unsigned long)&info) == 0);
  assert(info.nbuffers == 3 && info.buffer_size == 640);
  assert(device->ops->ioctl(device, AUDIOIOC_GETBUFFERINFO, 0) == -EINVAL);
  assert(device->ops->allocbuffer(device, &missing) == -EINVAL);
  assert(device->ops->freebuffer(device, &missing) == -EINVAL);
  assert(device->ops->start(device) == 0 && starts == count);
  assert(device->ops->enqueuebuffer(device, &invalid) == -EINVAL);
  invalid.nmaxbytes = 640;
  invalid.samp++;
  assert(device->ops->enqueuebuffer(device, &invalid) == -EINVAL);
  invalid.samp += 3;
  assert(device->ops->enqueuebuffer(device, &invalid) == -EINVAL);
  for (unsigned i = 0; i < submitted; i++)
    {
      buffers[i] = (struct ap_buffer_s){ .nmaxbytes = 640, .samp = (uint8_t *)dma_data[i] };
      assert(device->ops->enqueuebuffer(device, &buffers[i]) == 0);
      assert(device->ops->enqueuebuffer(device, &buffers[i]) == -EBUSY);
      invalid.samp = buffers[i].samp;
      assert(device->ops->enqueuebuffer(device, &invalid) == -EBUSY);
      if (i < 2) assert(starts == count);
    }
  if (submitted < 3) { assert(starts == count && !timer_running); return; }
  assert(starts == count + 1 && getreg32(NRF53_PDM_SAMPLE_MAXCNT) == 320);
  assert(regs[0x304 / 4] == 3 && timer_regs[0x508 / 4] == 3);
  assert(timer_regs[0x510 / 4] == 4 && timer_running);
  hardware_running = true;
  hardware_pointer = getreg32(NRF53_PDM_SAMPLE_PTR);
  assert(hardware_pointer != (uintptr_t)buffers[0].samp);
}

static void warmup(void)
{
  irq_event(1, true, false, false);
  irq_event(20, true, true, false);
  irq_event(40, true, true, false);
  assert(getreg32(NRF53_PDM_SAMPLE_PTR) == (uintptr_t)buffers[0].samp);
  irq_event(60, true, true, false);
  assert(hardware_pointer == (uintptr_t)buffers[0].samp);
  assert(getreg32(NRF53_PDM_SAMPLE_PTR) == (uintptr_t)buffers[1].samp);
  assert(full_count == 0 && queued_work == NULL);
}

static void finish_after_timeout(unsigned ms)
{
  struct audio_buf_desc_s desc = { .u.buffer = &buffers[2] };
  assert(device->ops->stop(device) == -ETIMEDOUT);
  assert(complete == 0 && device->ops->freebuffer(device, &desc) == -EBUSY);
  assert(device->ops->reserve(device) == -EBUSY);
  irq_event(ms, true, true, true); /* STOPPED takes precedence over partial data. */
  run_work();
  assert(complete == 1 && !timer_running && device->ops->stop(device) == 0);
  assert(device->ops->freebuffer(device, &desc) == sizeof(desc));
  assert(device->ops->release(device) == 0);
}

int main(void)
{
  device = nrf53_pdm_initialize(1, 2, true);
  assert(device != NULL && nrf53_pdm_initialize(1, 2, true) == NULL);
  device->upper = callback;
  assert(regs[0x504 / 4] == 0x0a000000 && regs[0x520 / 4] == 1);
  assert(regs[0x508 / 4] == 3 && regs[0x540 / 4] == 1 && regs[0x544 / 4] == 2);

  /* Cancellation of an armed session never enables DMA or its timer. */
  begin_session(2);
  assert(device->ops->stop(device) == 0);
  assert(complete == 1 && cancelled == 2 && !hardware_running);
  assert(device->ops->release(device) == 0);

  /* Normal joint and split events. Requeue only a delivered APB. */
  begin_session(3); warmup();
  irq_event(80, true, true, false); run_work();
  assert(full_count == 1 && received[0] == &buffers[0]);
  assert(device->ops->enqueuebuffer(device, received[0]) == 0);
  irq_event(100, false, true, false); run_work();
  assert(full_count == 1); /* No END callback or interrupt. */
  irq_event(100, true, false, false); run_work();
  assert(full_count == 2 && received[1] == &buffers[1]);
  finish_after_timeout(101);
  assert(full_count == 2 && cancelled == 2 && errors == 0);

  /* The consumer holds both returned APBs.  Never overwrite either. */
  begin_session(3); warmup();
  irq_event(80, true, true, false); run_work();
  irq_event(100, true, true, false); run_work();
  assert(full_count == 2 && errors == 1 && stops == 2);
  assert(getreg32(NRF53_PDM_SAMPLE_PTR) != (uintptr_t)buffers[0].samp);
  assert(getreg32(NRF53_PDM_SAMPLE_PTR) != (uintptr_t)buffers[1].samp);
  finish_after_timeout(101);
  assert(cancelled == 1 && errors == 1);

  /* Even after a previously delayed event, two coalesced boundaries fail
   * with no full APB from the ambiguous interval. */
  begin_session(3);
  irq_event(1, true, false, false);
  irq_event(20, true, true, false);
  irq_event(45, true, true, false);
  irq_event(72, true, true, false);
  irq_event(100, true, true, false); run_work();
  assert(full_count == 0 && errors == 1);
  finish_after_timeout(101);
  assert(cancelled == 3);

  /* Missing initial STARTED cannot authorize releasing the active pointer. */
  begin_session(3);
  irq_event(20, true, true, false); run_work();
  assert(full_count == 0 && errors == 1);
  finish_after_timeout(21);
  assert(cancelled == 3);
  /* Work queue rejection retains ownership and requests STOP.  STOPPED
   * retries task notification and reports the retained reason once. */
  begin_session(3); warmup();
  fail_work = 1;
  expected_error = EIO;
  irq_event(80, true, true, false);
  assert(queued_work == NULL && full_count == 0 && stop_requested);
  finish_after_timeout(81);
  assert(full_count == 1 && received[0] == &buffers[0]);
  assert(errors == 1 && cancelled == 2);
  /* A recording crosses the 32-bit 1 MHz TIMER2 wrap naturally, with
   * no reset of the absolute expected deadline or capture ownership. */
  begin_session(3); warmup();
  for (unsigned frame = 4; frame <= 214750; frame++)
    {
      full_count = 0;
      irq_event(frame * 20, true, true, false); run_work();
      assert(full_count == 1 && errors == 0 && !stop_requested);
      assert(device->ops->enqueuebuffer(device, received[0]) == 0);
    }
  finish_after_timeout(214750 * 20 + 1);
  assert(cancelled == 3 && errors == 0);

  /* Last close may discard the upper-half status even on timeout. No
   * callbacks may follow it, including an already deferred completion. */
  begin_session(3); warmup();
  irq_event(80, true, true, false); /* Keep the completed APB in HPWORK. */
  assert(device->ops->shutdown(device) == -ETIMEDOUT);
  assert(full_count == 0 && complete == 0 && errors == 0 && cancelled == 0);
  assert(device->ops->reserve(device) == -EBUSY);
  struct audio_buf_desc_s desc = { .u.buffer = &buffers[0] };
  assert(device->ops->freebuffer(device, &desc) == -EBUSY);
  irq_event(81, true, true, true); run_work();
  assert(full_count == 0 && complete == 0 && errors == 0 && cancelled == 0);
  assert(!timer_running && device->ops->freebuffer(device, &desc) == sizeof(desc));
  begin_session(0); /* Admission cleared only after delayed STOPPED. */
  assert(device->ops->shutdown(device) == 0 && complete == 0);
  assert(device->ops->reserve(device) == 0 && device->ops->release(device) == 0);
  puts("nRF53 PDM direct DMA ownership and STOPPED barrier passed");
  return 0;
}
