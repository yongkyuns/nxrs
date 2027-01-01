/* Test-only native request counters, copied at the existing resource sample. */
#ifndef TRACKER_HEAP_REQUESTS_H
#define TRACKER_HEAP_REQUESTS_H

#include <stdint.h>

enum tracker_heap_request_index
{
  TRACKER_KERNEL_REQUESTS,
  TRACKER_USER_REQUESTS,
  TRACKER_IMU_REQUESTS,
  TRACKER_GNSS_REQUESTS,
  TRACKER_FUSION_REQUESTS,
  TRACKER_APP_REQUESTS,
  TRACKER_COMMS_REQUESTS,
  TRACKER_WIFI_REQUESTS,
  TRACKER_CELLULAR_REQUESTS,
  TRACKER_TOUCH_REQUESTS,
  TRACKER_BT_COMMAND_REQUESTS,
  TRACKER_BT_DATA_REQUESTS,
  TRACKER_STORAGE_REQUESTS,
  TRACKER_OTHER_REQUESTS,
  TRACKER_REQUEST_FIELDS
};

extern volatile uint64_t tracker_heap_requests[TRACKER_REQUEST_FIELDS];
extern volatile int32_t tracker_heap_requests_status;
int tracker_heap_request_snapshot(void);

#endif
