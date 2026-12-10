#pragma once

#include <windows.h>
#include <cwchar>
#include <cwctype>
#include <filesystem>
#include <string>
#include <string_view>

namespace shell_paths {
namespace fs = std::filesystem;

inline bool EnsureDirectory(const fs::path& path, std::wstring& error) {
    std::error_code ec;
    fs::create_directories(path, ec);
    if (ec || !fs::is_directory(path, ec) || ec) {
        error = L"无法创建程序数据目录：\n" + path.wstring();
        return false;
    }
    return true;
}

inline bool SameOrInside(std::wstring_view path, std::wstring_view parent) {
    if (parent.empty() || path.size() < parent.size() || _wcsnicmp(path.data(), parent.data(), parent.size()) != 0) return false;
    return path.size() == parent.size() || parent.back() == L'\\' || path[parent.size()] == L'\\';
}

inline bool SeparateGameAndState(const fs::path& movie, const fs::path& state, std::wstring& error) {
    std::error_code ec;
    const fs::path gameDir = fs::canonical(movie.parent_path(), ec);
    if (ec) { error = L"无法确定所选 SWF 的所在目录。"; return false; }
    const fs::path stateDir = fs::weakly_canonical(state, ec);
    if (ec) { error = L"无法确定程序数据目录。"; return false; }
    const std::wstring game = gameDir.wstring();
    const std::wstring data = stateDir.wstring();
    if (SameOrInside(game, data) || SameOrInside(data, game)) {
        error = L"客户端目录与程序数据目录重叠，请将本程序放在独立的游戏客户端目录。";
        return false;
    }
    return true;
}

// Returns the value passed to `--graphics`, defaulting to "auto".
//
// "auto" is Ruffle's Default backend: Vulkan first, with an automatic
// full-chain fallback to DX12 and GL. The launcher no longer pins DX12, so a
// machine whose Vulkan ICD is missing or broken still starts on DX12 or GL.
//
// `MOLEHERO_GRAPHICS` may override the backend so a build can be A/B tested
// against Vulkan without shipping a second binary. Only a small whitelist is
// accepted; anything else (including an empty or malformed value) keeps the
// default so a typo can never break startup.
inline std::wstring GraphicsBackend() {
    constexpr const wchar_t* kDefault = L"auto";
    wchar_t buffer[64]{};
    const DWORD length = GetEnvironmentVariableW(L"MOLEHERO_GRAPHICS", buffer, 64);
    if (length == 0 || length >= 64) return kDefault;
    std::wstring value(buffer, length);
    const size_t first = value.find_first_not_of(L" \t\r\n");
    if (first == std::wstring::npos) return kDefault;
    const size_t last = value.find_last_not_of(L" \t\r\n");
    value = value.substr(first, last - first + 1);
    for (wchar_t& c : value) c = static_cast<wchar_t>(towlower(c));
    if (value == L"auto" || value == L"default" || value == L"dx12" || value == L"vulkan" || value == L"gl") {
        return value;
    }
    return kDefault;
}

inline bool IsExpectedProfile(const wchar_t* actual, const fs::path& expected) {
    if (!actual) return false;
    std::error_code ec;
    const fs::path actualPath = fs::weakly_canonical(actual, ec);
    if (ec) return false;
    const fs::path expectedPath = fs::weakly_canonical(expected, ec);
    return !ec && _wcsicmp(actualPath.c_str(), expectedPath.c_str()) == 0;
}

inline bool PrepareShellProfile(const fs::path& movie, const fs::path& state,
                                const fs::path& saves, std::wstring& error) {
    if (!SeparateGameAndState(movie, state, error) ||
        !SeparateGameAndState(movie, saves, error)) return false;
    const fs::path profile = state / L"webview2";
    if (!SeparateGameAndState(movie, profile, error) || !EnsureDirectory(profile, error)) return false;
    // WebView2 honours this process environment variable over its API argument.
    if (!SetEnvironmentVariableW(L"WEBVIEW2_USER_DATA_FOLDER", profile.c_str())) {
        error = L"无法配置桌面界面数据目录。";
        return false;
    }
    return true;
}
} // namespace shell_paths
