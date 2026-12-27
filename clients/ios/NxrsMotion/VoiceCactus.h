#ifndef NXRS_VOICE_CACTUS_H
#define NXRS_VOICE_CACTUS_H
// Cactus 4.2.2 C ABI. Used only in the explicitly prepared voice build.
int cactus_load(const unsigned char *weights, unsigned long long count);
int cactus_init(const char *prompt, const char *tools, const char *index_path);
void cactus_set_threads(int threads);
void cactus_reset(void);
int cactus_transcribe(const float *pcm, int samples, const char *language,
                      const char *keywords, int timestamps, char *out, int capacity);
int cactus_complete(const char *text, const float *pcm, int samples, int max_tokens,
                    char *out, int capacity);
#endif
