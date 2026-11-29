#ifndef GNSS_LANGUAGE_FIXTURE_SCHEMA_H
#define GNSS_LANGUAGE_FIXTURE_SCHEMA_H
#include "contract.h"

struct bench_segment {
  const uint8_t *data;
  uint32_t length;
  uint32_t repeat;
};

/* This describes only input bytes and mechanical I/O fault schedules. */
struct bench_fixture {
  struct bench_case input;
  const struct bench_segment *source;
  uint32_t source_count;
  const struct bench_segment *cache;
  uint32_t cache_count;
  const struct bench_segment *temporary;
  uint32_t temporary_count;
  uint32_t tick_us;
  uint32_t source_chunk;
  uint32_t request_chunk;
  uint32_t uart_chunk;
  uint32_t read_block_every;
  uint32_t read_intr_every;
  uint32_t request_block_every;
  uint32_t request_intr_every;
  uint32_t uart_block_every;
  uint32_t uart_intr_every;
  uint32_t flush_blocks;
  uint32_t source_fail_after;
  uint32_t source_stall_after;
  uint32_t uart_fail_after;
  uint32_t uart_stall_after;
  uint32_t uart_zero_after;
  uint32_t clock_jump_after_tx;
  uint32_t clock_jump_us;
};
#endif
