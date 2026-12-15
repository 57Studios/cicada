#define _GNU_SOURCE
#include "dfn.h"

#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <pthread.h>
#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

extern char **environ;

/* 2 seconds of output slack. ns-core's own algorithmic delay is 30 ms; this is
 * purely headroom for scheduling jitter inside the audio server. */
#define DFN_FIFO_SAMPLES (48000 * 2)
#define DFN_READ_CHUNK 8192

struct dfn_backend {
  pid_t pid;
  int in_fd;   /* parent writes -> child stdin */
  int out_fd;  /* child stdout -> parent reads */
  int alive;

  /* Output FIFO of float samples, wraparound. */
  float *fifo;
  size_t head;
  size_t count;

  /* Up to 3 leftover bytes of a partial float across read() calls. */
  unsigned char carry[4];
  size_t carry_len;

  unsigned long dropped_in;
  unsigned long underruns;
  unsigned long missed;
  long long frames_seen;
};

static int set_nonblock(int fd) {
  int fl = fcntl(fd, F_GETFL, 0);
  if (fl < 0) return -1;
  return fcntl(fd, F_SETFL, fl | O_NONBLOCK);
}

static void fifo_push(dfn_backend *b, const float *src, size_t n) {
  for (size_t i = 0; i < n; i++) {
    if (b->count >= DFN_FIFO_SAMPLES) { /* full: drop oldest half to recover */
      b->head = (b->head + DFN_FIFO_SAMPLES / 2) % DFN_FIFO_SAMPLES;
      b->count -= DFN_FIFO_SAMPLES / 2;
      b->underruns++;
    }
    size_t tail = (b->head + b->count) % DFN_FIFO_SAMPLES;
    b->fifo[tail] = src[i];
    b->count++;
  }
}

static size_t fifo_pop(dfn_backend *b, float *dst, size_t n) {
  size_t take = n < b->count ? n : b->count;
  for (size_t i = 0; i < take; i++) {
    dst[i] = b->fifo[b->head];
    b->head = (b->head + 1) % DFN_FIFO_SAMPLES;
  }
  b->count -= take;
  return take;
}

dfn_backend *dfn_start(const char *bin, int samplerate) {
  if (!bin || !*bin) return NULL;
  if (samplerate != 48000) return NULL; /* ns-core only speaks 48 kHz */

  dfn_backend *b = (dfn_backend *)calloc(1, sizeof(*b));
  if (!b) return NULL;
  b->in_fd = b->out_fd = -1;

  b->fifo = (float *)malloc(sizeof(float) * DFN_FIFO_SAMPLES);
  if (!b->fifo) { free(b); return NULL; }

  int to_child[2] = {-1, -1};
  int from_child[2] = {-1, -1};
  if (pipe(to_child) != 0) { free(b->fifo); free(b); return NULL; }
  if (pipe(from_child) != 0) {
    close(to_child[0]); close(to_child[1]);
    free(b->fifo); free(b);
    return NULL;
  }

  /* Child stderr to a log: silent failure here is undebuggable. */
  const char *logpath = "/tmp/noisetorch-dfn.log";
  int log_fd = open(logpath, O_WRONLY | O_CREAT | O_APPEND, 0644);

  posix_spawn_file_actions_t fa;
  posix_spawn_file_actions_init(&fa);
  posix_spawn_file_actions_adddup2(&fa, to_child[0], STDIN_FILENO);
  posix_spawn_file_actions_adddup2(&fa, from_child[1], STDOUT_FILENO);
  if (log_fd >= 0) posix_spawn_file_actions_adddup2(&fa, log_fd, STDERR_FILENO);
  /* The child must not inherit the parent's pipe ends, or EOF never arrives. */
  posix_spawn_file_actions_addclose(&fa, to_child[1]);
  posix_spawn_file_actions_addclose(&fa, from_child[0]);

  char *argv[] = {(char *)bin, "--quiet", NULL};
  pid_t pid = -1;
  int rc = posix_spawn(&pid, bin, &fa, NULL, argv, environ);
  posix_spawn_file_actions_destroy(&fa);
  if (log_fd >= 0) close(log_fd);

  close(to_child[0]);
  close(from_child[1]);

  if (rc != 0) {
    close(to_child[1]);
    close(from_child[0]);
    free(b->fifo);
    free(b);
    return NULL;
  }

  b->pid = pid;
  b->in_fd = to_child[1];
  b->out_fd = from_child[0];
  b->alive = 1;

  if (set_nonblock(b->in_fd) != 0 || set_nonblock(b->out_fd) != 0) {
    dfn_stop(b);
    return NULL;
  }

  /* Pre-roll. The child needs to be a block ahead or every block underruns,
   * because write() and read() happen back to back with no time in between.
   * This costs exactly that much added latency, so keep it small; tunable so
   * the trade-off can be measured rather than guessed. */
  {
    int preroll = 0;  /* measured: no benefit once the child is warm; see RESULTS */
    const char *env = getenv("DFN_PREROLL");
    if (env) preroll = atoi(env);
    if (preroll > 0) {
      float *zeros = (float *)calloc((size_t)preroll, sizeof(float));
      if (zeros) {
        ssize_t w = write(b->in_fd, zeros, (size_t)preroll * sizeof(float));
        (void)w; /* non-fatal: fewer zeros just means less head start */
        free(zeros);
      }
    }
  }
  return b;
}

/* Drain whatever the child has produced. Never blocks. */
static void pump_reads(dfn_backend *b) {
  if (!b->alive) return;
  /* float array so the byte view is 4-byte aligned for the float cast below. */
  float fbuf[(DFN_READ_CHUNK / sizeof(float)) + 1];
  unsigned char *buf = (unsigned char *)fbuf;

  for (;;) {
    /* Any partial float left over belongs at the front of this read. */
    if (b->carry_len) memcpy(buf, b->carry, b->carry_len);

    ssize_t got = read(b->out_fd, buf + b->carry_len, DFN_READ_CHUNK);
    if (got > 0) {
      size_t total = b->carry_len + (size_t)got;
      size_t nfloats = total / sizeof(float);
      if (nfloats) fifo_push(b, (const float *)buf, nfloats);
      b->carry_len = total % sizeof(float);
      if (b->carry_len) memcpy(b->carry, buf + total - b->carry_len, b->carry_len);
      continue;
    }
    if (got == 0) { /* EOF: child is gone. Fail open from here on. */
      b->alive = 0;
      close(b->out_fd);
      b->out_fd = -1;
      return;
    }
    if (errno == EINTR) continue;
    return; /* EAGAIN or a real error: nothing more right now. */
  }
}

void dfn_process(dfn_backend *b, const float *in, float *out, size_t n) {
  if (!b || !b->alive) {
    if (out != in) memcpy(out, in, n * sizeof(float));
    return;
  }
  b->frames_seen++;

  /* A dead child raises SIGPIPE on write, which by default KILLS the process —
   * inside pipewire-pulse that is the user's whole audio server. Reap first so
   * the common case never writes at all. */
  if (b->pid > 0) {
    int status = 0;
    if (waitpid(b->pid, &status, WNOHANG) == b->pid) {
      b->alive = 0;
      b->pid = -1;
    }
  }
  if (!b->alive) {
    if (out != in) memcpy(out, in, n * sizeof(float));
    return;
  }

  /* 1. Forward input. Drop on backpressure rather than stalling the server. */
  const unsigned char *p = (const unsigned char *)in;
  size_t left = n * sizeof(float);

  sigset_t pipe_set, old_set;
  sigemptyset(&pipe_set);
  sigaddset(&pipe_set, SIGPIPE);
  pthread_sigmask(SIG_BLOCK, &pipe_set, &old_set);
  int broke = 0;
  while (left > 0) {
    ssize_t wrote = write(b->in_fd, p, left);
    if (wrote > 0) {
      p += wrote;
      left -= (size_t)wrote;
      continue;
    }
    if (wrote < 0 && errno == EINTR) continue;
    if (wrote < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
      b->dropped_in += left / sizeof(float);
      break;
    }
    /* EPIPE / EBADF: the child died. */
    broke = 1;
    break;
  }

  if (broke) {
    /* Swallow the SIGPIPE that blocking the signal turned into a pending one,
     * otherwise it fires the moment the mask is restored. */
    struct timespec zero = {0, 0};
    while (sigtimedwait(&pipe_set, NULL, &zero) == SIGPIPE) {
    }
    b->alive = 0;
    pthread_sigmask(SIG_SETMASK, &old_set, NULL);
    memcpy(out, in, n * sizeof(float));
    return;
  }
  pthread_sigmask(SIG_SETMASK, &old_set, NULL);

  /* 2. Collect output. */
  pump_reads(b);

  /* 3. Emit. Short output pads silence at the FRONT, mirroring how upstream
   *    pads its own underruns; this is the 30 ms the model is behind. */
  if (b->count >= n) {
    fifo_pop(b, out, n);
  } else {
    size_t have = b->count;
    size_t skip = n - have;
    b->missed += skip;
    memset(out, 0, skip * sizeof(float));
    if (have) fifo_pop(b, out + skip, have);
    b->underruns++;
  }
}

void dfn_stop(dfn_backend *b) {
  if (!b) return;

  /* Close our end of the pipe FIRST: ns-core exits on stdin EOF, so this is a
   * clean shutdown that needs no signal at all. */
  if (b->in_fd >= 0) {
    close(b->in_fd);
    b->in_fd = -1;
  }

  /* Never block the audio server waiting for the child. Observed failure in the
   * field: a blocking waitpid here wedged module unload inside pipewire-pulse,
   * so `noisetorch -u` hung and the filtered source stayed behind. Bound the
   * wait, then insist. */
  if (b->pid > 0) {
    int reaped = 0;
    for (int i = 0; i < 60; i++) { /* 60 x 5 ms = 300 ms */
      int status = 0;
      if (waitpid(b->pid, &status, WNOHANG) == b->pid) {
        reaped = 1;
        break;
      }
      struct timespec ts = {0, 5 * 1000 * 1000};
      nanosleep(&ts, NULL);
    }
    if (!reaped) {
      kill(b->pid, SIGKILL);
      waitpid(b->pid, NULL, 0); /* after SIGKILL this cannot hang */
    }
    b->pid = -1;
  }

  if (b->out_fd >= 0) close(b->out_fd);
  free(b->fifo);
  free(b);
}

unsigned long dfn_dropped_input(const dfn_backend *b) { return b ? b->dropped_in : 0; }
unsigned long dfn_underruns(const dfn_backend *b) { return b ? b->underruns : 0; }
unsigned long dfn_missed_samples(const dfn_backend *b) { return b ? b->missed : 0; }
int dfn_alive(const dfn_backend *b) { return b ? b->alive : 0; }
