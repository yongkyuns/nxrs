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

#define FAR
#define OK 0
#define begin_packed_struct
#define end_packed_struct __attribute__((packed))
typedef unsigned irqstate_t;
typedef struct { int live; int signs; } sem_t;
struct rpmsg_endpoint { int unused; };
static unsigned critical, posts, releases;
static int mode;
enum { SUCCESS, TIMEOUT, SEND_ERROR, CANCEL, CANCEL_BEFORE_SEND, SMALL_BUFFER, NESTED };
static irqstate_t enter_critical_section(void) { return critical++; }
static void leave_critical_section(irqstate_t flags) { assert(critical == flags + 1); critical = flags; }
static int nxsem_init(sem_t *sem, int shared, int count)
{ (void)shared; *sem = (sem_t){1, count}; return 0; }
static int nxsem_destroy(sem_t *sem) { assert(sem->live); sem->live = 0; return 0; }
static int rpmsg_post(struct rpmsg_endpoint *ept, sem_t *sem)
{ (void)ept; assert(sem->live); posts++; sem->signs++; return 0; }
static int rpmsg_send_nocopy(struct rpmsg_endpoint *, void *, int);
static void *rpmsg_get_tx_payload_buffer(struct rpmsg_endpoint *, uint32_t *, bool);
static bool is_rpmsg_ept_ready(struct rpmsg_endpoint *ept) { return ept != NULL; }
static int rpmsg_wait(struct rpmsg_endpoint *, sem_t *);
static void rpmsg_release_tx_buffer(struct rpmsg_endpoint *ept, void *msg)
{ (void)ept; (void)msg; releases++; }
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
#include "rpmsghci-functions.h"
static struct rpmsg_endpoint ept;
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
  (void)wait;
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

int main(void)
{
  struct rpmsghci_header_s msg = {0};
#ifdef STOCK
  assert(request(&msg) == 0); /* Wrong: the peer returned -ERANGE. */
#else
  assert(request(&msg) == -ENOTCONN);
  rpmsghci_bound(&pending);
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
