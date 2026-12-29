/* Qualification-only: observe negotiated link-layer data length without
 * recording payloads or peer identifiers. The ESP32-S3 callback runs in
 * task context; never log from an interrupt-context provider.
 */
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <nuttx/arch.h>
#include <nuttx/wireless/bluetooth/bt_driver.h>
#include <nuttx/wireless/bluetooth/bt_hci.h>
#include <syslog.h>

static uint16_t le16(const uint8_t *value)
{
  return value[0] | ((uint16_t)value[1] << 8);
}

int __real_bt_receive(struct bt_driver_s *driver, enum bt_buf_type_e type,
                      void *data, size_t len);

int __wrap_bt_receive(struct bt_driver_s *driver, enum bt_buf_type_e type,
                      void *data, size_t len)
{
  const uint8_t *event = data;
  bool changed = type == BT_EVT && len >= 13 && event[1] >= 11 &&
                 event[1] <= len - 2 && event[0] == BT_HCI_EVT_LE_META_EVENT &&
                 event[2] == BT_HCI_EVT_LE_DATA_LEN_CHANGE;
  uint16_t tx = changed ? le16(event + 5) : 0;
  uint16_t rx = changed ? le16(event + 9) : 0;
  uint16_t tx_time = changed ? le16(event + 7) : 0;
  uint16_t rx_time = changed ? le16(event + 11) : 0;
  int ret = __real_bt_receive(driver, type, data, len);

  if (changed && ret >= 0 && !up_interrupt_context())
    {
      syslog(LOG_INFO, "NXRS_HCI_DATA_LENGTH tx=%u rx=%u tx_us=%u rx_us=%u\n",
             tx, rx, tx_time, rx_time);
    }

  return ret;
}
