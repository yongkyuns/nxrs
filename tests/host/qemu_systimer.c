/* Mechanical QEMU clock injection for the actual pinned SYSTIMER functions. */
#include <inttypes.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* Unused native device fields retain their declarations; no QEMU ABI claim. */
typedef int QEMUTimer;
typedef int qemu_irq;
typedef int SysBusDevice;
typedef int MemoryRegion;
#include "systimer_types.inc"
#include "muldiv64.inc"

#define NANOSECONDS_PER_SECOND INT64_C(1000000000)
#define QEMU_CLOCK_VIRTUAL 1
#define CHECK(condition) do { \
    if (!(condition)) { \
        fprintf(stderr, "check failed: %s\n", #condition); \
        exit(1); \
    } \
} while (0)

static int64_t virtual_ns;

static int64_t qemu_clock_get_ns(int clock)
{
    CHECK(clock == QEMU_CLOCK_VIRTUAL);
    return virtual_ns;
}

static void esp_systimer_comparator_reprogram(ESPSysTimerComp *comparator)
{
    (void)comparator;
    /* These counter tests deliberately leave all comparators disabled. */
    CHECK(false);
}

#include "systimer_functions.inc"

static uint64_t position(int64_t ns)
{
    /* Independent exact reference: 16 MHz is two ticks per 125 ns. */
    return (__uint128_t)(uint64_t)ns * 2 / 125;
}

static void expect(const ESPSysTimerCounter *counter, uint64_t expected)
{
    if (counter->value != expected) {
        fprintf(stderr, "counter mismatch at ns=%" PRId64 ": observed=%" PRIu64
                " expected=%" PRIu64 "\n", virtual_ns, counter->value, expected);
        exit(1);
    }
}

int main(int argc, char **argv)
{
    CHECK(argc == 2);
    ESPSysTimerCounter counter = { .enabled = true };
    if (strcmp(argv[1], "coarse") == 0) {
        for (int seconds = 1; seconds <= 6; seconds++) {
            virtual_ns = seconds * NANOSECONDS_PER_SECOND;
            esp_systimer_flush_counter(&counter);
            expect(&counter, seconds * UINT64_C(16000000));
            esp_systimer_flush_counter(&counter);
            expect(&counter, counter.flushed);
        }
    } else if (strcmp(argv[1], "subtick") == 0) {
        for (virtual_ns = 1; virtual_ns <= 1000; virtual_ns++) {
            esp_systimer_flush_counter(&counter);
            expect(&counter, position(virtual_ns));
            CHECK(counter.flushed == counter.value);
            CHECK(counter.base == virtual_ns);
        }
    } else if (strcmp(argv[1], "partition") == 0) {
        const int64_t start = 17, duration = INT64_C(6000000000), reads = 293362;
        counter.base = start;
        counter.value = 12345;
        ESPSysTimerCounter sparse = counter;
        for (int64_t i = 1; i <= reads; i++) {
            virtual_ns = start + duration * i / reads;
            esp_systimer_flush_counter(&counter);
        }
        esp_systimer_flush_counter(&sparse);
        printf("six-second ticks: dense=%" PRIu64 " sparse=%" PRIu64 "\n",
               counter.value - 12345, sparse.value - 12345);
        expect(&counter, sparse.value);
        expect(&counter, 12345 + position(virtual_ns) - position(start));
    } else if (strcmp(argv[1], "load") == 0) {
        ESPSysTimerState state = { 0 };
        ESPSysTimerCounter *loaded = &state.counter[0];
        loaded->enabled = true;
        virtual_ns = 1003;
        esp_systimer_flush_counter(loaded);
        loaded->toload = 5000;
        esp_systimer_load_counter(&state, 0);
        CHECK(loaded->base == 1003 && loaded->value == 5000);
        CHECK(loaded->flushed == position(1003));
        for (virtual_ns = 1004; virtual_ns <= 3000; virtual_ns++) {
            esp_systimer_flush_counter(loaded);
            expect(loaded, 5000 + position(virtual_ns) - position(1003));
        }
        ESPSysTimerCounter *stopped = &state.counter[1];
        stopped->value = 23;
        stopped->base = 700;
        stopped->toload = 900;
        virtual_ns = 20000;
        esp_systimer_load_counter(&state, 1);
        esp_systimer_flush_counter(stopped);
        CHECK(stopped->value == 900 && stopped->flushed == 900 && stopped->base == 700);
    } else if (strcmp(argv[1], "wrap") == 0) {
        counter.value = ESP_SYSTIMER_52BIT_MASK - 3;
        for (virtual_ns = 1; virtual_ns <= 500; virtual_ns++) {
            esp_systimer_flush_counter(&counter);
            expect(&counter, (ESP_SYSTIMER_52BIT_MASK - 3 + position(virtual_ns)) &
                             ESP_SYSTIMER_52BIT_MASK);
        }
    } else if (strcmp(argv[1], "large") == 0) {
        for (int i = 0; i <= 1000; i++) {
            virtual_ns = INT64_MAX - 1000 + i;
            esp_systimer_flush_counter(&counter);
            expect(&counter, position(virtual_ns) & ESP_SYSTIMER_52BIT_MASK);
        }
    } else {
        CHECK(false);
    }
    printf("%s: passed\n", argv[1]);
    return 0;
}
