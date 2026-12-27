/* SPDX-License-Identifier: MIT */
/* Exercise the actual native request and reply functions with forced reuse
 * of the transferred OpenAMP buffer and delayed/duplicate replies.
 */
#include <assert.h>
#include <errno.h>
#include <stdint.h>
#include <stdbool.h>
#include <limits.h>
#include <string.h>
#include <time.h>

#define FAR
#define OK 0
#define begin_packed_struct
#define end_packed_struct __attribute__((packed))
typedef unsigned irqstate_t;
typedef struct { int live; int signs; } sem_t;
struct rpmsg_device { int lock; };
struct rpmsg_endpoint { uint32_t addr, dest_addr; bool ready; struct rpmsg_device *rdev; };
#ifndef STOCK
struct rpmsg_s { bool closing; unsigned active; sem_t idle; };
static struct rpmsg_device test_rdev;
static struct rpmsg_s transport = {.idle = {1, 0}};
static struct rpmsg_s *rpmsg_get_by_rdev(struct rpmsg_device *rdev)
{ assert(rdev == NULL || rdev == &test_rdev); return rdev ? &transport : NULL; }
#define atomic_read(p) (*(p))
#define DEBUGASSERT assert
static void metal_mutex_acquire(int *lock) { assert(*lock == 0); *lock = 1; }
static void metal_mutex_release(int *lock) { assert(*lock == 1); *lock = 0; }
#endif
static unsigned critical, posts, releases;
static int mode;
enum { SUCCESS, TIMEOUT, SEND_ERROR, CANCEL, CANCEL_BEFORE_SEND, SMALL_BUFFER, NESTED, NO_BUFFER, CREDIT_DELAY, READY_DELAY, STALE_READY, RETIRE_WHILE_WAIT };
static irqstate_t enter_critical_section(void) { return critical++; }
static void leave_critical_section(irqstate_t flags) { assert(critical == flags + 1); critical = flags; }
static int nxsem_init(sem_t *sem, int shared, int count)
{ (void)shared; *sem = (sem_t){1, count}; return 0; }
static int nxsem_destroy(sem_t *sem) { assert(sem->live); sem->live = 0; return 0; }
static int rpmsg_post(struct rpmsg_endpoint *ept, sem_t *sem)
{ (void)ept; assert(sem->live); posts++; sem->signs++; return 0; }
static int rpmsg_send_nocopy(struct rpmsg_endpoint *, void *, int);
static void *rpmsg_get_tx_payload_buffer(struct rpmsg_endpoint *, uint32_t *, bool);
static bool is_rpmsg_ept_ready(struct rpmsg_endpoint *ept) { return ept && ept->ready; }
static uint32_t now_ms;
static void clock_systime_timespec(struct timespec *ts)
{ *ts = (struct timespec){ now_ms / 1000, (now_ms % 1000) * 1000000L }; }
#ifndef CLOCK_MONOTONIC
#define CLOCK_MONOTONIC 1
#endif
static void clock_timespec_add(const struct timespec *a, const struct timespec *b, struct timespec *out)
{
  long ns = a->tv_nsec + b->tv_nsec;
  *out = (struct timespec){a->tv_sec + b->tv_sec + ns / 1000000000L, ns % 1000000000L};
}
static int clock_timespec_compare(const struct timespec *a, const struct timespec *b)
{ return a->tv_sec == b->tv_sec ? (int)(a->tv_nsec - b->tv_nsec) : (a->tv_sec > b->tv_sec ? 1 : -1); }
static int nxsem_get_value(sem_t *sem, int *count) { *count = sem->signs; return 0; }
static int nxsem_post(sem_t *sem) { assert(sem->live); sem->signs++; return 0; }
static int nxsem_clockwait_uninterruptible(sem_t *, int, const struct timespec *);
static int rpmsg_clockwait(struct rpmsg_endpoint *, sem_t *, const struct timespec *);
static int rpmsg_reserve_tx(struct rpmsg_endpoint *, void **, uint32_t *, sem_t *, const struct timespec *);
static int rpmsg_return_tx(struct rpmsg_endpoint *ept, void *msg);
static int rpmsg_send_offchannel_nocopy(struct rpmsg_endpoint *ept, uint32_t src,
                                     uint32_t dst, void *msg, int len)
{ (void)src; (void)dst; return rpmsg_send_nocopy(ept, msg, len); }
static int rpmsg_wait(struct rpmsg_endpoint *, sem_t *);
static void rpmsg_release_tx_buffer(struct rpmsg_endpoint *ept, void *msg)
{ (void)ept; (void)msg; releases++; }
static int rpmsg_return_tx(struct rpmsg_endpoint *ept, void *msg)
{ rpmsg_release_tx_buffer(ept, msg); return 0; }
#include "rpmsghci-types.h"
#ifdef STOCK
struct rpmsghci_s { struct rpmsg_endpoint ept; };
#include "rpmsghci-functions.h"
static struct rpmsghci_s client;
#define ENDPOINT (&client.ept)
static int reply(struct rpmsghci_header_s *msg, size_t len)
{ return rpmsghci_default_handler(ENDPOINT, msg, len, 0, &client); }
static int request(struct rpmsghci_header_s *msg)
{ return rpmsghci_send(&client, RPMSGHCI_SEND, msg, sizeof(*msg)); }
#else
#include "rpmsg-retirement-functions.h"
#include "rpmsghci-functions.h"
static struct rpmsg_endpoint ept = {.rdev = &test_rdev};
static struct rpmsghci_pending_s pending;
#define ENDPOINT (&ept)
static int reply(struct rpmsghci_header_s *msg, size_t len)
{ return rpmsghci_ack(ENDPOINT, &pending, msg, len); }
static int request(struct rpmsghci_header_s *msg)
{ return rpmsghci_request(ENDPOINT, &pending, RPMSGHCI_SEND, 1, msg, sizeof(*msg)); }
#endif

static struct rpmsghci_header_s response;
#ifndef STOCK
static uint8_t tx[64];
static void *rpmsg_get_tx_payload_buffer(struct rpmsg_endpoint *endpoint,
                                         uint32_t *space, bool wait)
{
  assert(!wait);
  if (mode == NO_BUFFER) return NULL;
  if (mode == CANCEL_BEFORE_SEND)
    {
      rpmsghci_cancel(endpoint, &pending);
      rpmsghci_bound(&pending);
    }
  *space = mode == SMALL_BUFFER ? 1 : sizeof(tx);
  return tx;
}
#else
static void *rpmsg_get_tx_payload_buffer(struct rpmsg_endpoint *endpoint,
                                         uint32_t *space, bool wait)
{ (void)endpoint; (void)space; (void)wait; return NULL; }
#endif

static int rpmsg_send_nocopy(struct rpmsg_endpoint *endpoint, void *msg, int len)
{
  (void)endpoint;
  if (mode == SEND_ERROR) return -EIO;
  memcpy(&response, msg, sizeof(response));
  response.result = -ERANGE;
  /* OpenAMP can reuse the original buffer as soon as it takes ownership. */
  memset(msg, 0, len);
  return len;
}

static int rpmsg_wait(struct rpmsg_endpoint *endpoint, sem_t *sem)
{
  (void)endpoint;
  if (mode == TIMEOUT) return -ETIMEDOUT;
#ifndef STOCK
  if (mode == RETIRE_WHILE_WAIT)
    {
      assert(transport.active == 1);
      transport.closing = true;
      return -ETIMEDOUT;
    }
  if (mode == CANCEL)
    {
      rpmsghci_cancel(endpoint, &pending);
      return 0;
    }
  if (mode == NESTED)
    {
      struct rpmsghci_header_s outer = response;
      struct rpmsghci_header_s nested = {0};
      mode = SUCCESS;
      assert(request(&nested) == -ERANGE);
      assert(response.cookie != outer.cookie);
      response = outer;
    }
  struct rpmsghci_header_s wrong = response;
  wrong.cookie++;
  assert(reply(&wrong, sizeof(wrong)) == 0 && !sem->signs);
  wrong = response;
  wrong.command++;
  assert(reply(&wrong, sizeof(wrong)) == 0 && !sem->signs);
  assert(reply(&response, sizeof(response) - 1) == -EINVAL && !sem->signs);
#endif
  assert(reply(&response, sizeof(response)) == 0 && sem->signs == 1);
#ifndef STOCK
  assert(reply(&response, sizeof(response)) == 0 && sem->signs == 1);
#endif
  return 0;
}

static int rpmsg_reserve_tx(struct rpmsg_endpoint *endpoint, void **buffer,
                            uint32_t *space, sem_t *cancel,
                            const struct timespec *deadline)
{
  (void)cancel;
  if (mode == NO_BUFFER)
    {
      now_ms = deadline->tv_sec * 1000 + deadline->tv_nsec / 1000000;
      *buffer = NULL;
      return -ETIMEDOUT;
    }
  if (mode == CREDIT_DELAY) now_ms += 100;
  *buffer = rpmsg_get_tx_payload_buffer(endpoint, space, false);
  return *buffer ? 0 : -EAGAIN;
}

static int rpmsg_clockwait(struct rpmsg_endpoint *endpoint, sem_t *sem,
                           const struct timespec *deadline)
{
  struct timespec now;
  clock_systime_timespec(&now);
#ifndef STOCK
  uint32_t end = deadline->tv_sec * 1000 + deadline->tv_nsec / 1000000;
  assert(end - now_ms == (mode == CREDIT_DELAY ? 1900u : 2000u));
#endif
  return rpmsg_wait(endpoint, sem);
}

static int nxsem_clockwait_uninterruptible(sem_t *sem, int clockid,
                                           const struct timespec *deadline)
{
  assert(clockid == CLOCK_MONOTONIC);
  uint32_t end = deadline->tv_sec * 1000 + deadline->tv_nsec / 1000000;
#ifndef STOCK
  if (mode == READY_DELAY)
    {
      now_ms += 20;
      ept.ready = true;
      rpmsghci_bound(&pending);
      rpmsghci_ready_changed(&pending);
    }
  else if (mode == STALE_READY && now_ms + 10 < end)
    {
      now_ms += 10;
      rpmsghci_ready_changed(&pending);
    }
#endif
  if (sem->signs)
    {
      sem->signs--;
      return 0;
    }
  now_ms = end;
  return -ETIMEDOUT;
}

int main(void)
{
  struct rpmsghci_header_s msg = {0};
#ifdef STOCK
  assert(request(&msg) == 0); /* Wrong: the peer returned -ERANGE. */
#else
  assert(request(&msg) == -ENOTCONN);
  mode = STALE_READY;
  assert(rpmsghci_wait_bound(&ept, &pending, 50) == -ETIMEDOUT);
  assert(now_ms == 50 && pending.ready_waiter == NULL);
  mode = READY_DELAY;
  assert(rpmsghci_wait_bound(&ept, &pending, 50) == 0);
  assert(now_ms == 70 && pending.ready_waiter == NULL);
  mode = NO_BUFFER;
  assert(request(&msg) == -ETIMEDOUT && now_ms == 2070);
  mode = CREDIT_DELAY;
  assert(request(&msg) == -ERANGE && now_ms == 2170);
  mode = SUCCESS;
  assert(request(&msg) == -ERANGE);
  mode = TIMEOUT;
  assert(request(&msg) == -ETIMEDOUT);
  unsigned before = posts;
  assert(reply(&response, sizeof(response)) == 0 && posts == before);
  mode = SEND_ERROR;
  assert(request(&msg) == -EIO && releases == 1);
  mode = CANCEL;
  assert(request(&msg) == -ENOTCONN);
  assert(request(&msg) == -ENOTCONN);
  rpmsghci_bound(&pending);
  mode = CANCEL_BEFORE_SEND;
  assert(request(&msg) == -ENOTCONN && releases == 2);
  mode = SMALL_BUFFER;
  assert(request(&msg) == -EMSGSIZE && releases == 3);
  mode = NESTED;
  assert(request(&msg) == -ERANGE);
  mode = RETIRE_WHILE_WAIT;
  assert(request(&msg) == -ENOTCONN && transport.active == 0);
  assert(request(&msg) == -ENOTCONN && transport.active == 0);
  transport.closing = false;
  mode = SUCCESS;
  assert(request(&msg) == -ERANGE && transport.active == 0);
  struct rpmsg_device *lease = rpmsg_acquire(&ept);
  assert(lease == &test_rdev && transport.active == 1);
  transport.closing = true;
  struct timespec deadline;
  clock_systime_timespec(&deadline);
  deadline.tv_sec++;
  assert(rpmsg_device_drain(&transport, &deadline) == -ETIMEDOUT);
  assert(transport.active == 1 && rpmsg_acquire(&ept) == NULL);
  rpmsg_release(lease);
  assert(rpmsg_device_drain(&transport, &deadline) == 0);
  transport.closing = false;
  for (int i = 0; i < RPMSGHCI_MAX_PENDING; i++)
    {
      assert(pending.slots[i] == NULL);
      pending.slots[i] = (void *)&msg;
    }
  assert(request(&msg) == -EBUSY && releases == 3);
#endif
  assert(critical == 0);
  return 0;
}
