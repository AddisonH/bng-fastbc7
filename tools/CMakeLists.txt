# C++ tools that compare against real DirectXTex (which is C++):
#   bench    - DirectXTex BC7 vs Intel ISPC on BeamNG terrain textures
#   selftest - runs the Rust hook's fast path against DirectXTex: layouts, sizes, quality
# Needs DirectXTex, DirectXMath and DirectX-Headers in CMAKE_PREFIX_PATH, sal.h on the include
# path, and the ISPC compiler (for bench). See the README.
cmake_minimum_required(VERSION 3.24)
project(bng_fastbc7_tools LANGUAGES C CXX ISPC)

set(CMAKE_CXX_STANDARD 20)
set(CMAKE_CXX_STANDARD_REQUIRED ON)
if(NOT CMAKE_BUILD_TYPE)
  set(CMAKE_BUILD_TYPE Release)
endif()

find_package(directxtex CONFIG REQUIRED)

add_library(ispc_texcomp STATIC
  third_party/ispc_texcomp/kernel.ispc
  third_party/ispc_texcomp/ispc_texcomp.cpp)
set_target_properties(ispc_texcomp PROPERTIES
  ISPC_INSTRUCTION_SETS "sse4-i32x4;avx2-i32x8;avx512skx-x16")
target_compile_options(ispc_texcomp PRIVATE $<$<COMPILE_LANGUAGE:ISPC>:--opt=fast-math --pic>)
target_include_directories(ispc_texcomp
  PUBLIC third_party/ispc_texcomp
  PRIVATE "${CMAKE_CURRENT_BINARY_DIR}")

add_executable(bench bench/bench.cpp)
target_include_directories(bench PRIVATE third_party)
target_link_libraries(bench PRIVATE Microsoft::DirectXTex ispc_texcomp pthread)

add_executable(selftest selftest.cpp)
target_include_directories(selftest PRIVATE third_party)
target_link_libraries(selftest PRIVATE Microsoft::DirectXTex dl)
