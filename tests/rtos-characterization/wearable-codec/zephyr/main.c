#include <zephyr/kernel.h>
#include <zephyr/sys/printk.h>
#include <stdint.h>

extern uint64_t wearable_codec_check(void);

int main(void)
{
    uint64_t digest = wearable_codec_check();
    printk("50 blocks, 16000 samples, 8200 bytes, digest %08x%08x\n",
           (unsigned int)(digest >> 32), (unsigned int)digest);
    return 0;
}
