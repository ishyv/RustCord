# Persists past BoringSSL's cmake_minimum_required(VERSION 3.22) so CMake does not
# apply MSVC_RUNTIME_LIBRARY to ASM_NASM targets. Static CRT (/MT) is set on C/C++.
set(CMAKE_POLICY_DEFAULT_CMP0091 OLD)
set(CMAKE_MSVC_RUNTIME_LIBRARY "")
set(CMAKE_C_FLAGS_INIT "/MT")
set(CMAKE_CXX_FLAGS_INIT "/MT")
