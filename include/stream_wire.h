#pragma once
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif
typedef struct {
    uint8_t channel;
    uint8_t flags;
    uint32_t session_wire_id;
    uint32_t media_epoch;
    uint32_t sequence;
} StreamWireDatagramHeader;

enum {
    STREAM_WIRE_OK = 0, STREAM_WIRE_INVALID_ARGUMENT = -1,
    STREAM_WIRE_TRUNCATED = 1, STREAM_WIRE_RESERVED_BITS = 2,
};
int32_t stream_wire_decode_header(const uint8_t *input, size_t len, StreamWireDatagramHeader *out);
#ifdef __cplusplus
}
#endif
