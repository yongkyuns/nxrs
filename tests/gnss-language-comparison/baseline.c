/* Harness-only C app; the full pipeline translation unit is not linked. */
#include "contract.h"
#include <string.h>

int aiding_run(const struct bench_case *input, struct bench_report *report)
{
  (void)input;
  memset(report, 0, sizeof(*report));
  report->result = RESULT_BASELINE;
  return 0;
}

void aiding_layout(uint32_t out[8])
{
  const uint32_t layout[8] = {
    sizeof(struct bench_case), _Alignof(struct bench_case),
    sizeof(struct bench_report), _Alignof(struct bench_report),
    offsetof(struct bench_case, fresh_utc_ms),
    offsetof(struct bench_case, cache_path),
    offsetof(struct bench_report, request_started_us),
    offsetof(struct bench_report, initial_transport_us)
  };
  memcpy(out, layout, sizeof(layout));
}
