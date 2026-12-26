/* Compile the actual driver in this translation unit to seed its private
 * counters at UINT32 wrap. Only OS edges and libc memory-call observation are
 * replaced; byte copying, pointer advancement and overwrite remain upstream.
 */
#include "os.h"
#include <pthread.h>
#include <stdlib.h>
#include <string.h>

int fixture_task_ready, fixture_os_ready;
static pthread_mutex_t critical = PTHREAD_MUTEX_INITIALIZER;
static unsigned int depth;
static unsigned int allocations, frees, fail_allocation;
static unsigned int entries, early_entries, schedules, polls;
static size_t cleared, copied, allocated_bytes;

irqstate_t enter_critical_section(void)
{
  assert(pthread_mutex_lock(&critical) == 0);
  assert(depth == 0);
  depth = 1;
  entries++;
  return 0;
}
void leave_critical_section(irqstate_t flags)
{
  assert(flags == 0 && depth == 1);
  depth = 0;
  assert(pthread_mutex_unlock(&critical) == 0);
}
irqstate_t up_irq_save(void)
{
  irqstate_t flags = enter_critical_section();
  early_entries++;
  return flags;
}
void up_irq_restore(irqstate_t flags) { leave_critical_section(flags); }
bool up_interrupt_context(void) { return false; }
int sched_lock(void) { assert(depth == 1); schedules++; return 0; }
int sched_unlock(void) { assert(depth == 1); return 0; }
void poll_notify(struct pollfd **fds, int count, pollevent_t events)
{
  assert(depth == 1 && count == 1);
  polls++;
  if (*fds) { (*fds)->revents |= (*fds)->events & events; }
}
clock_t clock_systime_ticks(void) { return 0; }
void *kmm_zalloc(size_t size)
{
  assert(depth == 0);
  allocations++;
  allocated_bytes += size;
  return fail_allocation ? NULL : calloc(1, size);
}
void kmm_free(void *pointer)
{
  assert(depth == 0);
  frees++;
  free(pointer);
}
int register_driver(const char *name, const struct file_operations *operations,
                    int mode, void *private_data)
{
  assert(strcmp(name, "/dev/kmsg") == 0 && operations && private_data);
  assert(mode == 0600);
  return 0;
}
static void *observed_memcpy(void *target, const void *source, size_t size)
{
  assert(depth == 1);
  copied += size;
  return memcpy(target, source, size);
}
static void *observed_memset(void *target, int byte, size_t size)
{
  assert(depth == 1);
  cleared += size;
  return memset(target, byte, size);
}
#undef memcpy
#undef memset
#define memcpy observed_memcpy
#define memset observed_memset
#include "drivers/syslog/ramlog.c"
#undef memcpy
#undef memset

static struct inode node = { &g_sysdev };
static struct file reader = { &node, 0, NULL };

void fixture_reset(void)
{
  assert(depth == 0 && list_is_empty(&g_sysdev.rl_list));
  memset(g_sysbuffer, 0, sizeof(g_sysbuffer));
  memset(&g_sysdev.rl_ratelimit, 0, sizeof(g_sysdev.rl_ratelimit));
  reader.f_priv = NULL;
  fixture_task_ready = fixture_os_ready = 1;
  allocations = frees = fail_allocation = 0;
  entries = early_entries = schedules = polls = 0;
  cleared = copied = allocated_bytes = 0;
  ramlog_syslog_register();
}
void fixture_ready(int ready) { fixture_task_ready = fixture_os_ready = ready; }
void fixture_fail_allocation(int fail) { fail_allocation = fail; }
int fixture_open(void) { return g_ramlogfops.open(&reader); }
int fixture_close(void)
{
  int result = g_ramlogfops.close(&reader);
  reader.f_priv = NULL;
  return result;
}
ssize_t fixture_write(const char *data, size_t size)
{
  return ramlog_write(NULL, data, size);
}
ssize_t fixture_read(char *data, size_t size)
{
  return g_ramlogfops.read(&reader, data, size);
}
void fixture_seed_empty(uint32_t position)
{
  assert(reader.f_priv && depth == 0);
  g_sysdev.rl_header->rl_magic = RAMLOG_MAGIC_NUMBER;
  g_sysdev.rl_header->rl_head = position;
  ((struct ramlog_user_s *)reader.f_priv)->rl_tail = position;
}
size_t fixture_counter(int which)
{
  switch (which) {
    case 0: return allocations;
    case 1: return frees;
    case 2: return allocated_bytes;
    case 3: return cleared;
    case 4: return copied;
    case 5: return entries;
    case 6: return early_entries;
    case 7: return schedules;
    case 8: return polls;
    case 9: return depth;
    case 10: return sizeof(struct ramlog_header_s);
    case 11: return sizeof(struct ramlog_user_s);
    case 12: return g_sysdev.rl_bufsize;
    default: abort();
  }
}
