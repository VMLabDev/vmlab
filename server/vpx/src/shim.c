/* The few calls of libvpx that vmlab needs, without its structures, so that the Rust side
 * has no copy of them that could be wrong. */

#include <limits.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include "vpx/vp8cx.h"
#include "vpx/vp8dx.h"
#include "vpx/vpx_decoder.h"
#include "vpx/vpx_encoder.h"

/* ---- The encoder ------------------------------------------------------- */

struct vmlab_vpx_encoder {
  vpx_codec_ctx_t codec;
  vpx_image_t image;
  vpx_codec_pts_t number;
};

void vmlab_vpx_encoder_free(struct vmlab_vpx_encoder *encoder) {
  vpx_codec_destroy(&encoder->codec);
  free(encoder);
}

/* `kilobits` is for one second with 60 pictures, so it sets the size of a picture and not
 * of a second. */
struct vmlab_vpx_encoder *vmlab_vpx_encoder_new(unsigned width, unsigned height,
                                                unsigned threads, unsigned kilobits) {
  vpx_codec_enc_cfg_t config;
  struct vmlab_vpx_encoder *encoder = calloc(1, sizeof(*encoder));
  if (!encoder) return NULL;
  if (vpx_codec_enc_config_default(vpx_codec_vp9_cx(), &config, 0)) goto failed;
  config.g_w = width;
  config.g_h = height;
  config.g_profile = 1; /* 4:4:4 with 8 bits */
  config.g_threads = threads;
  config.g_timebase.num = 1;
  config.g_timebase.den = 60;
  /* Each picture comes out at once, and none is left out. */
  config.g_lag_in_frames = 0;
  config.rc_dropframe_thresh = 0;
  config.g_error_resilient = 0; /* nothing gets lost on the way */
  config.kf_mode = VPX_KF_DISABLED; /* only the first picture stands alone */
  config.rc_end_usage = VPX_CBR;
  config.rc_target_bitrate = kilobits;
  config.rc_min_quantizer = 4;
  config.rc_max_quantizer = 52;
  config.rc_undershoot_pct = 50;
  config.rc_overshoot_pct = 50;
  config.rc_buf_initial_sz = 500;
  config.rc_buf_optimal_sz = 600;
  config.rc_buf_sz = 1000;
  if (vpx_codec_enc_init(&encoder->codec, vpx_codec_vp9_cx(), &config, 0)) goto failed;

  {
    int tiles = 0;
    while (tiles < 2 && (width >> (tiles + 1)) >= 256) tiles++;
    if (vpx_codec_control(&encoder->codec, VP8E_SET_CPUUSED, 8) ||
        vpx_codec_control(&encoder->codec, VP9E_SET_TILE_COLUMNS, tiles) ||
        vpx_codec_control(&encoder->codec, VP9E_SET_ROW_MT, 1) ||
        vpx_codec_control(&encoder->codec, VP9E_SET_AQ_MODE, 3) ||
        vpx_codec_control(&encoder->codec, VP8E_SET_MAX_INTRA_BITRATE_PCT, 600))
      goto failed_later;
  }
  encoder->image.fmt = VPX_IMG_FMT_I444;
  encoder->image.w = encoder->image.d_w = width;
  encoder->image.h = encoder->image.d_h = height;
  encoder->image.bit_depth = 8;
  encoder->image.bps = 24;
  encoder->image.cs = VPX_CS_UNKNOWN;
  encoder->image.range = VPX_CR_FULL_RANGE;
  return encoder;

failed_later:
  vmlab_vpx_encoder_free(encoder);
  return NULL;
failed:
  free(encoder);
  return NULL;
}

/* Gives the data of this picture, which stays there until the next call. The planes have
 * no gap between their rows. */
const uint8_t *vmlab_vpx_encode(struct vmlab_vpx_encoder *encoder, const uint8_t *y,
                                const uint8_t *u, const uint8_t *v, size_t *size) {
  const uint8_t *const planes[3] = { y, u, v };
  vpx_codec_iter_t iterator = NULL;
  const vpx_codec_cx_pkt_t *packet;
  const uint8_t *data = NULL;
  for (int i = 0; i < 3; i++) {
    encoder->image.planes[i] = (uint8_t *)planes[i]; /* only read */
    encoder->image.stride[i] = (int)encoder->image.d_w;
  }
  if (vpx_codec_encode(&encoder->codec, &encoder->image, encoder->number++, 1, 0,
                       VPX_DL_REALTIME))
    return NULL;
  while ((packet = vpx_codec_get_cx_data(&encoder->codec, &iterator))) {
    if (packet->kind != VPX_CODEC_CX_FRAME_PKT) continue;
    if (data) return NULL; /* one picture is one piece */
    data = packet->data.frame.buf;
    *size = packet->data.frame.sz;
  }
  return data;
}

/* ---- The decoder ------------------------------------------------------- */

/* libvpx holds eight pictures at most, and some while it works. */
#define BUFFERS 16

struct buffer {
  uint8_t *data;
  size_t size;
  int is_used;
};

struct vmlab_vpx_decoder {
  vpx_codec_ctx_t codec;
  unsigned width, height;
  size_t most;
  struct buffer buffers[BUFFERS];
};

/* libvpx asks for the memory of each picture here, whatever part of the data named its
 * size. More than a picture of the agreed size needs is refused. */
static int take_buffer(void *of, size_t size, vpx_codec_frame_buffer_t *to) {
  struct vmlab_vpx_decoder *decoder = of;
  if (size > decoder->most) return -1;
  for (int i = 0; i < BUFFERS; i++) {
    struct buffer *buffer = &decoder->buffers[i];
    if (buffer->is_used) continue;
    if (buffer->size < size) {
      free(buffer->data);
      buffer->size = 0;
      /* Damaged data can show a part that nothing was written to. */
      buffer->data = calloc(1, size);
      if (!buffer->data) return -1;
      buffer->size = size;
    }
    buffer->is_used = 1;
    to->data = buffer->data;
    to->size = buffer->size;
    to->priv = buffer;
    return 0;
  }
  return -1;
}

static int give_buffer(void *of, vpx_codec_frame_buffer_t *from) {
  struct buffer *buffer = from->priv;
  (void)of;
  if (buffer) buffer->is_used = 0;
  from->priv = NULL;
  return 0;
}

void vmlab_vpx_decoder_free(struct vmlab_vpx_decoder *decoder) {
  vpx_codec_destroy(&decoder->codec);
  for (int i = 0; i < BUFFERS; i++) free(decoder->buffers[i].data);
  free(decoder);
}

struct vmlab_vpx_decoder *vmlab_vpx_decoder_new(unsigned width, unsigned height,
                                                unsigned threads) {
  const vpx_codec_dec_cfg_t config = { threads, width, height };
  struct vmlab_vpx_decoder *decoder = calloc(1, sizeof(*decoder));
  if (!decoder) return NULL;
  decoder->width = width;
  decoder->height = height;
  /* Three planes, each with a border of at most 160 pixels, and with what rounding its
   * sides and its address up can add. */
  decoder->most = 3 * ((size_t)width + 2 * 160 + 40) * ((size_t)height + 2 * 160 + 8) + 64;
  if (vpx_codec_dec_init(&decoder->codec, vpx_codec_vp9_dx(), &config, 0)) {
    free(decoder);
    return NULL;
  }
  if (vpx_codec_set_frame_buffer_functions(&decoder->codec, take_buffer, give_buffer,
                                           decoder)) {
    vmlab_vpx_decoder_free(decoder);
    return NULL;
  }
  return decoder;
}

/* Gives the planes of the picture and the bytes from one row to the next one. They stay
 * until the next call. Anything but one shown picture of the agreed size and form is a
 * failure, and then the decoder must not be used again. */
int vmlab_vpx_decode(struct vmlab_vpx_decoder *decoder, const uint8_t *data, size_t size,
                     const uint8_t *planes[3], size_t *stride) {
  vpx_codec_stream_info_t info = { .sz = sizeof(info) };
  vpx_codec_iter_t iterator = NULL;
  const vpx_image_t *image;
  if (size == 0 || size > UINT_MAX) return -1;
  /* A picture that stands alone names its size, which is known before any work. */
  if (vpx_codec_peek_stream_info(vpx_codec_vp9_dx(), data, (unsigned)size, &info)) return -1;
  if ((info.is_kf || info.w || info.h) &&
      (info.w != decoder->width || info.h != decoder->height))
    return -1;
  if (vpx_codec_decode(&decoder->codec, data, (unsigned)size, NULL, 0)) return -1;
  image = vpx_codec_get_frame(&decoder->codec, &iterator);
  if (!image || image->fmt != VPX_IMG_FMT_I444 || image->bit_depth != 8 ||
      image->d_w != decoder->width || image->d_h != decoder->height)
    return -1;
  if (image->stride[0] < (int)image->d_w || image->stride[1] != image->stride[0] ||
      image->stride[2] != image->stride[0])
    return -1;
  for (int i = 0; i < 3; i++) planes[i] = image->planes[i];
  *stride = (size_t)image->stride[0];
  return 0;
}
