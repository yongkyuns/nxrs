/* SPDX-License-Identifier: MIT */
/* Exercise both real HCI proxies over native SIM RPTUN. Only the controller
 * beneath the server's bt_driver_s contract is emulated.
 */
#include <nuttx/config.h>
#include <nuttx/clock.h>
#include <nuttx/signal.h>
#include <nuttx/rpmsg/rpmsg.h>
#include <nuttx/wqueue.h>
#include <nuttx/semaphore.h>
#include <nuttx/wireless/bluetooth/bt_rpmsghci.h>
#include <errno.h>
#include <stdio.h>
#include <string.h>

int nsh_main(int argc, char *argv[]);

#define CASE_NESTED 1
#define CASE_LATE 2
#define CASE_NORMAL 3
#define CASE_NESTED_LATE 4
#define CASE_RESTART 5
#define CHECK(expr) do { if (!(expr)) { printf("hci-test: %s failed at line %d\n", #expr, __LINE__); return -EIO; } } while (0)

static void trace_device(struct rpmsg_device *rdev, void *priv)
{
  (void)priv;
  printf("hci-test: RPMsg peer %s\n", rpmsg_get_cpuname(rdev));
}

#ifdef CONFIG_SIM_RPMSG_MASTER
static unsigned received;
static sem_t transport_destroyed = SEM_INITIALIZER(0);

static void trace_destroy(struct rpmsg_device *rdev, void *priv)
{
  (void)rdev; (void)priv;
  nxsem_post(&transport_destroyed);
}
static struct rpmsg_endpoint credit_endpoint;
static void *held[64];
static unsigned held_count;
static struct work_s release_work;
static sem_t released = SEM_INITIALIZER(0);
static int release_error;

static int credit_receive(struct rpmsg_endpoint *ept, void *data, size_t len,
                          uint32_t src, void *priv)
{
  (void)ept; (void)data; (void)len; (void)src; (void)priv;
  return 0;
}

static void credit_created(struct rpmsg_device *rdev, void *priv)
{
  (void)priv;
  rpmsg_create_ept(&credit_endpoint, rdev, "", RPMSG_ADDR_ANY,
                   RPMSG_ADDR_ANY, credit_receive, NULL);
}

static void release_credits(void *arg)
{
  (void)arg;
  release_error = rpmsg_return_tx(&credit_endpoint, held[0]);
  nxsem_post(&released);
}

static int hold_credits(void)
{
  uint32_t space;
  struct timespec deadline;
  struct timespec duration = {0, 100000000L};
  held_count = 0;
  CHECK(rpmsg_register_callback(NULL, credit_created, NULL, NULL, NULL) == 0);
  rpmsg_unregister_callback(NULL, credit_created, NULL, NULL, NULL);
  /* Drain available credits, including any late return, until a real
   * bounded allocation wait expires. Do not assume every ring descriptor
   * is immediately available to this endpoint.
   */
  while (held_count < sizeof(held) / sizeof(held[0]))
    {
      clock_systime_timespec(&deadline);
      clock_timespec_add(&deadline, &duration, &deadline);
      int reserve = rpmsg_reserve_tx(&credit_endpoint, &held[held_count],
                                    &space, NULL, &deadline);
      if (reserve == -ETIMEDOUT) break;
      CHECK(reserve == 0);
      held_count++;
    }
  CHECK(held_count > 0 && held_count < sizeof(held) / sizeof(held[0]));
  return 0;
}

static int verify_credit_wait(struct bt_driver_s *driver)
{
  uint8_t command[] = {CASE_NORMAL, 0xfc, 0};
  uint32_t space;
  struct timespec deadline;
  struct timespec duration;
  CHECK(hold_credits() == 0);
  printf("hci-test: exhausted %u TX buffers\n", held_count);
  CHECK(work_queue(LPWORK, &release_work, release_credits, NULL, MSEC2TICK(80)) == 0);
  /* Retain any late remote credits until the locally returned buffer is
   * acquired. Its identity provides the oracle independently of scheduler
   * timing and the controller's last used-ring update. */
  duration = (struct timespec){1, 0};
  clock_systime_timespec(&deadline);
  clock_timespec_add(&deadline, &duration, &deadline);
  for (;;)
    {
      void *buffer;
      CHECK(rpmsg_reserve_tx(&credit_endpoint, &buffer, &space, NULL, &deadline) == 0);
      if (buffer == held[0]) break;
      CHECK(held_count < sizeof(held) / sizeof(held[0]));
      held[held_count++] = buffer;
    }
  CHECK(nxsem_tickwait_uninterruptible(&released, SEC2TICK(1)) == 0);
  CHECK(release_error == 0);
  for (unsigned i = 0; i < held_count; i++)
    {
      CHECK(rpmsg_return_tx(&credit_endpoint, held[i]) == 0);
    }
  CHECK(driver->send(driver, BT_CMD, command, sizeof(command)) == sizeof(command));
  rpmsg_destroy_ept(&credit_endpoint);
  printf("hci-test: exhausted TX buffers recovered on return\n");
  return 0;
}

static int receive(struct bt_driver_s *driver, enum bt_buf_type_e type,
                   void *data, size_t len)
{
  const uint8_t *event = data;
  (void)driver;
  if (type != BT_EVT || len != 3 || event[0] != 0xff || event[1] != 1)
    {
      return -EINVAL;
    }

  if (event[2] == CASE_NESTED_LATE)
    {
      nxsig_usleep(2250000);
      return -ERANGE;
    }

  if (event[2] != CASE_NESTED) return -EINVAL;
  received++;
  return 0;
}

int rpmsghci_sim_init(int argc, char *argv[])
{
  struct bt_driver_s *driver = rpmsghci_register("proxy", "qualification");
  uint8_t command[] = {CASE_NESTED, 0xfc, 0};
  clock_t begin;
  clock_t elapsed;
  int i;

  CHECK(driver != NULL);
  CHECK(rpmsg_register_callback(NULL, trace_device, trace_destroy, NULL, NULL) == 0);
  driver->receive = receive;
  CHECK(rpmsghci_wait_ready(driver, 50) == -ETIMEDOUT);
  printf("hci-test: missing controller timed out\n");
  int ret = driver->open(driver);
  if (ret < 0) printf("hci-test: open returned %d\n", ret);
  CHECK(ret == 0);
  CHECK(driver->send(driver, BT_CMD, command, sizeof(command)) == 0);
  CHECK(received == 1);
  printf("hci-test: bound and nested receive verified\n");

  command[0] = CASE_LATE;
  begin = clock_systime_ticks();
  CHECK(driver->send(driver, BT_CMD, command, sizeof(command)) == -ETIMEDOUT);
  elapsed = clock_systime_ticks() - begin;
  CHECK(elapsed >= MSEC2TICK(1900) && elapsed <= MSEC2TICK(2400));
  command[0] = CASE_NORMAL;
  CHECK(driver->send(driver, BT_CMD, command, sizeof(command)) == sizeof(command));
  printf("hci-test: late ACK ignored, fresh request passed\n");

  command[0] = CASE_NESTED_LATE;
  CHECK(driver->send(driver, BT_CMD, command, sizeof(command)) == -ETIMEDOUT);
  command[0] = CASE_NORMAL;
  CHECK(driver->send(driver, BT_CMD, command, sizeof(command)) == sizeof(command));
  CHECK(verify_credit_wait(driver) == 0);

  for (i = 0; i < 100; i++)
    {
      driver->close(driver);
      CHECK(driver->open(driver) == 0);
      CHECK(driver->send(driver, BT_CMD, command, sizeof(command)) == sizeof(command));
    }

  driver->close(driver);
  printf("hci-test: 100 close/open cycles passed\n");

  /* The host restarts the controller twice: first during a credit wait,
   * then while it holds an already transmitted HCI command. Old buffers
   * belong to the destroyed transport and are never returned to a new one.
   */
  CHECK(hold_credits() == 0);
  printf("hci-test: restarting with TX credit exhausted\n");
  CHECK(driver->open(driver) == -ENOTCONN);
  CHECK(nxsem_tickwait_uninterruptible(&transport_destroyed, SEC2TICK(5)) == 0);
  CHECK(driver->open(driver) == 0);
  CHECK(driver->send(driver, BT_CMD, command, sizeof(command)) == sizeof(command));
  printf("hci-test: controller restart recovered TX credit wait\n");
  command[0] = CASE_RESTART;
  CHECK(driver->send(driver, BT_CMD, command, sizeof(command)) == -ENOTCONN);
  CHECK(nxsem_tickwait_uninterruptible(&transport_destroyed, SEC2TICK(5)) == 0);
  CHECK(driver->open(driver) == 0);
  command[0] = CASE_NORMAL;
  CHECK(driver->send(driver, BT_CMD, command, sizeof(command)) == sizeof(command));
  driver->close(driver);
  printf("hci-test: controller restart recovered ACK wait\n");
  return nsh_main(argc, argv);
}
#else
static bool opened;

static int controller_open(struct bt_driver_s *driver)
{
  (void)driver;
  if (opened) return -EBUSY;
  opened = true;
  return 0;
}

static void controller_close(struct bt_driver_s *driver)
{
  (void)driver;
  opened = false;
}

static int controller_send(struct bt_driver_s *driver, enum bt_buf_type_e type,
                           void *data, size_t len)
{
  uint8_t *command = data;
  uint8_t event[] = {0xff, 1, CASE_NESTED};
  if (!opened || type != BT_CMD || len != 3 || command[1] != 0xfc || command[2] != 0)
    {
      return -EINVAL;
    }

  switch (command[0])
    {
      case CASE_NESTED:
        /* This callback runs on the RPMsg RX worker. The nested HCI event
         * needs recursive RX to deliver its acknowledgment on that worker.
         */
        return driver->receive(driver, BT_EVT, event, sizeof(event));
      case CASE_LATE:
        nxsig_usleep(2250000);
        return -ERANGE;
      case CASE_NESTED_LATE:
        {
          clock_t begin = clock_systime_ticks();
          event[2] = CASE_NESTED_LATE;
          int ret = driver->receive(driver, BT_EVT, event, sizeof(event));
          clock_t elapsed = clock_systime_ticks() - begin;
          CHECK(ret == -ETIMEDOUT);
          CHECK(elapsed >= MSEC2TICK(1900) && elapsed <= MSEC2TICK(2400));
          printf("hci-test: recursive RX deadline passed\n");
          return ret;
        }
      case CASE_RESTART:
        printf("hci-test: restart with command in flight\n");
        nxsig_usleep(5000000);
        return -ERANGE;
      case CASE_NORMAL:
        return len;
      default:
        return -EINVAL;
    }
}

static struct bt_driver_s controller =
{
  .open = controller_open,
  .close = controller_close,
  .send = controller_send,
};

int rpmsghci_sim_init(int argc, char *argv[])
{
  CHECK(rpmsg_register_callback(NULL, trace_device, NULL, NULL, NULL) == 0);
  CHECK(rpmshci_server_init("qualification", &controller) == 0);
  printf("hci-test: controller registered\n");
  return nsh_main(argc, argv);
}
#endif
