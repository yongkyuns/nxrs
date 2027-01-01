/* Compile the actual pinned codec routines with fault-injected I2S and work
 * queue boundaries. The queue stub enforces unique ownership of each APB.
 */
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define FAR
#define OK 0
#define LPWORK 0
#define AUDIOIOC_STOP 1
#define AUDIO_CALLBACK_DEQUEUE 1
#define AUDIO_CALLBACK_COMPLETE 2
#define AUDIO_CALLBACK_IOERR 3
#define ES7210_ADC12_MUTE_REG47 0x47
#define ES7210_ADC34_MUTE_REG48 0x48
#define ES7210_ADC_MUTE 1
#define audinfo(...) ((void)0)
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "check failed: %s at %d\n", #x, __LINE__); exit(1); } } while (0)
#define DEBUGASSERT(x) CHECK(x)

typedef int irqstate_t;
typedef struct ap_buffer_s {
  struct ap_buffer_s *next;
  unsigned nbytes, curbyte, returned;
} dq_entry_t;
struct dq_queue_s { dq_entry_t *head, *tail; };
static void dq_addlast(dq_entry_t *apb, struct dq_queue_s *queue) {
  CHECK(apb->next == NULL);
  if (queue->tail) queue->tail->next = apb;
  else queue->head = apb;
  queue->tail = apb;
}
static dq_entry_t *dq_remfirst(struct dq_queue_s *queue) {
  dq_entry_t *apb = queue->head;
  if (apb) {
    queue->head = apb->next;
    if (!queue->head) queue->tail = NULL;
    apb->next = NULL;
  }
  return apb;
}
static void dq_cat(struct dq_queue_s *from, struct dq_queue_s *to) {
  dq_entry_t *apb;
  while ((apb = dq_remfirst(from))) dq_addlast(apb, to);
}
static unsigned irq_depth;
static irqstate_t enter_critical_section(void) { return irq_depth++; }
static void leave_critical_section(irqstate_t flags) { CHECK(irq_depth == (unsigned)flags + 1); --irq_depth; }
static int nxmutex_lock(int *lock) { return 0; }
static int nxmutex_unlock(int *lock) { return 0; }
struct work_s { void (*worker)(void *); void *arg; };
static int work_queue(int qid, struct work_s *work, void (*worker)(void *), void *arg, int delay) {
  CHECK(qid == LPWORK);
  work->worker = worker;
  work->arg = arg;
  return 0;
}
static int work_cancel(int qid, struct work_s *work) { work->worker = NULL; return 0; }
static void run_work(struct work_s *work) {
  CHECK(work->worker);
  void (*fn)(void *) = work->worker;
  work->worker = NULL;
  fn(work->arg);
}
struct i2s_dev_s { int unused; };
struct audio_lowerhalf_s {
  void *priv;
  void (*upper)(void *, int, struct ap_buffer_s *, int
#ifdef CONFIG_AUDIO_MULTI_SESSION
                , void *
#endif
                );
};
struct es7210_dev_s {
  struct audio_lowerhalf_s dev;
  struct i2s_dev_s *i2s;
  struct dq_queue_s pendq, doneq;
  struct work_s work;
  int devlock, result;
  bool running, paused, inflight, work_pending, stopping, reserved, error_reported;
};
static void es7210_processdone(struct i2s_dev_s *, struct ap_buffer_s *, void *, int);
static void es7210_worker(void *);
static void es7210_returnbuffers(struct es7210_dev_s *);
static int es7210_writereg(struct es7210_dev_s *p, int reg, int value) { return 0; }
static int stop(struct es7210_dev_s *p);
static int release(struct es7210_dev_s *p);
static struct es7210_dev_s codec;
static struct i2s_dev_s i2s;
static struct ap_buffer_s buffers[3];
static unsigned calls, completes, errors, dequeues;
static bool fail_stop, stop_in_submit, stop_in_worker, fail_receive;
static struct ap_buffer_s *native_apb;
static int i2s_ioctl(struct i2s_dev_s *dev, int cmd) {
  CHECK(dev == &i2s && cmd == AUDIOIOC_STOP && !irq_depth);
  calls++;
  if (fail_stop) return -EAGAIN;
  if (native_apb) {
    struct ap_buffer_s *apb = native_apb;
    native_apb = NULL;
    es7210_processdone(dev, apb, &codec, -ECANCELED);
  }
  return OK;
}
static int i2s_receive(struct i2s_dev_s *dev, struct ap_buffer_s *apb,
                       void (*cb)(struct i2s_dev_s *, struct ap_buffer_s *, void *, int), void *arg, int timeout) {
  CHECK(dev == &i2s && cb == es7210_processdone && arg == &codec && !irq_depth);
  if (stop_in_submit) {
    stop_in_submit = false;
    CHECK(stop(&codec) == -EAGAIN && !calls && !completes && !dequeues);
  }
  if (fail_receive) return -EAGAIN;
  CHECK(!native_apb);
  native_apb = apb;
  return OK;
}
#define I2S_IOCTL(p,c,a) i2s_ioctl(p,c)
#define I2S_RECEIVE(p,b,c,a,t) i2s_receive(p,b,c,a,t)
@@SOURCE@@
static int stop(struct es7210_dev_s *p) {
#ifdef CONFIG_AUDIO_MULTI_SESSION
  return es7210_stop(&p->dev, NULL);
#else
  return es7210_stop(&p->dev);
#endif
}
static int release(struct es7210_dev_s *p) {
#ifdef CONFIG_AUDIO_MULTI_SESSION
  return es7210_release(&p->dev, NULL);
#else
  return es7210_release(&p->dev);
#endif
}
static void upper(void *arg, int reason, struct ap_buffer_s *apb, int result
#ifdef CONFIG_AUDIO_MULTI_SESSION
                  , void *session
#endif
                  ) {
  CHECK(arg == &codec && !irq_depth);
  if (reason == AUDIO_CALLBACK_DEQUEUE) {
    CHECK(apb && apb->returned++ == 0 && !completes);
    if (stop_in_worker) {
      stop_in_worker = false;
      CHECK(stop(&codec) == -EAGAIN && !calls && !completes);
    }
    if (!codec.running) {
      CHECK(es7210_enqueuebuffer(&codec.dev, &buffers[2]) == -EBUSY);
    }
    if (result < 0) CHECK(apb->nbytes == 0 && apb->curbyte == 0);
    dequeues++;
  } else if (reason == AUDIO_CALLBACK_IOERR) {
    CHECK(!apb && result < 0);
    errors++;
  } else {
    CHECK(reason == AUDIO_CALLBACK_COMPLETE && !apb && !result);
    completes++;
  }
}
static void finish_stop(unsigned expected) {
  CHECK(stop(&codec) == 0 && completes == 1 && dequeues == expected);
  CHECK(!native_apb && !codec.work.worker && !codec.pendq.head && !codec.doneq.head);
  CHECK(release(&codec) == 0 && !codec.reserved);
}
int main(int argc, char **argv) {
  CHECK(argc == 2);
  codec.dev = (struct audio_lowerhalf_s){&codec, upper};
  codec.i2s = &i2s;
  codec.running = codec.reserved = true;
  if (!strcmp(argv[1], "lower-stop")) {
    CHECK(es7210_enqueuebuffer(&codec.dev, &buffers[0]) == 0);
    codec.paused = true;
    CHECK(es7210_enqueuebuffer(&codec.dev, &buffers[1]) == 0);
    fail_stop = true;
    CHECK(stop(&codec) == -EAGAIN && calls == 1 && !completes && !dequeues);
    CHECK(native_apb == &buffers[0] && !buffers[1].returned);
    CHECK(es7210_enqueuebuffer(&codec.dev, &buffers[2]) == -EBUSY);
    CHECK(release(&codec) == -EBUSY && codec.reserved);
    fail_stop = false;
    finish_stop(2);
  } else if (!strcmp(argv[1], "submit-stop")) {
    stop_in_submit = true;
    CHECK(es7210_enqueuebuffer(&codec.dev, &buffers[0]) == 0);
    CHECK(native_apb == &buffers[0] && !calls && !completes);
    finish_stop(1);
  } else if (!strcmp(argv[1], "queued-stop")) {
    buffers[0].nbytes = 64;
    es7210_processdone(&i2s, &buffers[0], &codec, OK);
    CHECK(stop(&codec) == -EAGAIN && !calls && !dequeues && !completes);
    CHECK(codec.work.worker && !buffers[0].returned);
    run_work(&codec.work);
    CHECK(!dequeues && !completes);
    finish_stop(1);
  } else if (!strcmp(argv[1], "worker-stop")) {
    stop_in_worker = true;
    buffers[0].nbytes = 64;
    es7210_processdone(&i2s, &buffers[0], &codec, OK);
    run_work(&codec.work);
    CHECK(dequeues == 1 && !completes && !calls);
    finish_stop(1);
  } else if (!strcmp(argv[1], "receive-error")) {
    fail_receive = true;
    buffers[0].nbytes = buffers[1].nbytes = 64;
    CHECK(es7210_enqueuebuffer(&codec.dev, &buffers[0]) == 0);
    es7210_processdone(&i2s, &buffers[1], &codec, -EIO);
    CHECK(!dequeues && !errors && codec.work.worker);
    run_work(&codec.work);
    CHECK(dequeues == 2 && errors == 1 && !completes);
    CHECK(buffers[0].nbytes == 0 && buffers[1].nbytes == 0);
    finish_stop(2);
  } else {
    CHECK(false);
  }
  return 0;
}
