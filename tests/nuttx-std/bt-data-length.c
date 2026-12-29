/* Exercise the actual HCI initialization helper with a controller stub. */
#include <assert.h>
#include <stdbool.h>
#include <errno.h>
#include <stddef.h>
#include <stdint.h>
#include <syslog.h>

#define FAR
#define MIN(a, b) ((a) < (b) ? (a) : (b))
#define BT_OGF_LE 8
#define BT_OP(group, command) (((group) << 10) | (command))

struct bt_buf_s
{
  uint8_t bytes[4];
  unsigned int len;
};

static struct
{
  uint8_t le_features[8];
  uint16_t le_mtu;
} g_btdev;

static struct bt_buf_s command;
static unsigned int sent;
static unsigned int warnings;
static bool no_buffer;
static int controller_result;

static struct bt_buf_s *bt_hci_cmd_create(uint16_t opcode, uint8_t len)
{
  assert(opcode == 0x2024 && len == 4);
  command.len = 0;
  return no_buffer ? NULL : &command;
}

static void bt_buf_put_le16(struct bt_buf_s *buf, uint16_t value)
{
  assert(buf->len + 2 <= sizeof(buf->bytes));
  buf->bytes[buf->len++] = value & 0xff;
  buf->bytes[buf->len++] = value >> 8;
}

static int bt_hci_cmd_send_sync(uint16_t opcode, struct bt_buf_s *buf,
                                struct bt_buf_s **response)
{
  assert(opcode == 0x2024 && buf == &command && buf->len == 4);
  assert(response == NULL);
  sent++;
  return controller_result;
}

static void log_warning(int priority, const char *format, int error)
{
  assert(priority == LOG_WARNING && format != NULL && error < 0);
  warnings++;
}

#define syslog log_warning
#include "bt-data-length-functions.h"

int main(void)
{
  g_btdev.le_mtu = 251;
  hci_suggest_data_length();
  assert(sent == 0 && warnings == 0);

  g_btdev.le_features[0] = 0x20;
  g_btdev.le_mtu = 27;
  hci_suggest_data_length();
  assert(sent == 0 && warnings == 0);

  g_btdev.le_mtu = 512;
  hci_suggest_data_length();
  assert(sent == 1 && warnings == 0);
  assert(command.bytes[0] == 0xfb && command.bytes[1] == 0);
  assert(command.bytes[2] == 0x48 && command.bytes[3] == 0x08);

  g_btdev.le_mtu = 64;
  hci_suggest_data_length();
  assert(sent == 2 && warnings == 0);
  assert(command.bytes[0] == 64 && command.bytes[1] == 0);
  assert(command.bytes[2] == 0x70 && command.bytes[3] == 0x02);

  no_buffer = true;
  hci_suggest_data_length();
  assert(sent == 2 && warnings == 1);

  no_buffer = false;
  controller_result = -EIO;
  hci_suggest_data_length();
  assert(sent == 3 && warnings == 2);
  return 0;
}
