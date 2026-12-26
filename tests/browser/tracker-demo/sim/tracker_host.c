/* Export the device fixture's shared memory addresses to the browser worker. */
#include <stdint.h>
#include <emscripten.h>

EM_JS(void, host_tracker_register, (uintptr_t panel, uintptr_t sequence,
      uintptr_t touch, uintptr_t reads, uintptr_t error, uintptr_t hci,
      unsigned size), {
  Module['trackerDevices']({
    tracker_panel_rgb565: panel, tracker_frame_sequence: sequence,
    tracker_touch_input: touch, tracker_touch_reads: reads,
    tracker_model_error: error, hci, size
  });
});
