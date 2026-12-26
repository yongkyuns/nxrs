/* Register the stock file-backed audio device without host audio hardware. */
#include <nuttx/audio/audio_fake.h>

int nsh_main(int argc, char *argv[]);

int audio_sim_init(int argc, char *argv[])
{
  int ret = audio_fake_initialize();
  return ret < 0 ? ret : nsh_main(argc, argv);
}
