// virgild - Virgil virtual soundcard daemon.
#include <atomic>
#include <csignal>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <stdexcept>
#include <string>

#include "virgil/client.h"
#include "virgil/engine.h"
#include "virgil/log.h"
#include "virgil/net.h"
#include "virgil/platform.h"
#include "virgil/shm.h"
#include "virgil/shm_layout.h"
#include "control.h"
#include "virgil/dante_bridge.h"

#ifndef VIRGIL_VERSION
#define VIRGIL_VERSION "dev"
#endif

#if defined(_WIN32)
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#else
#include <unistd.h>
#endif

namespace {

std::atomic<bool> g_quit{false};

// Remote access only for a configuration the engine accepts (a password of
// 8+ characters, no quotes): the panel was bound to every address, and took
// "abc", while the engine refused to start over it.
bool remote_allowed(const virgil::Config& c) {
  if (!c.remote_access) return false;
  virgil::Config v = c;
  std::string err;
  return virgil::validate_config(&v, &err);
}
void on_signal(int) { g_quit = true; }

// Is `addr` assigned to one of this computer's interfaces?
bool address_present(uint32_t addr) {
  for (const auto& i : virgil::list_interfaces())
    if (i.addr == addr) return true;
  return false;
}

// The address of the configured interface, like resolve_interface, except
// that an interface given as an address only counts while it is assigned.
bool interface_address(const std::string& iface, uint32_t* out) {
  if (!virgil::resolve_interface(iface, out)) return false;
  uint32_t literal = 0;
  return !virgil::parse_ipv4(iface, &literal) || address_present(*out);
}

bool file_exists(const std::string& p) {
  if (FILE* f = std::fopen(p.c_str(), "r")) {
    std::fclose(f);
    return true;
  }
  return false;
}

void usage() {
  std::printf(
      "usage: virgild [options]\n"
      "  -c, --config FILE     configuration file (default: the installed virgil.conf if\n"
      "                        present, else built-in defaults: 8x8 channels named Virgil)\n"
      "  -i, --interface IF    network interface name or IPv4 address\n"
      "  -n, --name NAME       device name\n"
      "      --free-run        do not use PTP; run on the local clock\n"
      "      --latency US      Dante receive latency in microseconds\n"
      "      --tx-latency US   Dante transmit latency in microseconds\n"
      "      --control-port N  web control panel port on 127.0.0.1 (0 = off; default 8480)\n"
      "      --status          print statistics of a running daemon and exit\n"
      "      --log FILE        append log output to FILE\n"
#if defined(_WIN32)
      "      --service         run under the Windows service control manager\n"
#endif
      "  -v, --verbose         debug logging\n"
      "  -q, --quiet           warnings and errors only\n");
}

// `shm_name`: the configured name ("" = the default), as the daemon uses it.
int status(const std::string& shm_name) {
  virgil::Client c;
  if (!c.open(shm_name)) {
    std::fprintf(stderr, "virgild is not running\n");
    return 1;
  }
  const virgil::ShmHeader* h = c.header();
  static const char* states[] = {"stopped", "free-run", "ptp-locked", "ptp-master"};
  const uint32_t st = h->state.load();
  std::printf("device       %s\n", std::string(h->device_name, strnlen(h->device_name, sizeof h->device_name)).c_str());
  std::printf("alive        %s\n", c.daemon_alive() ? "yes" : "NO");
  std::printf("clock        %s (offset %+.1f us)\n", st < 4 ? states[st] : "?",
              h->ptp_offset_ns.load() / 1000.0);
  std::printf("format       %u Hz, %u playback / %u capture channels\n", h->sample_rate,
              h->tx_channels, h->rx_channels);
  std::printf("timing       tick %u frames, capture lag %u frames, playback lead %u frames\n",
              h->period_frames, h->rx_latency_frames, h->tx_lead_frames);
  std::printf("scheduling   late ticks %llu, clock steps %llu\n",
              (unsigned long long)h->late_ticks.load(), (unsigned long long)h->clock_steps.load());
  for (uint32_t i = 0; i < virgil::kMaxTxClients; ++i) {
    const auto& s = h->clients[i];
    if (s.pid.load())
      std::printf("client %u     pid %u %s%s\n", i, s.pid.load(), virgil::slot_name(s).c_str(),
                  s.active.load() ? " (playing)" : "");
  }
  return 0;
}

// Runs until g_quit. `on_started` is called once, right away (services must
// report RUNNING quickly). The control panel can ask for a reload: the
// engine is then stopped, the configuration re-read and the engine started
// again, while the process (and the panel) stay up.
int run_daemon(virgil::DaemonContext& ctx, void (*on_started)()) {
  if (on_started) on_started();
  virgil::tune_process_timers();
#if defined(_WIN32)
  // The audio threads' priorities are relative to the process class: in the
  // HIGH class ordinary busy programs (normal class) cannot delay them.
  if (!SetPriorityClass(GetCurrentProcess(), HIGH_PRIORITY_CLASS))
    VIRGIL_LOG_WARN("could not raise virgild to high priority (error %lu); expect late wake-ups under load",
                    GetLastError());
#endif
  {
    unsigned major = 0, minor = 0, patch = 0;
    if (std::sscanf(VIRGIL_VERSION, "%u.%u.%u", &major, &minor, &patch) >= 2)
      vg_dante_set_version(major, minor, patch);
  }

  virgil::ControlServer control(&ctx);
  const uint16_t control_port = uint16_t(ctx.cfg.control_port);
  bool panel_up = false;
  if (control_port) {
    if ((panel_up = control.start(control_port, remote_allowed(ctx.cfg))))
      VIRGIL_LOG_INFO("control panel: http://127.0.0.1:%u/", control_port);
    else
      VIRGIL_LOG_WARN("control panel: port %u is in use; panel disabled", control_port);
  }

  auto set_status = [&](const char* st, const std::string& err = std::string()) {
    std::lock_guard<std::mutex> l(ctx.mutex);
    ctx.status = st;
    ctx.error = err;
  };
  auto wait_reload = [&](int64_t max_ns) {
    const int64_t end = virgil::mono_ns() + max_ns;
    while (!g_quit && !ctx.reload && virgil::mono_ns() < end)
      virgil::sleep_until_ns(virgil::mono_ns() + 100000000LL);
  };

  // The soundcard apps attach to also outlives engine restarts.
  virgil::SharedMemory soundcard;

  int rc = 0;
  int failed_starts = 0;  // in a row
  while (!g_quit) {
    virgil::Config cfg;
    {
      std::lock_guard<std::mutex> l(ctx.mutex);
      cfg = ctx.cfg;
    }
    // Stopped (Stop in Virgil Control): no engine, nothing on the network,
    // until Start (a reload with enabled = true).
    const bool stopped = !cfg.enabled;
    if (stopped) {
      VIRGIL_LOG_INFO("Virgil is stopped: the audio engine is off and Virgil is not on the Dante network "
                      "(Start in Virgil Control starts it again)");
      set_status("stopped");
    }

    // At boot the NIC may not have an address yet (DHCP, link): wait for it.
    uint32_t addr = 0;
    bool warned = false;
    while (!stopped && !g_quit && !ctx.reload && !interface_address(cfg.interface, &addr)) {
      if (!warned) {
        VIRGIL_LOG_WARN("waiting for network interface '%s' to come up...",
                     cfg.interface.empty() ? "(any)" : cfg.interface.c_str());
        set_status("waiting-for-network");
      }
      warned = true;
      wait_reload(2000000000LL);
    }
    if (warned && !g_quit && !ctx.reload)
      VIRGIL_LOG_INFO("network interface %s is up", virgil::ipv4_to_string(addr).c_str());

    std::unique_ptr<virgil::Engine> engine;
    if (!stopped && !g_quit && !ctx.reload) {
      virgil::clear_last_error();
      engine = std::make_unique<virgil::Engine>(cfg);
      engine->set_shared_memory(&soundcard);
      bool started = false;
      try {
        started = engine->start();
      } catch (const std::exception& e) {  // e.g. bad_alloc for an oversized ring
        VIRGIL_LOG_ERROR("audio engine failed to start: %s", e.what());
      }
      if (started) {
        std::lock_guard<std::mutex> l(ctx.mutex);
        ctx.engine = engine.get();
        ctx.cfg = engine->config();  // with defaults filled in by validation
        ctx.status = "running";
        ctx.error.clear();
        rc = 0;
        failed_starts = 0;
        ctx.diag.engine_started(ctx.cfg, virgil::wall_ms());
        ctx.diag.set_clock_problem(engine->clock_error(), virgil::wall_ms());
      } else {
        const std::string err = virgil::last_error_message();
        engine.reset();
        rc = 1;
        // Without the panel nobody can fix it from here: exit (the service
        // manager restarts us). With it, stay up and show the error.
        if (!panel_up) break;
        set_status("error", err.empty() ? "engine failed to start" : err);
        ++failed_starts;
      }
    }
    // A failed start is tried again: after 5 s, then 10, 20, 40 and every
    // 60 s, or as soon as the interface's address changes. (At boot Windows
    // can give the adapter a temporary 169.254 address that is gone before
    // the engine has bound to it.)
    const bool start_failed = !stopped && !engine && !g_quit && !ctx.reload;
    const int retry_s = failed_starts < 5 ? 5 << (failed_starts > 0 ? failed_starts - 1 : 0) : 60;
    int failed_s = 0;

    // Watchdog: if the Dante stack dies (a crash in one of its threads),
    // restart the audio engine rather than staying silent.
    int addr_gone_s = 0;
    while (!g_quit && !ctx.reload) {
      wait_reload(1000000000LL);
      if (start_failed && !g_quit && !ctx.reload) {
        uint32_t now_addr = 0;
        const bool moved = interface_address(cfg.interface, &now_addr) && now_addr != addr;
        if (moved || ++failed_s >= retry_s) {
          if (moved)
            VIRGIL_LOG_INFO("the network address changed from %s to %s: starting the audio engine again",
                            virgil::ipv4_to_string(addr).c_str(), virgil::ipv4_to_string(now_addr).c_str());
          else
            VIRGIL_LOG_INFO("starting the audio engine again");
          ctx.reload = true;
          break;
        }
      }
      // The engine is bound to the address it started with. When that
      // address goes away (DHCP renewal, Wi-Fi joining another network, a
      // cable or adapter change), every send fails with "address not
      // available" until the engine restarts: follow the interface. A few
      // seconds of grace so a brief link flap does not restart it.
      if (engine && !ctx.reload) {
        uint32_t now_addr = 0;
        const bool have = interface_address(cfg.interface, &now_addr);
        // Automatic: restart only when the address is gone from every
        // interface (a better adapter appearing does not move Virgil).
        const bool ok = cfg.interface.empty() ? address_present(addr) : have && now_addr == addr;
        if (ok) {
          addr_gone_s = 0;
        } else if (++addr_gone_s >= 3) {
          const std::string was = virgil::ipv4_to_string(addr);
          const std::string text =
              have && now_addr != addr
                  ? "The network address changed from " + was + " to " + virgil::ipv4_to_string(now_addr) +
                        "; the audio engine was restarted on the new address"
                  : "The network address " + was + " went away; the audio engine restarts when it is back";
          VIRGIL_LOG_WARN("%s", text.c_str());
          ctx.diag.note(virgil::Diagnostics::Kind::Service, text, virgil::wall_ms());
          ctx.reload = true;
          break;
        }
      }
      if (engine && !ctx.reload) {
        // Once a second: diagnostics, and channel names changed from the
        // network (Dante Controller), which the configuration keeps.
        engine->housekeeping();
        engine->sync_channel_names();
        const virgil::Config& ec = engine->config();
        ctx.diag.sample(engine->counters(), ec, virgil::wall_ms());
        for (const auto& rn : engine->take_renames()) {
          const std::string def = virgil::default_channel_name(rn.tx, rn.index + 1);
          const std::string keep = rn.name == def ? std::string() : rn.name;
          std::string path, err;
          {
            std::lock_guard<std::mutex> l(ctx.mutex);
            // The name comes from the network: only keep one the
            // configuration accepts (valid, unique), or the file could be
            // corrupted or fail to load at the next start.
            virgil::Config check = ctx.cfg;
            auto& cv = rn.tx ? check.tx_names : check.rx_names;
            if (cv.size() <= rn.index) cv.resize(rn.index + 1);
            cv[rn.index] = keep;
            std::string why = keep.empty() ? std::string() : virgil::channel_name_problem(keep);
            if (why.empty()) virgil::validate_config(&check, &why);
            if (!why.empty()) {
              VIRGIL_LOG_WARN("%s channel %u renamed from the network to a name Virgil cannot keep (%s); not saved",
                              rn.tx ? "transmit" : "receive", rn.index + 1, why.c_str());
              continue;
            }
            auto& v = rn.tx ? ctx.cfg.tx_names : ctx.cfg.rx_names;
            if (v.size() <= rn.index) v.resize(rn.index + 1);
            v[rn.index] = keep;
            if (ctx.config_path.empty()) ctx.config_path = virgil::default_config_path();
            path = ctx.config_path;
          }
          VIRGIL_LOG_INFO("%s channel %u renamed to \"%s\" from the network", rn.tx ? "transmit" : "receive",
                          rn.index + 1, rn.name.c_str());
          if (!virgil::save_channel_name(path, rn.tx, rn.index, keep, &err))
            VIRGIL_LOG_WARN("could not save the channel name: %s", err.c_str());
        }
      }
      if (engine && !engine->dante_healthy() && !g_quit && !ctx.reload) {
        ctx.diag.note(virgil::Diagnostics::Kind::Service,
                      "The Dante stack stopped unexpectedly; the audio engine was restarted", virgil::wall_ms());
        VIRGIL_LOG_ERROR("Dante stack stopped unexpectedly; restarting the audio engine");
        wait_reload(2000000000LL);  // do not spin if it keeps failing
        ctx.reload = true;
      }
    }

    if (engine) {
      {
        // The panel shows "Restarting…" / "Stopping…" (not "Dante stack
        // not running") while the engine is down for a reload. Stop from the
        // panel has already said "stopping".
        std::lock_guard<std::mutex> l(ctx.mutex);
        ctx.engine = nullptr;
        if (g_quit) ctx.status = "stopping";
        else if (ctx.status != "stopping") ctx.status = "restarting";
      }
      VIRGIL_LOG_INFO(g_quit ? "shutting down" : "stopping engine for reload");
      engine->stop();
      engine.reset();
    }

    if (ctx.reload.exchange(false)) {
      std::string path;
      {
        std::lock_guard<std::mutex> l(ctx.mutex);
        path = ctx.config_path;
      }
      virgil::Config fresh;
      std::string err;
      if (!path.empty() && virgil::load_config(path, &fresh, &err)) {
        std::lock_guard<std::mutex> l(ctx.mutex);
        if (ctx.overrides) ctx.overrides(fresh);
        fresh.control_port = ctx.cfg.control_port;  // the panel stays where it is
        ctx.cfg = fresh;
        VIRGIL_LOG_INFO("reloaded configuration %s", path.c_str());
      } else if (!path.empty()) {
        VIRGIL_LOG_ERROR("reload of %s failed: %s", path.c_str(), err.c_str());
      }
      {
        std::lock_guard<std::mutex> l(ctx.mutex);
        if (ctx.run_override >= 0) ctx.cfg.enabled = ctx.run_override != 0;
        ctx.status = ctx.cfg.enabled ? "starting" : "stopping";
        ctx.error.clear();
      }
      bool remote;
      {
        std::lock_guard<std::mutex> l(ctx.mutex);
        remote = remote_allowed(ctx.cfg);
      }
      if (panel_up) control.set_remote(remote);
    }
  }
  control.stop();
  if (soundcard.is_open())
    static_cast<virgil::ShmHeader*>(soundcard.data())->state.store(virgil::kStateStopped);
  return g_quit ? 0 : rc;
}

virgil::DaemonContext g_ctx;

#if defined(_WIN32)
SERVICE_STATUS_HANDLE g_svc = nullptr;
SERVICE_STATUS g_svc_status{};

void report_service(DWORD state, DWORD exit_code = NO_ERROR) {
  g_svc_status.dwServiceType = SERVICE_WIN32_OWN_PROCESS;
  g_svc_status.dwCurrentState = state;
  g_svc_status.dwWin32ExitCode = exit_code;
  g_svc_status.dwControlsAccepted =
      state == SERVICE_RUNNING ? SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN : 0;
  g_svc_status.dwWaitHint = state == SERVICE_RUNNING || state == SERVICE_STOPPED ? 0 : 10000;
  SetServiceStatus(g_svc, &g_svc_status);
}

void WINAPI service_ctrl(DWORD ctrl) {
  if (ctrl == SERVICE_CONTROL_STOP || ctrl == SERVICE_CONTROL_SHUTDOWN) {
    VIRGIL_LOG_INFO("service: %s requested", ctrl == SERVICE_CONTROL_STOP ? "stop" : "shutdown stop");
    report_service(SERVICE_STOP_PENDING);
    g_quit = true;
  }
}

void WINAPI service_main(DWORD, LPSTR*) {
  g_svc = RegisterServiceCtrlHandlerA("Virgil", service_ctrl);
  if (!g_svc) return;
  report_service(SERVICE_START_PENDING);
  VIRGIL_LOG_INFO("service: starting (pid %lu)", GetCurrentProcessId());
  const int rc = run_daemon(g_ctx, [] { report_service(SERVICE_RUNNING); });
  VIRGIL_LOG_INFO("service: exiting (status %d)", rc);
  report_service(SERVICE_STOPPED, rc ? ERROR_SERVICE_SPECIFIC_ERROR : NO_ERROR);
}
#endif

}  // namespace

int main(int argc, char** argv) {
  virgil::Config& cfg = g_ctx.cfg;
  std::string config_path, iface_override, name_override, log_path;
  bool free_run = false, do_status = false;
  bool service = false;
  uint32_t latency = 0, tx_latency = 0;
  long control_port = -1;

  for (int i = 1; i < argc; ++i) {
    std::string a = argv[i];
    auto next = [&]() -> std::string {
      if (i + 1 >= argc) {
        std::fprintf(stderr, "%s needs an argument\n", a.c_str());
        std::exit(2);
      }
      return argv[++i];
    };
    if (a == "-c" || a == "--config") config_path = next();
    else if (a == "-i" || a == "--interface") iface_override = next();
    else if (a == "-n" || a == "--name") name_override = next();
    else if (a == "--free-run") free_run = true;
    else if (a == "--latency") latency = uint32_t(std::strtoul(next().c_str(), nullptr, 10));
    else if (a == "--tx-latency") tx_latency = uint32_t(std::strtoul(next().c_str(), nullptr, 10));
    else if (a == "--log") log_path = next();
    else if (a == "--control-port") control_port = std::strtol(next().c_str(), nullptr, 10);
    else if (a == "--service") service = true;
    else if (a == "--status") do_status = true;
    else if (a == "-v" || a == "--verbose") virgil::g_log_level = virgil::kLogDebug;
    else if (a == "-q" || a == "--quiet") virgil::g_log_level = virgil::kLogWarn;
    else if (a == "-h" || a == "--help") { usage(); return 0; }
    else { usage(); return 2; }
  }

  std::signal(SIGINT, on_signal);
  std::signal(SIGTERM, on_signal);
#if !defined(_WIN32)
  std::signal(SIGPIPE, SIG_IGN);  // a peer that hung up is an error return, not death
#endif

  if (do_status) {
    // The daemon's shared memory name may be configured: read it from the
    // same file the daemon would use.
    std::string path = config_path;
    if (path.empty() && file_exists(virgil::default_config_path())) path = virgil::default_config_path();
    virgil::Config sc;
    if (!path.empty()) {
      std::string err;
      if (!virgil::load_config(path, &sc, &err)) {
        std::fprintf(stderr, "%s: %s\n", path.c_str(), err.c_str());
        return 2;
      }
    }
    return status(sc.shm_name);
  }

  if (!log_path.empty()) {
    if (!std::freopen(log_path.c_str(), "a", stderr)) {
      std::fprintf(stdout, "cannot open log file %s\n", log_path.c_str());
      return 2;
    }
    std::setvbuf(stderr, nullptr, _IOLBF, 1024);
    virgil::set_log_file(log_path);
  }

  if (config_path.empty() && file_exists(virgil::default_config_path()))
    config_path = virgil::default_config_path();
  if (!config_path.empty()) {
    VIRGIL_LOG_INFO("using configuration %s", config_path.c_str());
    std::string err;
    if (!virgil::load_config(config_path, &cfg, &err)) {
      std::fprintf(stderr, "%s: %s\n", config_path.c_str(), err.c_str());
      return 2;
    }
  }
  g_ctx.overrides = [=](virgil::Config& c) {
    if (!iface_override.empty()) c.interface = iface_override;
    if (!name_override.empty()) c.device_name = name_override;
    // Every installation starts out as "Virgil"; two of them on one network
    // conflict in Dante Controller, so the stock name means Virgil-<host>.
    else if (c.device_name == virgil::kStockDeviceName) c.device_name = virgil::host_device_name();
    if (free_run) c.clock = "free";
    if (latency) c.latency_us = latency;
    if (tx_latency) c.tx_latency_us = tx_latency;
  };
  g_ctx.overrides(cfg);
  // Save the generated name, so the control panel shows (and keeps) it.
  if (!config_path.empty() && name_override.empty() && cfg.device_name != virgil::kStockDeviceName) {
    std::string err;
    if (virgil::replace_stock_name(config_path, cfg.device_name, &err))
      VIRGIL_LOG_INFO("device name set to %s (was the stock name Virgil)", cfg.device_name.c_str());
    else if (!err.empty())
      VIRGIL_LOG_WARN("could not save device name %s: %s", cfg.device_name.c_str(), err.c_str());
  }
  if (control_port >= 0 && control_port <= 65535) cfg.control_port = uint32_t(control_port);
  g_ctx.config_path = config_path;

  for (const auto& n : cfg.notes) VIRGIL_LOG_WARN("config: %s", n.c_str());

  if (service) {
#if defined(_WIN32)
    SERVICE_TABLE_ENTRYA table[] = {{const_cast<char*>("Virgil"), service_main}, {nullptr, nullptr}};
    if (!StartServiceCtrlDispatcherA(table)) {
      std::fprintf(stderr, "--service must be started by the service control manager\n");
      return 1;
    }
    return 0;
#else
    std::fprintf(stderr, "--service is Windows-only; use systemd or launchd\n");
    return 2;
#endif
  }
  return run_daemon(g_ctx, nullptr);
}
