#pragma once
#include <stddef.h>
#include <stdint.h>
#include "stream_wire.h"
#ifdef __cplusplus
extern "C" {
#endif
typedef struct StreamWireAudioReceiver StreamWireAudioReceiver;
typedef struct { const uint8_t *data; size_t len; } StreamWireAudioPacket;
enum StreamWireAudioStatus {
    STREAM_WIRE_AUDIO_INVALID = 0,
    STREAM_WIRE_AUDIO_ACCEPTED = 1,
    STREAM_WIRE_AUDIO_DROPPED = 2,
    STREAM_WIRE_AUDIO_PUBLISHED = 3,
    STREAM_WIRE_AUDIO_PROTOCOL = 4,
    STREAM_WIRE_AUDIO_CODEC = 5,
    STREAM_WIRE_AUDIO_REJECTED = 6,
    STREAM_WIRE_AUDIO_RESOURCE = 7,
};
typedef struct { int32_t status; size_t emitted, repaired, concealed; uint8_t decoder_reset; } StreamWireAudioOutcome;
/* The four packet views live only for the callback. A null data pointer selects
 * PLC for that interval. A null packet array requests an Opus decoder reset.
 * Return 0 on success or an audio status of CODEC, REJECTED, or RESOURCE.
 * The callback cannot reenter the Rust receiver. */
typedef int32_t (*StreamWirePlayout)(void *, uint64_t, const StreamWireAudioPacket *, uint8_t);
StreamWireAudioReceiver *stream_wire_audio_new(uint32_t wire, uint16_t datagram_limit, uint16_t max_packet);
void stream_wire_audio_reset(StreamWireAudioReceiver *);
void stream_wire_audio_free(StreamWireAudioReceiver *);
/* Packet must be a live view from stream_wire_decode_media. */
StreamWireAudioOutcome stream_wire_audio_push_packet(StreamWireAudioReceiver *,
    const StreamWireMediaPacket *, StreamWirePlayout, void *);
StreamWireAudioOutcome stream_wire_audio_expire(StreamWireAudioReceiver *, uint64_t, StreamWirePlayout, void *);
#ifdef __cplusplus
}
#endif
