/* Physical CoreS3 witness. Run before either BMI270 is streaming. */

#include <errno.h>
#include <fcntl.h>
#include <nuttx/i2c/i2c_master.h>
#include <stdint.h>
#include <stdio.h>
#include <sys/ioctl.h>
#include <unistd.h>

static int read_id(int fd, uint16_t addr, size_t length)
{
  uint8_t reg = 0;
  uint8_t data[33] = {0};
  struct i2c_msg_s messages[] =
  {
    { .frequency = 400000, .addr = addr, .flags = I2C_M_NOSTOP,
      .buffer = &reg, .length = 1 },
    { .frequency = 400000, .addr = addr, .flags = I2C_M_READ,
      .buffer = data, .length = length }
  };
  struct i2c_transfer_s transfer = { .msgv = messages, .msgc = 2 };
  int ret = ioctl(fd, I2CIOC_TRANSFER, (unsigned long)&transfer);
  return ret < 0 ? -errno : data[0];
}

int i2c_chain_witness(void)
{
  int fd = open("/dev/i2c0", O_RDWR);
  if (fd < 0)
    {
      return -errno;
    }

  /* 31 is the chain limit. 32 and 33 take the legacy path. On this fixture,
   * 0x6f is unpopulated and 0x68/0x69 are BMI270s with chip ID 0x24.
   */

  int ret = 0;
  for (int i = 0; i < 16; i++)
    {
      if (read_id(fd, 0x68, 1) != 0x24 ||
          read_id(fd, 0x69, 31) != 0x24 ||
          read_id(fd, 0x68, 32) != 0x24 ||
          read_id(fd, 0x69, 33) != 0x24 ||
          read_id(fd, 0x6f, 1) != -EIO ||
          read_id(fd, 0x69, 33) != 0x24 ||
          read_id(fd, 0x6f, 33) != -EIO ||
          read_id(fd, 0x68, 2) != 0x24)
        {
          ret = -EIO;
          break;
        }
    }

  close(fd);
  return ret;
}

int __real_init_main(int argc, char *argv[]);

int __wrap_init_main(int argc, char *argv[])
{
  int ret = i2c_chain_witness();
  printf("CoreS3 I2C chain witness: %d\n", ret);
  return ret < 0 ? ret : __real_init_main(argc, argv);
}
