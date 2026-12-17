# The Dante library from virgil-dante (MIT OR Apache-2.0) in place of the
# Dante bridge: its C interface (crates/virgil-dante-capi) built by cargo as a
# static library, under the target name the bridge has (virgil_dante), which
# Virgil's engine calls through include/virgil/dante_bridge.h.
#
# Used when VIRGIL_DANTE_SOURCE_DIR (a CMake cache entry, or the environment
# variable of that name) points to a checkout of virgil-dante. Native builds,
# the MinGW-w64 cross build for Windows, the aarch64 cross build for the Pi
# and the universal macOS build (CMAKE_OSX_ARCHITECTURES) are covered.
if(NOT EXISTS "${VIRGIL_DANTE_SOURCE_DIR}/crates/virgil-dante-capi/Cargo.toml")
  message(FATAL_ERROR "VIRGIL_DANTE_SOURCE_DIR (${VIRGIL_DANTE_SOURCE_DIR}) is not a virgil-dante checkout")
endif()
message(STATUS "Dante library: virgil-dante from ${VIRGIL_DANTE_SOURCE_DIR}")
find_package(Threads REQUIRED)

set(_vd_cargo_dir "${CMAKE_BINARY_DIR}/virgil-dante-cargo")
set(_vd_targets "")
if(APPLE)
  set(_vd_archs ${CMAKE_OSX_ARCHITECTURES})
  if(NOT _vd_archs)
    set(_vd_archs ${CMAKE_HOST_SYSTEM_PROCESSOR})
  endif()
  foreach(_a IN LISTS _vd_archs)
    if(_a STREQUAL "arm64" OR _a STREQUAL "aarch64")
      list(APPEND _vd_targets aarch64-apple-darwin)
    elseif(_a STREQUAL "x86_64")
      list(APPEND _vd_targets x86_64-apple-darwin)
    endif()
  endforeach()
elseif(WIN32 AND NOT MSVC)
  set(_vd_targets x86_64-pc-windows-gnu)
elseif(CMAKE_CROSSCOMPILING AND CMAKE_SYSTEM_PROCESSOR MATCHES "^(aarch64|arm64)$")
  set(_vd_targets aarch64-unknown-linux-gnu)
endif()

set(_vd_env ${CMAKE_COMMAND} -E env)
if(MSVC AND CMAKE_MSVC_RUNTIME_LIBRARY MATCHES "^MultiThreaded(Debug)?$")
  list(APPEND _vd_env "RUSTFLAGS=-Ctarget-feature=+crt-static")
endif()
# Only the static library: the crate's cdylib would need a linker for the
# target, which a cross build may not have.
set(_vd_cargo cargo rustc --release --locked -p virgil-dante-capi --crate-type staticlib
    --target-dir "${_vd_cargo_dir}")
set(_vd_commands "")
set(_vd_libs "")
if(MSVC)
  set(_vd_name virgil_dante.lib)
else()
  set(_vd_name libvirgil_dante.a)
endif()
if(NOT _vd_targets)
  list(APPEND _vd_commands COMMAND ${_vd_env} ${_vd_cargo})
  list(APPEND _vd_libs "${_vd_cargo_dir}/release/${_vd_name}")
else()
  foreach(_t IN LISTS _vd_targets)
    list(APPEND _vd_commands COMMAND ${_vd_env} ${_vd_cargo} --target ${_t})
    list(APPEND _vd_libs "${_vd_cargo_dir}/${_t}/release/${_vd_name}")
  endforeach()
endif()
list(LENGTH _vd_libs _vd_count)
if(_vd_count GREATER 1)
  # Universal macOS: one archive holding both architectures.
  set(_vd_lib "${_vd_cargo_dir}/universal/${_vd_name}")
  list(APPEND _vd_commands
    COMMAND ${CMAKE_COMMAND} -E make_directory "${_vd_cargo_dir}/universal"
    COMMAND lipo -create ${_vd_libs} -output "${_vd_lib}")
else()
  set(_vd_lib "${_vd_libs}")
endif()

add_custom_target(virgil_dante_cargo ${_vd_commands}
  WORKING_DIRECTORY "${VIRGIL_DANTE_SOURCE_DIR}"
  BYPRODUCTS "${_vd_lib}"
  USES_TERMINAL)
add_library(virgil_dante INTERFACE)
add_dependencies(virgil_dante virgil_dante_cargo)

# What the library and Rust's standard library link against (cargo rustc --
# --print native-static-libs, per target).
if(MSVC)
  target_link_libraries(virgil_dante INTERFACE "${_vd_lib}" avrt winmm iphlpapi kernel32
    legacy_stdio_definitions ntdll userenv ws2_32 dbghelp synchronization)
elseif(WIN32)
  # Two of the crates bring their own import libraries (libwindows.0.52.0.a,
  # libwinapi_*.a): fetch the crates now and let the linker find them.
  execute_process(COMMAND cargo fetch --locked
    WORKING_DIRECTORY "${VIRGIL_DANTE_SOURCE_DIR}" RESULT_VARIABLE _vd_fetch)
  if(NOT _vd_fetch EQUAL 0)
    message(FATAL_ERROR "cargo fetch failed in ${VIRGIL_DANTE_SOURCE_DIR}")
  endif()
  if(DEFINED ENV{CARGO_HOME})
    set(_vd_cargo_home "$ENV{CARGO_HOME}")
  else()
    set(_vd_cargo_home "$ENV{HOME}/.cargo")
  endif()
  file(GLOB _vd_import_dirs LIST_DIRECTORIES true
    "${_vd_cargo_home}/registry/src/*/windows_x86_64_gnu-*/lib"
    "${_vd_cargo_home}/registry/src/*/winapi-x86_64-pc-windows-gnu-*/lib")
  if(NOT _vd_import_dirs)
    message(FATAL_ERROR "No windows_x86_64_gnu or winapi-x86_64-pc-windows-gnu crate under ${_vd_cargo_home}")
  endif()
  target_link_directories(virgil_dante INTERFACE ${_vd_import_dirs})
  target_link_libraries(virgil_dante INTERFACE "${_vd_lib}" winapi_iphlpapi winapi_kernel32
    windows.0.52.0 ws2_32 iphlpapi kernel32 avrt winmm ntdll userenv dbghelp synchronization)
elseif(APPLE)
  target_link_libraries(virgil_dante INTERFACE "${_vd_lib}" iconv)
else()
  target_link_libraries(virgil_dante INTERFACE "${_vd_lib}" Threads::Threads ${CMAKE_DL_LIBS} m rt util)
endif()
