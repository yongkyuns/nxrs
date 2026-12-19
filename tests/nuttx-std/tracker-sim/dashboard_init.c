/* Register the simulated tracker devices and, when configured, the H4 controller. */
#include <nuttx/config.h>

#include <errno.h>
#include <stdio.h>

#if defined(CONFIG_ESP32S3_SPIRAM_USER_HEAP) && defined(CONFIG_RAM_UART)
#  include <malloc.h>
#  include <stdint.h>
#  include <nuttx/arch.h>
#  include <nuttx/clock.h>
#  include <nuttx/mm/mm.h>
#  include <nuttx/wqueue.h>

/* Qtest requests observations from the existing low-priority work queue.
 * Both allocator walks run in task context with the normal heap locks.
 * Publish fixed scalar rows only after both walks finish. No logging,
 * retained allocation, or additional worker is needed for a sample.
 */

volatile uint32_t tracker_heap_request;
volatile uint32_t tracker_heap_ready;
volatile uint32_t tracker_heap_rows[2][7];
volatile int32_t tracker_heap_error;
static struct work_s g_tracker_heap_work;

static void tracker_store_heap(volatile uint32_t row[7], struct mallinfo info)
{
  row[0] = info.arena;
  row[1] = info.uordblks;
  row[2] = info.fordblks;
  row[3] = info.usmblks;
  row[4] = info.mxordblk;
  row[5] = info.aordblks;
  row[6] = info.ordblks;
}

static void tracker_heap_observe(void *arg)
{
  uint32_t request = tracker_heap_request;
  (void)arg;
  if (request == UINT32_MAX)
    {
      return;
    }

  if (request != tracker_heap_ready)
    {
      tracker_store_heap(tracker_heap_rows[0], kmm_mallinfo());
      tracker_store_heap(tracker_heap_rows[1], mallinfo());
      SMP_MB();
      tracker_heap_ready = request;
    }

  tracker_heap_error = work_queue(LPWORK, &g_tracker_heap_work,
                                  tracker_heap_observe, NULL,
                                  MSEC2TICK(250));
}
#endif

#if defined(CONFIG_SMP) && defined(CONFIG_ESP32S3_UART1)
#  include <fcntl.h>
#  include <sched.h>
#  include <stdbool.h>
#  include <unistd.h>
#  include <nuttx/arch.h>

/* Exercise the GNSS session's open/close pattern on different CPUs. Opening
 * again on the original CPU must be able to register the UART IRQ anew.
 */

static int check_gnss_uart_reopen(void)
{
  cpu_set_t saved;
  cpu_set_t core;
  int fd = -1;
  int ret = sched_getaffinity(0, sizeof(saved), &saved);
  if (ret < 0)
    {
      return -errno;
    }

  /* Reopen twice on each owner after closing from its peer. */

  for (unsigned int step = 0; step < 8; step++)
    {
      const bool opening = (step % 2) == 0;
      const unsigned int cpu = (step / 4) ^ (step % 2);
      CPU_ZERO(&core);
      CPU_SET(cpu, &core);
      if (sched_setaffinity(0, sizeof(core), &core) < 0 ||
          up_cpu_index() != cpu)
        {
          ret = -EIO;
          break;
        }

      if (opening)
        {
          fd = open("/dev/ttyS1", O_RDWR | O_NONBLOCK);
          if (fd < 0)
            {
              ret = -errno;
              break;
            }
        }
      else
        {
          ret = close(fd);
          fd = -1;
          if (ret < 0)
            {
              ret = -errno;
              break;
            }
        }
    }

  if (fd >= 0)
    {
      close(fd);
    }
  return sched_setaffinity(0, sizeof(saved), &saved) < 0 ? -errno : ret;
}
#endif

#if defined(CONFIG_STACKCHECK_MARGIN) && CONFIG_STACKCHECK_MARGIN == 256
#  include <stdint.h>
#  include <unistd.h>
#  include <nuttx/sched.h>

/* The QEMU guard control touches the last word inside this console task's
 * reserved margin after the tracker has exited.
 */

volatile uintptr_t tracker_console_stack_base;
#endif

#ifdef TRACKER_DEMO_AUTOSTART
#  include <builtin/builtin.h>
#endif

#ifdef CONFIG_RAM_UART
#include <stddef.h>
#include <nuttx/serial/uart_ram.h>

struct uart_rambuf_s tracker_hci_buffers[2];
_Static_assert(offsetof(struct uart_rambuf_s, wroff) == CONFIG_RAM_UART_BUFSIZE &&
               offsetof(struct uart_rambuf_s, rdoff) == CONFIG_RAM_UART_BUFSIZE + 4 &&
               sizeof(struct uart_rambuf_s) == CONFIG_RAM_UART_BUFSIZE + 8,
               "RAM UART layout must match the qtest peer");
#endif
#ifdef CONFIG_BLUETOOTH_UART_SHIM
#include <nuttx/wireless/bluetooth/bt_uart.h>
#include <nuttx/wireless/bluetooth/bt_uart_shim.h>
#endif

int tracker_sim_devices(void);
int nsh_main(int argc, char *argv[]);

int tracker_sim_init(int argc, char *argv[])
{
  const char *stage = "register simulated devices";
  int ret = tracker_sim_devices();
#if defined(CONFIG_SMP) && defined(CONFIG_ESP32S3_UART1)
  if (ret >= 0)
    {
      stage = "reopen GNSS UART after cross-core close";
      ret = check_gnss_uart_reopen();
      if (ret >= 0)
        {
          puts("PASS: GNSS UART reopened after cross-core close");
        }
    }
#endif
#ifdef CONFIG_BLUETOOTH_UART_SHIM
#ifdef CONFIG_RAM_UART
  const char *hci = "/dev/tracker_hci";
  if (ret >= 0)
    {
      stage = "register RAM UART";
      ret = uart_ram_register(hci, tracker_hci_buffers, false);
    }
#else
  const char *hci = "/dev/ttyS2";
#endif
  if (ret >= 0)
    {
      stage = "register H4 controller";
      struct btuart_lowerhalf_s *lower = btuart_shim_getdevice(hci);
      ret = lower ? btuart_register(lower) : -ENODEV;
    }

#endif

  if (ret < 0)
    {
      printf("tracker simulator initialization failed: %d (%s)\n", ret, stage);
      return ret;
    }

#ifdef TRACKER_DEMO_AUTOSTART
  char *tracker_args[] = { "motion_tracker", "--interval-ms", "500", NULL };
  if (exec_builtin(tracker_args[0], tracker_args, NULL) < 0)
    {
      printf("motion tracker startup failed: %d\n", errno);
    }
#endif

#if defined(CONFIG_STACKCHECK_MARGIN) && CONFIG_STACKCHECK_MARGIN == 256
  tracker_console_stack_base =
    (uintptr_t)nxsched_get_tcb(getpid())->stack_base_ptr;
#endif
#if defined(CONFIG_ESP32S3_SPIRAM_USER_HEAP) && defined(CONFIG_RAM_UART)
  ret = work_queue(LPWORK, &g_tracker_heap_work, tracker_heap_observe,
                   NULL, MSEC2TICK(250));
  if (ret < 0)
    {
      printf("tracker simulator initialization failed: %d (heap observer)\n",
             ret);
      return ret;
    }
#endif
  return nsh_main(argc, argv);
}
