/* SPDX-License-Identifier: MIT */
/* Host witness for extracted NuttX Bluetooth ACL credit accounting. */
#include <assert.h>
#include <errno.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define FAR
#define CODE
#define UNUSED(value) ((void)(value))
#define OK 0
#define BT_CONN_TX "bt-tx"
#define BT_DUMMY 0
#define BT_NORMAL_PRIO 0
#define SEM_PRIO_NONE 0
#define CONFIG_BLUETOOTH_MAX_CONN 2
#define CONFIG_BLUETOOTH_TXCONN_NMSGS 4
#define CONFIG_BLUETOOTH_TXCONN_PRIORITY 100
#define CONFIG_BLUETOOTH_TXCONN_STACKSIZE 1024
#define O_RDWR 0
#define O_CREAT 0
#define O_CLOEXEC 0
#define DEBUGASSERT(condition) assert(condition)
#define wlinfo(...) ((void)0)
#define wlerr(...) ((void)0)
#define wlwarn(...) ((void)0)
#define BT_LE162HOST(value) (value)

typedef unsigned int irqstate_t;
typedef void (*bt_conn_tx_ready_t)(uint16_t handle);
struct bt_buf_s { uint8_t *data; size_t len; };
struct bt_queue_s
{
  unsigned int dummy_wakeups;
  unsigned int queued;
  struct bt_queue_s *f_inode;
};
struct bt_conn_s;
enum bt_conn_state_e
{
  BT_CONN_DISCONNECTED,
  BT_CONN_CONNECT_SCAN,
  BT_CONN_CONNECT,
  BT_CONN_ADMITTING,
  BT_CONN_CONNECTED,
  BT_CONN_DISCONNECT
};
struct bt_conn_s
{
  enum bt_conn_state_e state;
  uint16_t pending_pkts;
  bt_conn_tx_ready_t notify_tx_ready;
  uint16_t handle;
  unsigned int refs;
  struct bt_queue_s tx_queue;
};

#include "bt-connection-credit-types.h"

static struct
{
  unsigned int le_pkts_sem;
  void *btdev;
} g_btdev;

static struct bt_conn_s g_conns[CONFIG_BLUETOOTH_MAX_CONN];

#ifdef EXPECT_BASELINE_CREDIT_LEAK
static struct
{
  struct bt_conn_s *conn;
  unsigned int sync_sem;
} g_conn_handoff = {.sync_sem = 1};
#else
struct conn_worker_s
{
  unsigned int session;
  unsigned int credit;
  bool waiting_credit;
  int pid;
};
static struct conn_worker_s g_conn_workers[CONFIG_BLUETOOTH_MAX_CONN];
static uint8_t g_conn_stacks[CONFIG_BLUETOOTH_MAX_CONN][CONFIG_BLUETOOTH_TXCONN_STACKSIZE];
static unsigned int worker_creates;
static int fail_slot = -1;
#endif

static unsigned int lookup_refs;
static unsigned int critical_depth;
static unsigned int queue_opens;
static unsigned int release_before_wakeup;
static unsigned int credits_at_wakeup;
static bool real_tx_thread;

const char *state2str(enum bt_conn_state_e state)
{
  return state == BT_CONN_CONNECTED ? "connected" :
         state == BT_CONN_DISCONNECTED ? "disconnected" : "other";
}

#ifndef EXPECT_BASELINE_CREDIT_LEAK
static irqstate_t enter_critical_section(void)
{
  irqstate_t previous = critical_depth;
  critical_depth++;
  return previous;
}

static void leave_critical_section(irqstate_t flags)
{
  assert(critical_depth == flags + 1);
  critical_depth = flags;
}
#endif

static int nxsem_post(unsigned int *sem)
{
  (*sem)++;
  return 0;
}

#ifndef EXPECT_BASELINE_CREDIT_LEAK
static void (*wait_hook)(unsigned int *);
#endif

static int nxsem_wait_uninterruptible(unsigned int *sem)
{
#ifndef EXPECT_BASELINE_CREDIT_LEAK
  if (*sem == 0 && wait_hook != NULL)
    {
      wait_hook(sem);
    }
#endif
  if (*sem == 0)
    {
      return -1;
    }

  (*sem)--;
  return 0;
}

static struct bt_conn_s *bt_conn_addref(struct bt_conn_s *conn)
{
  conn->refs++;
  return conn;
}

static void bt_conn_release(struct bt_conn_s *conn)
{
  assert(conn->refs > 0);
  conn->refs--;
}

#ifndef EXPECT_BASELINE_CREDIT_LEAK
static struct bt_conn_s *bt_conn_lookup_handle(uint16_t handle)
{
  for (unsigned int i = 0; i < CONFIG_BLUETOOTH_MAX_CONN; i++)
    {
      if (g_conns[i].handle == handle)
        {
          lookup_refs++;
          return bt_conn_addref(&g_conns[i]);
        }
    }

  return NULL;
}
#endif

static int bt_queue_open(const char *name, int flags, int max_messages,
                         struct bt_queue_s *queue)
{
#ifdef EXPECT_BASELINE_CREDIT_LEAK
  assert(strcmp(name, BT_CONN_TX) == 0);
#else
  assert((queue == &g_conns[0].tx_queue && strcmp(name, BT_CONN_TX "0") == 0) ||
         (queue == &g_conns[1].tx_queue && strcmp(name, BT_CONN_TX "1") == 0));
#endif
  assert(flags == 0);
  assert(max_messages == CONFIG_BLUETOOTH_TXCONN_NMSGS);
  queue->f_inode = queue;
  queue_opens++;
  return 0;
}

#ifdef EXPECT_BASELINE_CREDIT_LEAK
static int kthread_create(const char *name, int priority, int stack_size,
                          int (*entry)(int, char **), char * const argv[])
{
  assert(strcmp(name, "BT Conn Tx") == 0);
  assert(priority == CONFIG_BLUETOOTH_TXCONN_PRIORITY);
  assert(stack_size == CONFIG_BLUETOOTH_TXCONN_STACKSIZE);
  assert(entry != NULL && argv == NULL);
  nxsem_post(&g_conn_handoff.sync_sem);
  return 1;
}
#else
static int nxsem_init(unsigned int *sem, int shared, unsigned int value)
{
  *sem = value;
  return OK;
}

static int nxsem_destroy(unsigned int *sem)
{
  assert(*sem == 0);
  return OK;
}

static int nxsem_set_protocol(unsigned int *sem, int protocol)
{
  assert(protocol == SEM_PRIO_NONE);
  return OK;
}

static int nxsem_trywait(unsigned int *sem)
{
  if (*sem == 0)
    {
      return -EAGAIN;
    }

  (*sem)--;
  return OK;
}

static int kthread_create_with_stack(const char *name, int priority,
                                    void *stack, int stack_size,
                                    int (*entry)(int, char **), char * const argv[])
{
  assert(strcmp(name, "BT Conn Tx") == 0);
  assert(priority == CONFIG_BLUETOOTH_TXCONN_PRIORITY);
  assert(stack_size == CONFIG_BLUETOOTH_TXCONN_STACKSIZE);
  assert(entry != NULL && argv != NULL && argv[0] != NULL && argv[1] == NULL);
  unsigned int slot = (unsigned int)(argv[0][0] - '0');
  assert(slot < CONFIG_BLUETOOTH_MAX_CONN && argv[0][1] == '\0');
  assert(stack == g_conn_stacks[slot] && g_conns[slot].state == BT_CONN_DISCONNECTED);
  assert(g_conn_workers[slot].session == 0);
  if ((int)slot == fail_slot)
    {
      return -ENOMEM;
    }

  worker_creates++;
  return (int)slot + 1;
}
#endif

static struct bt_buf_s dummy_buf;
#ifdef EXPECT_BASELINE_CREDIT_LEAK
static int conn_tx_kthread(int argc, char **argv)
{
  (void)argc;
  (void)argv;
  return 0;
}
#endif

static struct bt_buf_s *bt_buf_alloc(int type, void *conn, size_t len)
{
  (void)conn;
  assert(type == BT_DUMMY && len == 0);
  return &dummy_buf;
}

static int bt_queue_send(struct bt_queue_s *queue, struct bt_buf_s *buf,
                         int priority)
{
  struct bt_conn_s *owner = (struct bt_conn_s *)
    ((char *)queue - offsetof(struct bt_conn_s, tx_queue));

  assert(buf == &dummy_buf && priority == BT_NORMAL_PRIO);
  assert(critical_depth == 0);
  assert(owner->pending_pkts == 0);
  queue->dummy_wakeups++;
  release_before_wakeup++;
  credits_at_wakeup = g_btdev.le_pkts_sem;
  if (!real_tx_thread)
    {
      bt_conn_release(owner); /* Simulate the worker's reference release. */
    }
  return 0;
}

#ifndef EXPECT_BASELINE_CREDIT_LEAK
static int bt_queue_try_send(struct bt_queue_s *queue, struct bt_buf_s *buf)
{
  struct bt_conn_s *owner = (struct bt_conn_s *)
    ((char *)queue - offsetof(struct bt_conn_s, tx_queue));

  assert(buf == NULL && critical_depth == 0 && owner->pending_pkts == 0);
  queue->dummy_wakeups++;
  release_before_wakeup++;
  credits_at_wakeup = g_btdev.le_pkts_sem;
  return OK;
}

/* Platform stand-ins for the actual TX body extracted below. */
struct mq_attr { unsigned int mq_curmsgs; };
static struct bt_conn_s *tx_connection;
static struct bt_buf_s tx_buffer;
static int tx_result;
static bool disconnect_in_send, complete_in_send;
static unsigned int tx_calls, tx_releases, tx_cleanup, tx_disconnects;
static unsigned int tx_wakes;
void bt_conn_tx_complete(struct bt_conn_s *, uint16_t);
void bt_conn_set_state(struct bt_conn_s *, enum bt_conn_state_e);

#define BT_HCI_ERR_REMOTE_USER_TERM_CONN 0x13
static int bt_hci_disconnect(uint16_t handle, uint8_t reason)
{
  assert(false && "unexpected HCI disconnect during TX startup");
  return -1;
}

static int bt_conn_disconnect(struct bt_conn_s *conn, uint8_t reason)
{
  assert(conn == tx_connection && critical_depth == 0);
  assert(reason == BT_HCI_ERR_REMOTE_USER_TERM_CONN);
  tx_disconnects++;
  if (conn->state != BT_CONN_DISCONNECTED)
    {
      bt_conn_set_state(conn, BT_CONN_DISCONNECTED);
    }
  return OK;
}

static int bt_queue_receive(struct bt_queue_s *queue, struct bt_buf_s **buf)
{
  if (queue->queued > 0)
    {
      queue->queued--;
    }
  else
    {
      assert(queue == &tx_connection->tx_queue);
    }
  *buf = &tx_buffer;
  return OK;
}

static int file_mq_getattr(struct bt_queue_s *queue, struct mq_attr *attr)
{
  attr->mq_curmsgs = queue->queued;
  return OK;
}

static void bt_buf_release(struct bt_buf_s *buf)
{
  assert(buf == &tx_buffer);
  tx_releases++;
}

static void tx_ready(uint16_t handle)
{
  assert(handle == tx_connection->handle && critical_depth == 0);
  assert(tx_releases == 1 && tx_connection->notify_tx_ready == NULL);
  tx_wakes++;
}

static void bt_conn_reset_rx_state(struct bt_conn_s *conn)
{
  assert(conn == tx_connection);
  tx_cleanup++;
}

static int bt_send(void *driver, struct bt_buf_s *buf)
{
  (void)driver;
  assert(buf == &tx_buffer && critical_depth == 0);
  assert(tx_connection->pending_pkts == 1);
  tx_calls++;
  if (complete_in_send) bt_conn_tx_complete(tx_connection, 1);
  if (disconnect_in_send)
    {
      bt_conn_set_state(tx_connection, BT_CONN_DISCONNECTED);
    }
  else if (tx_result == OK)
    {
      bt_conn_set_state(tx_connection, BT_CONN_DISCONNECTED);
    }
  return tx_result;
}
#endif

#include "bt-connection-credit-functions.h"

static void clear_fixture(void)
{
  memset(g_conns, 0, sizeof(g_conns));
  lookup_refs = 0;
  critical_depth = 0;
  queue_opens = 0;
  release_before_wakeup = 0;
  credits_at_wakeup = 0;
  g_btdev.le_pkts_sem = 0;
#ifdef EXPECT_BASELINE_CREDIT_LEAK
  g_conn_handoff.conn = NULL;
  g_conn_handoff.sync_sem = 1;
#else
  memset(g_conn_workers, 0, sizeof(g_conn_workers));
  worker_creates = 0;
  fail_slot = -1;
  wait_hook = NULL;
#endif
}

static void reset_fixture(void)
{
  clear_fixture();
#ifndef EXPECT_BASELINE_CREDIT_LEAK
  assert(bt_conn_initialize() == OK);
#endif
}

static void begin_connection(struct bt_conn_s *conn)
{
#ifdef EXPECT_BASELINE_CREDIT_LEAK
  bt_conn_set_state(conn, BT_CONN_CONNECTED);
#else
  assert(bt_conn_start_tx(conn) == OK);
  assert(conn->state == BT_CONN_CONNECTED);
  assert(nxsem_wait_uninterruptible(&g_conn_workers[conn - g_conns].session) == OK);
#endif
}

#ifndef EXPECT_BASELINE_CREDIT_LEAK
static void retire_connection(struct bt_conn_s *conn)
{
  bt_conn_set_state(conn, BT_CONN_DISCONNECTED);
  /* The slot remains reserved until the worker consumes the final wake. */
  assert(conn->refs == 1);
  assert(nxsem_wait_uninterruptible(&g_conn_workers[conn - g_conns].session) == OK);
  bt_conn_release(conn);
}

static void test_worker_initialization_retry(void)
{
  clear_fixture();
  fail_slot = 1;
  assert(bt_conn_initialize() == -ENOMEM);
  assert(worker_creates == 1 && g_conn_workers[0].pid > 0);
  fail_slot = -1;
  assert(bt_conn_initialize() == OK);
  assert(bt_conn_initialize() == OK);
  assert(worker_creates == CONFIG_BLUETOOTH_MAX_CONN);
  assert(queue_opens == CONFIG_BLUETOOTH_MAX_CONN);
}

static void spend_and_reserve(struct bt_conn_s *conn)
{
  bt_conn_tx_ready_t ready;
  assert(g_btdev.le_pkts_sem > 0);
  g_btdev.le_pkts_sem--; /* The token is consumed before reserve/send. */
  assert(bt_conn_reserve_tx(conn, &ready));
  assert(ready == NULL);
}

static void test_disconnect_reclaims_each_cycle(void)
{
  struct bt_conn_s *conn = &g_conns[0];
  reset_fixture();
  g_btdev.le_pkts_sem = 3;
  for (unsigned int cycle = 0; cycle < 32; cycle++)
    {
      bt_conn_reset_link(conn);
      conn->handle = 0x40;
      begin_connection(conn);
      spend_and_reserve(conn);
      spend_and_reserve(conn);
      spend_and_reserve(conn);
      assert(g_btdev.le_pkts_sem == 0 && conn->pending_pkts == 3);
      retire_connection(conn);
      assert(g_btdev.le_pkts_sem == 3 && conn->pending_pkts == 0);
      assert(credits_at_wakeup == 3);
      assert(conn->refs == 0 && conn->tx_queue.dummy_wakeups == cycle + 1);
      assert(release_before_wakeup == cycle + 1);
    }
  assert(queue_opens == CONFIG_BLUETOOTH_MAX_CONN && conn->tx_queue.f_inode == &conn->tx_queue);
  assert(worker_creates == CONFIG_BLUETOOTH_MAX_CONN);
  conn->tx_queue.queued = 1; /* A producer finished before releasing its last reference. */
  tx_releases = 0;
  begin_connection(conn);
  assert(conn->tx_queue.queued == 0 && tx_releases == 1);
  retire_connection(conn);
}

static void test_completion_and_connection_isolation(void)
{
  struct bt_conn_s *first = &g_conns[0];
  struct bt_conn_s *second = &g_conns[1];
  uint8_t event_storage[sizeof(struct bt_hci_evt_num_completed_packets_s) +
                        2 * sizeof(((struct bt_hci_evt_num_completed_packets_s *)0)->h[0])] = {0};
  struct bt_hci_evt_num_completed_packets_s *event =
    (struct bt_hci_evt_num_completed_packets_s *)event_storage;
  reset_fixture();
  first->handle = 0x41;
  second->handle = 0x42;
  g_btdev.le_pkts_sem = 3;
  begin_connection(first);
  begin_connection(second);
  spend_and_reserve(first);
  spend_and_reserve(first);
  spend_and_reserve(second);
  assert(g_btdev.le_pkts_sem == 0);

  event->num_handles = 2;
  event->h[0].handle = 0x41;
  event->h[0].count = 1;
  event->h[1].handle = 0x42;
  event->h[1].count = 8; /* Clamp to this connection's one outstanding packet. */
  hci_num_completed_packets(event_storage, sizeof(event_storage));
  assert(first->pending_pkts == 1 && second->pending_pkts == 0);
  assert(g_btdev.le_pkts_sem == 2 && lookup_refs == 2);
  assert(first->refs == 2 && second->refs == 2); /* State plus no leaked lookup ref. */

  event->num_handles = 1;
  event->h[0].handle = 0x43; /* Unknown handles do not mint credits. */
  event->h[0].count = 100;
  hci_num_completed_packets(event_storage, sizeof(*event) + sizeof(event->h[0]));
  assert(g_btdev.le_pkts_sem == 2 && lookup_refs == 2);

  retire_connection(first);
  assert(credits_at_wakeup == 3);
  retire_connection(second);
  assert(g_btdev.le_pkts_sem == 3);
  event->h[0].handle = 0x41;
  event->h[0].count = 1;
  hci_num_completed_packets(event_storage, sizeof(*event) + sizeof(event->h[0]));
  assert(g_btdev.le_pkts_sem == 3);
  bt_conn_tx_ready_t ready;
  assert(!bt_conn_reserve_tx(first, &ready)); /* Disconnect wins against a later reserve. */
}

static void test_send_failure_and_state_gate(void)
{
  struct bt_conn_s *conn = &g_conns[0];
  bt_conn_tx_ready_t ready;
  reset_fixture();
  conn->handle = 0x44;
  g_btdev.le_pkts_sem = 2;
  assert(!bt_conn_reserve_tx(conn, &ready));
  assert(conn->pending_pkts == 0);
  begin_connection(conn);
  g_btdev.le_pkts_sem--;
  assert(bt_conn_reserve_tx(conn, &ready));
  bt_conn_tx_complete(conn, 1); /* Driver send failure rolls back reservation. */
  assert(conn->pending_pkts == 0 && g_btdev.le_pkts_sem == 2);
  conn->notify_tx_ready = tx_ready;
  retire_connection(conn);
  assert(conn->notify_tx_ready == NULL);
  begin_connection(conn);
  assert(conn->notify_tx_ready == NULL);
  retire_connection(conn);
}

static void disconnect_waiting_link(unsigned int *sem)
{
  assert(sem == &g_conn_workers[0].credit);
  assert(g_conn_workers[0].waiting_credit);
  bt_conn_set_state(&g_conns[0], BT_CONN_DISCONNECTED);
}

static void test_disconnect_while_other_link_holds_credit(void)
{
  reset_fixture();
  begin_connection(&g_conns[0]);
  begin_connection(&g_conns[1]);
  g_btdev.le_pkts_sem = 1;
  spend_and_reserve(&g_conns[1]);
  wait_hook = disconnect_waiting_link;
  assert(bt_conn_wait_credit(&g_conns[0]) == -ENOTCONN);
  assert(g_btdev.le_pkts_sem == 0);
  assert(!g_conn_workers[0].waiting_credit && g_conn_workers[0].credit == 0);
  assert(nxsem_wait_uninterruptible(&g_conn_workers[0].session) == OK);
  bt_conn_release(&g_conns[0]);
  wait_hook = NULL;
  retire_connection(&g_conns[1]);
  assert(g_btdev.le_pkts_sem == 1);
}

static void complete_other_link(unsigned int *sem)
{
  assert(sem == &g_conn_workers[0].credit);
  assert(g_conn_workers[0].waiting_credit);
  bt_conn_tx_complete(&g_conns[1], 1);
}

static void test_credit_completion_wakes_waiting_link(void)
{
  bt_conn_tx_ready_t ready;
  reset_fixture();
  begin_connection(&g_conns[0]);
  begin_connection(&g_conns[1]);
  g_btdev.le_pkts_sem = 1;
  spend_and_reserve(&g_conns[1]);
  wait_hook = complete_other_link;
  assert(bt_conn_wait_credit(&g_conns[0]) == OK);
  assert(!g_conn_workers[0].waiting_credit && g_conn_workers[0].credit == 0);
  assert(bt_conn_reserve_tx(&g_conns[0], &ready));
  assert(g_btdev.le_pkts_sem == 0 && g_conns[0].pending_pkts == 1);
  wait_hook = NULL;
  retire_connection(&g_conns[0]);
  retire_connection(&g_conns[1]);
  assert(g_btdev.le_pkts_sem == 1);
}

static void test_actual_tx_driver_result(void)
{
  for (unsigned int scenario = 0; scenario < 3; scenario++)
    {
      struct bt_conn_s *conn = &g_conns[1];
      reset_fixture();
      conn->handle = 0x45;
      begin_connection(conn);
      conn->notify_tx_ready = tx_ready;
      tx_connection = conn;
      g_btdev.le_pkts_sem = 1;
      tx_result = scenario == 1 ? OK : -1;
      complete_in_send = scenario == 1;
      disconnect_in_send = scenario == 2;
      tx_calls = tx_releases = tx_cleanup = tx_disconnects = tx_wakes = 0;
      real_tx_thread = true;
      conn_tx_session(conn);
      assert(g_conn_workers[1].session == 0);
      assert(tx_calls == 1 && tx_releases == 1 && tx_cleanup == 1);
      assert(tx_disconnects == (tx_result < 0));
      assert(tx_wakes == (tx_result == OK));
      assert(conn->refs == 0 && conn->pending_pkts == 0);
      assert(g_btdev.le_pkts_sem == 1); /* Never lose or double-return a token. */
      real_tx_thread = false;
    }
}
#else
static void test_baseline_disconnect_leak(void)
{
  struct bt_conn_s *conn = &g_conns[0];
  reset_fixture();
  conn->handle = 0x40;
  g_btdev.le_pkts_sem = 3;
  begin_connection(conn);
  for (unsigned int sent = 0; sent < 3; sent++)
    {
      g_btdev.le_pkts_sem--;
    }

  bt_conn_set_state(conn, BT_CONN_DISCONNECTED);
  assert(g_btdev.le_pkts_sem == 0 && credits_at_wakeup == 0);
  assert(conn->refs == 0);

  begin_connection(conn);
  assert(g_btdev.le_pkts_sem == 0); /* No token exists for a next reservation. */
  bt_conn_set_state(conn, BT_CONN_DISCONNECTED);
  assert(g_btdev.le_pkts_sem == 0 && conn->refs == 0);
}
#endif

int main(void)
{
#ifndef EXPECT_BASELINE_CREDIT_LEAK
  test_worker_initialization_retry();
  test_disconnect_reclaims_each_cycle();
  test_completion_and_connection_isolation();
  test_send_failure_and_state_gate();
  test_disconnect_while_other_link_holds_credit();
  test_credit_completion_wakes_waiting_link();
  test_actual_tx_driver_result();
#else
  test_baseline_disconnect_leak();
#endif
  assert(critical_depth == 0);
  assert(lookup_refs == 2 || lookup_refs == 0);
  assert(release_before_wakeup > 0);
  return 0;
}
