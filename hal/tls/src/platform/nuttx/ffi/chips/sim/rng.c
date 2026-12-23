#include <nuttx/config.h>
#include <stdbool.h>

#if defined(CONFIG_HOST_WASM) && defined(CONFIG_DEV_RANDOM)
extern bool sim_entropy_available(void);
#endif

bool tls_rng_admitted(void)
{
#if defined(CONFIG_HOST_WASM) && defined(CONFIG_DEV_RANDOM)
  return sim_entropy_available();
#else
  return false;
#endif
}
