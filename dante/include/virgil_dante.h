// C interface Virgil calls into a Dante implementation. Copied from Virgil
// (include/virgil/dante_bridge.h) as the target ABI for virgil-dante.
// Copyright Audbol. Licensed here under MIT OR Apache-2.0.
#pragma once

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

typedef struct VgDanteConfig {
  const char* name;      // device name shown in Dante Controller (<= 31 chars)
  const char* bind_ip;   // IPv4 address of the Dante network interface
  uint32_t sample_rate;  // 44100 / 48000 / 88200 / 96000
  uint32_t tx_channels;  // channels this computer sends to the network
  uint32_t rx_channels;  // channels this computer receives
  uint32_t tx_latency_ns;     // latency demanded from receivers of our channels
  uint32_t rx_latency_ns;     // our receive latency
  uint32_t tx_send_delay_ns;  // frame f is read from tx_ring and sent at media time f + this
  // Interleaved 32-bit sample rings indexed by media frame (frame & (frames-1)),
  // owned by the caller and valid until vg_dante_stop() returns.
  int32_t* tx_ring;
  uint32_t tx_ring_frames;
  int32_t* rx_ring;
  uint32_t rx_ring_frames;
  // Monotonic clock the PTP overlay refers to (virgil::mono_ns).
  int64_t (*mono_ns)(void);
  // Log sink (level 0 error .. 3 debug); may be NULL.
  void (*log)(int level, const char* message);
  // Channel names, tx_channels / rx_channels entries (or NULL). A non-empty
  // entry sets the name; others keep the device's saved name ("TX n" / "RX n").
  const char* const* tx_names;
  const char* const* rx_names;
  // First of four alternative control ports (ARC, CMC, flow control, info),
  // or 0 for the standard Dante ports. Dante Controller finds them by mDNS.
  uint16_t alt_port;
} VgDanteConfig;

typedef struct VgDanteRxStats {
  uint64_t packets;          // audio packets received
  uint64_t late_packets;     // arrived after their receive latency (still written unless half a ring late)
  uint64_t gaps;             // holes in a stream (lost packets)
  uint64_t missing_samples;  // samples per channel that never arrived
  uint64_t max_age_samples;  // oldest packet on arrival since the last call
  uint64_t recv_errors;      // flow socket receive errors and too-short packets
} VgDanteRxStats;

typedef struct VgDanteTxStats {
  uint64_t late_wakeups;     // sending thread woke after the transmit latency: audio dropped
  uint64_t dropped_samples;  // samples per channel skipped by those late wakeups
  uint64_t max_lag_samples;  // worst late-wakeup lag since the last call
  uint64_t clock_jumps;      // media clock jumps seen by a running flow
  uint64_t send_errors;      // packets that could not be sent (dropped)
  uint64_t max_wakeup_lag_samples;  // worst lag of any wakeup, late or not, since the last call
  // Wakeups whose lag exceeded 0.5 / 1 / 2 / 4 ms (cumulative: a 3 ms wakeup
  // counts in the first three). Near misses below the transmit latency.
  uint64_t lag_over_0_5ms;
  uint64_t lag_over_1ms;
  uint64_t lag_over_2ms;
  uint64_t lag_over_4ms;
  // Wakeups that saw at least one running flow (packets going out): the
  // lag figures above only mean something while this grows.
  uint64_t running_wakeups;
} VgDanteTxStats;

// Starts the Dante device. Returns an opaque handle, or NULL on failure.
void* vg_dante_start(const VgDanteConfig* config);
// Software version Dante Controller shows for the device.
void vg_dante_set_version(unsigned major, unsigned minor, unsigned patch);
// Why the last vg_dante_start() failed (NULL if unknown).
const char* vg_dante_last_error(void);

// Read-only view of the Dante network as JSON: {"devices":[{name, address,
// port, manufacturer, model, tx_count, rx_count, error, rx:[{id, name,
// tx_channel, tx_device, status, rx_status, state, label}]}]}. Blocks a few
// seconds; independent of a running device. Free with vg_dante_free_string.
// NULL on an invalid bind address.
char* vg_dante_network_scan(const char* bind_ip);
void vg_dante_free_string(char* s);
// Publishes the PTP clock: ptp_ns = t + shift + (t - last_sync) * freq_scale,
// t being mono_ns(). Call whenever the servo updates.
void vg_dante_set_clock(int64_t last_sync, int64_t shift, double freq_scale);
// The PTP clock leader's EUI-64 identity (8 bytes), or NULL when there is
// none. Dante Controller shows it (and the sync state) in its clock status.
void vg_dante_set_clock_master(const uint8_t* id);
// Called from a Dante thread when a channel is renamed from the network
// (Dante Controller): is_tx, 0-based index, new name. NULL removes it.
void vg_dante_set_rename_callback(void (*cb)(int is_tx, uint32_t index, const char* name));
// Called from a Dante thread when Dante Controller asks for another sample
// rate (Device Config): 44100, 48000, 88200 or 96000. The device keeps its
// rate; Virgil restarts it at the new one (vg_dante_stop, then vg_dante_start
// from another thread: not from inside the callback). Set it before
// vg_dante_start: only then does Device Config offer the rates, otherwise it
// shows the current rate, fixed. NULL removes it.
void vg_dante_set_rate_callback(void (*cb)(uint32_t sample_rate));
// Called from a Dante thread when Dante Controller ticks (1) or unticks (0)
// Preferred Leader in its Clock Status: Virgil's PTP should then lead (a
// preferred leader wins before stratum), or stop insisting on it. The
// library keeps the setting across restarts and reports it to Dante
// Controller. NULL removes it.
void vg_dante_set_preferred_leader_callback(void (*cb)(int preferred));
// 1 when the running device is Preferred Leader (as Dante Controller last
// set it, also before a restart), else 0; 0 without a device.
int vg_dante_preferred_leader(void);
// Called from a Dante thread when Dante Controller's Identify is clicked for
// this device: Virgil shows it (an AVIO blinks its lights). NULL removes it.
void vg_dante_set_identify_callback(void (*cb)(void));
// Current name of a channel of the running device into buf (len bytes).
// Returns 0 if the device has not published its names yet.
int vg_dante_channel_name(int is_tx, uint32_t index, char* buf, uint32_t len);
// Receive counters since the device started (max_age resets per call).
void vg_dante_rx_stats(VgDanteRxStats* out);
// Transmit counters since the device started (max_lag and
// max_wakeup_lag reset per call).
void vg_dante_tx_stats(VgDanteTxStats* out);
// Stops the device and releases the rings.
// 1 while running normally, 0 after a crash of any of its threads.
int vg_dante_healthy(void* handle);

void vg_dante_stop(void* handle);

#ifdef __cplusplus
}
#endif
