/* Reuse the native tracker IMU and optical SPI/GPIO register models. */
int tracker_sim_imu_register(void);
int ppg_fixture_register_clocked_irq(void);
int nsh_main(int argc, char *argv[]);

int smartwatch_optical_init(int argc, char *argv[])
{
  int ret = tracker_sim_imu_register();
  if (ret >= 0)
    {
      ret = ppg_fixture_register_clocked_irq();
    }
  return ret < 0 ? ret : nsh_main(argc, argv);
}
