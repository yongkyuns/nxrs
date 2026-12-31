/* Matched WROOM code-size scaling control. */
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <pthread.h>
#include <time.h>
#include <errno.h>
#include <stdlib.h>
#if CASE >= 2
struct slot {
    pthread_mutex_t lock;
    pthread_cond_t ready;
    bool full;
    uint32_t id, sequence;
    size_t length;
    uint8_t bytes[32];
};
static void *produce(void *arg) {
    struct slot *s = arg;
    pthread_mutex_lock(&s->lock);
    s->sequence = s->id;
    for (size_t i=0; i<s->length; i++) s->bytes[i]=(uint8_t)s->id;
    s->full=true;
    pthread_cond_signal(&s->ready);
    pthread_mutex_unlock(&s->lock);
    return NULL;
}
static __attribute__((noinline,noclone)) bool exchange(uint32_t id, size_t n) {
    struct slot s={.lock=PTHREAD_MUTEX_INITIALIZER,.id=id,.length=n};
    pthread_condattr_t ca;
    pthread_attr_t attr;
    pthread_t worker;
    if (pthread_condattr_init(&ca)!=0) return false;
    int ret=pthread_condattr_setclock(&ca,CLOCK_MONOTONIC);
    if (!ret) ret=pthread_cond_init(&s.ready,&ca);
    pthread_condattr_destroy(&ca);
    if (ret) return false;
    ret=pthread_attr_init(&attr);
    if (!ret) {
        ret=pthread_attr_setstacksize(&attr,4096);
        if (!ret) ret=pthread_create(&worker,&attr,produce,&s);
        pthread_attr_destroy(&attr);
    }
    bool ok=false;
    if (!ret) {
        struct timespec deadline;
        clock_gettime(CLOCK_MONOTONIC,&deadline);
        deadline.tv_sec+=2;
        pthread_mutex_lock(&s.lock);
        while (!s.full && !ret) ret=pthread_cond_timedwait(&s.ready,&s.lock,&deadline);
        ok=s.full && s.sequence==id;
        for (size_t i=0;i<n && ok;i++) ok=s.bytes[i]==(uint8_t)id;
        pthread_mutex_unlock(&s.lock);
        if (pthread_join(worker,NULL)!=0) abort();
    }
    pthread_cond_destroy(&s.ready);
    pthread_mutex_destroy(&s.lock);
    return ok;
}
#endif
int main(void) {
#if CASE == 0
    return 0;
#elif CASE == 1
    puts("[INFO blinky] PASS");
    return 0;
#else
    volatile unsigned count = CASE == 2 ? 1 : 8;
#if CASE == 4
    const volatile size_t sizes[8]={1,2,4,8,12,16,24,32};
#endif
    for (uint32_t i=0;i<count;i++) {
#if CASE == 4
        if (!exchange(i,sizes[i])) return EXIT_FAILURE;
#else
        if (!exchange(i,16)) return EXIT_FAILURE;
#endif
    }
    puts("[INFO blinky] PASS");
    return 0;
#endif
}
