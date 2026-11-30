#pragma once
#include <stdbool.h>
#include <stdint.h>

/* Private ABI with moonlight/protocol/media.h. The enclosing C parser checks
 * complete header size and pointers before calling these fixed-width codecs. */
struct MoonlightProtocolV1VideoShardHeader;
struct MoonlightProtocolV1AudioShardHeader;
bool stream_wire_video_header_decode(const uint8_t input[24], struct MoonlightProtocolV1VideoShardHeader *out);
bool stream_wire_audio_header_decode(const uint8_t input[20], struct MoonlightProtocolV1AudioShardHeader *out);
void stream_wire_video_header_encode(const struct MoonlightProtocolV1VideoShardHeader *header, uint8_t output[24]);
void stream_wire_audio_header_encode(const struct MoonlightProtocolV1AudioShardHeader *header, uint8_t output[20]);
