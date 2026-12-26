/* Automated on-device 21-zone pipeline-state recording tour (R1-R9, Decision 7.1).
   Activated when CLAYSONG_RECORD_TOUR=1 (from nativeRunRecordingTour JNI or bench env.txt). */
#pragma once

#ifdef __cplusplus
extern "C" {
#endif

void hos_record_tour_start(void);

#ifdef __cplusplus
}
#endif
