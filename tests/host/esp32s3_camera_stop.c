/* Actual patched camera functions, with controlled hardware acknowledgments.
 * This is a source/ownership regression, not a hardware bus timing model.
 */
#include <assert.h>
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <sys/time.h>
#include <syslog.h>
#include <time.h>
static void clock_systime_timespec(struct timespec *ts)
{ ts->tv_sec = 3; ts->tv_nsec = 250000000; }
#include "dma_registers.h"
#define IRAM_ATTR
#define OK 0
#define ESP_OK 0
#define ESP32S3_CAM_DMA_ALIGN 64
#define ESP32S3_CAM_DMA_BUFLEN 4096
#define ESP32S3_CAM_RAW_NODE 3840
#define ESP32S3_PERIPH_DMA_IN_CH0 66
#define ESP32S3_DMA_CTRL_OWN (1u << 31)
#define ESP32S3_DMA_CTRL_BUFLEN_S 0
#define ESP32S3_DMA_CTRL_BUFLEN_V 4095
#ifdef CONFIG_ESP32S3_CAM_VSYNC_FRAME_HIGH
#define ESP32S3_DMA_CTRL_DATALEN_S 12
#else
#define ESP32S3_DMA_CTRL_DATALEN_S 0
#endif
#define ESP32S3_DMA_CTRL_DATALEN_V 4095
#define IMGDATA_PIX_FMT_JPEG 1
#define LCD_CAM_CAM_VSYNC_INT_ST_M 1
#define LCD_CAM_CAM_VSYNC_INT_CLR_M 1
#define LCD_CAM_CAM_HS_INT_ST_M 2
#define LCD_CAM_CAM_HS_INT_CLR_M 2
#define LCD_CAM_CAM_VSYNC_INT_ENA_M 1
#define CONFIG_ESP32S3_CAM_VSYNC_PIN 1
#define CONFIG_ESP32S3_CAM_HREF_PIN 2
#define GPIO_MATRIX_CONST_ZERO_INPUT 0
#define CAM_H_ENABLE_IDX 0
#define CAM_V_SYNC_IDX 1
#define ESP32S3_IRQ_LCD_CAM 0
#define ESP32S3_PERIPH_LCD_CAM 0
#define ESP_IRQ_PRIORITY_DEFAULT 0
#define ESP_IRQ_TRIGGER_LEVEL 0
#define DEBUGASSERT assert
#define GET_GDMA_CH_REG(reg, chan) read_dma(reg, chan)
typedef unsigned irqstate_t;
struct imgdata_s { int unused; };
typedef void (*imgdata_capture_t)(int, uint32_t, const struct timeval *, void *);
struct esp32s3_dmadesc_s { uint32_t ctrl; struct esp32s3_dmadesc_s *next; uint8_t *pbuf; };
#ifdef CONFIG_ESP32S3_CAM_VSYNC_FRAME_HIGH
#define ESP32S3_DMA_CTRL_EOF (1u << 30)
#define ESP32S3_DMA_CTRL_ERREOF (1u << 28)
#define CAM_JPEG_DMA_ERRORS (DMA_IN_DSCR_EMPTY_CH0_INT_ST_M | DMA_IN_DSCR_ERR_CH0_INT_ST_M | DMA_IN_ERR_EOF_CH0_INT_ST_M)
#define CAM_JPEG_DMA_IRQS (CAM_JPEG_DMA_ERRORS | DMA_IN_SUC_EOF_CH0_INT_ST_M)
#define LPWORK 0
#define SET_GDMA_CH_BITS(reg, ch, bits) ((void)0)
#define CLR_GDMA_CH_BITS(reg, ch, bits) ((void)0)
struct work_s { void (*callback)(void *); void *arg; };
typedef int sem_t;
#endif
struct hw_s {
  struct { unsigned cam_vsync_int_ena; uint32_t val; } lc_dma_int_ena;
  struct { unsigned cam_vs_eof_en, cam_update; } cam_ctrl;
};
struct esp32s3_cam_s {
  struct imgdata_s data;
  struct hw_s *hw;
  bool irq_registered, vsync_irq_registered, gpio_vsync, jpeg_eof;
#ifdef CONFIG_ESP32S3_CAM_VSYNC_FRAME_HIGH
  uint8_t *jpeg_ring;
  unsigned jpeg_nodes, jpeg_desc_capacity, jpeg_read, jpeg_end;
  struct timeval jpeg_timestamp;
  struct work_s jpeg_work;
  bool jpeg_pending, jpeg_scheduled, jpeg_running, jpeg_joining, jpeg_waiting;
  bool jpeg_abort_retry, jpeg_publishing, jpeg_sync, jpeg_fault;
  sem_t jpeg_idle;
#endif
  bool capturing, stop_pending;
  int cpuint, dma_channel, lock;
  int dma_irq_cpu, copy_channel, copy_irq_cpu;
  uint32_t raw_eof_bytes, raw_nodes, staging_size, captured_nodes, copied_nodes;
  uint8_t *staging;
  struct esp32s3_dmadesc_s *copydesc;
  bool staged, copying, rx_done, copy_failed;
  struct esp32s3_dmadesc_s *dmadesc;
  uint8_t *fb;
  uint32_t fb_size;
  bool fb_allocated;
  uint8_t vsync_cnt;
  imgdata_capture_t cb;
  void *cb_arg;
  uint16_t width, height;
  uint32_t pixfmt;
};
static unsigned park, fifo, reset_fifo, reads, resets, releases, frees;
static unsigned callbacks, enables, irq_teardowns, stop_commands;
static int last_error;
static uint32_t last_length;
static unsigned cpu, irq_registrations;
static int irq_cpu = -1;
static bool stop_from_callback, continue_from_callback;
static unsigned gpio_disables, matrix_calls;
static bool vsync_high = true, rise_on_start;
static uint32_t read_dma(uint32_t reg, int channel)
{
  assert(channel == 2); assert(++reads <= 20);
  if (reg == DMA_IN_LINK_CH0_REG) return park;
  assert(reg == DMA_INFIFO_STATUS_CH0_REG); return fifo;
}
static irqstate_t spin_lock_irqsave(int *lock) { (void)lock; return 0; }
static void spin_unlock_irqrestore(int *lock, irqstate_t f) { (void)lock; (void)f; }
static irqstate_t rspin_lock_irqsave(int *lock) { return spin_lock_irqsave(lock); }
static void rspin_unlock_irqrestore(int *lock, irqstate_t f) { spin_unlock_irqrestore(lock, f); }
static void cam_ll_stop(struct hw_s *hw) { (void)hw; }
static void cam_ll_reset(struct hw_s *hw) { (void)hw; }
static void cam_ll_fifo_reset(struct hw_s *hw) { (void)hw; }
static void esp32s3_dma_disable(int ch, bool tx)
{
  assert(ch == 3 || (ch == 2 && !tx));
  if (ch == 2) stop_commands++;
}
static void esp32s3_dma_reset_channel(int ch, bool tx)
{ assert(ch == 2 && !tx); resets++; fifo = reset_fifo; }
static void esp32s3_dma_release(int ch) { assert(ch == 2); releases++; }
static void esp32s3_dma_enable_interrupt(int ch, bool tx, uint32_t mask, bool on)
{ (void)ch; (void)tx; (void)mask; (void)on; }
static void esp32s3_dma_clear_interrupt(int ch, bool tx, uint32_t mask)
{ (void)ch; (void)tx; (void)mask; }
static bool esp32s3_dma_is_idle(int ch, bool tx)
{ (void)tx; return ch == 2 && park != 0; }
static uint32_t esp32s3_dma_setup(struct esp32s3_dmadesc_s *desc, uint32_t n,
                                 uint8_t *buf, uint32_t len, bool tx, int ch)
{ (void)desc; (void)n; (void)buf; (void)tx; (void)ch; return len; }
static void cam_ll_clear_interrupt_status(struct hw_s *hw, unsigned s) { (void)hw; (void)s; }
static void cam_ll_set_recv_data_bytelen(struct hw_s *hw, unsigned s) { (void)hw; (void)s; }
static void cam_ll_enable_vsync_filter(struct hw_s *hw, bool v) { (void)hw; (void)v; }
static void cam_ll_enable_rgb_yuv_convert(struct hw_s *hw, bool v) { (void)hw; (void)v; }
static void cam_ll_enable_vsync_generate_eof(struct hw_s *hw, bool v) { (void)hw; (void)v; }
static void cam_ll_start(struct hw_s *hw)
{ (void)hw; if (rise_on_start) vsync_high = true; }
static unsigned cam_ll_get_interrupt_status(struct hw_s *hw) { (void)hw; return 1; }
static int esp_gpioread(int pin)
{ return pin == CONFIG_ESP32S3_CAM_VSYNC_PIN && vsync_high; }
static void esp_gpio_matrix_in(int pin, int sig, bool inv)
{ (void)pin; (void)sig; (void)inv; matrix_calls++; }
static void up_udelay(unsigned us) { (void)us; }
static void esp32s3_dma_load(void *desc, int ch, bool tx) { (void)desc; (void)ch; (void)tx; }
static void esp32s3_dma_enable(int ch, bool tx) { (void)ch; (void)tx; enables++; }
static bool esp32s3_ptr_extram(void *p) { (void)p; return false; }
static void up_invalidate_dcache(uintptr_t p, uintptr_t end) { (void)p; (void)end; }
static void up_flush_dcache(uintptr_t p, uintptr_t end) { (void)p; (void)end; }
static unsigned cam_jpeg_length(void *p, unsigned len) { (void)p; return len; }
static int esp32s3_cam_dmasetup(struct esp32s3_cam_s *p) { p->dma_channel = 2; return 0; }
static int esp_setup_irq(int source, int priority, int trigger,
                         int (*handler)(int, void *, void *), void *arg)
{
  (void)source; (void)priority; (void)trigger; (void)handler; (void)arg;
  if (irq_cpu >= 0) return -EINVAL;
  irq_cpu = cpu;
  irq_registrations++;
  return 0;
}
static int gpio_intr_disable(int pin)
{ assert(pin == CONFIG_ESP32S3_CAM_VSYNC_PIN); gpio_disables++; return ESP_OK; }
static void up_enable_irq(int irq) { (void)irq; }
static void up_disable_irq(int irq) { (void)irq; }
static void esp_teardown_irq(int p, int irq)
{
  (void)p; (void)irq;
  if (irq_cpu == (int)cpu) {
    irq_cpu = -1;
    irq_teardowns++;
  }
}
static int esp_teardown_irq_on_cpu(int source, int owner)
{ (void)source; (void)owner; return 0; }
static void kmm_free(void *p) { if (p) frees++; }
#ifdef CONFIG_ESP32S3_CAM_VSYNC_FRAME_HIGH
static uintptr_t jpeg_desc;
static unsigned scheduler_locks;
static irqstate_t rspin_lock_irqsave_nopreempt(int *lock)
{ irqstate_t flags = rspin_lock_irqsave(lock); ++scheduler_locks; return flags; }
static void rspin_unlock_irqrestore_nopreempt(int *lock, irqstate_t f)
{ assert(scheduler_locks > 0); rspin_unlock_irqrestore(lock, f); --scheduler_locks; }
static uint32_t esp32s3_dma_get_interrupt(int ch, bool tx)
{ assert(ch == 2 && !tx); return DMA_IN_SUC_EOF_CH0_INT_ST_M; }
static uintptr_t esp32s3_dma_get_desc_addr(int ch, bool tx)
{ assert(ch == 2 && !tx); return jpeg_desc; }
static void cam_ll_enable_stop_signal(struct hw_s *hw, bool on) { (void)hw; (void)on; }
static void kumm_free(void *p) { kmm_free(p); }
static int nxsem_post(sem_t *sem) { assert(scheduler_locks > 0); ++*sem; return 0; }
static int nxsem_wait_uninterruptible(sem_t *sem)
{ assert(*sem > 0); --*sem; return 0; }
static int work_queue(int queue, struct work_s *work, void (*callback)(void *),
                      void *arg, int delay)
{ (void)queue; (void)delay; assert(!work->callback); work->callback = callback; work->arg = arg; return 0; }
static int work_cancel_sync(int queue, struct work_s *work)
{ (void)queue; work->callback = NULL; return 0; }
static void run_work(struct work_s *work)
{ void (*callback)(void *) = work->callback; assert(callback); work->callback = NULL; callback(work->arg); assert(scheduler_locks == 0); }
#endif
static int esp32s3_cam_stop_capture(struct imgdata_s *data);
#include "camera_stop.inc"
static void capture_done(int error, uint32_t len, const struct timeval *ts, void *arg)
{
  last_length = len;
#ifdef TEST_STAGED
  assert(ts && ts->tv_sec == 3 && ts->tv_usec == 250000);
#else
  (void)ts;
#endif
  struct esp32s3_cam_s *p = arg;
#ifdef CONFIG_ESP32S3_CAM_VSYNC_FRAME_HIGH
  if (p->jpeg_running) assert(scheduler_locks > 0);
#endif
  callbacks++;
  last_error = error;
  if (stop_from_callback) assert(esp32s3_cam_stop_capture(&p->data) == 0);
  else if (!continue_from_callback) p->capturing = false;
}
int main(int argc, char **argv)
{
  assert(argc == 2);
  struct hw_s hw = {0};
  struct esp32s3_dmadesc_s descriptor = {.ctrl = 2};
  uint8_t buffer[64];
  struct esp32s3_cam_s p = {.hw = &hw, .dma_channel = 2, .capturing = true,
    .copy_channel = -1, .dma_irq_cpu = -1, .copy_irq_cpu = -1,
    .cb = capture_done, .dmadesc = &descriptor, .fb = buffer, .fb_size = 64,
    .fb_allocated = true, .width = 1, .height = 1, .vsync_cnt = 1};
  p.cb_arg = &p;
  unsigned empty = DMA_INFIFO_EMPTY_L1_CH0 | DMA_INFIFO_EMPTY_L2_CH0 | DMA_INFIFO_EMPTY_L3_CH0;
  reset_fifo = empty;
  switch (atoi(argv[1])) {
    case 0: /* Delayed PARK: one snapshot, no reset/free, then explicit retry. */
      assert(esp32s3_cam_stop_capture(&p.data) == -EAGAIN);
      assert(!p.capturing && !p.cb && !p.cb_arg && p.stop_pending);
      assert(reads == 1 && resets == 0 && frees == 0 && releases == 0);
      park = DMA_INLINK_PARK_CH0;
      assert(esp32s3_cam_stop_capture(&p.data) == 0 && !p.stop_pending);
      assert(reads == 4 && resets == 1 && stop_commands == 2);
      break;
    case 1: /* Every FIFO level participates in the abort acknowledgment. */
      park = DMA_INLINK_PARK_CH0;
      for (unsigned bit = 1; bit <= 5; bit += 2) {
        reset_fifo = empty & ~(1u << bit); reads = 0;
        assert(esp32s3_cam_stop_capture(&p.data) == -EAGAIN && p.stop_pending);
        assert(reads == 3 && releases == 0 && frees == 0);
      }
      reset_fifo = empty;
      assert(esp32s3_cam_stop_capture(&p.data) == 0);
      break;
    case 2: /* Failed uninit retains IRQ context, channel and both allocations. */
      assert(esp32s3_cam_uninit(&p.data) == -EAGAIN);
      assert(p.dmadesc == &descriptor && p.fb == buffer && p.dma_channel == 2);
      assert(frees == 0 && releases == 0 && irq_teardowns == 0);
      park = DMA_INLINK_PARK_CH0;
      assert(esp32s3_cam_uninit(&p.data) == 0);
      assert(!p.dmadesc && !p.fb && p.dma_channel == -1);
      assert(frees == 2 && releases == 1 && irq_teardowns == 0);
      break;
    case 3: /* An ISR cannot publish/rearm pending DMA storage. */
      assert(cam_interrupt(0, NULL, &p) == -EAGAIN);
      assert(!p.capturing && !p.cb && callbacks == 0 && enables == 0);
      assert(cam_interrupt(0, NULL, &p) == 0 && callbacks == 0);
      park = DMA_INLINK_PARK_CH0;
      assert(esp32s3_cam_stop_capture(&p.data) == 0);
      break;
    case 4: /* Acknowledged frame still publishes once, without rearming after stop. */
      park = DMA_INLINK_PARK_CH0;
      stop_from_callback = true;
      assert(cam_interrupt(0, NULL, &p) == 0);
      assert(callbacks == 1 && enables == 0 && !p.capturing);
      break;
    case 5: /* Closing on CPU 1 must leave a usable camera on CPU 0. */
      park = DMA_INLINK_PARK_CH0;
      assert(esp32s3_cam_config(&p) == 0);
      cpu = 1;
      assert(esp32s3_cam_uninit(&p.data) == 0);
      cpu = 0;
      assert(esp32s3_cam_config(&p) == 0);
      assert(irq_registrations == 1 && releases == 1);
      assert(hw.lc_dma_int_ena.val == 0);
      break;
#ifdef TEST_STAGED
    case 6: { /* Reject a ring slot when capture reaches its next reuse. */
      struct esp32s3_dmadesc_s nodes[10] = {0};
      p.dmadesc = nodes;
      p.raw_nodes = 10;
      p.staging_size = 8 * ESP32S3_CAM_RAW_NODE;
      assert(!cam_copy_late(&p));
      nodes[7].ctrl = ESP32S3_CAM_RAW_NODE;
      assert(cam_copy_late(&p));
      p.copied_nodes = 1;
      assert(!cam_copy_late(&p));
      nodes[8].ctrl = ESP32S3_CAM_RAW_NODE;
      assert(cam_copy_late(&p));
      break;
    }
    case 7: /* A copy missing its next whole frame boundary is invalid. */
      park = DMA_INLINK_PARK_CH0;
      p.staged = p.gpio_vsync = true;
      p.rx_done = true;
      p.vsync_cnt = 2;
      stop_from_callback = true;
      cam_gpio_interrupt(&p);
      assert(callbacks == 1 && last_error == EIO && !p.capturing);
      break;
    case 8: /* A stalled memory DMA must acknowledge stop before release. */
      park = DMA_INLINK_PARK_CH0;
      p.staged = p.gpio_vsync = true;
      p.rx_done = true;
      p.copying = true;
      p.copy_channel = 3;
      p.vsync_cnt = 2;
      cam_gpio_interrupt(&p);
      assert(callbacks == 0 && !p.capturing && !p.cb && p.copying);
      assert(esp32s3_cam_uninit(&p.data) == -EAGAIN);
      assert(p.dmadesc == &descriptor && p.fb == buffer && frees == 0);
      break;
    case 9: /* A high VSYNC level after the last copy is still the same frame. */
      park = DMA_INLINK_PARK_CH0;
      p.staged = p.rx_done = p.gpio_vsync = true;
      p.raw_eof_bytes = ESP32S3_CAM_RAW_NODE;
      p.raw_nodes = p.captured_nodes = p.copied_nodes = 1;
      continue_from_callback = true;
      assert(cam_stage_progress(&p) == 0);
      assert(callbacks == 1 && last_error == 0 && enables == 0 && p.vsync_cnt == 0);
      /* A controller-generated synthetic edge cannot arm staged capture. */
      assert(cam_interrupt(0, NULL, &p) == 0 && enables == 0);
      cam_gpio_interrupt(&p);
      assert(callbacks == 1 && enables == 1 && p.vsync_cnt == 1);
      break;
    case 10: /* Retiring a staged stream masks the physical edge source. */
      park = DMA_INLINK_PARK_CH0;
      p.staged = p.vsync_irq_registered = p.gpio_vsync = true;
      assert(esp32s3_cam_stop_capture(&p.data) == 0 && gpio_disables == 1);
      cam_gpio_interrupt(&p);
      assert(callbacks == 0 && enables == 0 && !p.capturing);
      break;
    case 11: /* A subsequent direct-DMA buffer keeps the same physical edge. */
      park = DMA_INLINK_PARK_CH0;
      p.gpio_vsync = true;
      p.staged = false;
      p.vsync_cnt = 0;
      assert(cam_interrupt(0, NULL, &p) == 0 && enables == 0);
      cam_gpio_interrupt(&p);
      assert(enables == 1 && callbacks == 0 && p.vsync_cnt == 1);
      break;
    case 12: /* A delayed falling edge cannot arm in an active image. */
      park = DMA_INLINK_PARK_CH0;
      p.staged = p.gpio_vsync = true;
      p.raw_eof_bytes = ESP32S3_CAM_RAW_NODE;
      p.vsync_cnt = 0;
      cam_gpio_interrupt(&p);
      assert(enables == 0 && p.vsync_cnt == 0 && matrix_calls == 0);
      vsync_high = false;
      cam_gpio_interrupt(&p);
      assert(enables == 1 && p.vsync_cnt == 1 && matrix_calls == 0);
      break;
    case 13: /* A rising edge during arm rejects the incomplete frame. */
      park = DMA_INLINK_PARK_CH0;
      p.staged = p.gpio_vsync = true;
      p.raw_eof_bytes = ESP32S3_CAM_RAW_NODE;
      p.vsync_cnt = 0;
      vsync_high = false;
      rise_on_start = true;
      cam_gpio_interrupt(&p);
      assert(enables == 1 && p.vsync_cnt == 0 && callbacks == 0);
      assert(!p.stop_pending && p.capturing && matrix_calls == 0);
      rise_on_start = vsync_high = false;
      cam_gpio_interrupt(&p);
      assert(enables == 2 && p.vsync_cnt == 1 && matrix_calls == 0);
      break;
#ifdef CONFIG_ESP32S3_CAM_VSYNC_FRAME_HIGH
    case 14: /* EOF schedules one worker; first complete extent is discarded. */
    case 15: /* A later EOF publishes only in the worker and can stop there. */
      {
        struct esp32s3_dmadesc_s ring[2] = {0};
        uint8_t jpeg[2 * ESP32S3_CAM_RAW_NODE] = {0};
        park = DMA_INLINK_PARK_CH0;
        p.dmadesc = ring;
        p.jpeg_ring = jpeg;
        p.jpeg_nodes = 2;
        p.pixfmt = IMGDATA_PIX_FMT_JPEG;
        cam_jpeg_reset_ring(&p);
        ring[0].ctrl = ESP32S3_DMA_CTRL_EOF | (8u << ESP32S3_DMA_CTRL_DATALEN_S);
        jpeg_desc = (uintptr_t)&ring[0];
        assert(cam_raw_interrupt(0, NULL, &p) == 0);
        assert(callbacks == 0 && p.jpeg_pending && p.jpeg_scheduled);
        assert(!(ring[0].ctrl & ESP32S3_DMA_CTRL_OWN));
        run_work(&p.jpeg_work);
        assert(ring[0].ctrl & ESP32S3_DMA_CTRL_OWN);
        assert(callbacks == 0 && p.capturing && p.jpeg_sync && !p.jpeg_scheduled);
        if (atoi(argv[1]) == 15)
          {
            jpeg[ESP32S3_CAM_RAW_NODE] = 0x5a;
            ring[1].ctrl = ESP32S3_DMA_CTRL_EOF | (8u << ESP32S3_DMA_CTRL_DATALEN_S);
            jpeg_desc = (uintptr_t)&ring[1];
            assert(cam_raw_interrupt(0, NULL, &p) == 0);
            assert(callbacks == 0 && p.jpeg_scheduled);
            stop_from_callback = true;
            run_work(&p.jpeg_work);
            assert(callbacks == 1 && last_error == 0 && last_length == 8);
            assert(buffer[0] == 0x5a && (ring[1].ctrl & ESP32S3_DMA_CTRL_OWN));
            assert(!p.capturing && !p.jpeg_scheduled && !p.jpeg_running);
          }
        break;
      }
    case 16: /* Posting the worker's join notification must defer preemption. */
      p.capturing = false;
      p.jpeg_scheduled = p.jpeg_waiting = true;
      cam_jpeg_worker(&p);
      assert(p.jpeg_idle == 1 && !p.jpeg_waiting && !p.jpeg_running);
      assert(!p.jpeg_scheduled && scheduler_locks == 0);
      break;
#endif
#endif
    default: return 2;
  }
  return 0;
}
