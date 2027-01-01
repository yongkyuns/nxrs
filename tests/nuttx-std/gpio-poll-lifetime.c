/* Exercise the real GPIO handler, poll registration and VFS notification.
 * Model NuttX's SMP critical section with a mutex. At the notification
 * callback boundary a second CPU attempts to remove the live poll waiter.
 */
#include <assert.h>
#include <errno.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>
#include <stdio.h>
#include <time.h>

#define FAR
#define DEBUGASSERT assert
#define OK 0
#define CONFIG_DEV_GPIO_NSIGNALS 0
#define CONFIG_DEV_GPIO_NPOLLWAITERS 1
#define POLLIN 1
#define POLLOUT 2
#define POLLERR 4
#define POLLHUP 8
#define POLLALWAYS 16

typedef unsigned int pollevent_t;
typedef unsigned int irqstate_t;

struct pollfd
{
  pollevent_t events;
  pollevent_t revents;
  void *priv;
  void (*cb)(struct pollfd *);
};

struct gpio_dev_s
{
  uintptr_t int_count;
  struct timespec int_time;
  struct pollfd *fds[CONFIG_DEV_GPIO_NPOLLWAITERS];
};

struct inode { void *i_private; };
struct file { struct inode *f_inode; void *f_priv; };

static pthread_mutex_t critical = PTHREAD_MUTEX_INITIALIZER;

static irqstate_t enter_critical_section(void)
{
  assert(pthread_mutex_lock(&critical) == 0);
  return 0;
}

static void leave_critical_section(irqstate_t flags)
{
  (void)flags;
  assert(pthread_mutex_unlock(&critical) == 0);
}

#ifdef CONFIG_DEV_GPIO_EDGE_TIMESTAMP
static void clock_systime_timespec(struct timespec *time)
{
  *time = (struct timespec){ .tv_sec = 7, .tv_nsec = 8000 };
}
#endif

static void interrupt_notification_point(void);
#define finfo(...) interrupt_notification_point()

/* FUNCTIONS */

static struct gpio_dev_s device;
static struct inode inode = { .i_private = &device };
static struct file file = { .f_inode = &inode };
static bool retired;
static bool stale_callback;
static unsigned int callbacks;

static void callback(struct pollfd *fds)
{
  assert(fds->revents == POLLIN);
  stale_callback |= retired;
  callbacks++;
}

static struct pollfd waiter = { .events = POLLIN, .cb = callback };

static void *remove_on_other_cpu(void *unused)
{
  (void)unused;
  int ret = pthread_mutex_trylock(&critical);
  if (ret == 0)
    {
      assert(pthread_mutex_unlock(&critical) == 0);
      assert(gpio_poll(&file, &waiter, false) == OK);
      retired = true;
    }
  else
    {
      assert(ret == EBUSY);
    }

  return NULL;
}

static void interrupt_notification_point(void)
{
  if (!retired)
    {
      pthread_t other;
      assert(pthread_create(&other, NULL, remove_on_other_cpu, NULL) == 0);
      assert(pthread_join(other, NULL) == 0);
    }
}

int main(void)
{
  assert(gpio_poll(&file, &waiter, true) == OK);
  assert(gpio_handler(&device, 10) == OK);
  assert(device.int_count == 1 && callbacks == 1);
#ifdef CONFIG_DEV_GPIO_EDGE_TIMESTAMP
  assert(device.int_time.tv_sec == 7 && device.int_time.tv_nsec == 8000);
#endif

  if (stale_callback)
    {
      puts("callback reached retired poll waiter");
      return 1;
    }

  assert(!retired);
  assert(gpio_poll(&file, &waiter, false) == OK);
  retired = true;
  assert(gpio_handler(&device, 10) == OK);
  assert(device.int_count == 2 && callbacks == 1);
  puts("poll waiter protected through notification and teardown");
  return 0;
}
