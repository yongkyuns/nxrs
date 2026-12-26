/* Mechanical NuttX button ioctl argument adaptation. */
#include <nuttx/input/buttons.h>
#include <stdint.h>
#include <sys/ioctl.h>

_Static_assert(sizeof(btn_buttonset_t) == sizeof(uint32_t), "button state width");

int button_supported(int fd, uint32_t *supported)
{
    return ioctl(fd, BTNIOC_SUPPORTED, (unsigned long)(uintptr_t)supported);
}

int button_select(int fd, uint32_t mask)
{
    struct btn_pollevents_s events = { .bp_press = mask, .bp_release = mask };
    return ioctl(fd, BTNIOC_POLLEVENTS, (unsigned long)(uintptr_t)&events);
}
