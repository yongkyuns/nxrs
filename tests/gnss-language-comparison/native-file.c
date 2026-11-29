/* Qualification-only translation of native file headers and scalar ABI.
 * Rust owns file lifetime, exact-I/O loops, cache policy and all aiding logic.
 * These bytes are linked only into the full variants that call them. */
#include <errno.h>
#include <fcntl.h>
#include <stddef.h>
#include <stdio.h>
#include <sys/types.h>
#include <unistd.h>

int bench_file_open(const char *path, int create)
{
  return create ? open(path, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0666)
                : open(path, O_RDONLY | O_CLOEXEC);
}

ssize_t bench_file_read(int fd, void *bytes, size_t length)
{
  return read(fd, bytes, length);
}

ssize_t bench_file_write(int fd, const void *bytes, size_t length)
{
  return write(fd, bytes, length);
}

int bench_file_sync(int fd) { return fsync(fd); }
int bench_file_close(int fd) { return close(fd); }
int bench_file_rename(const char *from, const char *to) { return rename(from, to); }
int bench_file_unlink(const char *path) { return unlink(path); }

/* Translate only the native error constants needed by the Rust control. */
int bench_file_error(void)
{
  return errno == EINTR ? 1 : errno == ENOENT ? 2 : 3;
}
