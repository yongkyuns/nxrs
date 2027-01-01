/* Extracted native upper-half lifecycle and FT5X06 poll worker. */
#include <assert.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdlib.h>
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <sys/types.h>
#include <syslog.h>

#include "ft5x06-native.h"

#define FAR
#define OK 0
#define DEBUGASSERT assert
#define PANIC() abort()
#define TSIOC_GRAB 1
#define SIZEOF_TOUCH_SAMPLE_S(n) (sizeof(struct touch_sample_s) + ((n) - 1) * sizeof(struct touch_point_s))
#define CONFIG_FT5X06_POLLMODE 1
#define CONFIG_FT5X06_SINGLEPOINT 1
#define CONFIG_FT5X06_THRESHX 5
#define CONFIG_FT5X06_THRESHY 5
#define TOUCH_DOWN (1 << 0)
#define TOUCH_MOVE (1 << 1)
#define TOUCH_UP (1 << 2)
#define TOUCH_ID_VALID (1 << 3)
#define TOUCH_POS_VALID (1 << 4)
#define I2C_M_READ 1
#define POLL_MINDELAY 4
#define POLL_MAXDELAY 8
#define POLL_INCREMENT 1
#define MIN(a,b) ((a) < (b) ? (a) : (b))
#define HPWORK 0
#define DEV_NAMELEN 16
#define DEV_FORMAT "/dev/input%d"
#define CONFIG_FT5X06_SAMPLE_NBUFFER 1
#define iinfo(...) ((void)0)
#define ierr(...) ((void)0)

typedef uintptr_t wdparm_t;
typedef int mutex_t;
struct circbuf_s { void *storage; };
struct list_node { int count; };
struct touch_lowerhalf_s
{
  int maxpoint;
  void *priv;
  int (*open)(struct touch_lowerhalf_s *);
  int (*close)(struct touch_lowerhalf_s *);
  int (*control)(struct touch_lowerhalf_s *, int, unsigned long);
};
struct touch_openpriv_s
{
  struct circbuf_s circbuf;
  struct list_node node;
  int waitsem;
  mutex_t lock;
};
struct touch_upperhalf_s
{
  int nums;
  mutex_t lock;
  struct list_node head;
  struct touch_lowerhalf_s *lower;
  struct touch_openpriv_s *grab;
};
struct inode { void *i_private; };
struct file { struct inode *f_inode; void *f_priv; };
static struct touch_upperhalf_s upper;
static int allocs, users, lower_error, lock_error, rollback_error;
static void *kmm_zalloc(size_t n) { ++allocs; return calloc(1, n); }
static void kmm_free(void *p) { --allocs; free(p); }
static int circbuf_init(struct circbuf_s *buf, void *p, size_t n)
{
  (void)p;
  buf->storage = kmm_zalloc(n);
  return 0;
}
static void circbuf_uninit(struct circbuf_s *buf) { kmm_free(buf->storage); }
static void nxsem_init(int *sem, int shared, int count)
{ (void)shared; *sem = count; }
static void nxsem_destroy(int *sem) { (void)sem; }
static void nxmutex_init(mutex_t *m) { *m = 0; }
static void nxmutex_destroy(mutex_t *m) { assert(!*m); }
static int nxmutex_lock(mutex_t *m)
{
  if (lock_error)
    {
      int error = lock_error;
      lock_error = 0;
      return error;
    }
  assert(!*m);
  *m = 1;
  return 0;
}
static void nxmutex_unlock(mutex_t *m) { assert(*m); *m = 0; }
static void list_add_tail(struct list_node *head, struct list_node *node)
{ assert(!node->count); node->count = 1; ++head->count; }
static void list_delete(struct list_node *node)
{ assert(node->count && upper.head.count); node->count = 0; --upper.head.count; }
static int lower_open(struct touch_lowerhalf_s *lower)
{
  (void)lower;
  assert(!upper.lock && upper.head.count == 1);
  if (lower_error)
    {
      lock_error = rollback_error;
      return lower_error;
    }
  ++users;
  return 0;
}
static int lower_close(struct touch_lowerhalf_s *lower)
{ (void)lower; assert(!upper.lock && users); --users; return 0; }
static int lower_control(struct touch_lowerhalf_s *lower, int cmd, unsigned long arg)
{ (void)lower; (void)cmd; (void)arg; assert(!upper.lock); return -EIO; }

struct ft5x06_config_s { struct touch_lowerhalf_s lower; int address, frequency; };
struct i2c_master_s { int unused; };
struct i2c_msg_s { int frequency, addr, flags; uint8_t *buffer; size_t length; };
struct touch_point_s { uint8_t id, flags; int16_t x, y, h, w; uint16_t pressure; };
struct touch_sample_s { int npoints; struct touch_point_s point[1]; };
struct ft5x06_dev_s
{
  struct ft5x06_config_s config;
  int devlock, frequency, work, polltimer;
  struct i2c_master_s *i2c;
  uint8_t touchbuf[FT5X06_TOUCH_DATA_LEN];
  bool valid;
  unsigned int users, delay;
  uint8_t failures, lastevent, lastid;
  int16_t lastx, lasty;
};
static int transfer_error, queue_error, warnings, recoveries, reports, releases, rearms;
static struct ft5x06_touch_data_s next_report = { .tdstatus = 1 };
static struct touch_point_s last_report;
static const uint8_t g_event_map[4] = {
  TOUCH_DOWN | TOUCH_ID_VALID | TOUCH_POS_VALID,
  TOUCH_UP | TOUCH_ID_VALID,
  TOUCH_MOVE | TOUCH_ID_VALID | TOUCH_POS_VALID,
  TOUCH_ID_VALID
};
static int transfer(struct i2c_master_s *i2c, struct i2c_msg_s *msg, int count)
{
  (void)i2c; assert(count == 2);
  assert(msg[1].length == sizeof(next_report));
  if (!transfer_error) memcpy(msg[1].buffer, &next_report, sizeof(next_report));
  return transfer_error;
}
#define I2C_TRANSFER(i2c, msg, count) transfer(i2c, msg, count)
static void touch_event(void *priv, struct touch_sample_s *sample)
{
  (void)priv;
  assert(sample->npoints == 1);
  last_report = sample->point[0];
  if (last_report.flags == (TOUCH_UP | TOUCH_ID_VALID)) ++releases;
  else ++reports;
}
static void record_log(int priority, const char *format, ...)
{ (void)format; if (priority == LOG_WARNING) ++warnings; else if (priority == LOG_INFO) ++recoveries; }
#define syslog record_log
static void wd_start(int *timer, unsigned delay, void (*fn)(wdparm_t), wdparm_t arg)
{ (void)timer; (void)fn; (void)arg; assert(delay >= POLL_MINDELAY && delay <= POLL_MAXDELAY); ++rearms; }
static int work_queue(int queue, int *work, void (*fn)(void *), void *arg, int delay)
{ (void)queue; (void)work; (void)fn; (void)arg; (void)delay; return queue_error; }
static void ft5x06_poll_timeout(wdparm_t arg);
#define ft5x06_bringup lower_open
#define ft5x06_shutdown lower_close
#define ft5x06_ioctl lower_control
static struct ft5x06_dev_s *registered;
static int touch_register(struct touch_lowerhalf_s *lower, const char *path, int count)
{
  assert(!registered && strcmp(path, "/dev/input0") == 0 && count == 1);
  registered = (struct ft5x06_dev_s *)((char *)lower - offsetof(struct ft5x06_dev_s, config.lower));
  return OK;
}
#include "touchscreen-recovery-functions.h"

static int contact_release(void)
{
  struct i2c_master_s i2c = {0};
  const struct ft5x06_config_s config = { .frequency = 400000 };
  assert(ft5x06_register(&i2c, &config, 0) == OK);
  struct ft5x06_dev_s *device = registered;
  device->users = 1;
  reports = releases = 0;

  /* Registration must initialize contact state before the initial sample,
   * even without the polled bring-up reset used on first open.
   */
  next_report = (struct ft5x06_touch_data_s){0};
  ft5x06_data_worker(device);
  assert(reports == 0 && releases == 0);

  next_report = (struct ft5x06_touch_data_s){ .tdstatus = 1, .touch = {{
      .xh = FT5X06_CONTACT << 6, .xl = 20, .yh = 3 << 4, .yl = 30 }} };
  ft5x06_data_worker(device);
  assert(reports == 1 && releases == 0 && last_report.id == 3);
  assert(last_report.flags == (TOUCH_MOVE | TOUCH_ID_VALID | TOUCH_POS_VALID));

  /* A missed UP leaves stale contact coordinates in a zero-touch report. */
  next_report.tdstatus = 0;
  ft5x06_data_worker(device);
  if (releases != 1)
    {
      puts("zero-touch report failed to release the contact");
      nxmutex_destroy(&device->devlock);
      kmm_free(device);
      return 1;
    }

  assert(last_report.id == 3 && last_report.x == 20 && last_report.y == 30);
  ft5x06_data_worker(device);
  assert(reports == 1 && releases == 1);

  /* Even if an idle report contains a different stale DOWN, it has no contact. */
  next_report.touch[0].xh = FT5X06_DOWN << 6;
  next_report.touch[0].yh = 4 << 4;
  ft5x06_data_worker(device);
  assert(reports == 1 && releases == 1);
  next_report.tdstatus = 1;
  ft5x06_data_worker(device);
  assert(reports == 2 && releases == 1 && last_report.id == 4);
  assert(last_report.flags == (TOUCH_DOWN | TOUCH_ID_VALID | TOUCH_POS_VALID));

  /* A reserved status byte or event is not a valid absence of touch. */
  memset(&next_report, 0xff, sizeof(next_report));
  ft5x06_data_worker(device);
  next_report.tdstatus = 0x10;
  ft5x06_data_worker(device);
  next_report.tdstatus = 1;
  ft5x06_data_worker(device);
  assert(reports == 2 && releases == 1);

  /* A genuine empty report releases the remembered ID despite invalid fields. */
  next_report.tdstatus = 0;
  ft5x06_data_worker(device);
  assert(reports == 2 && releases == 2 && last_report.id == 4);
  ft5x06_data_worker(device);
  assert(reports == 2 && releases == 2);

  /* Explicit UP can coexist with a nonzero count for another contact. */
  next_report = (struct ft5x06_touch_data_s){ .tdstatus = 1, .touch = {{
      .xh = FT5X06_DOWN << 6, .yh = 4 << 4 }} };
  ft5x06_data_worker(device);
  assert(reports == 3 && releases == 2);
  next_report.touch[0].xh = FT5X06_UP << 6;
  ft5x06_data_worker(device);
  assert(reports == 3 && releases == 3 && last_report.id == 4);
  nxmutex_destroy(&device->devlock);
  kmm_free(device);
  assert(!allocs);
  return 0;
}

int main(void)
{
  struct touch_lowerhalf_s lower = { .maxpoint = 1, .open = lower_open,
      .close = lower_close, .control = lower_control };
  struct inode inode = { .i_private = &upper };
  struct file file = { .f_inode = &inode };
  upper.lower = &lower;
  upper.nums = 1;
  lower_error = -EIO;
  rollback_error = -EINTR;
  assert(touch_open(&file) == -EIO);
  assert(!allocs && !users && !upper.head.count && !file.f_priv);
  lower_error = 0;
  lock_error = -EINTR;
  assert(touch_open(&file) == -EINTR);
  assert(!allocs && !users && !upper.head.count && !file.f_priv);
  assert(touch_open(&file) == 0);
  assert(users == 1 && upper.head.count == 1 && allocs == 2);
  assert(touch_ioctl(&file, 2, 0) == -EIO);
  assert(touch_ioctl(&file, TSIOC_GRAB, 1) == 0 && upper.grab == file.f_priv);
  assert(touch_ioctl(&file, TSIOC_GRAB, 0) == 0 && !upper.grab);
  lock_error = -EINTR;
  assert(touch_close(&file) == 0);
  assert(!allocs && !users && !upper.head.count);

  struct ft5x06_dev_s device = { .users = 1, .delay = POLL_MAXDELAY,
      .lastevent = FT5X06_CONTACT };
  transfer_error = -EIO;
  ft5x06_data_worker(&device);
  ft5x06_data_worker(&device);
  assert(!warnings && !releases);
  ft5x06_data_worker(&device);
  ft5x06_data_worker(&device);
  assert(warnings == 1 && releases == 1 && reports == 0);
  transfer_error = 0;
  ft5x06_data_worker(&device);
  assert(recoveries == 1 && reports == 1 && device.failures == 0);
  int prior = rearms;
  queue_error = -EIO;
  ft5x06_poll_timeout((wdparm_t)&device);
  assert(rearms == prior + 1);
  lock_error = -EINTR;
  ft5x06_data_worker(&device);
  assert(rearms == prior + 2 && !device.devlock && reports == 1);
  device.users = 0;
  ft5x06_data_worker(&device);
  assert(rearms == prior + 2 && reports == 1);
  return contact_release();
}
