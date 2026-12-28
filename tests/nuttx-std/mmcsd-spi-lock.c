/* Exercise real MMCSD lock and initialization code with a shared bus. */
#include <assert.h>
#include <stdbool.h>
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <stdint.h>
#include <time.h>

#define FAR
#define OK 0
#define CONFIG_MMCSD_SPIMODE 0
#define CONFIG_MMCSD_IDMODE_CLOCK 400000
#define MMCSD_SLOTSTATUS_MEDIACHGD 1
#define MMCSD_MODE 0660
#define finfo(...) ((void)0)
#define ferr(...) ((void)0)

typedef struct { bool initialized, held; int error; } mutex_t;
struct spi_dev_s { bool lcd, sd, selected; int error, configured, clocks, busy_polls; };
struct mmcsd_slot_s { mutex_t lock; struct spi_dev_s *spi; int spispeed, state; };
static struct mmcsd_slot_s g_mmcsdslot[1];
static int g_bops;
static int initialized_media, registered;

static int nxmutex_init(mutex_t *lock) { lock->initialized = true; return 0; }
static int nxmutex_destroy(mutex_t *lock)
{
  assert(lock->initialized && !lock->held);
  lock->initialized = false;
  return 0;
}
static int nxmutex_lock(mutex_t *lock)
{
  assert(lock->initialized && !lock->held);
  if (lock->error) return lock->error;
  lock->held = true;
  return 0;
}
static int nxmutex_unlock(mutex_t *lock)
{
  assert(lock->held);
  lock->held = false;
  return 0;
}
static int SPI_LOCK(struct spi_dev_s *spi, bool lock)
{
  if (lock && spi->error) return spi->error;
  assert(!spi->lcd && spi->sd != lock);
  spi->sd = lock;
  return 0;
}

/* Count configuration even without ownership, to detect the baseline bug. */
#define SPI_SETMODE(spi, value) ((spi)->configured++)
#define SPI_SETBITS(spi, value) ((spi)->configured++)
#define SPI_HWFEATURES(spi, value) ((spi)->configured++)
#define SPI_SETFREQUENCY(spi, value) ((spi)->configured++)
static uint8_t SPI_SEND(struct spi_dev_s *spi, int value)
{
  assert(spi->sd && value == 0xff);
  spi->clocks++;
  if (spi->selected && spi->busy_polls > 0)
    {
      spi->busy_polls--;
      return 0;
    }

  return 0xff;
}
#ifndef EXPECT_BASELINE_BUG
#define SPIDEV_MMCSD(n) (n)
#define MMCSD_DELAY_500MS 5
static clock_t ticks;
static struct mmcsd_slot_s *active_slot;
static bool fail_reacquire;
#define START_TIME ticks
#define ELAPSED_TIME(start) (ticks - (start))
static void SPI_SELECT(struct spi_dev_s *spi, int device, bool selected)
{
  assert(device == 0 && spi->sd);
  spi->selected = selected;
}
static void nxsched_usleep(int usec)
{
  struct spi_dev_s *spi = active_slot->spi;
  assert(usec == 1000 && active_slot->lock.held);
  assert(!spi->sd && !spi->selected);
  /* A display operation can own and change the bus while the card is busy. */
  spi->configured = 0;
  ticks++;
  if (fail_reacquire) spi->error = -EINTR;
}
#endif
#define SPI_REGISTERCALLBACK(...) ((void)0)
static int mmcsd_mediainitialize(struct mmcsd_slot_s *slot)
{
  assert(slot->spi->sd);
  initialized_media++;
  return 0;
}
static int register_blockdriver(const char *name, const void *ops,
                                int mode, void *slot)
{
  assert(strcmp(name, "/dev/mmcsd0") == 0 && ops && mode && slot);
  registered++;
  return 0;
}

#include "mmcsd-spi-lock-functions.h"

int main(void)
{
  struct spi_dev_s spi = { .lcd = true, .error = -EINTR };
  struct mmcsd_slot_s slot = { .lock = { .initialized = true }, .spi = &spi };
  slot.lock.error = -EINTR;
  assert(mmcsd_lock(&slot) == -EINTR && !slot.lock.held && !spi.configured);
  slot.lock.error = 0;
#ifdef EXPECT_BASELINE_BUG
  assert(mmcsd_lock(&slot) == 0 && slot.lock.held && spi.configured == 4);
  assert(spi.lcd && !spi.sd && !spi.clocks);
#else
  for (int i = 0; i < 2; i++)
    {
      spi.error = i ? -EIO : -EINTR;
      assert(mmcsd_lock(&slot) == spi.error);
      assert(!slot.lock.held && spi.lcd && !spi.sd && !spi.configured && !spi.clocks);
    }
  assert(mmcsd_spislotinitialize(0, 0, &spi) == -EIO);
  assert(!g_mmcsdslot[0].lock.initialized && !g_mmcsdslot[0].spi);
  assert(!initialized_media && !registered && !spi.configured && !spi.clocks);
  spi.error = 0;
  spi.lcd = false;
  assert(mmcsd_lock(&slot) == 0 && slot.lock.held && spi.sd);
  assert(spi.configured == 4);
  mmcsd_unlock(&slot);
  assert(!slot.lock.held && !spi.sd && spi.clocks == 1);
  assert(mmcsd_spislotinitialize(0, 0, &spi) == 0);
  assert(initialized_media == 1 && registered == 1 && spi.clocks == 2);
  assert(!g_mmcsdslot[0].lock.held && !spi.sd);

  active_slot = &slot;
  assert(mmcsd_lock(&slot) == OK);
  SPI_SELECT(&spi, 0, true);
  spi.busy_polls = 2;
  assert(mmcsd_waitwrite(&slot) == OK && ticks == 2);
  assert(slot.lock.held && spi.sd && spi.selected && spi.configured == 4);
  SPI_SELECT(&spi, 0, false);
  mmcsd_unlock(&slot);

  assert(mmcsd_lock(&slot) == OK);
  SPI_SELECT(&spi, 0, true);
  spi.busy_polls = 100;
  ticks = 0;
  assert(mmcsd_waitwrite(&slot) == -ETIMEDOUT && ticks == MMCSD_DELAY_500MS);
  assert(slot.lock.held && !spi.sd && !spi.selected);
  nxmutex_unlock(&slot.lock);

  assert(mmcsd_lock(&slot) == OK);
  SPI_SELECT(&spi, 0, true);
  fail_reacquire = true;
  assert(mmcsd_waitwrite(&slot) == -EINTR);
  assert(slot.lock.held && !spi.sd && !spi.selected && spi.configured == 0);
  nxmutex_unlock(&slot.lock);
#endif
  return 0;
}
