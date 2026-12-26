/* No coprocessor state is needed for the generic CPU path. */
int execution_vector_enabled(void)
{
  return 0;
}

void execution_vector_set(int enabled)
{
  (void)enabled;
}
