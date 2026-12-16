/* Linker wrappers for the POSIX conformance build. Mark each simulated
 * Windows timer tick on the test socket between NUL announcements. */
#include "../src/plat.h"

static unsigned long now = ~0UL - 500UL;

unsigned long __wrap_plat_now_ms(void)
{
    return now;
}

void __wrap_plat_sleep_ms(int ms)
{
    (void)ms;
    now += 16UL;
    port_write(".", 1);
}
