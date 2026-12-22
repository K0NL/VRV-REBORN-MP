/* VRV (REBORN) engine bridge, second part: a video file, enhanced, as a stream
 * of encoded pictures (H.265 or H.264) instead of on a window.
 *
 * Beside veyra_capi.h and in the same veyra_capi.dll; nothing in there changes
 * for it. Used by vrv-enhance.exe (crates/enhance), which VRV Server runs.
 *
 *   veyra_stream_open   device, file, effects, encoder: a second or more
 *   veyra_stream_run    from a time on, picture by picture, until the end or
 *                       until the sink has had enough. Again and again: a jump
 *                       elsewhere keeps the effects loaded and takes a moment
 *   veyra_stream_turn   to another file, or other effects
 *   veyra_stream_close
 *
 * Threading: open, run and close on one thread. veyra_stream_cancel from any.
 */
#ifndef VEYRA_STREAM_H
#define VEYRA_STREAM_H

#include "veyra_capi.h"

#ifdef __cplusplus
extern "C" {
#endif

#define VEYRA_STREAM_VERSION 1u

/* The graphics card, without waking it: no effect is loaded. */
typedef struct veyra_stream_card {
    uint32_t struct_size;
    uint8_t  nvidia;
    uint32_t device_id;           /* PCI: 0x2F04 = RTX 5070 */
    uint64_t memory;              /* bytes of its own */
    char     name[128];
    char     driver[64];
} veyra_stream_card;

typedef struct veyra_stream_request {
    uint32_t struct_size;
    const char* path_utf8;
    veyra_settings settings;
    uint8_t  hevc;                /* 1: H.265, 10 bits. 0: H.264, 8 bits */
    uint8_t  hdr;                 /* 1: HDR may come out (an HDR file, or RTX Video HDR); needs hevc.
                                     0: an HDR file is brought into the ordinary range */
    uint32_t level;               /* as the codecs write it: 153 = H.265 5.1, 52 = H.264 5.2; 0: any */
    uint32_t quality;             /* constant quality aimed at, 1 (best) .. 51 */
    uint32_t most_kbps;           /* and at most this much */
    uint32_t every;               /* 1: all pictures come out. 2: every second one, so 24 made five times
                                     as many (120) come out as an even 60 */
    double   part_s;              /* a keyframe with the first picture at or after every multiple of it */
    double   frame_s;             /* seconds a picture when the file has a steady rate, else 0: times
                                     a file has rounded to milliseconds are set right with it */
    double   first_s;             /* when the first picture is shown, as the file has it */
} veyra_stream_request;

typedef struct veyra_stream_info {
    uint32_t struct_size;
    uint32_t source_width, source_height;
    uint32_t width, height;       /* what comes out */
    uint32_t rate_num, rate_den;  /* pictures a second that come out */
    uint32_t multiplier;
    uint8_t  hdr;                 /* it is HDR10 */
    uint8_t  hardware_decode;
    uint8_t  sr, fg, denoise, nr; /* what really runs */
    uint32_t headers_size;
    uint8_t  headers[1024];       /* VPS/SPS/PPS, with start codes */
    char     codec[32];           /* the file's, as FFmpeg calls it */
    uint32_t memory_mb;           /* graphics memory this process uses */
    uint32_t open_ms;             /* how long opening took: in all, */
    uint32_t device_ms, file_ms, effects_ms, encoder_ms;
} veyra_stream_info;

typedef struct veyra_stream_picture {
    const uint8_t* data;          /* with start codes */
    uint64_t size;
    double   time_s;              /* as the file has it */
    uint32_t part;                /* which multiple of part_s it belongs to */
    uint8_t  key;
    uint8_t  generated;           /* made by frame generation, not from the file */
} veyra_stream_picture;

/* Takes a picture; it may wait as long as it likes: that holds the card's work
 * back. 0: go on. Anything else: enough. */
typedef int (*veyra_stream_sink)(void* user, const veyra_stream_picture* picture);

typedef struct veyra_stream_totals {
    uint32_t struct_size;
    uint64_t source, generated, held;   /* held: a picture repeated where none could be made */
    double   seconds;             /* of video */
    double   seek_ms;             /* until the first source picture was there */
    double   read_ms, work_ms, encode_ms, wait_ms, sink_ms; /* where the time went */
    uint32_t memory_mb;
} veyra_stream_totals;

enum {
    VEYRA_STREAM_END = 1,         /* the file's end */
    VEYRA_STREAM_ENOUGH = 0,      /* the sink had enough, or it was cancelled */
    VEYRA_E_FAILED = -5,          /* see err */
};

typedef struct veyra_stream veyra_stream;

VEYRA_API uint32_t veyra_stream_version(void);
/* 0, or VEYRA_E_FAILED when there's no card for it at all. */
VEYRA_API int veyra_stream_card_get(veyra_stream_card* out);
/* Null when it can't be done; why is in err (English, for a log). */
VEYRA_API veyra_stream* veyra_stream_open(const veyra_stream_request* request, veyra_stream_info* info, char* err, uint32_t err_size);
/* Another file, or other effects, with the device and whatever else still fits
 * kept: the next episode with the same effects takes a tenth of a second,
 * other effects about two. When it fails, close the stream. */
VEYRA_API int veyra_stream_turn(veyra_stream* s, const veyra_stream_request* request, veyra_stream_info* info, char* err, uint32_t err_size);
/* From the first picture (a generated one, too) at or after start_s. */
VEYRA_API int veyra_stream_run(veyra_stream* s, double start_s, veyra_stream_sink sink, void* user, veyra_stream_totals* totals, char* err, uint32_t err_size);
/* Ends the run that's going on now, not the next one: whoever stops a run that
 * is about to start has to tell its sink. */
VEYRA_API void veyra_stream_cancel(veyra_stream* s);
VEYRA_API void veyra_stream_close(veyra_stream* s);

#ifdef __cplusplus
}
#endif
#endif /* VEYRA_STREAM_H */
