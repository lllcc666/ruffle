cmake_minimum_required(VERSION 3.24)
project(MoleHeroNativeLauncher LANGUAGES CXX RC)

if(NOT WIN32 OR NOT CMAKE_CXX_COMPILER_ID STREQUAL "MSVC" OR
   NOT CMAKE_CXX_COMPILER_ARCHITECTURE_ID STREQUAL "x64" OR NOT CMAKE_SIZEOF_VOID_P EQUAL 8)
    message(FATAL_ERROR "The native launcher requires the MSVC x64 compiler and Windows SDK.")
endif()

set(MOLEHERO_RUFFLE_EXE "" CACHE FILEPATH "Verified native Ruffle executable from GitHub Actions")
set(MOLEHERO_RUFFLE_SHA "" CACHE STRING "Expected SHA-256 from the verified native Actions artifact")
string(TOLOWER "${MOLEHERO_RUFFLE_SHA}" _ruffle_sha)
string(LENGTH "${_ruffle_sha}" _sha_length)
if(NOT _sha_length EQUAL 64 OR _ruffle_sha MATCHES "[^0-9a-f]")
    message(FATAL_ERROR "Provide the verified 64-digit native Ruffle SHA-256 as MOLEHERO_RUFFLE_SHA.")
endif()
set(_license "${CMAKE_CURRENT_SOURCE_DIR}/RUFFLE-LICENSE.md")
foreach(_file IN ITEMS "${MOLEHERO_RUFFLE_EXE}" "${_license}")
    if(NOT EXISTS "${_file}" OR IS_DIRECTORY "${_file}" OR IS_SYMLINK "${_file}" OR
       "${_file}" MATCHES "[;\"\r\n]")
        message(FATAL_ERROR "Expected a regular, safely named input file: ${_file}")
    endif()
endforeach()
file(SHA256 "${MOLEHERO_RUFFLE_EXE}" _actual_ruffle_sha)
if(NOT _actual_ruffle_sha STREQUAL _ruffle_sha)
    message(FATAL_ERROR "The native Ruffle executable does not match the verified Actions build.")
endif()
# Do not accidentally embed a stock desktop build that does not implement the
# parent-window protocol. The artifact installer independently verifies the
# upstream commit, recipe commit, PE architecture and executable digest.
get_filename_component(_ruffle_dir "${MOLEHERO_RUFFLE_EXE}" DIRECTORY)
set(_provenance "${_ruffle_dir}/native-build-provenance.txt")
set(_host_patch "${CMAKE_CURRENT_SOURCE_DIR}/../../docs/ruffle-native-host-child.patch")
if(NOT EXISTS "${_provenance}" OR NOT EXISTS "${_host_patch}")
    message(FATAL_ERROR "The native artifact provenance and host patch are required.")
endif()
file(READ "${_provenance}" _provenance_text)
file(SHA256 "${_host_patch}" _host_patch_sha)
string(FIND "${_provenance_text}" "executable-sha256=${_ruffle_sha}" _exe_record)
string(FIND "${_provenance_text}" "docs/ruffle-native-host-child.patch sha256=${_host_patch_sha}" _host_record)
if(_exe_record EQUAL -1 OR _host_record EQUAL -1)
    message(FATAL_ERROR "The artifact provenance does not match the executable and current host integration patch.")
endif()
file(SHA256 "${_license}" _license_sha)
file(TO_CMAKE_PATH "${MOLEHERO_RUFFLE_EXE}" _ruffle_rc_path)
file(TO_CMAKE_PATH "${_license}" _license_rc_path)

set(_rc "${CMAKE_CURRENT_BINARY_DIR}/embedded.rc")
set(_header "${CMAKE_CURRENT_BINARY_DIR}/embedded.h")
file(GENERATE OUTPUT "${_rc}" CONTENT
    "#pragma code_page(65001)\n1001 RCDATA \"${_ruffle_rc_path}\"\n1002 RCDATA \"${_license_rc_path}\"\n")
file(GENERATE OUTPUT "${_header}" CONTENT
    "#pragma once\ninline constexpr wchar_t kRuffleSha[] = L\"${_ruffle_sha}\";\ninline constexpr wchar_t kLicenseSha[] = L\"${_license_sha}\";\n")
set_source_files_properties("${_rc}" "${_header}" PROPERTIES GENERATED TRUE)
set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS "${MOLEHERO_RUFFLE_EXE}" "${_license}" "${_provenance}" "${_host_patch}")
set_property(SOURCE "${_rc}" PROPERTY OBJECT_DEPENDS "${MOLEHERO_RUFFLE_EXE};${_license}")

add_executable(MoleHero WIN32 native_launcher.cpp "${_rc}" "${_header}")
set_target_properties(MoleHero PROPERTIES
    CXX_STANDARD 20 CXX_STANDARD_REQUIRED YES CXX_EXTENSIONS NO
    MSVC_RUNTIME_LIBRARY MultiThreaded)
target_compile_definitions(MoleHero PRIVATE UNICODE _UNICODE)
target_compile_options(MoleHero PRIVATE
    $<$<COMPILE_LANGUAGE:CXX>:/W4>
    $<$<COMPILE_LANGUAGE:CXX>:/permissive->
    $<$<COMPILE_LANGUAGE:CXX>:/utf-8>)
target_include_directories(MoleHero PRIVATE "${CMAKE_CURRENT_BINARY_DIR}")
target_link_libraries(MoleHero PRIVATE bcrypt comdlg32 ole32 shell32)
