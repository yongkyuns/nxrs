/* Test-only OS edges for the unchanged pinned NuttX RAMLOG driver.
 * This is not a target ABI header or an implementation of its ring buffer.
 */
#ifndef RAMLOG_TEST_OS_H
#define RAMLOG_TEST_OS_H
#include <assert.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <sys/types.h>
#include <time.h>

#define FAR
#define UNUSED(x) ((void)(x))
#define DEBUGASSERT(x) assert(x)
#define CONFIG_RAMLOG 1
#define CONFIG_RAMLOG_SYSLOG 1
#define CONFIG_RAMLOG_NONBLOCKING 1
#define CONFIG_RAMLOG_POLLTHRESHOLD 1
#define CONFIG_SYSLOG_DEVPATH "/dev/kmsg"
#define CONFIG_USEC_PER_TICK 1000
#define OSINIT_TASK_READY() fixture_task_ready
#define OSINIT_OS_READY() fixture_os_ready
#define POLLIN 1
#define POLLOUT 4
#define PIPEIOC_POLLINTHRD 0x9101
#define BIOC_FLUSH 0x9102
#define SYSLOGIOC_SETRATELIMIT 0x9103
#define SYSLOGIOC_GETRATELIMIT 0x9104

typedef unsigned int irqstate_t;
typedef unsigned short pollevent_t;
typedef const struct syslog_channel_s syslog_channel_t;
struct pollfd { int fd; short events; short revents; void *priv; };
struct inode { void *i_private; };
struct file { struct inode *f_inode; int f_oflags; void *f_priv; };
struct file_operations {
  int (*open)(struct file *);
  int (*close)(struct file *);
  ssize_t (*read)(struct file *, char *, size_t);
  ssize_t (*write)(struct file *, const char *, size_t);
  void *seek;
  int (*ioctl)(struct file *, int, unsigned long);
  void *mmap;
  void *truncate;
  int (*poll)(struct file *, struct pollfd *, bool);
};
struct syslog_ratelimit_s { unsigned int interval; unsigned int burst; };

extern int fixture_task_ready, fixture_os_ready;
irqstate_t enter_critical_section(void);
void leave_critical_section(irqstate_t flags);
irqstate_t up_irq_save(void);
void up_irq_restore(irqstate_t flags);
bool up_interrupt_context(void);
int sched_lock(void);
int sched_unlock(void);
void poll_notify(struct pollfd **fds, int count, pollevent_t events);
clock_t clock_systime_ticks(void);
void *kmm_zalloc(size_t size);
void kmm_free(void *pointer);
int register_driver(const char *name, const struct file_operations *operations,
                    int mode, void *private_data);
#endif
