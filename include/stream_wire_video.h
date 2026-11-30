#pragma once
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
extern "C" {
#endif
typedef struct StreamWireVideoReceiver StreamWireVideoReceiver;
typedef struct {
    uint32_t sequence, frame_id, generation;
    uint16_t block, blocks, row, data, parity, size;
    uint8_t flags;
} StreamWireVideoShard;
typedef struct { int32_t status; uint32_t recovery_reason; size_t repaired; } StreamWireVideoOutcome;
/* Ready frames are copied directly into the client's independently owned access-unit buffers.
 * The callback returns NULL on allocation failure and exposes size writable bytes otherwise. */
typedef uint8_t *(*StreamWireVideoOutput)(void *user, uint32_t id, uint8_t key, size_t size);

StreamWireVideoReceiver *stream_wire_video_new(size_t max_au, uint32_t generation, uint8_t max_fec);
void stream_wire_video_reset(StreamWireVideoReceiver *receiver);
void stream_wire_video_free(StreamWireVideoReceiver *receiver);
StreamWireVideoOutcome stream_wire_video_push(StreamWireVideoReceiver *receiver,
    const StreamWireVideoShard *shard, const uint8_t *payload, size_t size,
    StreamWireVideoOutput output, void *user);
#ifdef __cplusplus
}
#endif
