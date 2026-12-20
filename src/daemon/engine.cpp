#include "virgil/engine.h"

#include <algorithm>
#include <cinttypes>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>

#include "virgil/client.h"
#include "virgil/dante_bridge.h"
#include "virgil/log.h"
#include "virgil/net.h"
#include "virgil/platform.h"
#include "virgil/ptp.h"
#include "virgil/sample_convert.h"

namespace virgil {

namespace {
// Lock-free running maximum of a non-negative float stored as its bits
// (IEEE-754 ordering of non-negative floats matches unsigned ordering).
inline void peak_max(std::atomic<uint32_t>& a, float v) {
  uint32_t b;
  std::memcpy(&b, &v, sizeof b);
  uint32_t cur = a.load(std::memory_order_relaxed);
  while (b > cur && !a.compare_exchange_weak(cur, b, std::memory_order_relaxed)) {
  }
}

// Silence n frames (ch samples each) of a power-of-two ring from frame
// `first`: one or two contiguous spans instead of a memset per frame.
template <class T>
inline void zero_frames(T* ring, uint64_t mask, uint32_t ch, uint64_t first, uint32_t n) {
  const uint64_t a = first & mask;
  const uint64_t n1 = std::min<uint64_t>(n, mask + 1 - a);
  std::memset(ring + a * ch, 0, size_t(n1) * ch * sizeof(T));
  if (n1 < n) std::memset(ring, 0, size_t(n - n1) * ch * sizeof(T));
}

// Mix a contiguous span of a client ring and consume it, in one pass.
inline void mix_and_clear(float* dst, float* src, size_t n) {
  for (size_t i = 0; i < n; ++i) {
    dst[i] += src[i];
    src[i] = 0.f;
  }
}

extern "C" int64_t bridge_mono_ns() { return mono_ns(); }

// The running engine, for the rename callback (one engine at a time).
std::mutex g_engine_mutex;
Engine* g_engine = nullptr;

extern "C" void bridge_log(int level, const char* msg) {
  log_message(level < 0 ? 0 : level > 3 ? 3 : level, "%s", msg);
}
}  // namespace

Engine::Engine(Config cfg) : cfg_(std::move(cfg)) {}
Engine::~Engine() { stop(); }

void Engine::on_clock(const ClockModel& m, void*) {
  // The clock overlay the Dante library takes: ptp = t + shift + (t - last_sync) * freq_scale.
  vg_dante_set_clock(m.base_local, m.base_ptp - m.base_local, m.ratio - 1.0);
}

bool Engine::start(std::unique_ptr<ClockSource> clock) {
  std::string err;
  if (!validate_config(&cfg_, &err)) {
    VIRGIL_LOG_ERROR("config: %s", err.c_str());
    return false;
  }
  if (!resolve_interface(cfg_.interface, &iface_)) {
    VIRGIL_LOG_ERROR("cannot find network interface '%s'", cfg_.interface.c_str());
    return false;
  }
  // macOS does not implement mlockall: nothing to warn about there.
#if !defined(__APPLE__)
  if (cfg_.lock_memory && !lock_memory())
    VIRGIL_LOG_WARN("mlockall failed; page faults may cause dropouts (raise RLIMIT_MEMLOCK)");
#endif

  // --- shared memory soundcard ---
  std::string shm_name = cfg_.shm_name.empty() ? default_shm_name() : cfg_.shm_name;
  const size_t bytes = shm_total_bytes(cfg_.ring_frames, cfg_.tx_channels, cfg_.rx_channels);
  SharedMemory& shm_ = shm();
  bool reused = false;
  if (shm_ext_ && shm_.is_open() && shm_.size() >= bytes) {
    const auto* old = static_cast<const ShmHeader*>(shm_.data());
    bool gen_name = false;
    for (int gen = 0; gen < kShmGenerations; ++gen) gen_name |= shm_.name() == shm_generation_name(shm_name, gen);
    const bool same_name = gen_name
#if defined(_WIN32)
                           || (cfg_.shm_name.empty() && shm_.name() == kFallbackShmName)
#endif
        ;
    reused = same_name && old->magic == kShmMagic && old->version == kShmVersion &&
             old->total_bytes == bytes && old->sample_rate == cfg_.sample_rate &&
             old->tx_channels == cfg_.tx_channels && old->rx_channels == cfg_.rx_channels &&
             old->ring_frames == cfg_.ring_frames && old->period_frames == cfg_.period_frames() &&
             old->tx_lead_frames == cfg_.tx_lead_frames() && old->rx_latency_frames == cfg_.rx_latency_frames();
  }
  bool created = reused;
  if (reused) {
    VIRGIL_LOG_INFO("reusing soundcard '%s'; connected apps stay attached", shm_.name().c_str());
  } else {
    if (shm_.is_open()) {
      // Layout changed: drivers holding the old segment see it stopped and
      // reconnect to the new one.
      static_cast<ShmHeader*>(shm_.data())->state.store(kStateStopped);
      shm_.close();
    }
    // Another live virgild already serves one of our names: do not touch it
    // (on POSIX, re-creating would unlink the soundcard under its apps).
    for (int gen = 0; gen < kShmGenerations; ++gen) {
      SharedMemory probe;
      if (!probe.open(shm_generation_name(shm_name, gen)) || probe.size() < kShmHeaderBytes) continue;
      const auto* h = static_cast<const ShmHeader*>(probe.data());
      if (h->magic != kShmMagic || h->state.load() == kStateStopped) continue;
      const int64_t beat = h->heartbeat_ns.load();
      if (mono_ns() - beat >= 1000000000LL) continue;
      // A daemon that just crashed leaves a young heartbeat behind: only a
      // heartbeat that still moves means a live one (it ticks every period).
      sleep_until_ns(mono_ns() + 100000000LL);
      if (h->heartbeat_ns.load() != beat) {
        VIRGIL_LOG_ERROR("another virgild is running (soundcard '%s' is live); not starting a second one",
                         shm_generation_name(shm_name, gen).c_str());
        return false;
      }
    }
    for (int gen = 0; gen < kShmGenerations && !created; ++gen) {
      created = shm_.create(shm_generation_name(shm_name, gen), bytes);
      if (created && gen > 0)
        VIRGIL_LOG_INFO("previous soundcard still open in apps; using '%s' until they reconnect",
                        shm_.name().c_str());
    }
    if (created) shm_name = shm_.name();
  }
#if defined(_WIN32)
  if (!created && cfg_.shm_name.empty() && !std::getenv("VIRGIL_SHM_NAME")) {
    // Global\ needs SeCreateGlobalPrivilege (services, elevated consoles).
    VIRGIL_LOG_WARN("cannot create %s (not elevated?); using %s, visible to this session only",
                 shm_name.c_str(), kFallbackShmName);
    shm_name = kFallbackShmName;
    created = shm_.create(shm_name, bytes);
  }
#endif
  if (!created) {
    VIRGIL_LOG_ERROR("cannot create shared memory '%s' (%llu bytes); is another virgild running?",
                  shm_name.c_str(), (unsigned long long)bytes);
    return false;
  }
  hdr_ = static_cast<ShmHeader*>(shm_.data());
  if (reused) clear_rings();  // keep client slots, drop stale audio
  hdr_->magic = kShmMagic;
  hdr_->version = kShmVersion;
  hdr_->total_bytes = bytes;
  hdr_->sample_rate = cfg_.sample_rate;
  hdr_->tx_channels = cfg_.tx_channels;
  hdr_->rx_channels = cfg_.rx_channels;
  hdr_->ring_frames = cfg_.ring_frames;
  hdr_->period_frames = cfg_.period_frames();
  hdr_->rx_latency_frames = cfg_.rx_latency_frames();
  hdr_->tx_lead_frames = cfg_.tx_lead_frames();
  std::memset(hdr_->device_name, 0, sizeof hdr_->device_name);
  std::strncpy(hdr_->device_name, cfg_.device_name.c_str(), sizeof hdr_->device_name - 1);
  mix_.assign(size_t(hdr_->period_frames) * std::max(1u, cfg_.tx_channels), 0.f);

  // --- Dante-side rings ---
  dtring_ = cfg_.dante_tx_ring_frames();
  drring_ = cfg_.dante_rx_ring_frames();
  dtx_.assign(size_t(dtring_) * std::max(1u, cfg_.tx_channels), 0);
  drx_.assign(size_t(drring_) * std::max(1u, cfg_.rx_channels), 0);

  // --- clock ---
  if (clock) {
    clock_ = std::move(clock);
  } else if (cfg_.clock == "ptp") {
    auto p = std::make_unique<PtpClock>();
    PtpClock::Options o;
    o.interface_addr = iface_;
    o.subdomain = cfg_.ptp_subdomain;
    o.master_capable = cfg_.ptp_master_capable;
    o.wifi = cfg_.ptp_wifi;
    p->set_listener(&Engine::on_clock, this);
    if (!p->start(o)) {
      clock_error_ = p->start_error();
      VIRGIL_LOG_WARN("falling back to a free-running clock; Dante devices will not lock to it");
      clock_ = std::make_unique<FreeRunClock>();
    } else {
      clock_ = std::move(p);
    }
  } else {
    VIRGIL_LOG_WARN("clock: local only (clock = free in the settings); Dante devices will not sync with "
                    "Virgil and Dante Controller shows it as not routable");
    clock_ = std::make_unique<FreeRunClock>();
  }
  on_clock(clock_->model(), this);

  // --- Dante device ---
  if (dante_enabled_) {
    const std::string ip = ipv4_to_string(iface_);
    VgDanteConfig dc{};
    dc.name = cfg_.device_name.c_str();
    dc.bind_ip = ip.c_str();
    dc.sample_rate = cfg_.sample_rate;
    dc.tx_channels = cfg_.tx_channels;
    dc.rx_channels = cfg_.rx_channels;
    dc.tx_latency_ns = cfg_.tx_latency_us * 1000;
    dc.tx_send_delay_ns = cfg_.tx_send_delay_us() * 1000;
    dc.rx_latency_ns = cfg_.latency_us * 1000;
    dc.tx_ring = dtx_.data();
    dc.tx_ring_frames = dtring_;
    dc.rx_ring = drx_.data();
    dc.rx_ring_frames = drring_;
    dc.mono_ns = &bridge_mono_ns;
    dc.log = &bridge_log;
    // Without configured names the device keeps its own; with any, every
    // channel is named (configured or default) so a name the device saved
    // earlier cannot duplicate a configured one. Only the device is told:
    // defaults are not written into the configuration.
    const std::vector<std::string> txs = device_channel_names(cfg_, true), rxs = device_channel_names(cfg_, false);
    std::vector<const char*> txn(cfg_.tx_channels), rxn(cfg_.rx_channels);
    for (uint32_t i = 0; i < cfg_.tx_channels; ++i) txn[i] = txs[i].c_str();
    for (uint32_t i = 0; i < cfg_.rx_channels; ++i) rxn[i] = rxs[i].c_str();
    dc.tx_names = txn.data();
    dc.rx_names = rxn.data();
    // Dante software on this computer (Dante Controller's services, Dante
    // Virtual Soundcard) listens on the standard control ports for all
    // addresses. Then replies sent to it would reach us instead (Dante
    // Controller kept asking and showed Virgil as not routable): move to
    // alternative ports, which Dante Controller finds through mDNS.
    alt_port_ = 0;
    if (cfg_.ports == "auto") {
      std::string busy;
      for (uint16_t p : {uint16_t(4440), uint16_t(8800), uint16_t(4455), uint16_t(8700)}) {
        UdpSocket probe;
        if (!probe.open(p, false)) busy += (busy.empty() ? "" : ", ") + std::to_string(p);
      }
      if (!busy.empty()) {
        alt_port_ = 24440;
        VIRGIL_LOG_INFO("other Dante software on this computer uses UDP %s; Virgil uses control ports "
                        "%u-%u instead (Dante Controller finds them by itself)",
                        busy.c_str(), alt_port_, alt_port_ + 3);
      }
    } else if (cfg_.ports != "standard") {
      alt_port_ = uint16_t(std::atoi(cfg_.ports.c_str()));
    }
    dc.alt_port = alt_port_;
    {
      std::lock_guard<std::mutex> l(g_engine_mutex);
      g_engine = this;
    }
    vg_dante_set_rename_callback(&Engine::on_rename);
    dante_ = vg_dante_start(&dc);
    if (!dante_) {
      const char* why = vg_dante_last_error();
      const std::string reason = why ? why : "";
      if (reason.empty() || reason.find("in use") != std::string::npos ||
          reason.find("AddrInUse") != std::string::npos)
        VIRGIL_LOG_ERROR("Dante device failed to start%s%s (is another Virgil or Inferno instance "
                         "running? Dante ports 4440/4455/8700/8800 must be free)",
                         reason.empty() ? "" : ": ", reason.c_str());
      else
        VIRGIL_LOG_ERROR("Dante device failed to start: %s", reason.c_str());
      // Nothing may call back into this engine (a task of the failed start
      // can outlive it): clear the rename hook as stop() would.
      {
        std::lock_guard<std::mutex> l(g_engine_mutex);
        if (g_engine == this) g_engine = nullptr;
      }
      vg_dante_set_rename_callback(nullptr);
      clock_.reset();
      return false;
    }
  }

  {
    // Until the device publishes its names: the configured ones, or defaults.
    std::lock_guard<std::mutex> l(names_mutex_);
    tx_names_.resize(cfg_.tx_channels);
    rx_names_.resize(cfg_.rx_channels);
    for (uint32_t i = 0; i < cfg_.tx_channels; ++i)
      tx_names_[i] = cfg_.tx_name(i).empty() ? default_channel_name(true, i + 1) : cfg_.tx_name(i);
    for (uint32_t i = 0; i < cfg_.rx_channels; ++i)
      rx_names_[i] = cfg_.rx_name(i).empty() ? default_channel_name(false, i + 1) : cfg_.rx_name(i);
    publish_names_locked();
  }
  sync_channel_names();

  running_ = true;
  hdr_->state.store(clock_->state(), std::memory_order_release);
  tick_thread_ = std::thread([this] { tick_loop(); });

  // Which adapter that is, and what else is up: two adapters on the same
  // network (e.g. Wi-Fi and Ethernet) are a common cause of missing clock
  // packets, which are multicast.
  {
    std::string mine, others;
    for (const auto& i : list_interfaces()) {
      if (i.loopback) continue;
      const std::string d = "'" + i.name + "' " + ipv4_to_string(i.addr) + (i.virtual_adapter ? " (virtual)" : "");
      if (i.addr == iface_) mine = d;
      else others += (others.empty() ? "" : ", ") + d;
    }
    VIRGIL_LOG_INFO("network adapter: %s%s%s", mine.empty() ? ipv4_to_string(iface_).c_str() : mine.c_str(),
                    others.empty() ? "" : "; other adapters: ", others.c_str());
  }
  VIRGIL_LOG_INFO("\"%s\" up on %s: %u Hz, %u transmit / %u receive channels, latency rx %.1f ms "
               "tx %.1f ms",
               cfg_.device_name.c_str(), ipv4_to_string(iface_).c_str(), cfg_.sample_rate,
               cfg_.tx_channels, cfg_.rx_channels, cfg_.latency_us / 1000.0,
               cfg_.tx_latency_us / 1000.0);
  return true;
}

void Engine::stop() {
  if (!running_.exchange(false)) {
    if (!shm_ext_) shm_own_.close();
    return;
  }
  if (tick_thread_.joinable()) tick_thread_.join();
  // Until the Dante library stops it keeps sending from the ring: silence, not the
  // last ring of audio.
  std::fill(dtx_.begin(), dtx_.end(), 0);
  bool was_current = false;
  {
    std::lock_guard<std::mutex> l(g_engine_mutex);
    if (g_engine == this) {
      g_engine = nullptr;  // on_rename checks it: late renames are dropped
      was_current = true;
    }
  }
  // Outside g_engine_mutex: clearing takes the bridge's locks, which a
  // rename in flight holds while it waits for g_engine_mutex.
  if (was_current) vg_dante_set_rename_callback(nullptr);
  if (dante_) {
    vg_dante_set_clock_master(nullptr);
    reported_master_ = false;
    vg_dante_stop(dante_);
  }
  dante_ = nullptr;
  if (hdr_) hdr_->state.store(kStateStopped, std::memory_order_release);
  clock_.reset();
  hdr_ = nullptr;
  if (!shm_ext_) shm_own_.close();  // a shared segment stays for the next engine
}

bool Engine::dante_healthy() const {
  return !dante_ || vg_dante_healthy(dante_) != 0;
}

void Engine::clear_rings() {
  const size_t txf = size_t(cfg_.ring_frames) * cfg_.tx_channels, rxf = size_t(cfg_.ring_frames) * cfg_.rx_channels;
  for (uint32_t i = 0; i < kMaxTxClients; ++i)
    std::memset(tx_ring_at(hdr_, cfg_.ring_frames, cfg_.tx_channels, i), 0, txf * sizeof(float));
  std::memset(rx_ring_at(hdr_, cfg_.ring_frames, cfg_.tx_channels), 0, rxf * sizeof(float));
}

// ---------------------------------------------------------------------------
// The real-time tick, once per tick_us on media-clock boundaries T:
//   1. publish the clock anchor drivers use to time their callbacks
//   2. mix [T-P, T) from every client slot into the Dante transmit ring
//      (the Dante library sends frame f at media time f + tx_send_delay)
//   3. copy received frames [T-2P, T) from the Dante ring to the capture
//      ring. The network library writes each packet at its timestamp +
//      rx_latency as it arrives, drivers read frame f at f + 2P or later:
//      [T-P, T) is copied now and again at T+P, so audio that arrives up to
//      a tick late still reaches the apps. Only [T-2P, T-P), copied for the
//      last time, is cleared in the Dante ring.
//   4. frames written into the Dante ring after their last copy arrived too
//      late: found (and cleared again) at the next tick, and counted.
namespace {
// Zero n frames ending at frame `end` (exclusive), at most the whole ring.
template <class T>
inline void zero_before(T* ring, uint64_t mask, uint32_t ch, uint64_t end, uint64_t n) {
  const uint64_t size = mask + 1;
  if (n >= size) {
    std::memset(ring, 0, size_t(size) * ch * sizeof(T));
    return;
  }
  zero_frames(ring, mask, ch, end - n, uint32_t(n));
}
inline void atomic_max(std::atomic<int64_t>& a, int64_t v) {
  int64_t cur = a.load(std::memory_order_relaxed);
  while (v > cur && !a.compare_exchange_weak(cur, v, std::memory_order_relaxed)) {
  }
}
}  // namespace

void Engine::tick_loop() {
  // Geometry from our own configuration, never from the shared header.
  const uint32_t P = cfg_.period_frames();
  const uint32_t rate = cfg_.sample_rate;
  const int64_t period_ns = int64_t(P) * 1000000000LL / rate;
  if (!set_realtime_priority(cfg_.rt_priority, period_ns))
    VIRGIL_LOG_WARN("could not get real-time scheduling; expect higher jitter (see README)");
  if (cfg_.tick_us < 1000 && !precise_sleep_available())
    VIRGIL_LOG_WARN("tick_us = %u needs high-resolution timers (Windows 10 version 1803 or later); this system "
                    "wakes the engine on the 1 ms timer, so expect late ticks: use tick_us = 1000",
                    cfg_.tick_us);

  const uint32_t ring = cfg_.ring_frames;
  const uint64_t mask = ring - 1;
  const uint64_t dtmask = dtring_ - 1, drmask = drring_ - 1;
  const uint32_t txch = cfg_.tx_channels;
  const uint32_t rxch = cfg_.rx_channels;
  float* rx = rx_ring_at(hdr_, ring, txch);
  const int64_t spin = int64_t(cfg_.spin_us) * 1000;
  const int64_t resync_ns = std::max<int64_t>(50000000, 4 * period_ns);
  // The Dante library reads frame f of the transmit ring at f + tx_send_delay; the
  // tick that writes [T-P, T) is due at T: later than send_delay - P and the
  // network got silence instead.
  const int64_t overdue_ns =
      std::max<int64_t>(period_ns / 2, int64_t(cfg_.tx_send_delay_us()) * 1000 - period_ns);

  // A new engine (reload) may run on a different timeline than the one
  // connected drivers were following: tell them to realign. Counted once the
  // new timeline's anchor is published, so a driver that sees the new count
  // also sees the new anchor.
  bool step_pending = true;
  bool was_overdue = false;
  // The late-audio scan looks at the slot cleared by the previous tick; not
  // meaningful on the first tick of a timeline or after a stall.
  bool scan_late = false;

  ClockModel m = clock_->model();
  ClockModel prev_m = m;  // model of the last tick that ran
  uint64_t next = (ptp_ns_to_frames(m.ptp_at(mono_ns()), rate) / P + 1) * P;

  while (running_) {
    m = clock_->model();
    const int64_t deadline = m.local_at(frames_to_ptp_ns(next, rate));
    const int64_t now = mono_ns();
    if (deadline - now > resync_ns || now - deadline > resync_ns) {
      // Did the clock itself move, or was this thread just not running (a
      // stalled computer)? A servo update keeps PTP time continuous; a step
      // (PTP lock, master change) does not.
      const int64_t shift = m.ptp_at(now) - prev_m.ptp_at(now);
      const bool stepped = deadline - now > resync_ns || shift > resync_ns / 2 || shift < -resync_ns / 2;
      const uint64_t to = (ptp_ns_to_frames(m.ptp_at(now), rate) / P + 1) * P;
      if (stepped || to <= next) {
        // Realign instead of bursting or stalling: audio of the old timeline
        // must not go out, drivers resync.
        step_pending = true;
        resyncs_.fetch_add(1, std::memory_order_relaxed);
        next = to;
        clear_rings();
        std::fill(drx_.begin(), drx_.end(), 0);
        std::fill(dtx_.begin(), dtx_.end(), 0);
      } else {
        // Same timeline: skip the ticks that could not run. Drivers keep
        // their position (no clock step, so no xrun storm or ASIO reset);
        // only the slots those ticks would have mixed, copied or silenced
        // are cleared. o = the first tick skipped, to = the next one to run.
        const uint64_t o = next, skipped = to - o;
        stalls_.fetch_add(1, std::memory_order_relaxed);
        if (!was_overdue) overdue_episodes_.fetch_add(1, std::memory_order_relaxed);
        overdue_ticks_.fetch_add(1, std::memory_order_relaxed);
        hdr_->late_ticks.fetch_add(1, std::memory_order_relaxed);
        atomic_max(max_late_ns_, now - deadline);
        was_overdue = true;
        // Client rings: unconsumed [o-P, to-P) and the quarter-ring-behind
        // slots of the skipped ticks; never the half ring drivers write ahead.
        const uint64_t cn = std::min<uint64_t>(skipped + ring / 4, ring / 2);
        for (uint32_t i = 0; i < kMaxTxClients && txch; ++i)
          zero_before(tx_ring_at(hdr_, ring, txch, i), mask, txch, to - P, cn);
        // Capture ring: frames [o-2P, to-2P) never copied for the last time,
        // and the slots up to half a ring ahead that the skipped ticks did not
        // silence.
        if (rxch) zero_before(rx, mask, rxch, to + ring / 2 - P, skipped + ring / 2 + P);
        // Transmit ring: [o-P, to-P) never written, half a ring ahead not
        // silenced. The Dante library is reading it: silence goes out.
        if (txch) zero_before(dtx_.data(), dtmask, txch, to + dtring_ / 2 - P, skipped + dtring_ / 2);
        // Receive ring: [o-3P, to-2P) would have been cleared; frames from
        // to-2P on are still to be copied.
        if (rxch) zero_before(drx_.data(), drmask, rxch, to - 2 * P, std::min<uint64_t>(skipped + P, drring_ / 2));
        next = to;
      }
      scan_late = false;
      prev_m = m;
      continue;
    }
    sleep_until_ns(deadline, spin);
    const int64_t woke = mono_ns();
    {
      // Late by more than the drivers' margin: their audio missed the tick.
      const int64_t late = woke - deadline;
      if (late > period_ns / 2) hdr_->late_ticks.fetch_add(1, std::memory_order_relaxed);
      atomic_max(max_late_ns_, late);
      if (late > overdue_ns) {
        overdue_ticks_.fetch_add(1, std::memory_order_relaxed);
        // The catch-up ticks after a stall are the same episode.
        if (!was_overdue) overdue_episodes_.fetch_add(1, std::memory_order_relaxed);
        was_overdue = true;
      } else {
        was_overdue = false;
      }
    }
    prev_m = m;

    ClockAnchor a;
    a.host_ns = deadline;
    a.frame = next;
    a.frames_per_ns = double(rate) * 1e-9 * m.ratio;
    publish_anchor(hdr_, a);
    if (step_pending) {
      hdr_->clock_steps.fetch_add(1, std::memory_order_release);
      step_pending = false;
    }
    hdr_->now_frames.store(next, std::memory_order_release);
    hdr_->heartbeat_ns.store(mono_ns(), std::memory_order_release);
    hdr_->state.store(clock_->state(), std::memory_order_relaxed);
    const int64_t off = clock_->last_offset_ns();
    hdr_->ptp_offset_ns.store(off, std::memory_order_relaxed);
    atomic_max(max_offset_ns_, off < 0 ? -off : off);

    // --- transmit: mix clients into the Dante ring ---
    if (txch) {
      const uint64_t start = next - P;
      std::fill(mix_.begin(), mix_.end(), 0.f);
      for (uint32_t i = 0; i < kMaxTxClients; ++i) {
        ClientSlot& s = hdr_->clients[i];
        if (s.pid.load(std::memory_order_acquire) == 0) continue;
        float* cring = tx_ring_at(hdr_, ring, txch, i);
        const bool active = s.active.load(std::memory_order_acquire) != 0;
        // An app that has written before but not this tick's audio missed
        // its deadline: the network gets silence from it.
        const uint32_t pid = s.pid.load(std::memory_order_relaxed);
        if (underrun_pid_[i] != pid) {
          underrun_pid_[i] = pid;
          underrun_ticks_[i].store(0, std::memory_order_relaxed);
        }
        if (active) {
          const uint64_t w = s.written_until.load(std::memory_order_acquire);
          if (w != 0 && w < start + P) underrun_ticks_[i].fetch_add(1, std::memory_order_relaxed);
          // [start, start + P) is contiguous in the ring but for one wrap.
          const uint64_t a = start & mask;
          const uint32_t n1 = uint32_t(std::min<uint64_t>(P, ring - a));
          mix_and_clear(mix_.data(), cring + a * txch, size_t(n1) * txch);
          if (n1 < P) mix_and_clear(mix_.data() + size_t(n1) * txch, cring, size_t(P - n1) * txch);
        } else {
          zero_frames(cring, mask, txch, start, P);  // consumed
        }
        // A driver that was preempted past a tick may still write frames
        // that tick already mixed; they would play one ring later. Silence
        // the slots a quarter ring behind (well past any late write, well
        // before the next lap and beyond how far ahead drivers write).
        zero_frames(cring, mask, txch, start + ring - ring / 4, P);
      }
      float peaks[kMaxChannels] = {};
      for (uint32_t f = 0; f < P; ++f) {
        const float* src = mix_.data() + size_t(f) * txch;
        int32_t* dst = dtx_.data() + size_t((start + f) & dtmask) * txch;
        for (uint32_t c = 0; c < txch; ++c) {
          dst[c] = float_to_s32(src[c]);
          peaks[c] = std::max(peaks[c], std::fabs(src[c]));
        }
      }
      for (uint32_t c = 0; c < txch; ++c)
        if (peaks[c] > 0) peak_max(tx_peak_[c], peaks[c]);
    }

    // --- receive: from the Dante ring to the capture ring ---
    if (rxch) {
      // Written after its last copy (one tick ago): lost. Cleared again so
      // it cannot play a ring later.
      if (scan_late) {
        uint64_t lost = 0;
        const uint64_t old = next - 3 * P;
        for (uint32_t f = 0; f < P; ++f) {
          int32_t* src = drx_.data() + size_t((old + f) & drmask) * rxch;
          int32_t any = 0;
          for (uint32_t c = 0; c < rxch; ++c) any |= src[c];
          if (any) {
            ++lost;
            std::memset(src, 0, size_t(rxch) * sizeof(int32_t));
          }
        }
        if (lost) rx_lost_late_.fetch_add(lost, std::memory_order_relaxed);
      }
      scan_late = true;
      const uint64_t start = next - 2 * P;
      float peaks[kMaxChannels] = {};
      for (uint32_t f = 0; f < 2 * P; ++f) {
        const int32_t* src = drx_.data() + size_t((start + f) & drmask) * rxch;
        float* dst = rx + size_t((start + f) & mask) * rxch;
        for (uint32_t c = 0; c < rxch; ++c) dst[c] = s32_to_float(src[c]);
        if (f < P)  // final copy: meter it once
          for (uint32_t c = 0; c < rxch; ++c) peaks[c] = std::max(peaks[c], std::fabs(dst[c]));
      }
      // Consumed: a stopped stream must not replay a ring later.
      zero_frames(drx_.data(), drmask, rxch, start, P);
      for (uint32_t c = 0; c < rxch; ++c)
        if (peaks[c] > 0) peak_max(rx_peak_[c], peaks[c]);
      // Silence the capture slot half a ring ahead (== half a ring behind).
      zero_frames(rx, mask, rxch, next + ring / 2 - P, P);
    }
    if (txch) {
      // The Dante library reads the transmit ring by media time and never clears it:
      // silence the slots half a ring ahead, so a stalled tick sends
      // silence, not audio from a ring ago.
      zero_frames(dtx_.data(), dtmask, txch, next + dtring_ / 2 - P, P);
    }

    {
      const int64_t work = mono_ns() - woke;
      atomic_max(max_work_ns_, work);
      work_ns_total_.fetch_add(uint64_t(work > 0 ? work : 0), std::memory_order_relaxed);
      work_ticks_.fetch_add(1, std::memory_order_relaxed);
    }
    next += P;
  }
}

// Dante Controller's clock status needs the leader's identity. PTPv1 uses
// 6-byte clock UUIDs; Dante shows them as EUI-64 (ff:fe in the middle).
void Engine::report_clock_master() {
  if (!dante_) return;
  // Reported as soon as Virgil follows (or is) a leader, like Dante devices
  // that are still settling; the grandmaster is cleared when it is lost.
  unsigned b[6];
  const std::string gm = clock_->grandmaster();
  const bool have = std::sscanf(gm.c_str(), "%x:%x:%x:%x:%x:%x", &b[0], &b[1], &b[2], &b[3],
                                &b[4], &b[5]) == 6;
  uint8_t id[8] = {};
  if (have) {
    id[0] = uint8_t(b[0]); id[1] = uint8_t(b[1]); id[2] = uint8_t(b[2]);
    id[3] = 0xff; id[4] = 0xfe;
    id[5] = uint8_t(b[3]); id[6] = uint8_t(b[4]); id[7] = uint8_t(b[5]);
  }
  if (have == reported_master_ && std::memcmp(id, reported_id_, 8) == 0) return;
  reported_master_ = have;
  std::memcpy(reported_id_, id, 8);
  vg_dante_set_clock_master(have ? id : nullptr);
}

void Engine::reclaim_clients(int64_t now) {
  for (uint32_t i = 0; i < kMaxTxClients; ++i) {
    ClientSlot& s = hdr_->clients[i];
    const uint32_t pid = s.pid.load(std::memory_order_acquire);
    if (pid == 0) continue;
    if (!process_alive(pid)) {
      // Only if the slot still belongs to that process: it may have released
      // it and another app taken it meanwhile (acquiring resets `active`).
      uint32_t expected = pid;
      if (s.pid.compare_exchange_strong(expected, 0, std::memory_order_acq_rel)) {
        // Free slots must not be mixed: the next owner's ring starts dirty
        // until it has cleared it.
        s.active.store(0, std::memory_order_release);
        VIRGIL_LOG_INFO("client slot %u (%s, pid %u) died; releasing", i, slot_name(s).c_str(), pid);
      }
      client_stalled_[i] = false;
      continue;
    }
    // A client whose heartbeat stalled stays active: its ring is consumed
    // every tick, so it contributes silence until it resumes. (Deactivating
    // it here used to mute an app for good after a long hiccup, since only
    // the app sets `active` again, on its next start.) Just say so.
    const bool stalled = s.active.load(std::memory_order_acquire) != 0 &&
                         now - s.heartbeat_ns.load(std::memory_order_relaxed) > 2000000000LL;
    if (stalled != client_stalled_[i]) {
      if (stalled)
        VIRGIL_LOG_WARN("client slot %u (%s, pid %u) stopped sending audio", i, slot_name(s).c_str(), pid);
      else
        VIRGIL_LOG_INFO("client slot %u (%s, pid %u) is sending audio again", i, slot_name(s).c_str(), pid);
      client_stalled_[i] = stalled;
    }
  }
}

void Engine::take_peaks(std::vector<float>* tx, std::vector<float>* rx) {
  auto drain = [](std::array<std::atomic<uint32_t>, kMaxChannels>& a, uint32_t n,
                  std::vector<float>* out) {
    out->assign(n, 0.f);
    for (uint32_t c = 0; c < n; ++c) {
      const uint32_t b = a[c].exchange(0, std::memory_order_relaxed);
      std::memcpy(&(*out)[c], &b, sizeof b);
    }
  };
  drain(tx_peak_, cfg_.tx_channels, tx);
  drain(rx_peak_, cfg_.rx_channels, rx);
}

void Engine::on_rename(int is_tx, uint32_t index, const char* name) {
  std::lock_guard<std::mutex> l(g_engine_mutex);
  if (!g_engine || !name) return;
  std::lock_guard<std::mutex> n(g_engine->names_mutex_);
  g_engine->renames_.push_back({is_tx != 0, index, name});
}

std::vector<Engine::Rename> Engine::take_renames() {
  std::lock_guard<std::mutex> l(names_mutex_);
  std::vector<Rename> r;
  r.swap(renames_);
  return r;
}

std::vector<std::string> Engine::channel_names(bool tx) const {
  std::lock_guard<std::mutex> l(names_mutex_);
  return tx ? tx_names_ : rx_names_;
}

void Engine::sync_channel_names() {
  if (!dante_ || !hdr_) return;
  std::lock_guard<std::mutex> l(names_mutex_);
  bool changed = false;
  char buf[64];
  for (int dir = 0; dir < 2; ++dir) {
    auto& v = dir == 0 ? tx_names_ : rx_names_;
    for (uint32_t i = 0; i < v.size(); ++i) {
      if (!vg_dante_channel_name(dir == 0, i, buf, sizeof buf)) continue;
      if (v[i] != buf) {
        v[i] = buf;
        changed = true;
      }
    }
  }
  if (changed) publish_names_locked();
}

// Names for the drivers (ASIO channel names, Core Audio element names).
void Engine::publish_names_locked() {
  if (!hdr_) return;
  for (int dir = 0; dir < 2; ++dir) {
    const auto& v = dir == 0 ? tx_names_ : rx_names_;
    auto& dst = dir == 0 ? hdr_->tx_names : hdr_->rx_names;
    for (uint32_t i = 0; i < kMaxChannels; ++i) {
      std::memset(dst[i], 0, kChannelNameBytes);
      if (i < v.size()) std::strncpy(dst[i], v[i].c_str(), kChannelNameBytes - 1);
    }
  }
  hdr_->names_seq.fetch_add(1, std::memory_order_release);
}

// Once a second from the daemon's main loop: never on the tick thread, which
// must not log (a slow log file or journal would stall the audio) or lock.
void Engine::housekeeping() {
  if (!running_ || !hdr_) return;
  reclaim_clients(mono_ns());
  report_clock_master();
  const std::string sched = take_scheduling_warnings();
  if (!sched.empty()) VIRGIL_LOG_WARN("scheduling: %s; expect late wake-ups under load", sched.c_str());
}

EngineCounters Engine::counters() {
  EngineCounters c;
  if (!hdr_) return c;
  c.state = hdr_->state.load(std::memory_order_relaxed);
  c.grandmaster = clock_ ? clock_->grandmaster() : std::string();
  c.late_ticks = hdr_->late_ticks.load(std::memory_order_relaxed);
  c.overdue_ticks = overdue_ticks_.load(std::memory_order_relaxed);
  c.overdue_episodes = overdue_episodes_.load(std::memory_order_relaxed);
  c.stalls = stalls_.load(std::memory_order_relaxed);
  c.max_late_ns = max_late_ns_.exchange(0, std::memory_order_relaxed);
  c.max_work_ns = max_work_ns_.exchange(0, std::memory_order_relaxed);
  c.work_ns_total = work_ns_total_.load(std::memory_order_relaxed);
  c.work_ticks = work_ticks_.load(std::memory_order_relaxed);
  c.rx_lost_late_samples = rx_lost_late_.load(std::memory_order_relaxed);
  c.resyncs = resyncs_.load(std::memory_order_relaxed);
  c.max_offset_ns = max_offset_ns_.exchange(0, std::memory_order_relaxed);
  if (dante_) {
    VgDanteRxStats rs{};
    vg_dante_rx_stats(&rs);
    c.rx_packets = rs.packets;
    c.rx_late_packets = rs.late_packets;
    c.rx_gaps = rs.gaps;
    c.rx_missing_samples = rs.missing_samples;
    c.rx_max_age_samples = rs.max_age_samples;
    VgDanteTxStats ts{};
    vg_dante_tx_stats(&ts);
    c.tx_late_wakeups = ts.late_wakeups;
    c.tx_dropped_samples = ts.dropped_samples;
    c.tx_max_lag_samples = ts.max_lag_samples;
    c.tx_clock_jumps = ts.clock_jumps;
    c.tx_max_wakeup_lag_samples = ts.max_wakeup_lag_samples;
    c.tx_lag_over[0] = ts.lag_over_0_5ms;
    c.tx_lag_over[1] = ts.lag_over_1ms;
    c.tx_lag_over[2] = ts.lag_over_2ms;
    c.tx_lag_over[3] = ts.lag_over_4ms;
    c.tx_running_wakeups = ts.running_wakeups;
  }
  for (uint32_t i = 0; i < kMaxTxClients; ++i) {
    const ClientSlot& s = hdr_->clients[i];
    const uint32_t pid = s.pid.load(std::memory_order_acquire);
    if (!pid) continue;
    EngineCounters::App a;
    a.slot = i;
    a.pid = pid;
    a.name = slot_name(s);
    a.active = s.active.load(std::memory_order_relaxed) != 0;
    a.underrun_ticks = underrun_ticks_[i].load(std::memory_order_relaxed);
    a.late_frames = s.late_frames.load(std::memory_order_relaxed);
    c.apps.push_back(a);
  }
  return c;
}

std::string Engine::status_line() const {
  if (!hdr_) return "stopped";
  static const char* states[] = {"stopped", "free-run", "ptp-locked", "ptp-master"};
  const uint32_t st = hdr_->state.load();
  uint32_t clients = 0;
  for (const auto& c : hdr_->clients)
    if (c.pid.load() && c.active.load()) ++clients;
  char buf[200];
  std::snprintf(buf, sizeof buf, "clock %s offset %+.1f us | late ticks %" PRIu64
                " | clock steps %" PRIu64 " | apps playing %u",
                st < 4 ? states[st] : "?", double(hdr_->ptp_offset_ns.load()) / 1000.0,
                hdr_->late_ticks.load(), hdr_->clock_steps.load(), clients);
  return buf;
}

}  // namespace virgil
