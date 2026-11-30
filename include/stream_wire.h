#pragma once
#include <stddef.h>
#include <stdint.h>
#include <stdbool.h>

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
typedef struct {
    StreamWireDatagramHeader header;
    const uint8_t *payload;
    size_t payload_len;
} StreamWireMediaPacket;

enum {
    STREAM_WIRE_OK = 0, STREAM_WIRE_INVALID_ARGUMENT = -1,
    STREAM_WIRE_TRUNCATED = 1, STREAM_WIRE_RESERVED_BITS = 2,
};
typedef struct { uint8_t kind; uint32_t wire_id; } StreamWireLane;
typedef struct {
    uint16_t kind, flags;
    uint32_t payload_len, status;
    uint64_t correlation;
} StreamWireEnvelope;
/* Validate a complete SQM1 input notification or channel-5 input DATAGRAM. */
bool stream_wire_validate_reliable_input(const uint8_t *data, size_t len);
bool stream_wire_validate_realtime_input(uint32_t wire_id, const uint8_t *data, size_t len);
/* Private fixed-header ABI: caller checks pointers and a minimum size of 16/24. */
void stream_wire_encode_lane(StreamWireLane value, uint8_t *output);
bool stream_wire_decode_lane(const uint8_t *input, StreamWireLane *out);
void stream_wire_encode_envelope(StreamWireEnvelope value, uint8_t *output);
bool stream_wire_decode_envelope(const uint8_t *input, StreamWireEnvelope *out);
/* Decode a host media envelope and borrow its payload from input.
 * On success, use header to route to a receiver and pass the packet view unchanged.
 * The view expires with input. On failure, out is untouched. */
bool stream_wire_decode_media(const uint8_t *input, size_t len, StreamWireMediaPacket *out);
int32_t stream_wire_decode_header(const uint8_t *input, size_t len, StreamWireDatagramHeader *out);
/* RS hooks for the checked moonlight protocol C ABI. Dimensions and readable,
 * non-overlapping row buffers are validated by its public entry points. */
void stream_wire_rs_coefficients(uint8_t *out, uint16_t data, uint16_t parity);
void stream_wire_rs_encode(const uint8_t *coefficients, uint16_t data, uint16_t parity,
                           size_t size, const uint8_t *const *sources, uint8_t *const *outputs);
int32_t stream_wire_rs_reconstruct(const uint8_t *coefficients, uint16_t data, uint16_t parity,
                                   size_t size, uint8_t *const *rows, const uint8_t *missing,
                                   uint8_t *workspace, size_t workspace_size);
#ifdef __cplusplus
}
#endif
