/* Register only the existing simulator I2C model before the shell. The
 * smartwatch profile excludes the tracker model's SPI, touch and MTD options.
 */
#include <stdio.h>

int tracker_sim_imu_register(void);
int nsh_main(int argc, char *argv[]);

int smartwatch_activity_init(int argc, char *argv[])
{
  int ret = tracker_sim_imu_register();
  if (ret < 0)
    {
      printf("smartwatch I2C model initialization failed: %d\n", ret);
      return ret;
    }
  return nsh_main(argc, argv);
}
