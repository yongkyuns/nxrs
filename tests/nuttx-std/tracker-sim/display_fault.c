/* Test only: interrupt one LCD scene at the native SPI transaction boundary. */
#include <errno.h>
#include <nuttx/spi/spi_transfer.h>
#include <stdio.h>

int __real_spi_transfer(struct spi_dev_s *dev, struct spi_sequence_s *seq);

int __wrap_spi_transfer(struct spi_dev_s *dev, struct spi_sequence_s *seq)
{
  static unsigned int strips;
  if (seq->dev == SPIDEV_DISPLAY(0) && seq->ntrans == 2 &&
      seq->trans[0].nwords == 1 && seq->trans[0].txbuffer != NULL &&
      *(const uint8_t *)seq->trans[0].txbuffer == 0x2c && ++strips == 200)
    {
      /* Earlier strips of this scene may already be visible. The next
       * presentation must retry a complete scene, not just its damage.
       */
      printf("NXRS_LCD_INJECT strip=%u\n", strips);
      return -EIO;
    }

  return __real_spi_transfer(dev, seq);
}
