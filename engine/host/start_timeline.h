/* (claysong) The start-up timeline: each stage of a start marked, as milliseconds since the process started, and one
   log line of them all at the first frame in play ("start: timeline ms: <key>=<ms> ... rss_mb= shmem_mb="; docs/dev/reference/profiling.md
   "The start-up timeline"). Any thread; a key marked again keeps its first time. */
#ifndef HOS_START_TIMELINE_H
#define HOS_START_TIMELINE_H

#ifdef __cplusplus
extern "C" {
#endif

/* key: a static string of [a-z0-9_]. "play" also writes the line (once) */
void hos_start_mark(const char *key);
/* The line, now, with the marks so far (none when it was written before) */
void hos_start_timeline_log(void);

#ifdef __cplusplus
}
#endif

#endif
