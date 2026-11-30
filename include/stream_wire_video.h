#pragma once
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef struct StreamWireVideoReceiver StreamWireVideoReceiver;
typedef struct { int32_t status; uint32_t recovery_reason; size_t repaired; } StreamWireVideoOutcome;
/* Ready frames are copied directly into the client's independently owned access-unit buffers.
 * The callback returns NULL on allocation failure and exposes size writable bytes otherwise. */
typedef uint8_t *(*StreamWireVideoOutput)(void *user, uint32_t id, uint8_t key, size_t size);

StreamWireVideoReceiver *stream_wire_video_new(uint32_t wire, uint32_t epoch,
    uint16_t datagram_limit, uint16_t maximum_shard, size_t max_au, uint32_t generation, uint8_t max_fec);
void stream_wire_video_reset(StreamWireVideoReceiver *receiver);
void stream_wire_video_free(StreamWireVideoReceiver *receiver);
StreamWireVideoOutcome stream_wire_video_push(StreamWireVideoReceiver *receiver,
    const uint8_t *datagram, size_t size,
    StreamWireVideoOutput output, void *user);
#ifdef __cplusplus
}
#endif
