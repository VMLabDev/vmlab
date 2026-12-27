/* A monotonic clock that runs SKEW_PPM millionths too fast, for one process
 * that has this library in LD_PRELOAD (card #3489). The times of an absolute
 * timer are turned back, so the timer goes off when the wrong clock says so.
 * A private PipeWire with it has a sink that plays at that wrong rate. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdlib.h>
#include <sys/timerfd.h>
#include <time.h>

static int (*real_gettime)(clockid_t, struct timespec *);
static int (*real_settime)(int, int, const struct itimerspec *, struct itimerspec *);
static double skew;
static long long start;

static long long nanoseconds(const struct timespec *t)
{
	return t->tv_sec * 1000000000LL + t->tv_nsec;
}

static void set(struct timespec *t, long long ns)
{
	t->tv_sec = ns / 1000000000LL;
	t->tv_nsec = ns % 1000000000LL;
}

__attribute__((constructor)) static void begin(void)
{
	struct timespec now;
	const char *ppm = getenv("SKEW_PPM");

	real_gettime = dlsym(RTLD_NEXT, "clock_gettime");
	real_settime = dlsym(RTLD_NEXT, "timerfd_settime");
	skew = ppm ? atof(ppm) * 1e-6 : 0;
	real_gettime(CLOCK_MONOTONIC, &now);
	start = nanoseconds(&now);
}

int clock_gettime(clockid_t clock, struct timespec *t)
{
	int result = real_gettime ? real_gettime(clock, t) : -1;

	if (result == 0 && start && clock == CLOCK_MONOTONIC) {
		long long now = nanoseconds(t);
		set(t, now + (long long)((double)(now - start) * skew));
	}
	return result;
}

int timerfd_settime(int fd, int flags, const struct itimerspec *value, struct itimerspec *old)
{
	struct itimerspec right = *value;
	long long at = nanoseconds(&value->it_value);

	if ((flags & TFD_TIMER_ABSTIME) && at > start)
		set(&right.it_value, start + (long long)((double)(at - start) / (1 + skew)));
	return real_settime(fd, flags, &right, old);
}
