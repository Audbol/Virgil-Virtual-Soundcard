#include "virgil/ptp.h"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <random>

#include "virgil/log.h"
#include "virgil/platform.h"

#if defined(__linux__)
#include <sys/timex.h>
#endif

namespace virgil {

FreeRunClock::FreeRunClock() {
  m_.base_local = mono_ns();
  m_.base_ptp = realtime_ns() + kTaiUtcOffsetNs;
  m_.ratio = 1.0;
}

namespace ptp1 {

static uint16_t rd16(const uint8_t* p) { return uint16_t(p[0] << 8 | p[1]); }
static void wr16(uint8_t* p, uint16_t v) {
  p[0] = uint8_t(v >> 8);
  p[1] = uint8_t(v);
}
static uint32_t rd32(const uint8_t* p) {
  return uint32_t(p[0]) << 24 | uint32_t(p[1]) << 16 | uint32_t(p[2]) << 8 | p[3];
}
static void wr32(uint8_t* p, uint32_t v) {
  wr16(p, uint16_t(v >> 16));
  wr16(p + 2, uint16_t(v));
}

bool parse_header(const uint8_t* p, size_t len, Header* h) {
  if (len < kHeaderBytes) return false;
  if (rd16(p) != 1) return false;  // versionPTP 1 (v2 packets start with 0x?2)
  std::memcpy(h->subdomain, p + 4, 16);
  h->message_type = p[20];
  std::memcpy(h->source.uuid.data(), p + 22, 6);
  h->source.port = rd16(p + 28);
  h->sequence = rd16(p + 30);
  h->control = p[32];
  h->flags = p[35];
  return true;
}

void write_header(uint8_t* p, const Header& h) {
  std::memset(p, 0, kHeaderBytes);
  wr16(p, 1);      // versionPTP
  wr16(p + 2, 1);  // versionNetwork
  std::memcpy(p + 4, h.subdomain, 16);
  p[20] = h.message_type;
  p[21] = 1;  // sourceCommunicationTechnology: Ethernet
  std::memcpy(p + 22, h.source.uuid.data(), 6);
  wr16(p + 28, h.source.port);
  wr16(p + 30, h.sequence);
  p[32] = h.control;
  p[35] = h.flags;
}

Timestamp read_timestamp(const uint8_t* p) { return {rd32(p), rd32(p + 4)}; }
void write_timestamp(uint8_t* p, const Timestamp& t) {
  wr32(p, t.seconds);
  wr32(p + 4, t.nanoseconds);
}

bool parse_sync(const uint8_t* p, size_t len, Timestamp* origin, ClockProps* c) {
  if (len < kSyncBytes) return false;
  *origin = read_timestamp(p + 40);
  const uint8_t* g = p + 52;  // grandmaster properties
  std::memcpy(c->gm_uuid.data(), g + 2, 6);
  c->gm_port = rd16(g + 8);
  c->gm_sequence = rd16(g + 10);
  c->stratum = g[15];
  std::memcpy(c->identifier, g + 16, 4);
  c->variance = int16_t(rd16(g + 22));
  c->preferred = g[25] != 0;
  c->boundary_clock = g[27] != 0;
  c->sync_interval = int8_t(p[83]);
  return true;
}

size_t write_sync(uint8_t* p, const Header& h, const Timestamp& origin, const ClockProps& c,
                  const PortId& parent) {
  write_header(p, h);
  std::memset(p + kHeaderBytes, 0, kSyncBytes - kHeaderBytes);
  write_timestamp(p + 40, origin);
  uint8_t* g = p + 52;
  g[1] = 1;  // communication technology
  std::memcpy(g + 2, c.gm_uuid.data(), 6);
  wr16(g + 8, c.gm_port);
  wr16(g + 10, c.gm_sequence);
  g[15] = c.stratum;
  std::memcpy(g + 16, c.identifier, 4);
  wr16(g + 22, uint16_t(c.variance));
  g[25] = c.preferred;
  g[27] = c.boundary_clock;
  p[83] = uint8_t(c.sync_interval);
  wr16(p + 86, uint16_t(c.variance));  // localClockVariance
  p[95] = c.stratum;                   // localClockStratum
  std::memcpy(p + 96, c.identifier, 4);
  p[101] = 1;  // parentCommunicationTechnology
  std::memcpy(p + 102, parent.uuid.data(), 6);
  wr16(p + 110, parent.port);
  return kSyncBytes;
}

bool parse_follow_up(const uint8_t* p, size_t len, uint16_t* seq, Timestamp* t) {
  if (len < kFollowUpBytes) return false;
  *seq = rd16(p + 42);
  *t = read_timestamp(p + 44);
  return true;
}

size_t write_follow_up(uint8_t* p, const Header& h, uint16_t seq, const Timestamp& t) {
  write_header(p, h);
  std::memset(p + kHeaderBytes, 0, kFollowUpBytes - kHeaderBytes);
  wr16(p + 42, seq);
  write_timestamp(p + 44, t);
  return kFollowUpBytes;
}

bool parse_delay_resp(const uint8_t* p, size_t len, Timestamp* receipt, PortId* req,
                      uint16_t* req_seq) {
  if (len < kDelayRespBytes) return false;
  *receipt = read_timestamp(p + 40);
  std::memcpy(req->uuid.data(), p + 50, 6);
  req->port = rd16(p + 56);
  *req_seq = rd16(p + 58);
  return true;
}

size_t write_delay_resp(uint8_t* p, const Header& h, const Timestamp& receipt, const PortId& req,
                        uint16_t req_seq) {
  write_header(p, h);
  std::memset(p + kHeaderBytes, 0, kDelayRespBytes - kHeaderBytes);
  write_timestamp(p + 40, receipt);
  p[49] = 1;
  std::memcpy(p + 50, req.uuid.data(), 6);
  wr16(p + 56, req.port);
  wr16(p + 58, req_seq);
  return kDelayRespBytes;
}

int compare_masters(const ClockProps& a, const PortId& ap, const ClockProps& b, const PortId& bp) {
  if (a.preferred != b.preferred) return a.preferred ? -1 : 1;
  if (a.stratum != b.stratum) return a.stratum < b.stratum ? -1 : 1;
  if (a.variance != b.variance) return a.variance < b.variance ? -1 : 1;
  if (ap.uuid != bp.uuid) return ap.uuid < bp.uuid ? -1 : 1;
  if (ap.port != bp.port) return ap.port < bp.port ? -1 : 1;
  return 0;
}

std::string format_uuid(const Uuid& u) {
  char b[24];
  std::snprintf(b, sizeof b, "%02x:%02x:%02x:%02x:%02x:%02x", u[0], u[1], u[2], u[3], u[4], u[5]);
  return b;
}

}  // namespace ptp1

// ---- Servo ----------------------------------------------------------------

void PiServo::set_wifi(bool wifi) {
  const PiServo d;
  step_threshold_ns = wifi ? 10000000 : d.step_threshold_ns;
  confirm_windows = wifi ? 8 : d.confirm_windows;
  lock_error_ns = wifi ? 2000000 : d.lock_error_ns;
  // Milliseconds of noise per window: the frequency estimate moves more
  // while settled, and the seed needs a longer baseline (2 ms over 8 s
  // would be 250 ppm off). The gains stay: with 16-Sync windows they keep
  // the error within about 0.5 ms in simulation, where gentler gains let
  // the bursts pull it several ms off.
  lock_drift_ppb = wifi ? 3000 : d.lock_drift_ppb;
  seed_after_ns = wifi ? 30000000000LL : d.seed_after_ns;
}

// While samples are being rejected, keep the phase and run at the estimated
// frequency only: the proportional term was meant for one interval.
void PiServo::hold(int64_t local, int64_t est) {
  m_.base_local = local;
  m_.base_ptp = est;
  m_.ratio = 1.0 + drift_ppb_ * 1e-9;
}

PiServo::Result PiServo::sample(int64_t local, int64_t master, int64_t delay) {
  if (!init_) {
    m_ = ClockModel{local, master, m_.ratio > 0 ? m_.ratio : 1.0};
    init_ = true;
    count_ = 0;
    last_local_ = first_local_ = local;
    first_master_ = master;
    first_delay_ = delay;
    return kInit;
  }
  const int64_t est = m_.ptp_at(local);
  const int64_t err = est - master;
  last_err_ = err;
  if (first_local_ == 0 && std::llabs(err) <= step_threshold_ns) {
    // First sample after reset_to: start the frequency measurement here.
    last_local_ = first_local_ = local;
    first_master_ = master;
    first_delay_ = delay;
    return kTracking;
  }
  const double dt = double(local - last_local_) * 1e-9;
  if (dt <= 0 && first_local_ != 0) return kOutlier;

  if (std::llabs(err) > step_threshold_ns) {
    // Before tracking (first lock, master change) step at once. Once
    // tracking, a disturbance in the software timestamps or the path delay
    // can look like a jump for a few seconds; stepping to it and then back
    // costs two dropouts. Step only when several windows agree.
    if (count_ > 0) {
      const bool agrees = nbig_ > 0 && ((err > 0) == (big_errs_[0] > 0)) &&
                          std::llabs(err - big_errs_[0]) < std::max<int64_t>(200000, std::llabs(big_errs_[0]) / 4);
      if (!agrees) nbig_ = 0;
      big_errs_[nbig_ % 8] = err;
      if (++nbig_ < confirm_windows) {
        hold(local, est);
        return kOutlier;
      }
      int64_t sorted[8];
      const int k = std::min(nbig_, 8);
      std::copy(big_errs_, big_errs_ + k, sorted);
      std::nth_element(sorted, sorted + k / 2, sorted + k);
      last_err_ = sorted[k / 2];
      m_.base_local = local;
      m_.base_ptp = est - sorted[k / 2];
    } else {
      m_.base_local = local;
      m_.base_ptp = master;
    }
    nbig_ = 0;
    // Keep the frequency estimate and stay in tracking mode, so the next
    // windows are judged with the same care. A confirmed step while tracking
    // realigns to the same master: it stays locked (otherwise the state read
    // 'free-run' for 16 s and diagnostics reported a lost leader). Only an
    // initial step starts over.
    const bool tracking = count_ > 0;
    count_ = tracking ? 1 : 0;
    if (!tracking) {
      good_ = 0;
      locked_ = false;
      rms_ = 0;
      age_ = 0;  // a fresh start: fast gains again
      aerr_ = 0;
      calm_since_ = 0;
      hist_n_ = 0;
    }
    rejects_ = 0;
    m_.ratio = 1.0 + drift_ppb_ * 1e-9;
    last_local_ = local;
    if (count_ == 0) {
      first_local_ = local;
      first_master_ = master;
      first_delay_ = delay;
    }
    return kStep;
  }
  nbig_ = 0;
  // Software timestamps occasionally catch a scheduling hiccup; once tracking,
  // ignore samples far outside the recent error envelope. A run of them is a
  // real change (or a too-tight envelope): accept it then, so the gate can
  // never shut for good.
  if (locked_ && std::fabs(double(err)) > 6.0 * rms_ + 20000.0) {
    if (++rejects_ < 4) {
      hold(local, est);
      return kOutlier;
    }
    rms_ = std::min(std::fabs(double(err)), 200000.0);
  }
  rejects_ = 0;

  big_ = 0;
  last_local_ = local;
  ++count_;
  ++age_;
  // Gain schedule: the fast gains pull in the initial phase and frequency
  // error within a few tens of seconds; the slow ones then average the
  // timestamp noise. Geometric blend so neither end jumps.
  double KP = kp, KI = ki;
  if (age_ < 3 * fast_updates) {
    const double x = std::clamp(double(age_ - fast_updates) / double(2 * fast_updates), 0.0, 1.0);
    KP = std::exp(std::log(kp_fast) * (1 - x) + std::log(kp) * x);
    KI = std::exp(std::log(ki_fast) * (1 - x) + std::log(ki) * x);
  }
  if (seeded_ && !reseeded_ && local - first_local_ > 4 * seed_after_ns) {
    // Once more over a 4x longer baseline: on a noisy machine (Windows user
    // space, busy Pi) the 8 s seed can be several ppm off, and the integral
    // term then needed a minute to work it out. Only replace the running
    // estimate when the two disagree clearly.
    reseeded_ = true;
    const double raw = double((master - delay) - (first_master_ - first_delay_)) /
                       double(local - first_local_);
    if (std::fabs((raw - 1.0) * 1e9 - drift_ppb_) > 1000.0) drift_ppb_ = (raw - 1.0) * 1e9;
    else drift_ppb_ -= KI * double(err) / dt;
  } else if (!seeded_ && count_ >= 4 && local - first_local_ > seed_after_ns) {
    // Seed the integrator with the raw frequency offset so the first lock
    // does not have to wait for the slow integral term (only once: after
    // that the running estimate is better). By elapsed time, not a window
    // count: confirmed steps restart the count, and with a large frequency
    // offset (VM clocks, 100+ ppm) the count never reached the seeding point
    // and the servo stepped again and again. The raw measurement stays valid
    // across phase steps (both ends are untouched master and local time).
    // Without the path-delay term: during the first samples the delay
    // estimate is still unfiltered and its change over these 8 s biased the
    // seed by up to several ppm.
    const double raw = double((master - delay) - (first_master_ - first_delay_)) /
                       double(local - first_local_);
    drift_ppb_ = (raw - 1.0) * 1e9;
    seeded_ = true;
  } else {
    drift_ppb_ -= KI * double(err) / dt;
  }
  drift_ppb_ = std::clamp(drift_ppb_, -1e6, 1e6);
  const double adj =
      std::clamp(drift_ppb_ - KP * double(err) / dt, -1e6, 1e6);

  m_.base_local = local;
  m_.base_ptp = est;  // keep phase continuous; frequency does the steering
  m_.ratio = 1.0 + adj * 1e-9;

  rms_ = rms_ == 0 ? std::fabs(double(err)) : 0.95 * rms_ + 0.05 * std::fabs(double(err));
  update_lock(local, err, dt);
  return kTracking;
}

// Locked once the smoothed error is small and the frequency has settled,
// both for lock_hold_s seconds (by time, not by window count). Software
// timestamps on a busy or small computer (Raspberry Pi, Windows) scatter
// single measurements by a few hundred us while the clock itself is within
// tens of us, so the decision uses the smoothed |error|, not raw samples;
// and before the frequency has settled the phase error is still growing
// even when the last samples were small.
void PiServo::update_lock(int64_t local, int64_t err, double dt) {
  const double a = std::clamp(dt / 5.0, 0.02, 1.0);  // ~5 s time constant
  const double e = std::fabs(double(err));
  aerr_ = aerr_ == 0 ? e : (1 - a) * aerr_ + a * e;
  if (hist_n_ == 0 || local - hist_local_[(hist_n_ - 1) % 8] >= 1000000000LL) {
    hist_local_[hist_n_ % 8] = local;
    hist_drift_[hist_n_ % 8] = drift_ppb_;
    ++hist_n_;
  }
  // Frequency change over the last >= 4 s of history.
  bool settled = false;
  if (seeded_ && hist_n_ >= 5) {
    const int i = (hist_n_ - 5) % 8;
    settled = std::fabs(drift_ppb_ - hist_drift_[i]) < lock_drift_ppb;
  }
  if (settled && aerr_ < lock_error_ns) {
    if (calm_since_ == 0) calm_since_ = local;
    if (double(local - calm_since_) * 1e-9 >= lock_hold_s) locked_ = true;
  } else {
    calm_since_ = 0;
  }
}

// ---- PtpClock (PTPv1) -------------------------------------------------------

bool PtpClock::start(const Options& o) {
  stop();
  opt_ = o;
  if (o.wifi) opt_.sync_window = std::max(opt_.sync_window, 16);
  servo_.set_wifi(o.wifi);
  master_timeout_ns_ = o.wifi ? 10000000000LL : 4000000000LL;
  start_error_.clear();
  if (!event_.open(ptp1::kEventPort) || !general_.open(ptp1::kGeneralPort)) {
    const bool denied = event_.last_open_denied() || general_.last_open_denied();
    start_error_ = denied ? "permission" : "in-use";
    VIRGIL_LOG_ERROR("ptp: cannot bind UDP 319/320 (%s)",
                     denied ? "not allowed: needs root, or CAP_NET_BIND_SERVICE on Linux"
                            : "another PTP program uses them");
    event_.close();
    general_.close();
    return false;
  }
  for (UdpSocket* s : {&event_, &general_}) {
    s->join_multicast(ptp1::kDefaultGroup, o.interface_addr);
    s->set_multicast_interface(o.interface_addr);
    s->set_multicast_ttl(1);
    s->set_multicast_loop(true);  // several instances may share a host
    s->set_dscp(kDscpPtp);
  }
  const bool rx_ts = event_.enable_rx_timestamps();
  general_.enable_rx_timestamps();
  const bool tx_ts = event_.enable_tx_timestamps();
  tx_kernel_tries_ = tx_ts ? 8 : 0;
  tx_span_min_ = 0;
  tx_wide_run_ = 0;
  tx_kernel_ = tx_bracket_ = tx_discarded_ = 0;
  VIRGIL_LOG_INFO("ptp: receive timestamps %s, send timestamps %s",
                  rx_ts ? "from the kernel" : "in user space",
                  tx_ts ? "from the kernel where the driver provides them" : "bracketed in user space");

  // 6-byte UUID: the interface's MAC address, as Dante devices use. Dante
  // Controller matches the clock leader's identity to a device by it, so a
  // made-up one left Virgil-as-leader unsynchronised and not routable.
  // Random (locally administered) only if the MAC is unknown.
  bool have_mac = false;
  for (const auto& i : list_interfaces()) {
    if (i.addr != o.interface_addr) continue;
    for (uint8_t b : i.mac) have_mac |= b != 0;
    if (have_mac) std::memcpy(self_.uuid.data(), i.mac, 6);
    break;
  }
  if (!have_mac) {
    std::random_device rd;
    std::mt19937_64 rng((uint64_t(rd()) << 32) ^ rd() ^ uint64_t(mono_ns()) ^ o.interface_addr);
    const uint64_t r = rng();
    for (int i = 0; i < 6; ++i) self_.uuid[i] = uint8_t(r >> (i * 8));
    self_.uuid[0] = uint8_t((self_.uuid[0] & 0xFC) | 0x02);
  }
  self_.port = 1;
  {
    std::random_device rd;
    jitter_state_ = (((uint64_t(rd()) << 32) | rd()) ^ uint64_t(mono_ns())) | 1;
  }
  proto_ = ptp1::Header{};
  std::memset(proto_.subdomain, 0, sizeof proto_.subdomain);
  std::memcpy(proto_.subdomain, o.subdomain.data(), std::min<size_t>(15, o.subdomain.size()));
  proto_.source = self_;

  ClockModel initial;
  initial.base_local = mono_ns();
  initial.base_ptp = realtime_ns() + kTaiUtcOffsetNs;
  // Tests: start from a Dante-like time base (seconds since power-on) so a
  // follower has to step its clock by decades, as with real Dante masters.
  if (const char* e = std::getenv("VIRGIL_TEST_PTP_EPOCH_S"); e && *e)
    initial.base_ptp = std::atoll(e) * 1000000000LL;
  servo_.reset_to(initial);
  publish(initial);
  state_ = kStateFreeRun;
  start_ns_ = mono_ns();
  master_seen_ns_ = start_ns_;
  sender_count_ = 0;
  senders_seen_ = 0;
  master_ever_ = false;
  no_master_since_ns_ = start_ns_;
  running_ = true;
  thread_ = std::thread([this] { run(); });
  VIRGIL_LOG_INFO("ptp: PTPv1 on %s subdomain %s, clock id %s%s%s",
               ipv4_to_string(o.interface_addr).c_str(), o.subdomain.c_str(),
               ptp1::format_uuid(self_.uuid).c_str(),
               o.master_capable ? " (may act as master)" : "", o.wifi ? ", Wi-Fi clock filter" : "");
  return true;
}

void PtpClock::stop() {
  running_ = false;
  if (thread_.joinable()) thread_.join();
  event_.close();
  general_.close();
}

std::string PtpClock::grandmaster() const {
  std::lock_guard<std::mutex> l(gm_mutex_);
  return gm_string_;
}

void PtpClock::publish(const ClockModel& m) {
  cell_.store(m);
  if (listener_) listener_(m, listener_ctx_);
}

void PtpClock::run() {
  // Receive timestamps are taken in software: wake promptly.
  set_realtime_priority(75, 1000000);
  uint8_t buf[1500];
  while (running_) {
    const int ready = UdpSocket::wait_readable(event_, &general_, 20);
    if (ready & 1) {
      Endpoint from;
      int64_t rx = 0;
      const int n = event_.recv_from(buf, sizeof buf, &from, &rx);
      if (n > 0) note_sender(from, buf, size_t(n), true);
      if (n > 0) handle_event(buf, size_t(n), rx);
    }
    if (ready & 2) {
      Endpoint from;
      const int n = general_.recv_from(buf, sizeof buf, &from);
      if (n > 0) note_sender(from, buf, size_t(n), false);
      if (n > 0) handle_general(buf, size_t(n));
    }
    const int64_t now = mono_ns();

    if (have_master_ && !is_master_ && now - master_seen_ns_ > master_timeout_ns_) {
      VIRGIL_LOG_WARN("ptp: lost master %s, holding over", ptp1::format_uuid(master_.uuid).c_str());
      have_master_ = false;
      state_ = kStateFreeRun;
      master_seen_ns_ = now;
      no_master_since_ns_ = now;
      std::lock_guard<std::mutex> l(gm_mutex_);
      gm_string_.clear();
    }
    if (!have_master_ && !is_master_ && !opt_.master_capable && !warned_no_master_ &&
        gm_string_.empty() && master_seen_ns_ == start_ns_ &&
        now - start_ns_ > 15000000000LL) {
      warned_no_master_ = true;
      VIRGIL_LOG_WARN("ptp: no Dante clock master heard after 15 s (%d PTP sender(s) seen); "
                      "running on the local clock. Check that the Dante network is on this "
                      "interface and the firewall allows UDP 319/320",
                      sender_count_);
    }
    if (!have_master_ && !is_master_ && opt_.master_capable && now - master_seen_ns_ > master_timeout_ns_) {
      VIRGIL_LOG_INFO("ptp: no master found, acting as PTPv1 master (stratum %u)", opt_.stratum);
      is_master_ = true;
      state_ = kStatePtpMaster;
      no_master_since_ns_ = 0;
      next_sync_ns_ = now;
      std::lock_guard<std::mutex> l(gm_mutex_);
      gm_string_ = ptp1::format_uuid(self_.uuid);
    }
    if (is_master_) {
      master_duties(now);
    } else if (have_master_ && have_pair_ && now >= next_delay_req_ns_) {
      send_delay_req();
      // xorshift: per-instance jitter (std::rand was never seeded, so every
      // instance used the same sequence).
      jitter_state_ ^= jitter_state_ << 13;
      jitter_state_ ^= jitter_state_ >> 7;
      jitter_state_ ^= jitter_state_ << 17;
      next_delay_req_ns_ = now + 750000000LL + int64_t(jitter_state_ % 500) * 1000000LL;
    }
  }
}

void PtpClock::note_sender(const Endpoint& from, const uint8_t* p, size_t n, bool event_port) {
  if (from.addr == opt_.interface_addr) return;  // our own multicast, looped back
  for (int i = 0; i < sender_count_; ++i)
    if (senders_[i] == from.addr) return;
  if (sender_count_ >= int(sizeof senders_ / sizeof senders_[0])) return;
  senders_[sender_count_++] = from.addr;
  senders_seen_ = sender_count_;
  const std::string ip = ipv4_to_string(from.addr);
  if (n >= 2 && (p[1] & 0x0f) == 2) {  // PTPv2: versionPTP is the low nibble of byte 1
    VIRGIL_LOG_WARN("ptp: %s sends PTPv2 (ignored; Dante clocking uses PTPv1)", ip.c_str());
    return;
  }
  ptp1::Header h;
  if (!ptp1::parse_header(p, n, &h)) {
    VIRGIL_LOG_INFO("ptp: %s sent an unrecognised %u-byte packet on port %d", ip.c_str(), unsigned(n),
                    event_port ? 319 : 320);
    return;
  }
  char sub[17] = {};
  std::memcpy(sub, h.subdomain, 16);
  VIRGIL_LOG_INFO("ptp: hearing %s (clock %s, subdomain %s, message %u, %u bytes)", ip.c_str(),
                  ptp1::format_uuid(h.source.uuid).c_str(), sub, unsigned(h.control), unsigned(n));
}

static bool same_subdomain(const ptp1::Header& h, const ptp1::Header& mine) {
  return std::strncmp(h.subdomain, mine.subdomain, 16) == 0;
}

void PtpClock::consider_master(const ptp1::PortId& src, const ptp1::ClockProps& props,
                               int64_t now) {
  if (is_master_) {
    ptp1::ClockProps mine;
    mine.gm_uuid = self_.uuid;
    mine.stratum = opt_.stratum;
    if (ptp1::compare_masters(props, src, mine, self_) >= 0) return;
    VIRGIL_LOG_INFO("ptp: better master %s appeared, leaving master role",
                 ptp1::format_uuid(src.uuid).c_str());
    is_master_ = false;
    no_master_since_ns_ = 0;  // following the better master from here on
    state_ = kStateFreeRun;  // until locked to the new master
    servo_.reset_to(cell_.load());
  }
  const bool same = have_master_ && src == master_;
  if (!same && have_master_ && now - master_seen_ns_ < master_timeout_ns_ &&
      ptp1::compare_masters(props, src, master_props_, master_) >= 0)
    return;  // keep the current, better master
  if (!same) {
    VIRGIL_LOG_INFO("ptp: following master %s (stratum %u%s)", ptp1::format_uuid(src.uuid).c_str(),
                 props.stratum, props.preferred ? ", preferred" : "");
    master_ = src;
    sync_pending_ = false;
    delay_pending_ = false;
    have_pair_ = false;
    // The last window's Sync was measured against the previous master (or
    // timeline): using it for the first delay of the new one rejected every
    // delay measurement, so the clock never locked again.
    have_best_ms_ = false;
    delay_count_ = 0;
    window_count_ = 0;
    mean_path_delay_ = 0;
    next_delay_req_ns_ = now;
    servo_.allow_step();  // a new timeline steps at once
  }
  have_master_ = true;
  master_ever_ = true;
  no_master_since_ns_ = 0;
  master_props_ = props;
  master_seen_ns_ = now;
  std::lock_guard<std::mutex> l(gm_mutex_);
  gm_string_ = ptp1::format_uuid(props.gm_uuid);
}

void PtpClock::handle_event(const uint8_t* p, size_t n, int64_t rx_ns) {
  ptp1::Header h;
  if (!ptp1::parse_header(p, n, &h) || !same_subdomain(h, proto_) || h.source == self_) return;

  if (h.control == ptp1::kSync) {
    ptp1::Timestamp origin;
    ptp1::ClockProps props;
    if (!ptp1::parse_sync(p, n, &origin, &props)) return;
    consider_master(h.source, props, mono_ns());
    if (is_master_ || !have_master_ || h.source != master_) return;
    if (h.flags & ptp1::kFlagAssist) {
      // The same Sync can arrive twice (two interfaces on one LAN); keep the
      // first, earliest copy.
      if (sync_pending_ && h.sequence == sync_seq_) return;
      sync_seq_ = h.sequence;
      sync_rx_ns_ = rx_ns;
      sync_pending_ = true;
    } else {
      process_sync_pair(origin.ns(), rx_ns);
    }
  } else if (h.control == ptp1::kDelayReq && is_master_) {
    uint8_t out[ptp1::kDelayRespBytes];
    ptp1::Header r = proto_;
    r.message_type = ptp1::kGeneralMessage;
    r.control = ptp1::kDelayResp;
    r.sequence = h.sequence;
    const size_t len = ptp1::write_delay_resp(
        out, r, ptp1::Timestamp::from_ns(cell_.load().ptp_at(rx_ns)), h.source, h.sequence);
    general_.send_to(out, len, {ptp1::kDefaultGroup, ptp1::kGeneralPort});
  }
}

void PtpClock::handle_general(const uint8_t* p, size_t n) {
  ptp1::Header h;
  if (!ptp1::parse_header(p, n, &h) || !same_subdomain(h, proto_) || h.source == self_) return;
  if (is_master_ || !have_master_ || h.source != master_) return;

  if (h.control == ptp1::kFollowUp) {
    uint16_t seq;
    ptp1::Timestamp t;
    if (!ptp1::parse_follow_up(p, n, &seq, &t)) return;
    if (sync_pending_ && seq == sync_seq_) {
      sync_pending_ = false;
      process_sync_pair(t.ns(), sync_rx_ns_);
    }
  } else if (h.control == ptp1::kDelayResp) {
    ptp1::Timestamp receipt;
    ptp1::PortId req;
    uint16_t req_seq;
    if (!ptp1::parse_delay_resp(p, n, &receipt, &req, &req_seq)) return;
    if (req != self_ || req_seq != delay_seq_ || !delay_pending_) return;
    delay_pending_ = false;
    const int64_t t4 = receipt.ns();
    // Master-to-us leg from the least-delayed Sync of the last window (a late
    // software receive timestamp only ever adds delay).
    int64_t ms = have_best_ms_ ? last_best_ms_ : last_t2_ - last_t1_;
    // The master-local offset moves at the relative frequency between that
    // Sync (t2) and our Delay_Req (t3): remove it, or the path delay is
    // biased by drift * (t3 - t2) / 2.
    const int64_t ms_t2 = have_best_ms_ ? last_best_t2_ : last_t2_;
    ms -= int64_t(double(delay_tx_ns_ - ms_t2) * (servo_.model().ratio - 1.0));
    int64_t d = (ms + (t4 - delay_tx_ns_)) / 2;
    // The send time comes from a software stamp around sendto() (or the
    // kernel's), so on fast links the estimate can dip slightly below zero:
    // clamp, don't discard.
    if (d < -1000000 || d > 10000000) return;  // not a LAN path
    if (d < 0) d = 0;
    delays_[delay_count_ % 9] = d;
    ++delay_count_;
    const int k = std::min(delay_count_, 9);
    int64_t sorted[9] = {};
    std::copy(delays_, delays_ + k, sorted);
    std::sort(sorted, sorted + k);
    // Delays only grow from scheduling noise: take the lower quartile, not
    // the median, and once settled move at most 5 us per update so a burst
    // of late timestamps cannot shift the clock by its size.
    const int64_t target = sorted[k / 4];
    if (delay_count_ <= 9) {
      mean_path_delay_ = target;
    } else {
      mean_path_delay_ += std::clamp<int64_t>(target - mean_path_delay_, -5000, 5000);
    }
  }
}

void PtpClock::process_sync_pair(int64_t t1, int64_t t2) {
  last_t1_ = t1;
  last_t2_ = t2;
  have_pair_ = true;
  // Need a few path delays before steering: the first ones are unfiltered
  // (the lower quartile of one or two samples is just the latest sample).
  if (delay_count_ < 4) return;
  // Least delayed by the model's estimate of the master time at arrival; raw
  // t2 - t1 trends with the frequency offset across the window.
  const ClockModel mm = servo_.model();
  if (window_count_ == 0 || mm.ptp_at(t2) - t1 < mm.ptp_at(best_t2_) - best_t1_) {
    best_t1_ = t1;
    best_t2_ = t2;
  }
  if (++window_count_ < std::max(1, opt_.sync_window)) return;
  window_count_ = 0;
  t1 = best_t1_;
  t2 = best_t2_;
  last_best_ms_ = t2 - t1;
  last_best_t2_ = t2;
  have_best_ms_ = true;
  const auto r = servo_.sample(t2, t1 + mean_path_delay_, mean_path_delay_);
  if (r == PiServo::kOutlier) {
    publish(servo_.model());  // held at the estimated frequency
    return;
  }
  if (r == PiServo::kStep)
    VIRGIL_LOG_WARN("ptp: stepped clock by %.3f ms", double(servo_.last_error_ns()) / 1e6);
  publish(servo_.model());
  VIRGIL_LOG_DEBUG("ptp: offset %lld ns, delay %lld ns, ratio %.9f", (long long)servo_.last_error_ns(),
                   (long long)mean_path_delay_, servo_.model().ratio);
  if (t2 >= next_diag_ns_) {
    next_diag_ns_ = t2 + 60000000000LL;
    // Once a minute: where send stamps came from, and (Linux) the kernel's
    // NTP frequency correction, which slews CLOCK_MONOTONIC too: a servo
    // drift that wanders with it points at NTP rather than the oscillator.
    char ntp[96] = "";
#if defined(__linux__)
    timex tx{};
    tx.modes = 0;  // read only
    if (adjtimex(&tx) >= 0)
      std::snprintf(ntp, sizeof ntp, ", kernel NTP frequency %.3f ppm (status 0x%x)",
                    double(tx.freq) / 65536.0, unsigned(tx.status));
#endif
    VIRGIL_LOG_DEBUG("ptp: servo drift %.3f ppm, smoothed error %.1f us%s; send stamps kernel %llu, "
                     "bracketed %llu, discarded %llu",
                     servo_.drift_ppb() / 1000.0, servo_.filtered_error_ns() / 1000.0, ntp,
                     (unsigned long long)tx_kernel_, (unsigned long long)tx_bracket_,
                     (unsigned long long)tx_discarded_);
  }
  offset_ns_ = servo_.last_error_ns();
  state_ = servo_.locked() ? kStatePtpLocked : kStateFreeRun;
}

void PtpClock::send_delay_req() {
  // Dante sends Delay_Req as a full Sync-sized message echoing the master's
  // grandmaster properties (stratum 255, identifier DFLT, sync interval 0x7f).
  uint8_t out[ptp1::kSyncBytes];
  ptp1::Header h = proto_;
  h.message_type = ptp1::kEventMessage;
  h.control = ptp1::kDelayReq;
  h.sequence = ++delay_seq_;
  ptp1::ClockProps props = master_props_;
  props.stratum = 255;
  std::memcpy(props.identifier, "DFLT", 4);
  props.sync_interval = 0x7f;
  ptp1::write_sync(out, h, ptp1::Timestamp{}, props, master_);
  out[95] = 255;  // local stratum: slave only
  delay_pending_ = false;
  // Bracket the send: a stamp taken only after sendto() is late by however
  // long the call was preempted, which makes the path delay look *shorter*,
  // and the lower-quartile delay filter then preferred exactly those samples.
  const int64_t before = mono_ns();
  const int sent = event_.send_to(out, sizeof out, {ptp1::kDefaultGroup, ptp1::kEventPort});
  const int64_t after = mono_ns();
  if (sent <= 0) return;
  int64_t kernel = 0;
  if (tx_kernel_tries_ > 0) {
    if (event_.read_tx_timestamp(&kernel, 2)) {
      tx_kernel_tries_ = 8;
    } else {
      kernel = 0;
      // A driver without software TX stamps: stop waiting 2 ms per request.
      if (--tx_kernel_tries_ == 0)
        VIRGIL_LOG_INFO("ptp: the network driver gives no send timestamps; using user-space ones");
    }
  }
  accept_delay_tx(before, after, kernel);
}

void PtpClock::accept_delay_tx(int64_t before, int64_t after, int64_t kernel_ns) {
  delay_pending_ = false;
  // A kernel (driver) TX stamp is taken next to the wire. It must fall inside
  // the bracket, allowing for the realtime->monotonic conversion and for a
  // stamp taken on completion just after sendto() returned.
  if (kernel_ns != 0 && kernel_ns >= before - 50000 && kernel_ns <= after + 5000000) {
    delay_tx_ns_ = kernel_ns;
    delay_pending_ = true;
    ++tx_kernel_;
    return;
  }
  const int64_t span = std::max<int64_t>(after - before, 0);
  if (tx_span_min_ <= 0 || span < tx_span_min_) tx_span_min_ = std::max<int64_t>(span, 1);
  // Preempted around sendto(): the departure time is unknown within the
  // bracket, discard. A long run of wide brackets means the minimum was a
  // fluke (or the machine got slower): adopt the current width.
  if (span > tx_span_min_ * 3 / 2 + 15000) {
    if (++tx_wide_run_ < 8) {
      ++tx_discarded_;
      return;
    }
    tx_span_min_ = span;
  }
  tx_wide_run_ = 0;
  // The packet leaves during the call. Of before / midpoint / after, the
  // stamp before it gave the smallest bias in simulation (with preemption
  // modelled on either side of the departure): the late receive stamps on
  // the Sync leg already bias the path delay low, and an early t3 offsets it.
  delay_tx_ns_ = before;
  delay_pending_ = true;
  ++tx_bracket_;
}

void PtpClock::master_duties(int64_t now) {
  if (now < next_sync_ns_) return;
  const ClockModel m = cell_.load();
  ptp1::ClockProps props;
  props.gm_uuid = self_.uuid;
  props.gm_port = self_.port;
  props.gm_sequence = m_sync_seq_;
  props.stratum = opt_.stratum;
  props.sync_interval = -2;  // 250 ms, as Dante masters
  uint8_t out[ptp1::kSyncBytes];
  ptp1::Header h = proto_;
  h.message_type = ptp1::kEventMessage;
  h.control = ptp1::kSync;
  h.sequence = m_sync_seq_;
  h.flags = ptp1::kFlagAssist;  // two-step
  ptp1::write_sync(out, h, ptp1::Timestamp{}, props, self_);
  event_.send_to(out, sizeof out, {ptp1::kDefaultGroup, ptp1::kEventPort});
  const int64_t t1 = m.ptp_at(mono_ns());

  uint8_t fu[ptp1::kFollowUpBytes];
  ptp1::Header fh = proto_;
  fh.message_type = ptp1::kGeneralMessage;
  fh.control = ptp1::kFollowUp;
  fh.sequence = m_sync_seq_;
  ptp1::write_follow_up(fu, fh, m_sync_seq_, ptp1::Timestamp::from_ns(t1));
  general_.send_to(fu, sizeof fu, {ptp1::kDefaultGroup, ptp1::kGeneralPort});
  ++m_sync_seq_;
  next_sync_ns_ = now + 250000000LL;
}

}  // namespace virgil
