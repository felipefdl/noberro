#ifndef NOBERRO_OPUS_CONTROL_H
#define NOBERRO_OPUS_CONTROL_H

#include <opus.h>

/// `opus_encoder_ctl` for a request that sets one `opus_int32`. The ctl functions are variadic, which Swift cannot
/// call.
int noberro_opus_encoder_set(OpusEncoder *encoder, int request, opus_int32 value);

/// `opus_encoder_ctl` for a request that reads one `opus_int32`.
int noberro_opus_encoder_get(OpusEncoder *encoder, int request, opus_int32 *value);

#endif
