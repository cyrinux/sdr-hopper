cmake_minimum_required(VERSION 3.16)
project(sdr-hopper VERSION 0.1.0 LANGUAGES C)

set(CMAKE_C_STANDARD 11)
set(CMAKE_C_STANDARD_REQUIRED ON)
set(CMAKE_C_EXTENSIONS OFF)
set(CMAKE_EXPORT_COMPILE_COMMANDS ON)
if(NOT CMAKE_BUILD_TYPE)
  set(CMAKE_BUILD_TYPE RelWithDebInfo)
endif()
# -O2 rather than -O3: GCC 12 (Debian bookworm, aarch64) hits an internal
# compiler error in the -O3 loop vectoriser on a test reduction.
set(CMAKE_C_FLAGS_RELEASE "-O2 -DNDEBUG")

option(SDRH_WERROR "Treat warnings as errors" OFF)
option(SDRH_COVERAGE "Build with gcov instrumentation" OFF)
option(SDRH_SANITIZE "Build with ASan and UBSan" OFF)
option(SDRH_WITH_RTLSDR "Build the librtlsdr radio backend" ON)
option(SDRH_WITH_MOSQUITTO "Build the MQTT status client" ON)

add_compile_definitions(_GNU_SOURCE)
add_compile_options(-Wall -Wextra -Wshadow -Wstrict-prototypes)
if(SDRH_WERROR)
  add_compile_options(-Werror)
endif()
if(SDRH_COVERAGE)
  add_compile_options(--coverage -O0)
  add_link_options(--coverage)
endif()
if(SDRH_SANITIZE)
  add_compile_options(-fsanitize=address,undefined -fno-omit-frame-pointer)
  add_link_options(-fsanitize=address,undefined)
endif()

find_package(Threads REQUIRED)
find_package(PkgConfig)

add_library(cjson STATIC third_party/cjson/cJSON.c)
target_include_directories(cjson PUBLIC third_party/cjson)
target_compile_options(cjson PRIVATE -w)

# Pure logic and DSP: no hardware, no child processes. Unit tested.
add_library(sdrh_core STATIC
  src/log.c src/config.c src/config_fields.c src/ring.c src/fir.c src/filler.c
  src/router.c src/clockslave.c src/sink.c src/rtltcp.c src/events.c src/child.c
  src/simgen.c src/acquire.c src/learner.c src/scheduler.c src/state.c src/status_json.c
  src/http.c)
target_include_directories(sdrh_core PUBLIC src)
target_link_libraries(sdrh_core PUBLIC cjson m Threads::Threads)

set(SDRH_IO_SOURCES
  src/main.c src/app.c src/app_loop.c src/app_status.c src/tuner.c src/mqtt.c src/radio.c
  src/radio_sim.c src/radio_file.c src/bench.c src/record.c)
add_executable(sdr-hopper ${SDRH_IO_SOURCES})
target_link_libraries(sdr-hopper PRIVATE sdrh_core)

if(SDRH_WITH_RTLSDR AND PKG_CONFIG_FOUND)
  pkg_check_modules(RTLSDR IMPORTED_TARGET librtlsdr)
endif()
if(RTLSDR_FOUND)
  target_sources(sdr-hopper PRIVATE src/radio_rtlsdr.c)
  target_compile_definitions(sdr-hopper PRIVATE HAVE_RTLSDR=1)
  target_link_libraries(sdr-hopper PRIVATE PkgConfig::RTLSDR)
else()
  message(STATUS "librtlsdr not found: building without the rtlsdr backend")
endif()

if(SDRH_WITH_MOSQUITTO AND PKG_CONFIG_FOUND)
  pkg_check_modules(MOSQ IMPORTED_TARGET libmosquitto)
endif()
if(MOSQ_FOUND)
  target_compile_definitions(sdr-hopper PRIVATE HAVE_MOSQUITTO=1)
  target_link_libraries(sdr-hopper PRIVATE PkgConfig::MOSQ)
else()
  message(STATUS "libmosquitto not found: building without MQTT status")
endif()

install(TARGETS sdr-hopper RUNTIME DESTINATION bin)

enable_testing()
foreach(t config ring fir filler router clockslave sink events simgen learner sched state status child)
  add_executable(test_${t} tests/test_${t}.c)
  target_link_libraries(test_${t} PRIVATE sdrh_core)
  add_test(NAME ${t} COMMAND test_${t})
endforeach()
set_tests_properties(sched PROPERTIES TIMEOUT 900)
add_test(NAME daemon_lifecycle
         COMMAND ${CMAKE_CURRENT_SOURCE_DIR}/tests/daemon_lifecycle.sh $<TARGET_FILE:sdr-hopper>)
set_tests_properties(daemon_lifecycle PROPERTIES TIMEOUT 120)
