cmake_minimum_required(VERSION 3.24)
project(MoleHeroDesktopClient LANGUAGES CXX RC)

if(NOT WIN32 OR NOT CMAKE_CXX_COMPILER_ID STREQUAL "MSVC" OR
   NOT CMAKE_CXX_COMPILER_ARCHITECTURE_ID STREQUAL "x64" OR NOT CMAKE_SIZEOF_VOID_P EQUAL 8)
    message(FATAL_ERROR "The desktop client requires MSVC x64 and the Windows SDK.")
endif()

set(MOLEHERO_RUFFLE_EXE "" CACHE FILEPATH "Verified native Actions executable")
set(MOLEHERO_RUFFLE_SHA "" CACHE STRING "Verified native Actions executable SHA-256")
set(MOLEHERO_WEBVIEW2_SDK "" CACHE PATH "Microsoft.Web.WebView2 1.0.3595.46 package directory")
string(TOLOWER "${MOLEHERO_RUFFLE_SHA}" _runtime_sha)
string(LENGTH "${_runtime_sha}" _sha_length)
if(NOT _sha_length EQUAL 64 OR _runtime_sha MATCHES "[^0-9a-f]")
    message(FATAL_ERROR "Provide the verified 64-digit runtime SHA-256.")
endif()

set(_header "${MOLEHERO_WEBVIEW2_SDK}/build/native/include/WebView2.h")
set(_loader "${MOLEHERO_WEBVIEW2_SDK}/build/native/x64/WebView2LoaderStatic.lib")
set(_web_license "${MOLEHERO_WEBVIEW2_SDK}/LICENSE.txt")
set(_web_notice "${MOLEHERO_WEBVIEW2_SDK}/NOTICE.txt")
set(_runtime_license "${CMAKE_CURRENT_SOURCE_DIR}/RUFFLE-LICENSE.md")
set(_ui "${CMAKE_CURRENT_SOURCE_DIR}/ui/index.html")
set(_host_patch "${CMAKE_CURRENT_SOURCE_DIR}/../../docs/ruffle-native-host-child.patch")
get_filename_component(_runtime_dir "${MOLEHERO_RUFFLE_EXE}" DIRECTORY)
set(_provenance "${_runtime_dir}/native-build-provenance.txt")
foreach(_path IN ITEMS "${MOLEHERO_RUFFLE_EXE}" "${_header}" "${_loader}" "${_web_license}"
                       "${_web_notice}" "${_runtime_license}" "${_ui}" "${_host_patch}" "${_provenance}")
    if(NOT EXISTS "${_path}" OR IS_DIRECTORY "${_path}" OR IS_SYMLINK "${_path}" OR
       "${_path}" MATCHES "[;\"\r\n]")
        message(FATAL_ERROR "Expected a safe regular build input: ${_path}")
    endif()
endforeach()
file(SHA256 "${MOLEHERO_RUFFLE_EXE}" _actual_runtime_sha)
file(SHA256 "${_host_patch}" _host_patch_sha)
file(READ "${_provenance}" _provenance_text)
string(FIND "${_provenance_text}" "executable-sha256=${_runtime_sha}" _exe_record)
string(FIND "${_provenance_text}" "docs/ruffle-native-host-child.patch sha256=${_host_patch_sha}" _patch_record)
if(NOT _actual_runtime_sha STREQUAL _runtime_sha OR _exe_record EQUAL -1 OR _patch_record EQUAL -1)
    message(FATAL_ERROR "Native runtime, provenance and current host patch do not match.")
endif()

file(SHA256 "${_runtime_license}" _runtime_license_sha)
file(SHA256 "${_ui}" _ui_sha)
file(SHA256 "${_web_license}" _web_license_sha)
file(SHA256 "${_web_notice}" _web_notice_sha)
file(TO_CMAKE_PATH "${MOLEHERO_RUFFLE_EXE}" _runtime_rc)
file(TO_CMAKE_PATH "${_runtime_license}" _license_rc)
file(TO_CMAKE_PATH "${_ui}" _ui_rc)
file(TO_CMAKE_PATH "${_web_license}" _web_license_rc)
file(TO_CMAKE_PATH "${_web_notice}" _web_notice_rc)

set(_rc "${CMAKE_CURRENT_BINARY_DIR}/client_embedded.rc")
set(_generated_header "${CMAKE_CURRENT_BINARY_DIR}/client_embedded.h")
file(GENERATE OUTPUT "${_rc}" CONTENT
    "// sha256: ${_runtime_sha} ${_runtime_license_sha} ${_ui_sha} ${_web_license_sha} ${_web_notice_sha}\n#pragma code_page(65001)\n1001 RCDATA \"${_runtime_rc}\"\n1002 RCDATA \"${_license_rc}\"\n1003 RCDATA \"${_ui_rc}\"\n1004 RCDATA \"${_web_license_rc}\"\n1005 RCDATA \"${_web_notice_rc}\"\n")
file(GENERATE OUTPUT "${_generated_header}" CONTENT
    "#pragma once\ninline constexpr wchar_t kRuntimeSha[] = L\"${_runtime_sha}\";\ninline constexpr wchar_t kRuntimeLicenseSha[] = L\"${_runtime_license_sha}\";\ninline constexpr wchar_t kWebLicenseSha[] = L\"${_web_license_sha}\";\ninline constexpr wchar_t kWebNoticeSha[] = L\"${_web_notice_sha}\";\n")
set_source_files_properties("${_rc}" "${_generated_header}" PROPERTIES GENERATED TRUE)
set(_resource_inputs "${MOLEHERO_RUFFLE_EXE}" "${_runtime_license}" "${_ui}" "${_web_license}" "${_web_notice}")
# Visual Studio regenerates the RC when an input hash changes; other generators also use OBJECT_DEPENDS.
set_property(DIRECTORY APPEND PROPERTY CMAKE_CONFIGURE_DEPENDS
    ${_resource_inputs} "${_host_patch}" "${_provenance}")
set_property(SOURCE "${_rc}" PROPERTY OBJECT_DEPENDS "${_resource_inputs}")

add_executable(MoleHeroDesktop WIN32 molehero_client.cpp shell_navigation.h shell_paths.h shell_viewport.h "${_rc}" "${_generated_header}")
set_target_properties(MoleHeroDesktop PROPERTIES CXX_STANDARD 20 CXX_STANDARD_REQUIRED YES
    CXX_EXTENSIONS NO MSVC_RUNTIME_LIBRARY MultiThreaded)
target_compile_definitions(MoleHeroDesktop PRIVATE UNICODE _UNICODE)
target_compile_options(MoleHeroDesktop PRIVATE
    $<$<COMPILE_LANGUAGE:CXX>:/W4> $<$<COMPILE_LANGUAGE:CXX>:/permissive-> $<$<COMPILE_LANGUAGE:CXX>:/utf-8>)
target_include_directories(MoleHeroDesktop PRIVATE "${MOLEHERO_WEBVIEW2_SDK}/build/native/include" "${CMAKE_CURRENT_BINARY_DIR}")
target_link_libraries(MoleHeroDesktop PRIVATE "${_loader}" bcrypt version advapi32 ole32 shell32 shlwapi uuid user32 ntdll)
