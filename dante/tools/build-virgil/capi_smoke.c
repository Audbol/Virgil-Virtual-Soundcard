/* capi_smoke: calls every function of include/virgil_dante.h from C.
 *
 *   capi_smoke              checks the answers without a network
 *   capi_smoke IP [SECS [PORT]]  also starts a 2 x 2 device "vd-smoke" on IP
 *                           for SECS seconds (default 5), on alternative
 *                           ports PORT..PORT+3 if given, prints its channel
 *                           names, counters and a network scan, and stops it
 *
 * Exit status 0 when every check passed. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#include <windows.h>
static void sleep_ms(unsigned ms) { Sleep(ms); }
static int64_t mono(void) {
  LARGE_INTEGER t, f;
  QueryPerformanceCounter(&t);
  QueryPerformanceFrequency(&f);
  return (int64_t)((double)t.QuadPart * 1e9 / (double)f.QuadPart);
}
#else
#include <time.h>
static void sleep_ms(unsigned ms) {
  struct timespec ts = {ms / 1000, (long)(ms % 1000) * 1000000L};
  nanosleep(&ts, NULL);
}
static int64_t mono(void) {
  struct timespec ts;
  clock_gettime(CLOCK_MONOTONIC, &ts);
  return (int64_t)ts.tv_sec * 1000000000LL + ts.tv_nsec;
}
#endif

#include "virgil_dante.h"

static int failures = 0;
#define CHECK(cond)                                         \
  do {                                                      \
    if (!(cond)) {                                          \
      fprintf(stderr, "FAILED line %d: %s\n", __LINE__, #cond); \
      failures++;                                           \
    }                                                       \
  } while (0)

static void on_log(int level, const char* message) { printf("log %d: %s\n", level, message); }
static int renames = 0;
static void on_rename(int is_tx, uint32_t index, const char* name) {
  printf("renamed %s %u to %s\n", is_tx ? "tx" : "rx", index, name);
  renames++;
}

static void on_rate(uint32_t sample_rate) {
  printf("Dante Controller asks for %u Hz\n", (unsigned)sample_rate);
}

static void on_identify(void) { printf("asked to identify\n"); }

static void on_preferred(int preferred) {
  printf("Preferred Leader %s\n", preferred ? "ticked" : "unticked");
}

enum { FRAMES = 16384, CH = 2 };
static int32_t tx_ring[FRAMES * CH], rx_ring[FRAMES * CH];

int main(int argc, char** argv) {
  char buf[64];
  VgDanteRxStats rx;
  VgDanteTxStats tx;
  VgDanteConfig c;
  const uint8_t leader[8] = {0x00, 0x1d, 0xc1, 0xff, 0xfe, 0x12, 0x34, 0x56};

  vg_dante_set_version(0, 8, 8);
  vg_dante_set_clock(mono(), 0, 0.0);
  vg_dante_set_clock_master(leader);
  vg_dante_set_clock_master(NULL);
  vg_dante_set_rename_callback(on_rename);
  vg_dante_set_rename_callback(NULL);
  vg_dante_set_rate_callback(on_rate);
  vg_dante_set_rate_callback(NULL);
  vg_dante_set_preferred_leader_callback(on_preferred);
  vg_dante_set_preferred_leader_callback(NULL);
  vg_dante_set_identify_callback(on_identify);
  vg_dante_set_identify_callback(NULL);
  CHECK(vg_dante_preferred_leader() == 0); /* no device */
  CHECK(vg_dante_channel_name(1, 0, buf, sizeof buf) == 0);
  memset(&rx, 0xff, sizeof rx);
  vg_dante_rx_stats(&rx);
  CHECK(rx.packets == 0 && rx.max_age_samples == 0);
  memset(&tx, 0xff, sizeof tx);
  vg_dante_tx_stats(&tx);
  CHECK(tx.late_wakeups == 0 && tx.running_wakeups == 0);
  CHECK(vg_dante_healthy(NULL) == 0);
  vg_dante_stop(NULL);
  CHECK(vg_dante_network_scan(NULL) == NULL);
  CHECK(vg_dante_network_scan("nowhere") == NULL);
  vg_dante_free_string(NULL);

  memset(&c, 0, sizeof c);
  c.name = "vd-smoke";
  c.bind_ip = "10.0.0.300";
  c.sample_rate = 48000;
  c.tx_channels = CH;
  c.rx_channels = CH;
  c.tx_ring = tx_ring;
  c.tx_ring_frames = FRAMES;
  c.rx_ring = rx_ring;
  c.rx_ring_frames = FRAMES;
  c.mono_ns = mono;
  c.log = on_log;
  CHECK(vg_dante_start(&c) == NULL);
  CHECK(vg_dante_last_error() != NULL && strstr(vg_dante_last_error(), "bind address") != NULL);
  c.bind_ip = "127.0.0.1";
  c.tx_ring_frames = 1000;
  CHECK(vg_dante_start(&c) == NULL);
  CHECK(vg_dante_last_error() != NULL && strstr(vg_dante_last_error(), "power-of-two") != NULL);

  if (argc > 1) {
    const char* names[CH] = {"Left", ""};
    unsigned secs = argc > 2 ? (unsigned)atoi(argv[2]) : 5;
    void* dev;
    char* json;
    c.bind_ip = argv[1];
    c.tx_ring_frames = FRAMES;
    c.tx_names = names;
    c.tx_latency_ns = 2000000;
    c.rx_latency_ns = 2000000;
    if (argc > 3) c.alt_port = (uint16_t)atoi(argv[3]);
    vg_dante_set_rename_callback(on_rename);
    vg_dante_set_rate_callback(on_rate);
    vg_dante_set_preferred_leader_callback(on_preferred);
    vg_dante_set_clock_master(leader);
    dev = vg_dante_start(&c);
    CHECK(dev != NULL);
    if (!dev) {
      printf("start failed: %s\n", vg_dante_last_error() ? vg_dante_last_error() : "?");
      return 1;
    }
    CHECK(vg_dante_start(&c) == NULL); /* one device per process */
    CHECK(vg_dante_channel_name(1, 0, buf, sizeof buf) == 1 && strcmp(buf, "Left") == 0);
    CHECK(vg_dante_channel_name(1, 1, buf, sizeof buf) == 1 && strcmp(buf, "TX 2") == 0);
    CHECK(vg_dante_channel_name(0, 0, buf, 3) == 1 && strcmp(buf, "RX") == 0); /* cut to fit */
    CHECK(vg_dante_channel_name(0, 2, buf, sizeof buf) == 0);
    CHECK(vg_dante_preferred_leader() == 0 || vg_dante_preferred_leader() == 1);
    sleep_ms(secs * 1000);
    CHECK(vg_dante_healthy(dev) == 1);
    json = vg_dante_network_scan(argv[1]);
    CHECK(json != NULL && strstr(json, "\"vd-smoke\"") != NULL);
    printf("scan: %s\n", json ? json : "(null)");
    vg_dante_free_string(json);
    vg_dante_rx_stats(&rx);
    vg_dante_tx_stats(&tx);
    printf("rx: packets %llu late %llu gaps %llu; tx: late wakeups %llu, running wakeups %llu\n",
           (unsigned long long)rx.packets, (unsigned long long)rx.late_packets,
           (unsigned long long)rx.gaps, (unsigned long long)tx.late_wakeups,
           (unsigned long long)tx.running_wakeups);
    vg_dante_set_rename_callback(NULL);
    vg_dante_set_rate_callback(NULL);
    vg_dante_set_preferred_leader_callback(NULL);
    vg_dante_set_clock_master(NULL);
    vg_dante_stop(dev);
    /* The ports are free again: a second start works. */
    dev = vg_dante_start(&c);
    CHECK(dev != NULL);
    vg_dante_stop(dev);
    printf("renames seen: %d\n", renames);
  }
  printf(failures ? "%d checks FAILED\n" : "all checks passed\n", failures);
  return failures ? 1 : 0;
}
