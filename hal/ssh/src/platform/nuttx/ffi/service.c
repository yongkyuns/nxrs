/* SPDX-License-Identifier: MIT */
#include <nuttx/config.h>
#include <builtin/builtin.h>
#include <errno.h>
#include <stddef.h>
#include <stdlib.h>
#include <sys/wait.h>

int maintenance_spawn(void)
{
  char *argv[] = {"dropbear", "start", NULL};
  int pid = exec_builtin("dropbear", argv, NULL);
  return pid < 0 ? -errno : pid;
}

int maintenance_reaped(int pid)
{
  int status;
  int found = waitpid(pid, &status, WNOHANG);
  if (found <= 0)
    {
      return found < 0 && errno != EINTR ? -errno : 0;
    }

  return WIFEXITED(status) && WEXITSTATUS(status) == EXIT_SUCCESS ? 1 : 2;
}

const char *maintenance_hostkey(void)
{
  return CONFIG_NETUTILS_DROPBEAR_HOSTKEY_PATH;
}

const char *maintenance_passwd(void)
{
  return CONFIG_FSUTILS_PASSWD_PATH;
}

const char *maintenance_bind_address(void)
{
  return CONFIG_NETUTILS_DROPBEAR_BIND_ADDRESS;
}
