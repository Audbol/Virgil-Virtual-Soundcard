// vd_tone: the signal and the listener of the shop check (tools/virgil-check.ps1),
// on Virgil's client interface (include/virgil/client.h). virgil-dante's own
// tool, not part of Virgil.
//
//   vd_tone play SECONDS     transmit channel n: a sine at 250 x n Hz (n over
//                            16 starts again at 250 Hz) peaking at -20 dBFS
//                            (-23 dBFS RMS), and on
//                            every channel a click (0.9) on each media frame
//                            that is a multiple of the sample rate
//   vd_tone listen SECONDS   then, for every receive channel: its level, its
//                            frequency and so which transmit channel of
//                            vd_tone it carries, where the clicks land (frames
//                            after the second: the latency), and gaps (three or
//                            more samples of exact silence inside a tone)
//
// Uses the daemon named by $VIRGIL_SHM_NAME, as Virgil's own tools do.
#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <vector>

#include "virgil/client.h"
#include "virgil/platform.h"

using virgil::Client;

static const double kPi = 3.14159265358979323846;

static double tone_hz(uint32_t channel) { return 250.0 * double(channel % 16 + 1); }

static int play(Client& c, double seconds) {
  if (!c.acquire_tx_slot("vd_tone")) return 1;
  c.set_tx_active(true);
  const uint32_t rate = c.sample_rate(), ch = c.tx_channels();
  const uint64_t lead = rate / 50;  // 20 ms ahead
  double now = 0;
  while (!c.frame_now(&now)) virgil::sleep_until_ns(virgil::mono_ns() + 5000000);
  uint64_t steps = c.clock_steps();
  uint64_t next = c.tx_horizon() + lead;
  int restarts = 0;
  const int64_t end = virgil::mono_ns() + int64_t(seconds * 1e9);
  std::vector<float> buf;
  while (virgil::mono_ns() < end) {
    const uint64_t s = c.clock_steps();
    if (!c.frame_now(&now)) {
      virgil::sleep_until_ns(virgil::mono_ns() + 5000000);
      continue;
    }
    // A clock step (Virgil locking to a Dante leader moves media time by
    // decades) starts a new timeline: write from its present, as drivers do.
    if (s != steps || now + rate < double(next) || double(next) + rate < now) {
      steps = s;
      next = c.tx_horizon() + lead;
      std::fprintf(stderr, "vd_tone: clock step, playing from frame %llu\n", (unsigned long long)next);
      ++restarts;
    }
    const uint64_t until = uint64_t(now) + 2 * lead;
    if (until > next) {
      const uint32_t n = uint32_t(until - next);
      buf.assign(size_t(n) * ch, 0.f);
      for (uint32_t i = 0; i < n; ++i) {
        const uint64_t f = next + i;
        for (uint32_t k = 0; k < ch; ++k) {
          const double phase = std::fmod(tone_hz(k) * double(f % rate) / rate, 1.0);
          buf[size_t(i) * ch + k] = f % rate == 0 ? 0.9f : float(0.1 * std::sin(2 * kPi * phase));
        }
      }
      c.write_tx(next, buf.data(), n, ch);
      next = until;
    }
    c.touch();
    virgil::sleep_until_ns(virgil::mono_ns() + 5000000);
  }
  c.release_tx_slot();
  if (restarts) std::fprintf(stderr, "vd_tone: followed %d clock step(s)\n", restarts);
  return 0;
}

struct Second {
  double rms = 0, hz = 0;
  long click = -1;  // frames after the second, or -1
  int gaps = 0;
};

static Second measure(const std::vector<float>& buf, uint32_t ch, uint32_t k, uint32_t rate, uint64_t pos) {
  Second r;
  double sum = 0, peak = 0;
  int crossings = 0, zeros = 0;
  for (uint32_t i = 0; i < rate; ++i) {
    const float s = buf[size_t(i) * ch + k];
    sum += double(s) * s;
    peak = std::max(peak, double(std::fabs(s)));
    zeros = s == 0.f ? zeros + 1 : 0;
    if (zeros == 3) ++r.gaps;
  }
  r.rms = std::sqrt(sum / rate);
  // Zero crossings with hysteresis: the signal counts as having changed
  // sides only once it passes half its rms the other way, so noise around
  // zero (a quiet tone back through converters) adds none.
  const double h = 0.5 * r.rms;
  int side = 0;
  for (uint32_t i = 0; i < rate && h > 0; ++i) {
    const double s = buf[size_t(i) * ch + k];
    const int now = s > h ? 1 : s < -h ? -1 : side;
    if (side && now != side) ++crossings;
    side = now;
  }
  r.hz = crossings / 2.0;
  // A click stands well above the sine's own peak (rms x sqrt 2).
  if (peak > 2.5 * r.rms * std::sqrt(2.0)) {
    for (uint32_t i = 0; i < rate; ++i) {
      if (std::fabs(buf[size_t(i) * ch + k]) > peak / 2) {
        r.click = long((pos + i) % rate);
        break;
      }
    }
  }
  return r;
}

static int listen(Client& c, double seconds) {
  const uint32_t rate = c.sample_rate(), ch = c.rx_channels();
  double now = 0;
  while (!c.frame_now(&now)) virgil::sleep_until_ns(virgil::mono_ns() + 5000000);
  // Capture is complete up to now - one tick and kept for half a ring.
  const uint64_t behind = 4 * c.period_frames();
  uint64_t pos = uint64_t(now) - behind;
  uint64_t steps = c.clock_steps();
  const int64_t end = virgil::mono_ns() + int64_t(seconds * 1e9);
  std::vector<float> buf(size_t(rate) * ch);
  std::vector<std::vector<Second>> seen(ch);
  while (virgil::mono_ns() < end) {
    // One second in 20 ms pieces: the capture ring is shorter than a second.
    for (uint32_t got = 0; got < rate;) {
      virgil::sleep_until_ns(virgil::mono_ns() + 20000000LL);
      c.touch();
      const uint64_t s = c.clock_steps();
      if (!c.frame_now(&now)) continue;
      const uint64_t ready = uint64_t(now) - behind;
      // A clock step: this second is lost, start one on the new timeline.
      if (s != steps || ready + rate < pos + got || pos + got + 2 * rate < ready) {
        steps = s;
        pos = ready;
        got = 0;
        std::fprintf(stderr, "vd_tone: clock step, listening from frame %llu\n", (unsigned long long)pos);
        continue;
      }
      if (ready <= pos + got) continue;
      const uint32_t n = uint32_t(std::min<uint64_t>(ready - (pos + got), rate - got));
      c.read_rx(pos + got, buf.data() + size_t(got) * ch, n, ch);
      got += n;
    }
    for (uint32_t k = 0; k < ch; ++k) seen[k].push_back(measure(buf, ch, k, rate, pos));
    pos += rate;
  }
  int carrying = 0;
  for (uint32_t k = 0; k < ch; ++k) {
    const auto& v = seen[k];
    if (v.empty()) continue;
    double rms = 0;
    for (const auto& s : v) rms = std::max(rms, s.rms);
    if (rms < 1e-4) {
      std::printf("rx %2u  silent\n", k + 1);
      continue;
    }
    // The source: the tone nearest the frequency most seconds show.
    std::vector<double> hz;
    for (const auto& s : v) hz.push_back(s.hz);
    std::sort(hz.begin(), hz.end());
    const double f = hz[hz.size() / 2];
    const long n = std::lround(f / 250.0);
    const bool ours = n >= 1 && n <= 16 && std::fabs(f - 250.0 * double(n)) < 5;
    int steady = 0, gaps = 0;
    long cmin = -1, cmax = -1;
    for (const auto& s : v) {
      gaps += s.gaps;
      if (std::fabs(s.hz - f) <= 2 && std::fabs(20 * std::log10(s.rms / rms)) < 1) ++steady;
      if (s.click >= 0) {
        cmin = cmin < 0 ? s.click : std::min(cmin, s.click);
        cmax = std::max(cmax, s.click);
      }
    }
    char source[48];
    if (ours) std::snprintf(source, sizeof source, "tx %ld of vd_tone", n);
    else std::snprintf(source, sizeof source, "not vd_tone");
    char click[64] = "no click";
    if (cmin >= 0)
      std::snprintf(click, sizeof click, "click +%ld frames (%.2f ms)%s", cmin, 1000.0 * cmin / rate,
                    cmax != cmin ? " varies" : "");
    std::printf("rx %2u  %6.1f dBFS  %5.0f Hz  %-17s  %-32s  %d/%zu s steady  %d gaps\n", k + 1,
                20 * std::log10(rms), f, source, click, steady, v.size(), gaps);
    if (ours) ++carrying;
  }
  std::fflush(stdout);
  return carrying > 0 ? 0 : 3;
}

int main(int argc, char** argv) {
  if (argc < 3 || (std::strcmp(argv[1], "play") && std::strcmp(argv[1], "listen"))) {
    std::fprintf(stderr, "usage: vd_tone play|listen SECONDS\n");
    return 2;
  }
  Client c;
  if (!c.open() || !c.daemon_alive()) {
    std::fprintf(stderr, "virgild is not running (%s)\n", c.open_error().c_str());
    return 1;
  }
  const double s = std::atof(argv[2]);
  return !std::strcmp(argv[1], "play") ? play(c, s) : listen(c, s);
}
