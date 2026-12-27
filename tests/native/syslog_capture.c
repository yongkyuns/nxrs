/* Capture the application's Info records at the native syslog boundary.
 * The descriptor belongs to the process-lifecycle test, not the application.
 */
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <syslog.h>
#include <unistd.h>

#ifdef __APPLE__
#define CAPTURE_SYSLOG capture_syslog
static
#else
#define CAPTURE_SYSLOG syslog
#endif
void CAPTURE_SYSLOG(int priority, const char *format, ...)
{
    if (priority != (LOG_USER | LOG_INFO)) {
        return;
    }
    const char *descriptor = getenv("NXRS_TEST_SYSLOG_FD");
    if (!descriptor) {
        abort();
    }
    char bytes[512];
    va_list args;
    va_start(args, format);
    int length = vsnprintf(bytes, sizeof(bytes), format, args);
    va_end(args);
    if (length < 0 || (size_t)length >= sizeof(bytes) ||
        write(atoi(descriptor), bytes, (size_t)length) != length) {
        abort();
    }
}

#ifdef __APPLE__
/* Mach-O uses a two-level namespace. Explicitly interpose libc's symbol. */
typedef void (*syslog_callback)(int, const char *, ...);
__attribute__((used, section("__DATA,__interpose")))
static const struct {
    syslog_callback replacement;
    syslog_callback original;
} interpose_syslog = { capture_syslog, syslog };
#endif
