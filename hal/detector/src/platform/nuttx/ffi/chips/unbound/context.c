/* No coprocessor state is needed for the generic CPU path. */
int detector_compute_enabled(void)
{
  return 0;
}

void detector_compute_set(int enabled)
{
  (void)enabled;
}
