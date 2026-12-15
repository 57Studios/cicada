/* dfn.h — DeepFilterNet backend for NoiseTorch's LADSPA filter.
 *
 * Runs `ns-core` as a child process and forwards raw f32 PCM to it over pipes.
 * The process boundary is deliberate: ns-core stays MIT while this plugin
 * inherits NoiseTorch's GPL-3.0 (PLAN.md D5).
 *
 * Three rules this file exists to enforce:
 *   1. NEVER block the audio thread. Both pipes are non-blocking; input that
 *      cannot be written is dropped and counted, and a short output is padded
 *      with silence, exactly as upstream pads its own underruns.
 *   2. Fail OPEN. If the child dies the plugin passes audio through untouched,
 *      because dead air mid-call is worse than noisy audio (PLAN.md R2).
 *   3. No scaling. The RNNoise path multiplies by 32767; ns-core expects
 *      -1..1 and returns the same domain, so the backend does neither.
 */
#ifndef NT_DFN_H
#define NT_DFN_H

#include <stddef.h>

typedef struct dfn_backend dfn_backend;

/* Spawn the filter process. Returns NULL on failure (caller falls back to
 * RNNoise). `bin` must be an absolute path to an executable. */
dfn_backend *dfn_start(const char *bin, int samplerate);

/* Process `n` samples in place-through-buffers. Never blocks, never allocates.
 * Falls back to copying input to output whenever the child is not answering. */
void dfn_process(dfn_backend *b, const float *in, float *out, size_t n);

/* Kill the child and release everything. Safe on NULL. */
void dfn_stop(dfn_backend *b);

/* Diagnostics for the plugin's stderr log. */
unsigned long dfn_dropped_input(const dfn_backend *b);
unsigned long dfn_underruns(const dfn_backend *b);
unsigned long dfn_missed_samples(const dfn_backend *b);
int dfn_alive(const dfn_backend *b);

#endif
