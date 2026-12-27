/* Shared native test MTD registration. The caller owns its backing storage. */
#ifndef RECORDING_FIXTURE_H
#define RECORDING_FIXTURE_H
#include <stddef.h>
#include <stdint.h>

int recording_fixture_register(uint8_t *settings_memory, size_t settings_size,
                               uint8_t *record_memory, size_t record_size,
                               const char *key, const char *raw,
                               const char *partition);
#endif
