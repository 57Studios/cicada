/* Deterministic test of the DFN backend: paces input at real-time rate (so the
 * non-blocking path behaves as it would in the audio server) and writes output. */
#define _GNU_SOURCE
#include "dfn.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

static void nap_ms(long ms) {
  struct timespec ts = {ms / 1000, (ms % 1000) * 1000000L};
  nanosleep(&ts, NULL);
}

int main(int argc, char **argv) {
  if (argc < 5) { fprintf(stderr, "usage: dfn_test <bin> <in.raw> <out.raw> <block>\n"); return 2; }
  const char *bin = argv[1];
  long blk = atol(argv[4]);

  FILE *fi = fopen(argv[2], "rb");
  if (!fi) { perror("in"); return 1; }
  fseek(fi, 0, SEEK_END); long sz = ftell(fi); fseek(fi, 0, SEEK_SET);
  long n = sz / 4;
  float *in = malloc((size_t)sz);
  if (fread(in, 4, (size_t)n, fi) != (size_t)n) { fprintf(stderr, "short read\n"); return 1; }
  fclose(fi);

  FILE *fo = fopen(argv[3], "wb");
  if (!fo) { perror("out"); return 1; }

  dfn_backend *b = dfn_start(bin, 48000);
  if (!b) { fprintf(stderr, "dfn_start failed\n"); return 1; }

  float *out = malloc((size_t)blk * sizeof(float));
  long fed = 0;
  for (long i = 0; i < n; i += blk) {
    long m = (n - i < blk) ? (n - i) : blk;
    dfn_process(b, in + i, out, (size_t)m);
    fwrite(out, 4, (size_t)m, fo);
    fed += m;
    nap_ms((long)((double)m / 48000.0 * 1000.0));  /* real-time pacing */
  }
  /* Drain: keep feeding silence so the 30 ms in flight comes out. */
  memset(out, 0, (size_t)blk * sizeof(float));
  for (int k = 0; k < 4; k++) {
    dfn_process(b, out, out, (size_t)blk);
    fwrite(out, 4, (size_t)blk, fo);
    fed += blk;
    nap_ms((long)((double)blk / 48000.0 * 1000.0));
  }
  fprintf(stderr, "fed=%ld alive=%d dropped=%lu underruns=%lu missed=%lu\n",
          fed, dfn_alive(b), dfn_dropped_input(b), dfn_underruns(b), dfn_missed_samples(b));
  fclose(fo);
  dfn_stop(b);
  free(in); free(out);
  return 0;
}
