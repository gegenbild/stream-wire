#pragma once
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef struct StreamWireAudioReceiver StreamWireAudioReceiver;
typedef struct { const uint8_t *data; size_t len; } StreamWireAudioPacket;
typedef struct { int32_t status; size_t emitted, repaired, concealed; uint8_t decoder_reset; } StreamWireAudioOutcome;
/* The four packet views live only for the callback. A null data pointer selects
 * PLC for that interval. A null packet array requests an Opus decoder reset.
 * The callback cannot reenter the Rust receiver. */
typedef int32_t (*StreamWirePlayout)(void *, uint64_t, const StreamWireAudioPacket *, uint8_t);
StreamWireAudioReceiver *stream_wire_audio_new(uint32_t wire, uint16_t datagram_limit, uint16_t max_packet);
void stream_wire_audio_reset(StreamWireAudioReceiver *);
void stream_wire_audio_free(StreamWireAudioReceiver *);
StreamWireAudioOutcome stream_wire_audio_push(StreamWireAudioReceiver *,
    const uint8_t *, size_t, StreamWirePlayout, void *);
StreamWireAudioOutcome stream_wire_audio_expire(StreamWireAudioReceiver *, uint64_t, StreamWirePlayout, void *);
#ifdef __cplusplus
}
#endif
