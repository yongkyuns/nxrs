/* Register the simulated tracker devices and, when configured, the H4 controller. */
#include <nuttx/config.h>

#include <errno.h>
#include <stdio.h>
#include "h4_uart.h"

#if defined(CONFIG_FS_FAT) && defined(CONFIG_XTENSA_EXTMEM_BSS)
#  include <nuttx/fs/fs.h>
#  include <nuttx/fs/ioctl.h>
#  include <string.h>
#  define ARCHIVE_SECTOR_BYTES 512
static uint8_t tracker_archive_disk[512 * 1024]
  __attribute__((section(".ext_ram.bss")));
volatile int32_t tracker_archive_write_error;
volatile uint32_t tracker_archive_rejected_writes;
volatile uint32_t tracker_archive_written_sectors;

static bool archive_span(blkcnt_t start, unsigned int count)
{
  const size_t sectors = sizeof(tracker_archive_disk) / ARCHIVE_SECTOR_BYTES;
  return start < sectors && count <= sectors - start;
}

static ssize_t archive_read(struct inode *inode, unsigned char *buffer,
                            blkcnt_t start, unsigned int count)
{
  if (!archive_span(start, count))
    {
      return -EINVAL;
    }
  memcpy(buffer, tracker_archive_disk + start * ARCHIVE_SECTOR_BYTES,
         count * ARCHIVE_SECTOR_BYTES);
  return count;
}

static ssize_t archive_write(struct inode *inode, const unsigned char *buffer,
                             blkcnt_t start, unsigned int count)
{
  if (!archive_span(start, count))
    {
      return -EINVAL;
    }
  int error = tracker_archive_write_error;
  if (error != 0)
    {
      tracker_archive_rejected_writes++;
      return -error;
    }
  memcpy(tracker_archive_disk + start * ARCHIVE_SECTOR_BYTES, buffer,
         count * ARCHIVE_SECTOR_BYTES);
  tracker_archive_written_sectors += count;
  return count;
}

static int archive_geometry(struct inode *inode, struct geometry *geometry)
{
  memset(geometry, 0, sizeof(*geometry));
  geometry->geo_available = true;
  geometry->geo_writeenabled = true;
  geometry->geo_nsectors = sizeof(tracker_archive_disk) / ARCHIVE_SECTOR_BYTES;
  geometry->geo_sectorsize = ARCHIVE_SECTOR_BYTES;
  return 0;
}

/* The FAT driver operates on real sectors. QTest can reject writes without
 * changing the filesystem, archive implementation or application. */
static const struct block_operations archive_operations =
{
  .read = archive_read,
  .write = archive_write,
  .geometry = archive_geometry,
};
#endif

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
#ifdef CONFIG_MM_ALLOC_REQUEST_TRACE
int tracker_heap_request_snapshot(void) weak_function;
#endif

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
#ifdef CONFIG_MM_ALLOC_REQUEST_TRACE
      if (tracker_heap_request_snapshot != NULL)
        {
          tracker_heap_request_snapshot();
        }
#endif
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
#  ifdef CONFIG_ESP32S3_SYSTIMER_PERF
#    include <nuttx/clock.h>
#  endif

/* Exercise the GNSS session's open/close pattern on different CPUs. Opening
 * again on the original CPU must be able to register the UART IRQ anew.
 */

static int check_gnss_uart_reopen(void)
{
  cpu_set_t saved;
  cpu_set_t core;
  int fd = -1;
#ifdef CONFIG_ESP32S3_SYSTIMER_PERF
  clock_t previous = 0;
#endif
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

#ifdef CONFIG_ESP32S3_SYSTIMER_PERF
      /* A timestamp on either CPU must fall between the device-clock reads.
       * Keep the actual count across CPU migrations to catch epoch jumps.
       */

      struct timespec before;
      struct timespec after;
      struct timespec stamp;
      if (clock_gettime(CLOCK_MONOTONIC, &before) < 0)
        {
          ret = -errno;
          break;
        }
      clock_t count = perf_gettime();
      perf_convert(count, &stamp);
      if (clock_gettime(CLOCK_MONOTONIC, &after) < 0 ||
          count <= previous || perf_getfreq() != 16000000 ||
          clock_timespec_compare(&before, &stamp) > 0 ||
          clock_timespec_compare(&stamp, &after) > 0)
        {
          ret = -EIO;
          break;
        }
      previous = count;
#endif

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
struct uart_rambuf_s tracker_hci_buffers[2];
#endif

#if defined(CONFIG_NET_TUN) && defined(CONFIG_NET_BINDTODEVICE) && \
    CONFIG_TUN_NINTERFACES >= 2
#  include <arpa/inet.h>
#  include <fcntl.h>
#  include <net/if.h>
#  include <netinet/in.h>
#  include <netutils/netlib.h>
#  include <nuttx/net/tun.h>
#  include <poll.h>
#  include <sys/ioctl.h>
#  include <sys/socket.h>
#  include <stdint.h>
#  include <string.h>
#  include <unistd.h>

int tls_tcp_bind_interface(int fd, uint32_t index);

static int route_interface(const char *ip, struct ifreq *request)
{
  struct in_addr address = { .s_addr = inet_addr(ip) };
  struct in_addr mask = { .s_addr = inet_addr("255.255.255.0") };
  int fd = open("/dev/tun", O_NONBLOCK | O_RDWR);
  if (fd < 0)
    {
      return -1;
    }

  if (ioctl(fd, TUNSETIFF, (unsigned long)request) < 0 ||
      netlib_set_ipv4addr(request->ifr_name, &address) < 0 ||
      netlib_set_ipv4netmask(request->ifr_name, &mask) < 0 ||
      netlib_ifup(request->ifr_name) < 0)
    {
      close(fd);
      return -1;
    }

  return fd;
}

/* The ordinary OS route to 192.0.2.3 is the first TUN. Select the second,
 * then require its queue alone to receive the TCP SYN. Exercise the exact
 * native helper used by TcpDial and keep this control outside app runtime.
 */
static int check_bound_route(void)
{
  struct ifreq ordinary = { .ifr_flags = IFF_TUN };
  struct ifreq selected = { .ifr_flags = IFF_TUN };
  int first = route_interface("192.0.2.1", &ordinary);
  int second = route_interface("198.51.100.1", &selected);
  int result = -EIO;
  int fd = -1;
  const char *stage = "open both TUN devices";
  struct sockaddr_in peer = {0};
  struct pollfd fds[2] = {
    { .fd = first, .events = POLLIN },
    { .fd = second, .events = POLLIN },
  };
  unsigned char packet[128];

  if (first < 0 || second < 0)
    {
      goto out;
    }

  peer.sin_family = AF_INET;
  peer.sin_port = htons(12345);
  peer.sin_addr.s_addr = inet_addr("192.0.2.3");

  for (int bound = 0; bound < 2; bound++)
    {
      stage = "open nonblocking TCP socket";
      fd = socket(AF_INET, SOCK_STREAM, 0);
      if (fd < 0 || fcntl(fd, F_SETFL, O_NONBLOCK) < 0)
        {
          goto out;
        }

      if (bound)
        {
          stage = "bind TCP socket to second interface";
          unsigned int index = if_nametoindex(selected.ifr_name);
          if (index == 0 || tls_tcp_bind_interface(fd, index) < 0)
            {
              goto out;
            }
        }

      stage = bound ? "connect bound TCP socket" : "connect ordinary TCP socket";
      int connected = connect(fd, (const struct sockaddr *)&peer, sizeof(peer));
      if (connected < 0 && errno != EINPROGRESS)
        {
          goto out;
        }

      stage = bound ? "read bound TCP SYN" : "read ordinary TCP SYN";
      int events = poll(fds, 2, 2000);
      if (events != 1 || !(fds[bound].revents & POLLIN) ||
          fds[1 - bound].revents != 0)
        {
          printf("route control: bound=%d events=%d first=%x second=%x\n",
                 bound, events, fds[0].revents, fds[1].revents);
          goto out;
        }

      ssize_t length = read(fds[bound].fd, packet, sizeof(packet));
      if (length < 40 || (packet[0] >> 4) != 4 ||
          packet[9] != IPPROTO_TCP)
        {
          printf("route control: bound=%d packet bytes=%ld\n", bound,
                 (long)length);
          goto out;
        }

      struct in_addr source = { .s_addr = inet_addr(bound ?
                                  "198.51.100.1" : "192.0.2.1") };
      if (memcmp(packet + 12, &source, 4) != 0)
        {
          printf("route control: bound=%d source=%u.%u.%u.%u\n",
                 bound, packet[12], packet[13], packet[14], packet[15]);
          goto out;
        }

      close(fd);
      fd = -1;
    }

  result = 0;

out:
  if (result < 0)
    {
      printf("route control failed: %s errno=%d\n", stage, errno);
    }
  if (fd >= 0)
    {
      close(fd);
    }
  if (second >= 0)
    {
      close(second);
    }
  if (first >= 0)
    {
      close(first);
    }
  return result;
}
#endif

int tracker_sim_devices(void);
int nsh_main(int argc, char *argv[]);

int tracker_sim_init(int argc, char *argv[])
{
  const char *stage = "register simulated devices";
  int ret = tracker_sim_devices();
#if defined(CONFIG_FS_FAT) && defined(CONFIG_XTENSA_EXTMEM_BSS)
  if (ret >= 0)
    {
      stage = "register fixed archive test disk";
      ret = register_blockdriver("/dev/ram7", &archive_operations, 0660, NULL);
    }
#endif
#if defined(CONFIG_NET_TUN) && defined(CONFIG_NET_BINDTODEVICE) && \
    CONFIG_TUN_NINTERFACES >= 2
  if (ret >= 0)
    {
      stage = "bind TCP to the selected interface";
      ret = check_bound_route();
      if (ret >= 0)
        {
          puts("PASS: TCP interface selection with two live IPv4 routes");
        }
    }
#endif
#if defined(CONFIG_SMP) && defined(CONFIG_ESP32S3_UART1)
  if (ret >= 0)
    {
      stage = "reopen GNSS UART after cross-core close";
      ret = check_gnss_uart_reopen();
      if (ret >= 0)
        {
          puts("PASS: GNSS UART reopened after cross-core close");
#ifdef CONFIG_ESP32S3_SYSTIMER_PERF
          puts("PASS: shared performance timestamps on both CPUs");
#endif
        }
    }
#endif
#ifdef CONFIG_BLUETOOTH_UART_SHIM
#ifdef CONFIG_RAM_UART
  const char *hci = "/dev/tracker_hci";
  if (ret >= 0)
    {
      stage = "register RAM UART";
      ret = h4_ram_uart_register(hci, tracker_hci_buffers);
    }
#else
  const char *hci = "/dev/ttyS2";
#endif
  if (ret >= 0)
    {
      stage = "register H4 controller";
      ret = h4_uart_register(hci);
    }

#endif

  if (ret < 0)
    {
      printf("tracker simulator initialization failed: %d (%s)\n", ret, stage);
      return ret;
    }

#ifdef TRACKER_DEMO_AUTOSTART
  char *tracker_args[] = { "motion_tracker", "--interval-ms", "500",
#ifdef TRACKER_DEMO_RECORDED
                           "--map-zoom", "16",
#endif
                           NULL };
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
