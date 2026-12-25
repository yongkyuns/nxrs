/* Exercise the native stack monitor's procfs reads with a retiring task. */
#include <assert.h>
#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

static enum { VALID, STATUS_GONE, STACK_GONE, STACK_PARTIAL,
              STACK_MISSING, STACK_IO, ZERO_REPORTED, OPEN_GONE } scenario;
static int status_token, stack_token;
static int line, read_error;
static int opened, closed;

static FILE *sample_open(const char *path, const char *mode)
{
  int status = strstr(path, "/status") != NULL;
  if (!status && scenario == OPEN_GONE)
    {
      errno = ENOENT;
      return NULL;
    }
  line = read_error = 0;
  opened++;
  return (FILE *)(status ? &status_token : &stack_token);
}

static char *sample_read(char *output, int size, FILE *stream)
{
  const char *value = NULL;
  int index = line++;
  if (stream == (FILE *)&status_token)
    {
      if (index == 0) value = "Name: cellular\n";
      else if (scenario == STATUS_GONE) read_error = ENODEV;
    }
  else if (scenario == STACK_GONE || scenario == STACK_IO)
    {
      read_error = scenario == STACK_GONE ? ENODEV : EIO;
    }
  else if (index == 0)
    {
      value = scenario == ZERO_REPORTED ? "StackSize: 0\n" : "StackSize: 15136\n";
    }
  else if (index == 1 && scenario == STACK_PARTIAL)
    {
      read_error = ENODEV;
    }
  else if (index == 1 && scenario != STACK_MISSING)
    {
      value = scenario == ZERO_REPORTED ? "StackUsed: 0\n" : "StackUsed: 11872\n";
    }
  if (read_error) errno = read_error;
  if (value == NULL) return NULL;
  assert(strlen(value) < (size_t)size);
  return strcpy(output, value);
}

static int sample_error(FILE *stream) { return read_error != 0; }
static int sample_close(FILE *stream) { closed++; return 0; }

#define fopen sample_open
#define fgets sample_read
#define ferror sample_error
#define fclose sample_close
#define main stackmonitor_start_main
#include "stackmonitor.c"
#undef main

int main(void)
{
  struct dirent entry = {0};
  strcpy(entry.d_name, "15");
  const int expected[] = {0, 0, 0, 0, -EINVAL, -EIO, 0, 0};
  for (scenario = VALID; scenario <= OPEN_GONE; scenario++)
    {
      int result = stkmon_process_directory(&entry);
      if (result != expected[scenario]) return 1 + scenario;
      assert(opened == closed);
    }
  return 0;
}
