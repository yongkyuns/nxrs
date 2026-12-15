/* Target-header scheduler access. Rust owns the scoped lease. */
#include <stdint.h>
#include <sched.h>
#include <unistd.h>
int detector_compute_cpus(void)
{
  return (int)sysconf(_SC_NPROCESSORS_ONLN);
}
int detector_affinity_get(uint32_t *result)
{
  cpu_set_t mask = 0;
  _Static_assert(sizeof(cpu_set_t) <= sizeof(uint32_t), "affinity mask capacity");
  int status = sched_getaffinity(0, sizeof(mask), &mask);
  if (status == 0) *result = (uint32_t)mask;
  return status;
}
int detector_affinity_set(uint32_t value)
{
  cpu_set_t mask = (cpu_set_t)value;
  return sched_setaffinity(0, sizeof(mask), &mask);
}
int detector_current_cpu(void) { return sched_getcpu(); }
