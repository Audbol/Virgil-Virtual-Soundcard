# Builds Virgil's daemon and tests against virgil-dante's C interface
# (crates/virgil-dante-capi) instead of the Dante bridge Virgil ships.
#
# VIRGIL_SRC is a sparse checkout of Virgil (Audbol/Virgil-Virtual-Soundcard)
# with src/, include/, tools/, tests/ and its top CMakeLists.txt only (see
# CLAUDE.md: never third_party/ or bridge/). This file stands in for
# Virgil's own build, which brings its bridge in through cmake/.
#
#   cmake -S tools/build-virgil -B build/virgil -DVIRGIL_SRC=PATH
#   cmake --build build/virgil --config Release
#   ctest --test-dir build/virgil -C Release
#
# -DVIRGIL_STATIC_RUNTIME=ON (Windows) links the C and C++ runtimes into the
# programs, Rust's too, so they run without the Visual C++ Redistributable:
# the shop test kit is built that way.
#
# cargo builds the library into build/virgil/cargo.
cmake_minimum_required(VERSION 3.19)
project(virgil_on_virgil_dante LANGUAGES C CXX)

set(VIRGIL_SRC "" CACHE PATH "Sparse checkout of Virgil")
if(NOT EXISTS "${VIRGIL_SRC}/src/daemon/engine.cpp")
  message(FATAL_ERROR "VIRGIL_SRC (${VIRGIL_SRC}) has no src/daemon/engine.cpp")
endif()
file(STRINGS "${VIRGIL_SRC}/CMakeLists.txt" _project REGEX "^project[(]virgil VERSION")
string(REGEX MATCH "[0-9]+[.][0-9]+[.][0-9]+" VIRGIL_VERSION "${_project}")
message(STATUS "Virgil ${VIRGIL_VERSION} from ${VIRGIL_SRC}")

set(CMAKE_CXX_STANDARD 17)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
option(VIRGIL_STATIC_RUNTIME "Windows: link the C and C++ runtimes in" OFF)
set(VD_CARGO_ENV "")
if(MSVC AND VIRGIL_STATIC_RUNTIME)
  set(CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded$<$<CONFIG:Debug>:Debug>")
  set(VD_CARGO_ENV ${CMAKE_COMMAND} -E env "RUSTFLAGS=-Ctarget-feature=+crt-static")
endif()
if(NOT CMAKE_BUILD_TYPE AND NOT CMAKE_CONFIGURATION_TYPES)
  set(CMAKE_BUILD_TYPE Release)
endif()
find_package(Threads REQUIRED)
if(MSVC)
  add_compile_options(/W4 /permissive- /wd4324)
  add_compile_definitions(_CRT_SECURE_NO_WARNINGS NOMINMAX)
else()
  add_compile_options(-Wall -Wextra -Wno-unused-parameter)
endif()
if(WIN32)
  add_compile_definitions(NOMINMAX _WIN32_WINNT=0x0A00)
endif()

# ---- virgil-dante: the C interface, a static library built by cargo -------
set(VD_ROOT "${CMAKE_CURRENT_SOURCE_DIR}/../..")
set(VD_CARGO_DIR "${CMAKE_BINARY_DIR}/cargo")
if(MSVC)
  set(VD_LIB "${VD_CARGO_DIR}/release/virgil_dante.lib")
else()
  set(VD_LIB "${VD_CARGO_DIR}/release/libvirgil_dante.a")
endif()
add_custom_target(virgil_dante_cargo
  COMMAND ${VD_CARGO_ENV} cargo build --release -p virgil-dante-capi --target-dir "${VD_CARGO_DIR}"
  WORKING_DIRECTORY "${VD_ROOT}"
  BYPRODUCTS "${VD_LIB}"
  USES_TERMINAL)
add_library(virgil_dante INTERFACE)
add_dependencies(virgil_dante virgil_dante_cargo)
# What the library and Rust's standard library need (cargo rustc --
# --print native-static-libs); avrt and winmm for the audio thread's
# scheduling.
if(WIN32)
  target_link_libraries(virgil_dante INTERFACE "${VD_LIB}" avrt winmm iphlpapi kernel32 legacy_stdio_definitions ntdll userenv ws2_32 dbghelp synchronization)
else()
  target_link_libraries(virgil_dante INTERFACE "${VD_LIB}" Threads::Threads ${CMAKE_DL_LIBS} m)
endif()

# ---- Virgil, as its own CMakeLists.txt builds it ---------------------------
set(S "${VIRGIL_SRC}")
add_library(virgil_client STATIC
  ${S}/src/common/platform.cpp ${S}/src/common/shm.cpp
  ${S}/src/common/client.cpp ${S}/src/common/resampler.cpp)
target_include_directories(virgil_client PUBLIC ${S}/include)
set_target_properties(virgil_client PROPERTIES POSITION_INDEPENDENT_CODE ON)
target_link_libraries(virgil_client PUBLIC Threads::Threads)
if(WIN32)
  target_link_libraries(virgil_client PUBLIC avrt winmm advapi32)
elseif(CMAKE_SYSTEM_NAME STREQUAL "Linux")
  target_link_libraries(virgil_client PUBLIC rt)
endif()

add_library(virgil_net STATIC
  ${S}/src/common/log.cpp ${S}/src/common/net.cpp ${S}/src/common/ptp.cpp
  ${S}/src/common/config.cpp ${S}/src/daemon/engine.cpp)
target_link_libraries(virgil_net PUBLIC virgil_client virgil_dante)
if(WIN32)
  target_link_libraries(virgil_net PUBLIC ws2_32 iphlpapi)
endif()

# The control panel page, embedded as Virgil embeds it (our own script).
set(UI_HEADER "${CMAKE_BINARY_DIR}/generated/ui_html.h")
add_custom_command(
  OUTPUT "${UI_HEADER}"
  COMMAND ${CMAKE_COMMAND} "-DIN=${S}/src/daemon/ui/index.html" "-DOUT=${UI_HEADER}"
          -P "${CMAKE_CURRENT_SOURCE_DIR}/embed.cmake"
  DEPENDS "${S}/src/daemon/ui/index.html" "${CMAKE_CURRENT_SOURCE_DIR}/embed.cmake")

add_executable(virgild
  ${S}/src/daemon/main.cpp ${S}/src/daemon/control.cpp ${S}/src/daemon/diagnostics.cpp
  ${S}/src/daemon/http_server.cpp ${S}/src/daemon/remote_auth.cpp "${UI_HEADER}")
target_include_directories(virgild PRIVATE "${CMAKE_BINARY_DIR}/generated")
target_compile_definitions(virgild PRIVATE VIRGIL_VERSION="${VIRGIL_VERSION}")
target_link_libraries(virgild PRIVATE virgil_net)

enable_testing()
add_executable(virgil_unit_tests
  ${S}/tests/unit_tests.cpp ${S}/tests/asio_convert_test.cpp
  ${S}/src/daemon/diagnostics.cpp ${S}/src/daemon/remote_auth.cpp
  ${S}/tools/control_common/api.cpp ${S}/tools/control_common/settings_model.cpp
  ${S}/tools/control_common/diagnostics_model.cpp ${S}/tools/control_common/config_model.cpp
  ${S}/tools/control_common/desktop_audio_settings.cpp ${S}/tools/control_common/view.cpp)
target_include_directories(virgil_unit_tests PRIVATE ${S}/src/daemon ${S}/tools/control_common)
target_link_libraries(virgil_unit_tests PRIVATE virgil_net)
add_test(NAME unit COMMAND virgil_unit_tests)

add_executable(virgil_loopback_test ${S}/tests/loopback_test.cpp)
target_link_libraries(virgil_loopback_test PRIVATE virgil_net)
add_test(NAME loopback COMMAND virgil_loopback_test)

# The end-to-end helper: plays a tone into a daemon, or listens to one.
add_executable(virgil_tone ${S}/tests/tone_tool.cpp)
target_link_libraries(virgil_tone PRIVATE virgil_client)

# A C program that calls every function of the interface (ours).
# The shop check's signal and listener (tools/virgil-check.ps1), ours.
add_executable(vd_tone "${CMAKE_CURRENT_SOURCE_DIR}/vd_tone.cpp")
target_link_libraries(vd_tone PRIVATE virgil_client)

add_executable(capi_smoke "${CMAKE_CURRENT_SOURCE_DIR}/capi_smoke.c")
target_include_directories(capi_smoke PRIVATE "${VD_ROOT}/include")
target_link_libraries(capi_smoke PRIVATE virgil_dante)
add_test(NAME capi_smoke COMMAND capi_smoke)
